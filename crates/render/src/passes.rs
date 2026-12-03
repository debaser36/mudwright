//! The main view's frame targets and the passes that end a frame (ENG-REN, Frame and passes,
//! Post-processing, Presentation).
//!
//! The 3D image is an HDR texture at the render size: the output size times the render scale,
//! each dimension rounded down (ENG-REN-023). It follows the output size, the window's size in
//! physical pixels, from the first frame drawn at a new size (ENG-REN-026). Frames drawn with
//! the world measure its luminance histogram for automatic exposure, which post-processing
//! multiplies it by (ENG-REN, Exposure). Post-processing then tone-maps it with Khronos PBR Neutral and applies color grading, both always on and not
//! settings (ENG-REN-040, ENG-REN-070), into an 8-bit image at the render size that holds
//! sRGB-encoded values. Below 100 % render scale, FSR 1 then upscales that image to one of the
//! [`OUTPUT_TEXTURES`] at the output size, which the present thread shows: EASU upscales it
//! into an image at the output size, and RCAS sharpens that into the output texture
//! (ENG-REN-023). At 100 %, the image is copied to the output texture as it is.
//!
//! Color grading looks each color up in the weather's two tables and blends the results
//! (ENG-REN-022). A table is a texture of [`GRADING_SIZE`] slices side by side, each
//! [`GRADING_SIZE`] texels square (ENG-REN, Post-processing). It grades with its finest level
//! loaded: a coarser level still holds every slice, only with fewer texels each. A table that
//! isn't uploaded yet, and a texture of another shape, grade as the neutral table; the latter
//! logs a warning once.
//!
//! With TAA, the jittered 3D image is first resolved against its history (see [`crate::taa`]),
//! and post-processing reads the resolved image. With SMAA, the post-processed image is
//! smoothed (see [`crate::smaa`]) before the scaling. Each frame follows the anti-aliasing mode
//! of its settings, so a change takes effect in the next frame drawn (ENG-REN-006).
//!
//! SSAO runs between the prepass and opaque shading (see [`crate::ssao`]), and bloom between
//! TAA's resolve and post-processing (see [`crate::bloom`]); both follow their settings in the
//! same way (ENG-REN-009).
//!
//! The 2D pass then draws the frame's 2D draw lists over the output texture, at the output
//! size whatever the render scale (see [`crate::draw2d`]); a frame drawn without the world
//! draws them too, over black. Before it, a frame drawn with the world draws the preview views
//! that its lists show (see [`crate::opaque`]'s `preview` module); a frame without the world
//! draws none.

use std::collections::HashSet;
use std::sync::Weak;

use crate::bloom::{BLOOM_STRENGTH, BloomPass, BloomTargets};
use crate::cluster::{ClusterInputs, ClusterPass};
use crate::custom::{CustomMaterialId, MaterialShader, ShaderError};
use crate::draw2d::pass::Pass2d;
use crate::draw2d::{DrawList2d, Image2dFormat, Image2dHandle};
use crate::exposure::pass::ExposurePass;
use mudwright_core::math::Vec2;

use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::maps::Table;
use crate::mesh::MeshData;
use crate::opaque::{
    self, DEPTH_FORMAT, MOTION_FORMAT, NORMAL_FORMAT, OpaquePass, REACTIVE_FORMAT,
};
use crate::prepare::Prepared;
use crate::present::OUTPUT_TEXTURES;
use crate::residency::TextureHandle;
use crate::scene::{MeshHandle, Scene};
use crate::settings::{AntiAliasing, GraphicsSettings};
use crate::shadow::pass::ShadowPass;
use crate::sky::ColorGrading;
use crate::sky::pass::SkyPass;
use crate::smaa::{SmaaPass, SmaaTargets};
use crate::ssao::{SsaoPass, SsaoTargets};
use crate::taa::{self, TaaPass};
use crate::texture::{TextureData, TextureLevel};
use crate::thumbnail::{ThumbnailPass, ThumbnailRequests};
use crate::timing::{GpuPass, GpuTimer, GpuTimes, TerrainShare};

/// The side of a color grading table's cube, in texels: a table texture holds this many slices
/// of this many texels square, side by side.
pub const GRADING_SIZE: u32 = 32;
/// The bytes of post-processing's uniform.
const POST_PARAMS: u64 = 32;

/// The format of the 3D image before post-processing.
pub(crate) const IMAGE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// The format of the post-processed image and the output textures: sRGB-encoded values.
pub(crate) const OUTPUT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const POST_SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/tonemap.wgsl"),
    include_str!("shaders/post.wgsl")
);
const FSR_SHADER: &str = concat!(
    include_str!("shaders/fullscreen.wgsl"),
    include_str!("shaders/fsr.wgsl")
);

/// The sizes of the last frame drawn, as render's statistics report them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameStats {
    /// The 3D image's size in pixels.
    pub image: (u32, u32),
    /// The output size, which the 3D image is upscaled to.
    pub output: (u32, u32),
}

/// The textures sized by the output, recreated when the output or render size changes.
struct Targets {
    image: GpuTexture,
    depth: GpuTexture,
    normals: GpuTexture,
    motion: GpuTexture,
    reactive: GpuTexture,
    graded: GpuTexture,
    smaa: SmaaTargets,
    ssao: SsaoTargets,
    bloom: BloomTargets,
    outputs: [GpuTexture; OUTPUT_TEXTURES],
    /// FSR 1's upscaling, while the render size is below the output size.
    fsr: Option<FsrTargets>,
    histogram: wgpu::BindGroup,
    stats: FrameStats,
}

/// FSR 1's image at the output size, which EASU upscales into and RCAS sharpens from.
struct FsrTargets {
    upscaled: GpuTexture,
    /// EASU reading the post-processed image.
    easu: wgpu::BindGroup,
    /// EASU reading SMAA's smoothed image.
    easu_smoothed: wgpu::BindGroup,
    rcas: wgpu::BindGroup,
}

/// The main view's frame targets and passes; created at Boot with every pipeline they use.
pub struct Passes {
    post_layout: wgpu::BindGroupLayout,
    post: wgpu::RenderPipeline,
    fsr_layout: wgpu::BindGroupLayout,
    easu: wgpu::RenderPipeline,
    rcas: wgpu::RenderPipeline,
    neutral: GpuTexture,
    lut_sampler: wgpu::Sampler,
    params: GpuBuffer,
    targets: Option<Targets>,
    skip_grading: bool,
    /// The textures warned about as grading tables of the wrong shape.
    odd_tables: HashSet<TextureHandle>,
    #[cfg(test)]
    slow: Option<crate::testing::Slow>,
    opaque: OpaquePass,
    clusters: ClusterPass,
    exposure: ExposurePass,
    shadows: ShadowPass,
    sky: SkyPass,
    taa: TaaPass,
    smaa: SmaaPass,
    ssao: SsaoPass,
    bloom: BloomPass,
    draw2d: Pass2d,
    thumbnail: ThumbnailPass,
    timer: GpuTimer,
}

impl std::fmt::Debug for Passes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Passes")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl Passes {
    /// Creates the pipelines, the neutral grading table, and the samplers.
    pub fn new(gpu: &mut Gpu) -> Self {
        let neutral = neutral_table(gpu);
        let params = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("post params"),
            size: POST_PARAMS,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let device = gpu.device();
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let texture = |binding, view_dimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension,
                multisampled: false,
            },
            count: None,
        };
        let sampler = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: fragment,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        };
        let post_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post"),
            entries: &[
                texture(0, wgpu::TextureViewDimension::D2),
                texture(1, wgpu::TextureViewDimension::D2),
                texture(2, wgpu::TextureViewDimension::D2),
                sampler(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: fragment,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                texture(5, wgpu::TextureViewDimension::D2),
            ],
        });
        let fsr_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fsr"),
            entries: &[texture(0, wgpu::TextureViewDimension::D2)],
        });
        let post = fullscreen_pipeline(
            device,
            "post",
            POST_SHADER,
            "tone_map_and_grade",
            &post_layout,
            OUTPUT_FORMAT,
        );
        let fsr = |entry| {
            fullscreen_pipeline(device, entry, FSR_SHADER, entry, &fsr_layout, OUTPUT_FORMAT)
        };
        let (easu, rcas) = (fsr("easu"), fsr("rcas"));
        let lut_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("grading"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            post_layout,
            post,
            fsr_layout,
            easu,
            rcas,
            neutral,
            lut_sampler,
            params,
            targets: None,
            skip_grading: false,
            odd_tables: HashSet::new(),
            #[cfg(test)]
            slow: None,
            opaque: OpaquePass::new(gpu),
            clusters: ClusterPass::new(gpu, crate::warn::DEVELOPMENT),
            exposure: ExposurePass::new(gpu),
            shadows: ShadowPass::new(gpu),
            sky: SkyPass::new(gpu),
            taa: TaaPass::new(gpu),
            smaa: SmaaPass::new(gpu),
            ssao: SsaoPass::new(gpu),
            bloom: BloomPass::new(gpu),
            draw2d: Pass2d::new(gpu),
            thumbnail: ThumbnailPass::new(gpu),
            timer: GpuTimer::new(gpu),
        }
    }

    /// Discards TAA's history after a frame that render skipped (ENG-REN, Presentation): call
    /// it for each skipped frame, before the next drawn one.
    pub fn skip_frame(&mut self) {
        self.taa.discard();
        self.draw2d.clear();
        self.thumbnail.requests().drop_pending();
    }

    /// Writes the next chunks of the scene's terrain, at most its cap (ENG-TER, Uploads), in a
    /// frame drawn without the world: [`Passes::draw_world`] does the same in its Uploads pass,
    /// and only a frame's first upload step writes anything.
    pub fn upload_terrain(&mut self, gpu: &mut Gpu, scene: &Scene) {
        self.opaque.upload_terrain(gpu, scene);
    }

    /// The terrain whose GPU data is complete, which the passes draw.
    pub fn uploaded_terrain(&self) -> Weak<mudwright_terrain::Terrain> {
        self.opaque.terrain().uploaded()
    }

    /// The terrain replacing the drawn one in a hot reload, once its GPU data is complete
    /// (ENG-TER, Hot reload).
    pub fn uploaded_next_terrain(&self) -> Weak<mudwright_terrain::Terrain> {
        self.opaque.terrain().uploaded_next()
    }

    /// The terrain bytes the last frame's upload step wrote: the per-frame upload log
    /// (ENG-TER-031).
    pub fn terrain_upload_bytes(&self) -> u64 {
        self.opaque.terrain().uploaded_bytes()
    }

    /// The queue that save thumbnails are requested through (ENG-REN, Presentation); the next
    /// frame drawn with the world serves the requests it finds.
    pub fn thumbnails(&self) -> ThumbnailRequests {
        self.thumbnail.requests().clone()
    }

    /// The sizes of the last frame drawn; zero before the first.
    pub fn stats(&self) -> FrameStats {
        self.targets.as_ref().map(|t| t.stats).unwrap_or_default()
    }

    /// Test hook for ENG-REN-040: skips color grading.
    pub fn skip_grading(&mut self, skip: bool) {
        self.skip_grading = skip;
    }

    /// Test hook: post-processing multiplies the 3D image by `multiplier` instead of the
    /// adapted exposure; `None` returns to adaptation.
    pub fn fix_exposure(&mut self, multiplier: Option<f32>) {
        self.exposure.fix(multiplier);
    }

    /// Uploads a mesh's geometry for drawing, replacing an earlier upload under the same
    /// handle; the old geometry is freed once the frames in flight have finished.
    pub fn upload_mesh(&mut self, gpu: &mut Gpu, mesh: MeshHandle, data: &MeshData) {
        self.opaque.upload_mesh(gpu, mesh, data);
    }

    /// Frees a mesh's geometry once the frames in flight that draw it have finished.
    pub fn remove_mesh(&mut self, gpu: &mut Gpu, mesh: MeshHandle) {
        self.opaque.remove_mesh(gpu, mesh);
    }

    /// Uploads a texture's base part for materials to draw with, replacing an earlier upload
    /// under the same handle; the old texture is freed once the frames in flight have
    /// finished. A failed texture uploads its kind's placeholder, which the assets crate gives
    /// in its place (ENG-REN-033).
    pub fn upload_texture(&mut self, gpu: &mut Gpu, texture: TextureHandle, data: &TextureData) {
        self.opaque.upload_texture(gpu, texture, data);
        self.draw2d.forget_texture(texture);
    }

    /// Uploads a texture with its loaded detail levels, finest first, as the texture stream
    /// does; false, with the earlier upload kept, when the GPU allocation failed.
    pub(crate) fn upload_texture_detail(
        &mut self,
        gpu: &mut Gpu,
        texture: TextureHandle,
        data: &TextureData,
        details: &[&TextureLevel],
    ) -> bool {
        let done = self
            .opaque
            .upload_texture_detail(gpu, texture, data, details);
        if done {
            self.draw2d.forget_texture(texture);
        }
        done
    }

    /// The bytes of the uploaded material textures.
    pub(crate) fn texture_bytes(&self) -> u64 {
        self.opaque.texture_bytes()
    }

    /// Frees a texture once the frames in flight that use it have finished; materials still
    /// using it draw the placeholder in its slot.
    pub fn remove_texture(&mut self, gpu: &mut Gpu, texture: TextureHandle) {
        self.opaque.remove_texture(gpu, texture);
        self.draw2d.forget_texture(texture);
    }

    /// Adds a 2D draw list to the next frame drawn, over the lists submitted before it. A
    /// skipped frame drops its lists.
    pub fn submit_2d(&mut self, list: DrawList2d) {
        self.draw2d.submit(list);
    }

    /// Creates a 2D image of `width` by `height` texels, all zero, for 2D draw lists to
    /// sample; `None` for a side of 0 or above the device's limit.
    pub fn create_image_2d(
        &mut self,
        gpu: &mut Gpu,
        width: u32,
        height: u32,
        format: Image2dFormat,
    ) -> Option<Image2dHandle> {
        self.draw2d.create_image(gpu, (width, height), format)
    }

    /// Writes `texels`, rows top to bottom in the image's format, into the part of a 2D image
    /// at `origin` of `size`, from the next frame drawn. False, writing nothing, for a removed
    /// image, a part outside it, or texels of the wrong length.
    pub fn write_image_2d(
        &mut self,
        gpu: &mut Gpu,
        image: Image2dHandle,
        origin: (u32, u32),
        size: (u32, u32),
        texels: &[u8],
    ) -> bool {
        self.draw2d.write_image(gpu, image, origin, size, texels)
    }

    /// Frees a 2D image once the frames in flight that draw it have finished; later draws of
    /// it draw nothing. False for a removed image.
    pub fn remove_image_2d(&mut self, gpu: &mut Gpu, image: Image2dHandle) -> bool {
        self.draw2d.remove_image(gpu, image)
    }

    /// Registers a custom material shader at startup and creates its pipelines (ENG-REN-008).
    /// A material uses it through [`crate::CustomMaterial`].
    pub fn register_material_shader(
        &mut self,
        gpu: &mut Gpu,
        shader: &MaterialShader,
    ) -> Result<CustomMaterialId, ShaderError> {
        self.opaque.register_custom(gpu, shader)
    }

    /// Recompiles a changed custom material shader in a development build, so the next frame
    /// draws with it (ENG-REN-032). A shader that fails to compile keeps its previous version,
    /// and the error, naming the file, line, and column, is logged and returned (ENG-REN-068).
    /// False for an unknown shader.
    pub fn reload_material_shader(
        &mut self,
        gpu: &mut Gpu,
        id: CustomMaterialId,
        source: &str,
    ) -> Result<bool, ShaderError> {
        match self.opaque.reload_custom(gpu, id, source) {
            None => Ok(false),
            Some(Ok(())) => Ok(true),
            Some(Err(e)) => {
                log::error!("{e}");
                Err(e)
            }
        }
    }

    /// The preview views drawn in the last frame drawn: those that its 2D draw lists showed
    /// (ENG-REN-011).
    pub fn previews_drawn(&self) -> usize {
        self.opaque.previews_drawn()
    }

    /// The main view's primitive draws issued in the last frame drawn with the world.
    pub fn main_view_draws(&self) -> usize {
        self.opaque.draws()
    }

    /// Test hook for ENG-REN-002: shades each pixel with every light in view, instead of its
    /// cluster's, as a reference render.
    pub fn sum_all_lights(&mut self, on: bool) {
        self.opaque.sum_all_lights(on);
    }

    /// The GPU time of each pass in the newest frame whose timestamps were read back, usually
    /// two frames old; `None` before the first, and on a GPU without timestamp queries.
    pub fn gpu_times(&self) -> Option<GpuTimes> {
        self.timer.latest()
    }

    /// Draws a frame without world geometry into output texture `texture` (from
    /// [`crate::Presenter`]) at `output`, the window's size in physical pixels, and submits it;
    /// call after [`Gpu::begin_frame`]. An output without area draws and submits nothing.
    pub fn draw(
        &mut self,
        gpu: &mut Gpu,
        output: (u32, u32),
        settings: &GraphicsSettings,
        texture: usize,
    ) -> FrameStats {
        self.draw_frame(gpu, None, output, settings, texture)
    }

    /// Draws a frame of `scene`, which `prepared` came from with the 3D image's aspect ratio,
    /// like [`Passes::draw`].
    pub fn draw_world(
        &mut self,
        gpu: &mut Gpu,
        scene: &Scene,
        prepared: &Prepared,
        output: (u32, u32),
        settings: &GraphicsSettings,
        texture: usize,
    ) -> FrameStats {
        self.draw_frame(gpu, Some((scene, prepared)), output, settings, texture)
    }

    fn draw_frame(
        &mut self,
        gpu: &mut Gpu,
        world: Option<(&Scene, &Prepared)>,
        output: (u32, u32),
        settings: &GraphicsSettings,
        texture: usize,
    ) -> FrameStats {
        if world.is_none() || output.0 == 0 || output.1 == 0 || texture >= OUTPUT_TEXTURES {
            // A frame that draws no 3D image gives the saves serialized in it no thumbnail.
            self.thumbnail.requests().drop_pending();
        }
        if output.0 == 0 || output.1 == 0 || texture >= OUTPUT_TEXTURES {
            self.draw2d.clear();
            return self.stats();
        }
        let stats = FrameStats {
            image: settings.render_size(output),
            output,
        };
        let grading = world.map_or_else(ColorGrading::default, |(_, p)| p.weather.grading);
        self.warn_odd_tables(grading);
        if self.targets.as_ref().is_none_or(|t| t.stats != stats) {
            self.resize(gpu, stats);
        }
        let Some(targets) = &self.targets else {
            self.draw2d.clear();
            self.thumbnail.requests().drop_pending();
            return stats;
        };

        // Frames without the world measure nothing, so they keep the exposure.
        let exposure = match world {
            Some((scene, _)) => self
                .exposure
                .adapt(scene.frame_seconds, scene.camera_exposure_bias()),
            None => self.exposure.current(),
        };
        let bloom_on = world.is_some() && settings.bloom;
        let bloom = if bloom_on {
            BLOOM_STRENGTH / targets.bloom.count() as f32
        } else {
            0.0
        };
        let neutral = self
            .neutral
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let sides = [grading.from, grading.to].map(|t| {
            let (_, side, decoded) = table(&self.opaque, &neutral, t);
            (side, decoded)
        });
        let mut params = [0u8; POST_PARAMS as usize];
        params[0..4].copy_from_slice(&exposure.to_le_bytes());
        params[4..8].copy_from_slice(&grading.blend.clamp(0.0, 1.0).to_le_bytes());
        params[8..12].copy_from_slice(&u32::from(!self.skip_grading).to_le_bytes());
        params[12..16].copy_from_slice(&bloom.to_le_bytes());
        for (i, (side, decoded)) in sides.into_iter().enumerate() {
            let side = side as f32;
            params[16 + 4 * i..20 + 4 * i].copy_from_slice(&side.to_le_bytes());
            let decoded = u32::from(decoded);
            params[24 + 4 * i..28 + 4 * i].copy_from_slice(&decoded.to_le_bytes());
        }
        gpu.queue().write_buffer(&self.params.buffer, 0, &params);

        let mut encoder = gpu
            .device()
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("frame"),
            });
        #[cfg(test)]
        if let Some(slow) = &self.slow {
            slow.record(&mut encoder);
        }
        let timer = &mut self.timer;
        timer.begin(gpu.frame());
        let taa_on = world.is_some() && settings.anti_aliasing == AntiAliasing::Taa;
        let smaa_on = world.is_some() && settings.anti_aliasing == AntiAliasing::Smaa;
        let jitter = match world {
            Some((scene, _)) if taa_on => self.taa.begin(gpu, stats.image, scene.camera.cut),
            _ => {
                self.taa.discard();
                Vec2::ZERO
            }
        };
        let mut post_source = &targets.image.texture;
        self.opaque.clear_previews();
        if let Some((scene, prepared)) = world {
            let frame_targets = opaque::Targets {
                depth: &targets.depth.texture,
                normals: &targets.normals.texture,
                motion: &targets.motion.texture,
                reactive: &targets.reactive.texture,
                image: &targets.image.texture,
                ao: &targets.ssao.ao.texture,
            };
            let shown = self.draw2d.shown_previews();
            timer.mark(&mut encoder, GpuPass::Uploads);
            self.opaque.sync_terrain(gpu, scene, prepared);
            self.opaque
                .record_skinning(gpu, &mut encoder, scene, prepared, shown);
            // Ground cover's scatter counts against opaque shading (ENG-TER, Budget).
            if self.opaque.terrain().has_cover() {
                let share = Some(TerrainShare::Cover);
                timer.mark_share(&mut encoder, GpuPass::OpaqueShading, share);
            }
            self.opaque
                .record_cover(gpu, &mut encoder, settings.draw_distance_scale());
            timer.mark(&mut encoder, GpuPass::Sky);
            let image = &targets.image.texture;
            self.sky
                .record_tables(gpu, &mut encoder, (scene, prepared), image, &self.opaque);
            let shared = opaque::Shared {
                clusters: &self.clusters,
                shadows: &self.shadows,
                sky: self.sky.cube(),
                ao: &targets.ssao.ao.texture,
            };
            timer.mark(&mut encoder, GpuPass::Reflections);
            self.opaque.record_probes(gpu, &mut encoder, scene, &shared);
            timer.mark(&mut encoder, GpuPass::Shadows);
            self.shadows.record(
                gpu,
                (&mut encoder, &mut *timer),
                scene,
                prepared,
                &self.opaque,
                settings,
            );
            timer.mark(&mut encoder, GpuPass::Prepass);
            self.opaque.record_prepass(
                gpu,
                &mut encoder,
                scene,
                prepared,
                &self.clusters,
                &self.shadows,
                self.sky.cube(),
                &frame_targets,
                (jitter, &mut *timer),
            );
            timer.mark(&mut encoder, GpuPass::Ssao);
            self.ssao.record(
                gpu,
                &mut encoder,
                &targets.ssao,
                &scene.camera,
                settings.ssao,
            );
            let aspect = stats.image.0 as f32 / stats.image.1 as f32;
            let inputs = ClusterInputs::gather(scene, prepared, aspect);
            timer.mark(&mut encoder, GpuPass::Clusters);
            self.clusters.record(gpu, &mut encoder, &inputs);
            timer.mark(&mut encoder, GpuPass::OpaqueShading);
            self.opaque
                .take_sky_ambient(&mut encoder, self.sky.ambient());
            self.opaque
                .record_shading(&mut encoder, &frame_targets, timer);
            timer.mark(&mut encoder, GpuPass::Sky);
            self.sky.record(
                gpu,
                &mut encoder,
                &targets.image.texture,
                &targets.depth.texture,
            );
            timer.mark(&mut encoder, GpuPass::Transparent);
            self.opaque.record_transparent(&mut encoder, &frame_targets);
            let shared = opaque::Shared {
                clusters: &self.clusters,
                shadows: &self.shadows,
                sky: self.sky.cube(),
                ao: &targets.ssao.ao.texture,
            };
            timer.mark(&mut encoder, GpuPass::Previews);
            self.opaque
                .record_previews(gpu, &mut encoder, scene, prepared, shown, &shared);
            timer.mark(&mut encoder, GpuPass::Post);
            self.exposure
                .record(gpu, &mut encoder, &targets.histogram, stats.image);
            if taa_on {
                let inputs = taa::Inputs {
                    image: &targets.image.texture,
                    motion: &targets.motion.texture,
                    depth: &targets.depth.texture,
                    reactive: &targets.reactive.texture,
                    exposure,
                    near: scene.camera.near,
                    far: scene.camera.far,
                };
                if let Some(resolved) = self.taa.record(gpu, &mut encoder, &inputs) {
                    post_source = resolved;
                }
            }
        }
        timer.mark(&mut encoder, GpuPass::Post);
        if bloom_on {
            self.bloom
                .record(gpu.device(), &mut encoder, &targets.bloom, post_source);
        }
        let [from, to] = [grading.from, grading.to].map(|t| table(&self.opaque, &neutral, t).0);
        let post = Post {
            layout: &self.post_layout,
            tables: [from, to],
            sampler: &self.lut_sampler,
            params: &self.params,
            image: post_source,
            bloom: targets.bloom.result(),
        }
        .bind_group(gpu.device());
        fullscreen_pass(&mut encoder, "post", &targets.graded, &self.post, &post);
        let source = if smaa_on {
            self.smaa.record(&mut encoder, &targets.smaa);
            &targets.smaa.smoothed
        } else {
            &targets.graded
        };
        let output = &targets.outputs[texture];
        match &targets.fsr {
            Some(fsr) => {
                let easu = if smaa_on {
                    &fsr.easu_smoothed
                } else {
                    &fsr.easu
                };
                fullscreen_pass(&mut encoder, "easu", &fsr.upscaled, &self.easu, easu);
                fullscreen_pass(&mut encoder, "rcas", output, &self.rcas, &fsr.rcas);
            }
            None => encoder.copy_texture_to_texture(
                source.texture.as_image_copy(),
                output.texture.as_image_copy(),
                output.texture.size(),
            ),
        }
        // The finished 3D image, before the 2D pass draws screens and menus over it.
        let readback = self.thumbnail.record(gpu, &mut encoder, &output.texture);
        let previews = self.opaque.preview_views();
        timer.mark(&mut encoder, GpuPass::TwoD);
        self.draw2d
            .record(gpu, &mut encoder, output, &self.opaque, previews);
        let timed = timer.finish(&mut encoder);
        gpu.submit_frame([encoder.finish()]);
        if timed {
            timer.start_readback();
        }
        if let Some(readback) = readback {
            readback.start();
        }
        stats
    }

    /// Replaces the targets with ones of the new sizes; the old ones are freed once the frames
    /// in flight that use them have finished (ENG-REN-061).
    fn resize(&mut self, gpu: &mut Gpu, stats: FrameStats) {
        if let Some(old) = self.targets.take() {
            gpu.release_texture(old.image);
            gpu.release_texture(old.depth);
            gpu.release_texture(old.normals);
            gpu.release_texture(old.motion);
            gpu.release_texture(old.reactive);
            gpu.release_texture(old.graded);
            old.smaa.release(gpu);
            old.ssao.release(gpu);
            old.bloom.release(gpu);
            for output in old.outputs {
                gpu.release_output_texture(output);
            }
            if let Some(fsr) = old.fsr {
                gpu.release_texture(fsr.upscaled);
            }
        }
        let attachment =
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING;
        let image = create_2d(
            gpu,
            "3D image",
            stats.image,
            IMAGE_FORMAT,
            attachment | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        );
        let prepass = attachment | wgpu::TextureUsages::COPY_SRC;
        let depth = create_2d(gpu, "depth", stats.image, DEPTH_FORMAT, prepass);
        let normals = create_2d(gpu, "normals", stats.image, NORMAL_FORMAT, prepass);
        let motion = create_2d(gpu, "motion vectors", stats.image, MOTION_FORMAT, prepass);
        let reactive = create_2d(gpu, "reactive mask", stats.image, REACTIVE_FORMAT, prepass);
        let graded = create_2d(
            gpu,
            "post-processed image",
            stats.image,
            OUTPUT_FORMAT,
            attachment | wgpu::TextureUsages::COPY_SRC,
        );
        let outputs = std::array::from_fn(|_| {
            create_2d(
                gpu,
                "output",
                stats.output,
                OUTPUT_FORMAT,
                attachment | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            )
        });
        let smaa = self.smaa.targets(gpu, &graded, stats.image);
        let ssao = self
            .ssao
            .targets(gpu, &depth.texture, &normals.texture, stats.image);
        let bloom = self.bloom.targets(gpu, stats.image);
        let fsr = (stats.image != stats.output).then(|| {
            let upscaled = create_2d(
                gpu,
                "upscaled image",
                stats.output,
                OUTPUT_FORMAT,
                attachment,
            );
            let device = gpu.device();
            FsrTargets {
                easu: self.fsr_bind_group(device, &graded),
                easu_smoothed: self.fsr_bind_group(device, &smaa.smoothed),
                rcas: self.fsr_bind_group(device, &upscaled),
                upscaled,
            }
        });
        let histogram = self.exposure.bind_group(gpu, &image);
        self.targets = Some(Targets {
            histogram,
            image,
            depth,
            normals,
            motion,
            reactive,
            graded,
            smaa,
            ssao,
            bloom,
            outputs,
            fsr,
            stats,
        });
    }

    /// An FSR 1 pass's bind group, reading `source`.
    fn fsr_bind_group(&self, device: &crate::gpu::Device, source: &GpuTexture) -> wgpu::BindGroup {
        let view = source
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fsr"),
            layout: &self.fsr_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            }],
        })
    }

    /// Warns once for each texture of the wrong shape that `grading` uses as a table.
    fn warn_odd_tables(&mut self, grading: ColorGrading) {
        for t in [grading.from, grading.to].into_iter().flatten() {
            if matches!(self.opaque.grading_table(t), Table::Other) && self.odd_tables.insert(t) {
                log::warn!(
                    "color grading table {t:?} isn't an uncompressed {}x{GRADING_SIZE} texture; \
                     the neutral table grades in its place",
                    GRADING_SIZE * GRADING_SIZE
                );
            }
        }
    }
}

impl Passes {
    /// Test hook for ENG-REN-061: keeps the GPU busy for `iterations` steps each frame.
    #[cfg(test)]
    pub(crate) fn slow_gpu(&mut self, gpu: &mut Gpu, iterations: u32) {
        self.slow = Some(crate::testing::Slow::new(gpu, iterations));
    }

    /// The clusters that overflowed in the latest frame read back, a few frames late; empty
    /// outside development builds (ENG-REN-045, ENG-REN-084).
    pub fn cluster_overflow(&self) -> &[crate::cluster::ClusterOverflow] {
        self.clusters.overflow()
    }

    /// The prepass, opaque shading, and the GPU meshes.
    #[cfg(test)]
    pub(crate) fn opaque(&self) -> &OpaquePass {
        &self.opaque
    }

    /// TAA's resolve.
    #[cfg(test)]
    pub(crate) fn taa(&mut self) -> &mut TaaPass {
        &mut self.taa
    }

    /// The exposure multiplier of the last frame drawn.
    #[cfg(test)]
    pub(crate) fn exposure_multiplier(&self) -> f32 {
        self.exposure.current()
    }

    /// SSAO's occlusion in the last frame drawn with the world.
    #[cfg(test)]
    pub(crate) fn ambient_occlusion(&self) -> Option<&wgpu::Texture> {
        self.targets.as_ref().map(|t| &t.ssao.ao.texture)
    }

    /// The prepass's depth.
    #[cfg(any(test, feature = "testkit"))]
    pub(crate) fn depth(&self) -> Option<&wgpu::Texture> {
        self.targets.as_ref().map(|t| &t.depth.texture)
    }

    /// The 3D image, before post-processing.
    #[cfg(test)]
    pub(crate) fn image(&self) -> Option<&wgpu::Texture> {
        self.targets.as_ref().map(|t| &t.image.texture)
    }

    /// The reactive mask of the last frame drawn with the world.
    #[cfg(test)]
    pub(crate) fn reactive(&self) -> Option<&wgpu::Texture> {
        self.targets.as_ref().map(|t| &t.reactive.texture)
    }

    /// The motion vector target of the prepass.
    #[cfg(test)]
    pub(crate) fn motion(&self) -> Option<&wgpu::Texture> {
        self.targets.as_ref().map(|t| &t.motion.texture)
    }

    /// The texture of preview view `index`, while it has one.
    #[cfg(test)]
    pub(crate) fn preview_texture(&self, index: usize) -> Option<&wgpu::Texture> {
        self.opaque.preview_texture(index)
    }

    /// Output texture `index`.
    pub(crate) fn output(&self, index: usize) -> Option<&wgpu::Texture> {
        self.targets
            .as_ref()
            .and_then(|t| t.outputs.get(index))
            .map(|t| &t.texture)
    }
}

/// The view that grades for table `texture`, the side of its slices at the level sampled, and
/// whether sampling decodes its sRGB values; `neutral` for none.
fn table<'a>(
    opaque: &'a OpaquePass,
    neutral: &'a wgpu::TextureView,
    texture: Option<TextureHandle>,
) -> (&'a wgpu::TextureView, u32, bool) {
    match texture.map(|t| opaque.grading_table(t)) {
        Some(Table::Loaded(view, side)) => (view, side, true),
        _ => (neutral, GRADING_SIZE, false),
    }
}

/// What post-processing reads in a frame.
struct Post<'a> {
    layout: &'a wgpu::BindGroupLayout,
    /// The grading tables blended from and to.
    tables: [&'a wgpu::TextureView; 2],
    sampler: &'a wgpu::Sampler,
    params: &'a GpuBuffer,
    /// The 3D image, or TAA's resolve of it.
    image: &'a wgpu::Texture,
    /// Bloom's blur.
    bloom: &'a wgpu::TextureView,
}

impl Post<'_> {
    fn bind_group(&self, device: &crate::gpu::Device) -> wgpu::BindGroup {
        let image = self
            .image
            .create_view(&wgpu::TextureViewDescriptor::default());
        let view = wgpu::BindingResource::TextureView;
        let resources = [
            view(&image),
            view(self.tables[0]),
            view(self.tables[1]),
            wgpu::BindingResource::Sampler(self.sampler),
            self.params.buffer.as_entire_binding(),
            view(self.bloom),
        ];
        let entries: Vec<_> = (0..)
            .zip(resources)
            .map(|(binding, resource)| wgpu::BindGroupEntry { binding, resource })
            .collect();
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post"),
            layout: self.layout,
            entries: &entries,
        })
    }
}

pub(crate) fn create_2d(
    gpu: &mut Gpu,
    label: &str,
    size: (u32, u32),
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> GpuTexture {
    gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

/// The engine's neutral grading table: each texel holds its own coordinates, so grading with
/// it changes nothing. Its half floats hold them more exactly than a game's 8-bit table.
fn neutral_table(gpu: &mut Gpu) -> GpuTexture {
    let side = GRADING_SIZE;
    let size = wgpu::Extent3d {
        width: side * side,
        height: side,
        depth_or_array_layers: 1,
    };
    let table = gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some("neutral grading table"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let step = |i: u32| f16_bits(i as f32 / (side - 1) as f32).to_le_bytes();
    let mut data = Vec::with_capacity((side * side * side * 8) as usize);
    for g in 0..side {
        for b in 0..side {
            for r in 0..side {
                for channel in [step(r), step(g), step(b), f16_bits(1.0).to_le_bytes()] {
                    data.extend_from_slice(&channel);
                }
            }
        }
    }
    gpu.queue().write_texture(
        table.texture.as_image_copy(),
        &data,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(side * side * 8),
            rows_per_image: None,
        },
        size,
    );
    table
}

pub(crate) fn fullscreen_pipeline(
    device: &crate::gpu::Device,
    label: &str,
    source: &str,
    fragment: &str,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
) -> wgpu::RenderPipeline {
    fullscreen_pipeline_blended(device, label, source, fragment, layout, format, None)
}

/// A full-screen pipeline whose output is blended into its target with `blend`.
pub(crate) fn fullscreen_pipeline_blended(
    device: &crate::gpu::Device,
    label: &str,
    source: &str,
    fragment: &str,
    layout: &wgpu::BindGroupLayout,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some(label),
        bind_group_layouts: &[Some(layout)],
        immediate_size: 0,
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(&pipeline_layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("fullscreen"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// Records a pass that draws one full-screen triangle into `target`.
pub(crate) fn fullscreen_pass(
    encoder: &mut wgpu::CommandEncoder,
    label: &str,
    target: &GpuTexture,
    pipeline: &wgpu::RenderPipeline,
    bind_group: &wgpu::BindGroup,
) {
    let view = target
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
        multiview_mask: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, &[]);
    pass.draw(0..3, 0..1);
}

/// The IEEE half-precision bits of `value`, rounded to nearest; values below half's normal
/// range become zero and values above it infinity.
pub(crate) fn f16_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if exponent < 1 {
        return sign;
    }
    if exponent >= 31 {
        return sign | 0x7c00;
    }
    // A carry from rounding the mantissa moves into the exponent, which is still correct.
    let mantissa = (bits & 0x7f_ffff) + 0x1000;
    sign | (((exponent as u32) << 10) + (mantissa >> 13)).min(0x7c00) as u16
}

#[cfg(test)]
mod draw2d_tests;
#[cfg(test)]
mod lifetime_tests;
#[cfg(test)]
mod pipeline_tests;
#[cfg(test)]
mod post_tests;
#[cfg(test)]
mod tests;
