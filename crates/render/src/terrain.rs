//! Terrain (ENG-TER, Drawing and level of detail, Holes): the region's cooked terrain on the
//! GPU, the blocks each pass draws, and its draws in the shadow cascades, the prepass, and
//! opaque shading.
//!
//! Render uploads the height grid whole, as a 16-bit integer texture, and the hole mask as
//! packed bits in an integer texture, 32 cells along X per texel, since the GPU has no one-bit
//! format. The upload runs in chunks, at most the scene's cap per frame, in every frame drawn,
//! with the world or without it (see `upload`), and the passes draw the terrain once its GPU
//! data is complete; the scene's report of it tells the world layer when the terrain counts as
//! loaded (ENG-TER, Uploads). Each frame, [`Scene::prepare`] walks the
//! quadtree for the main view and for each shadow cascade, which draws terrain one level
//! coarser (see [`mudwright_terrain::Lod`]), and each pass draws its blocks with one instanced
//! draw of the shared block mesh. The vertex shader raises and blends each vertex as
//! `Lod::vertex` does (`shaders/terrain.wgsl`), and every pass discards the pixels of hole
//! cells and of blocks' parts beyond the grid. Shading calls the engine's lighting function,
//! so local lights, shadows, interior volumes, decals, wetness, and the fog pass apply to
//! terrain as to the standard material.
//!
//! The weight points are uploaded with the heights, 5 bytes each as cooked: the layer indices
//! and the first two weights in a 32-bit texel, the third weight in an 8-bit one. A terrain
//! without weight images uploads one point of layer 0 alone, which every pixel reads. Shading
//! blends the layers of the four weight points around a pixel by their distance, keeps the
//! four strongest, and samples each one's textures, tiled by its tiling size, through the three
//! binding arrays of ADR-0036. Beyond the far shading distance, the color map alone shades:
//! its color and roughness, which span the grid's extent edge to edge, with the ground's own
//! normal. The two blend over the last 30 m before that distance, measured from the camera.
//! The prepass writes the ground's own normal, without the layers' normal maps.
//!
//! The scene names the layers' and the color map's textures ([`TerrainTextures`]). A texture it
//! names that isn't uploaded shows the checkerboard placeholder, as a material's does; a layer
//! it names none for, and distant ground without a color map, shade as a neutral, rough
//! dielectric.
//!
//! Ground cover's scatter, a compute pass after skinning, reads the terrain through the same
//! bind group (see `cover`), and ground cover draws the meshes the scene names for its kinds
//! ([`CoverMesh`]) in the prepass and opaque shading, after the terrain (see `crate::opaque`'s
//! `cover`).

use std::ops::Range;
use std::sync::{Arc, Weak};

use mudwright_core::math::{Mat4, Vec4};
use mudwright_terrain::source::MAX_LAYERS;
use mudwright_terrain::{Block, Lod, LodView, Terrain, mesh_indices};

use crate::gpu::{Device, Gpu, GpuBuffer, GpuTexture};
use crate::maps::MaterialMaps;
use crate::material::MaterialHandle;
use crate::opaque::{DEPTH_FORMAT, DRAW_BYTES, MOTION_FORMAT, NORMAL_FORMAT};
use crate::passes::{IMAGE_FORMAT, create_2d};
use crate::prepare::Prepared;
use crate::residency::TextureHandle;
use crate::scene::{MeshHandle, Scene};
use crate::shadow::Cascade;
use crate::shadow::pass::{CASCADE_SIZE, cascade_matrix, caster_depth};

#[cfg(test)]
mod capture;
mod cover;
#[cfg(test)]
mod cover_tests;
#[cfg(test)]
mod gpu_tests;
#[cfg(test)]
mod layer_tests;
#[cfg(test)]
mod tests;
mod upload;
#[cfg(test)]
mod upload_tests;

pub(crate) use cover::{CoverDraw, draw_layout as cover_draw_layout};
pub use upload::{TERRAIN_UPLOAD_CAP_LOADING, TERRAIN_UPLOAD_CAP_OTHER};

const COMMON: &str = include_str!("shaders/terrain.wgsl");
const DRAW_SHADER: &str = include_str!("shaders/terrain_draw.wgsl");
const SHADOW_SHADER: &str = include_str!("shaders/terrain_shadow.wgsl");
/// The directive the draw shader's binding arrays of layer textures need, which must come
/// before everything else in the module.
const ENABLE: &str = "enable wgpu_binding_array;\n";
/// The terrain uniform: four vectors, two sets of eight levels' ranges, the shading vector,
/// and the sixteen layers' tiling sizes.
const UNIFORM_BYTES: u64 = 4 * 16 + 4 * 16 + 16 + 4 * 16;
/// The byte offset of the terrain's index in the opaque draw buffer, in the uniform.
const DRAW_OFFSET: u64 = 2 * 16 + 4;
/// The byte offset of the view the opaque shading shows, in the uniform.
const VIEW_OFFSET: usize = 3 * 16 + 4;
/// The distance in meters over which layer shading blends into the color map's, ending at the
/// far shading distance (ENG-TER-013).
const FAR_BLEND: f32 = 30.0;
/// The elements of the terrain's three binding arrays of layer textures (ADR-0036).
pub(crate) const LAYER_BINDINGS: u32 = 3 * MAX_LAYERS as u32;
/// A block in the block buffer: its level, first cell along X and Z, and view.
const BLOCK_BYTES: u64 = 16;
/// The block buffer's first capacity, in blocks; it doubles when a frame needs more.
const FIRST_BLOCKS: u64 = 1024;
/// The levels whose ranges the uniform holds per view: a maximum-size grid's root is level 7.
const RANGES: u32 = 8;
/// The bytes of the shadow uniform's cascade matrices, which the terrain's shadow draws read.
const CASCADE_BYTES: u64 = 4 * 64;

/// The textures of one terrain layer, as the scene's textures (ENG-TER, Material layers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerrainLayerTextures {
    /// The base color texture.
    pub base_color: TextureHandle,
    /// The tangent-space normal texture.
    pub normal: TextureHandle,
    /// The occlusion, roughness, and metallic texture.
    pub orm: TextureHandle,
}

/// The textures the scene's terrain shades with (see [`crate::terrain`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainTextures {
    /// Entry n is layer n's textures; a layer without an entry shades as a neutral surface.
    pub layers: Vec<TerrainLayerTextures>,
    /// The color map, whose color and roughness shade distant ground (ENG-TER, Drawing and
    /// level of detail); without one, distant ground shades as a neutral surface.
    pub color_map: Option<TextureHandle>,
}

/// The mesh one kind of the terrain's ground cover draws with, and its materials, as an
/// instance's (ENG-TER, Ground cover).
#[derive(Debug, Clone, PartialEq)]
pub struct CoverMesh {
    /// The mesh.
    pub mesh: MeshHandle,
    /// Entry n is primitive n's material; the last stands in for the primitives beyond.
    pub materials: Arc<[MaterialHandle]>,
}

/// What the terrain's opaque shading shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TerrainView {
    /// The lit surface.
    #[default]
    Shaded,
    /// The shading path, unlit: red is the share of layer shading, blue the color map's.
    ShadingPath,
}

/// The terrain blocks the frame's passes draw (ENG-TER, Drawing and level of detail).
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TerrainBlocks {
    /// The main view's blocks.
    pub main: Vec<Block>,
    /// Each shadow cascade's blocks, near to far, one level coarser than the main view's.
    pub cascades: Vec<Vec<Block>>,
}

/// The six planes of the volume that a view-projection maps into wgpu's clip volume, each
/// pointing inward, as [`LodView::planes`] takes them.
pub(crate) fn planes(m: Mat4) -> [Vec4; 6] {
    let (x, y, z, w) = (m.row(0), m.row(1), m.row(2), m.row(3));
    [w + x, w - x, w + y, w - y, z, w - z].map(|p| p / p.truncate().length().max(f32::MIN_POSITIVE))
}

impl Scene {
    /// The blocks of the scene's terrain that the main view, of this width-to-height ratio,
    /// and each of `cascades` draw; none without a terrain.
    pub(crate) fn prepare_terrain(&self, aspect: f32, cascades: &[Cascade]) -> TerrainBlocks {
        let Some(terrain) = &self.terrain else {
            return TerrainBlocks::default();
        };
        let select = |m: Mat4, finest_level: u32| {
            let planes = planes(m);
            let view = LodView {
                camera: self.camera.position,
                planes: &planes,
                view_distance: self.view_distance,
                finest_level,
            };
            let mut out = Vec::new();
            Lod::new(terrain, finest_level).select(terrain, &view, &mut out);
            out
        };
        TerrainBlocks {
            main: select(crate::opaque::view_proj(&self.camera, aspect), 0),
            cascades: cascades
                .iter()
                .map(|c| select(cascade_matrix(c, CASCADE_SIZE).0, 1))
                .collect(),
        }
    }
}

/// A terrain's GPU data.
struct GpuTerrain {
    /// The terrain it was uploaded from.
    source: Weak<Terrain>,
    heights: GpuTexture,
    holes: GpuTexture,
    /// Each weight point's layer indices and first two weights.
    weights: GpuTexture,
    /// Each weight point's third weight.
    third: GpuTexture,
    /// The uniform's bytes, without the camera's position, which each frame sets, and the
    /// terrain's index in the opaque draw buffer, which the prepass sets.
    uniform: Vec<u8>,
    /// How many of the scene's terrain patches its heights hold.
    #[cfg(feature = "editor")]
    patched: usize,
}

/// Which pipeline a main-view pass draws the terrain with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerrainStage {
    Prepass,
    Shade,
}

/// The textures that stand in for those the scene doesn't name: a neutral base color, a flat
/// normal, a rough dielectric's `orm`, and a neutral color map.
struct Defaults {
    base_color: wgpu::TextureView,
    normal: wgpu::TextureView,
    orm: wgpu::TextureView,
    color_map: wgpu::TextureView,
    /// The textures the views are of, kept alive with them.
    _textures: [GpuTexture; 4],
}

/// The terrain's pipelines, its GPU data, and the frame's blocks.
pub(crate) struct TerrainPass {
    layout: wgpu::BindGroupLayout,
    layer_layout: wgpu::BindGroupLayout,
    cascade_layout: wgpu::BindGroupLayout,
    /// The layer textures' sampler, which repeats, and the color map's, which clamps.
    samplers: [wgpu::Sampler; 2],
    defaults: Defaults,
    /// Ground cover's scatter, which reads the terrain's bind group.
    cover: cover::CoverScatter,
    prepass: wgpu::RenderPipeline,
    shade: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    indices: GpuBuffer,
    uniform: GpuBuffer,
    blocks: GpuBuffer,
    /// The scene's terrain, once its GPU data is complete.
    terrain: Option<GpuTerrain>,
    /// The scene's terrain while its GPU data is being uploaded.
    upload: Option<upload::Upload>,
    /// The frame of the last upload step, and the terrain bytes it wrote.
    stepped: Option<u64>,
    uploaded_bytes: u64,
    bind_group: Option<wgpu::BindGroup>,
    /// This frame's layer textures and color map.
    layer_group: Option<wgpu::BindGroup>,
    /// This frame's blocks in the block buffer: the main view's, then each cascade's.
    main: Range<u32>,
    cascades: Vec<Range<u32>>,
}

impl std::fmt::Debug for TerrainPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerrainPass")
            .field("main", &self.main)
            .field("cascades", &self.cascades)
            .finish_non_exhaustive()
    }
}

fn push(out: &mut Vec<u8>, values: &[f32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn push_u32(out: &mut Vec<u8>, values: &[u32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn layout_entry(
    binding: u32,
    visibility: wgpu::ShaderStages,
    ty: wgpu::BindingType,
) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility,
        ty,
        count: None,
    }
}

fn texture_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    layout_entry(
        binding,
        visibility,
        wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Uint,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
    )
}

fn uniform_entry(binding: u32, visibility: wgpu::ShaderStages) -> wgpu::BindGroupLayoutEntry {
    layout_entry(
        binding,
        visibility,
        wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
    )
}

/// A terrain pipeline: its vertex and fragment entry points, color targets, and depth state.
struct PipelineDesc<'a> {
    label: &'a str,
    entry: (&'a str, &'a str),
    targets: &'a [Option<wgpu::ColorTargetState>],
    depth: wgpu::DepthStencilState,
}

fn pipeline(
    device: &Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    desc: &PipelineDesc<'_>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(desc.label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(desc.entry.0),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        // Back faces aren't culled: where vertices have almost blended into the next level, a
        // block's thin triangles can tilt away from the camera, and culling them would leave
        // pixel gaps. The far sides of ridges still fail the early depth test.
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: Some(desc.depth.clone()),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(desc.entry.1),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: desc.targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn main_depth(write: bool) -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: DEPTH_FORMAT,
        depth_write_enabled: Some(write),
        depth_compare: Some(if write {
            wgpu::CompareFunction::Greater
        } else {
            wgpu::CompareFunction::Equal
        }),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState::default(),
    }
}

fn target(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })
}

/// A 1×1 texture of one texel, and its view.
fn single(
    gpu: &mut Gpu,
    label: &str,
    format: wgpu::TextureFormat,
    texel: &[u8],
) -> (GpuTexture, wgpu::TextureView) {
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    let texture = create_2d(gpu, label, (1, 1), format, usage);
    upload::write_rows(gpu, &texture, texel, 0, 1);
    let view = texture
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

impl Defaults {
    fn new(gpu: &mut Gpu) -> Self {
        use wgpu::TextureFormat::{Rgba8Unorm, Rgba8UnormSrgb, Rgba16Float};
        // sRGB 188 is a linear 0.5; roughness 230 / 255 is 0.9.
        let (base_texture, base_color) = single(
            gpu,
            "terrain base color",
            Rgba8UnormSrgb,
            &[188, 188, 188, 255],
        );
        // (0.5, 0.5, 1, 1) in half floats: a flat normal, exactly.
        let flat: Vec<u8> = [0x3800u16, 0x3800, 0x3c00, 0x3c00]
            .into_iter()
            .flat_map(u16::to_le_bytes)
            .collect();
        let (normal_texture, normal) = single(gpu, "terrain normal", Rgba16Float, &flat);
        let (orm_texture, orm) = single(gpu, "terrain orm", Rgba8Unorm, &[255, 230, 0, 255]);
        let (map_texture, color_map) = single(
            gpu,
            "terrain color map",
            Rgba8UnormSrgb,
            &[188, 188, 188, 230],
        );
        Self {
            base_color,
            normal,
            orm,
            color_map,
            _textures: [base_texture, normal_texture, orm_texture, map_texture],
        }
    }
}

/// The layout of the layer textures' bind group: the three binding arrays, the color map, and
/// the two samplers.
fn layer_layout(device: &Device) -> wgpu::BindGroupLayout {
    let fragment = wgpu::ShaderStages::FRAGMENT;
    let texture = |binding, count| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: fragment,
        ty: wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Float { filterable: true },
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        },
        count,
    };
    let layers = std::num::NonZeroU32::new(MAX_LAYERS as u32);
    let sampler = |binding| {
        layout_entry(
            binding,
            fragment,
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
        )
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("terrain layers"),
        entries: &[
            texture(0, layers),
            texture(1, layers),
            texture(2, layers),
            texture(3, None),
            sampler(4),
            sampler(5),
        ],
    })
}

fn samplers(device: &Device) -> [wgpu::Sampler; 2] {
    let sampler = |label, address_mode| {
        device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some(label),
            address_mode_u: address_mode,
            address_mode_v: address_mode,
            address_mode_w: address_mode,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            anisotropy_clamp: 16,
            ..Default::default()
        })
    };
    [
        sampler("terrain layers", wgpu::AddressMode::Repeat),
        sampler("terrain color map", wgpu::AddressMode::ClampToEdge),
    ]
}

fn block_buffer(gpu: &mut Gpu, blocks: u64) -> GpuBuffer {
    gpu.create_buffer(&wgpu::BufferDescriptor {
        label: Some("terrain blocks"),
        size: blocks * BLOCK_BYTES,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

impl TerrainPass {
    /// Creates the pipelines: the prepass's and opaque shading's, whose group 0 is `frame`,
    /// the opaque passes' frame bind group layout, and the shadow cascades'. `cover_draws` is
    /// group 2 of the ground cover draw pipelines (see [`cover_draw_layout`]).
    pub(crate) fn new(
        gpu: &mut Gpu,
        frame: &wgpu::BindGroupLayout,
        cover_draws: &wgpu::BindGroupLayout,
    ) -> Self {
        let indices = mesh_indices();
        let index_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let index_buffer = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain block mesh"),
            size: index_bytes.len() as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue()
            .write_buffer(&index_buffer.buffer, 0, &index_bytes);
        let uniform = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("terrain uniform"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        use wgpu::ShaderStages as S;
        let blocks = block_buffer(gpu, FIRST_BLOCKS);
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain"),
            entries: &[
                // Ground cover's scatter reads the grid, its heights, holes, and weights.
                uniform_entry(0, S::VERTEX | S::FRAGMENT | S::COMPUTE),
                texture_entry(1, S::VERTEX | S::COMPUTE),
                texture_entry(2, S::FRAGMENT | S::COMPUTE),
                layout_entry(
                    3,
                    wgpu::ShaderStages::VERTEX,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                texture_entry(4, S::FRAGMENT | S::COMPUTE),
                texture_entry(5, S::FRAGMENT | S::COMPUTE),
            ],
        });
        let cover = cover::CoverScatter::new(device, &layout, cover_draws);
        let layer_layout = layer_layout(device);
        let samplers = samplers(device);
        let cascade_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("terrain cascades"),
            entries: &[uniform_entry(0, wgpu::ShaderStages::VERTEX)],
        });
        let draw_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain"),
            source: wgpu::ShaderSource::Wgsl(
                [ENABLE, crate::opaque::SHADER, COMMON, DRAW_SHADER]
                    .concat()
                    .into(),
            ),
        });
        let shadow_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("terrain shadow"),
            source: wgpu::ShaderSource::Wgsl([COMMON, SHADOW_SHADER].concat().into()),
        });
        let draw_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain"),
            bind_group_layouts: &[Some(frame), Some(&layer_layout), Some(&layout)],
            immediate_size: 0,
        });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("terrain shadow"),
            bind_group_layouts: &[Some(&cascade_layout), None, Some(&layout)],
            immediate_size: 0,
        });
        let prepass = pipeline(
            device,
            &draw_layout,
            &draw_module,
            &PipelineDesc {
                label: "terrain prepass",
                entry: ("terrain_vertex", "terrain_prepass"),
                targets: &[target(NORMAL_FORMAT), target(MOTION_FORMAT)],
                depth: main_depth(true),
            },
        );
        let shade = pipeline(
            device,
            &draw_layout,
            &draw_module,
            &PipelineDesc {
                label: "terrain shading",
                entry: ("terrain_vertex", "terrain_shade"),
                targets: &[target(IMAGE_FORMAT)],
                depth: main_depth(false),
            },
        );
        let shadow = pipeline(
            device,
            &shadow_layout,
            &shadow_module,
            &PipelineDesc {
                label: "terrain shadow",
                entry: ("terrain_shadow_vertex", "terrain_shadow"),
                targets: &[],
                depth: caster_depth(),
            },
        );
        let defaults = Defaults::new(gpu);
        Self {
            layout,
            layer_layout,
            cascade_layout,
            samplers,
            defaults,
            cover,
            prepass,
            shade,
            shadow,
            indices: index_buffer,
            uniform,
            blocks,
            terrain: None,
            upload: None,
            stepped: None,
            uploaded_bytes: 0,
            bind_group: None,
            layer_group: None,
            main: 0..0,
            cascades: Vec::new(),
        }
    }

    /// The frame's upload step (ENG-TER, Uploads, Hot reload): follows the scene's terrain,
    /// releasing GPU data the scene no longer names once the frames in flight are done with it,
    /// and writes the next chunks of the terrain being uploaded, at most the scene's cap: the
    /// scene's terrain until its GPU data is complete, then the one replacing it in a hot
    /// reload, while the drawn one stays. A completed replacement is drawn from the frame whose
    /// scene names it as its terrain. Only the first call in a frame does anything.
    pub(crate) fn upload(&mut self, gpu: &mut Gpu, scene: &Scene) {
        if self.stepped == Some(gpu.frame()) {
            return;
        }
        self.stepped = Some(gpu.frame());
        self.uploaded_bytes = 0;
        let wanted = scene.terrain.as_ref();
        let names = |t: Option<&Arc<Terrain>>, u: &upload::Upload| {
            t.is_some_and(|t| Arc::ptr_eq(&u.terrain, t))
        };
        if let Some(done) = self.upload.take_if(|u| u.done() && names(wanted, u)) {
            if let Some(old) = self.terrain.take() {
                release(gpu, old);
            }
            self.cover.set_terrain(gpu, Some(&done.terrain));
            self.terrain = Some(done.gpu);
        }
        if let Some(old) = self
            .terrain
            .take_if(|g| wanted.is_none_or(|t| !std::ptr::eq(Weak::as_ptr(&g.source), &**t)))
        {
            release(gpu, old);
            self.cover.set_terrain(gpu, None);
        }
        #[cfg(feature = "editor")]
        if let Some(g) = self.terrain.as_mut() {
            g.patch(gpu, &scene.terrain_patches);
        }
        let target = if self.terrain.is_none() {
            wanted
        } else {
            scene.next_terrain.as_ref()
        };
        if let Some(old) = self.upload.take_if(|u| !names(target, u)) {
            release(gpu, old.gpu);
        }
        let Some(t) = target else {
            return;
        };
        let upload = self
            .upload
            .get_or_insert_with(|| upload::Upload::new(gpu, t));
        self.uploaded_bytes = upload.step(gpu, scene.terrain_upload_cap);
        if self.terrain.is_none()
            && let Some(done) = self.upload.take_if(|u| u.done())
        {
            self.cover.set_terrain(gpu, Some(&done.terrain));
            self.terrain = Some(done.gpu);
        }
    }

    /// The terrain whose GPU data is complete: what the passes draw.
    pub(crate) fn uploaded(&self) -> Weak<Terrain> {
        self.terrain
            .as_ref()
            .map_or_else(Weak::new, |g| g.source.clone())
    }

    /// The terrain replacing the drawn one in a hot reload, once its GPU data is complete.
    pub(crate) fn uploaded_next(&self) -> Weak<Terrain> {
        self.upload
            .as_ref()
            .filter(|u| u.done() && self.terrain.is_some())
            .map_or_else(Weak::new, |u| Arc::downgrade(&u.terrain))
    }

    /// The terrain bytes the last upload step wrote.
    pub(crate) fn uploaded_bytes(&self) -> u64 {
        self.uploaded_bytes
    }

    /// The frame's upload step, then writes the frame's blocks and binds the terrain's layers'
    /// textures from `maps`, once its GPU data is complete; called in the Uploads pass.
    pub(crate) fn sync(
        &mut self,
        gpu: &mut Gpu,
        scene: &Scene,
        prepared: &Prepared,
        maps: &MaterialMaps,
    ) {
        self.main = 0..0;
        self.cascades.clear();
        self.bind_group = None;
        self.layer_group = None;
        self.upload(gpu, scene);
        let Some(terrain) = &self.terrain else {
            return;
        };

        let mut bytes = Vec::new();
        let mut add = |blocks: &[Block], view: u32| {
            let first = u32::try_from(bytes.len() as u64 / BLOCK_BYTES).unwrap_or(u32::MAX);
            for b in blocks {
                push_u32(&mut bytes, &[b.level, b.x, b.z, view]);
            }
            let end = u32::try_from(bytes.len() as u64 / BLOCK_BYTES).unwrap_or(u32::MAX);
            first..end
        };
        self.main = add(&prepared.terrain.main, 0);
        for (n, blocks) in prepared.terrain.cascades.iter().enumerate() {
            let range = add(blocks, u32::try_from(n + 1).unwrap_or(u32::MAX));
            self.cascades.push(range);
        }
        let needed = bytes.len() as u64;
        if self.blocks.buffer.size() < needed {
            let size = (needed / BLOCK_BYTES).next_power_of_two().max(FIRST_BLOCKS);
            let old = std::mem::replace(&mut self.blocks, block_buffer(gpu, size));
            gpu.release_buffer(old);
        }
        if !bytes.is_empty() {
            gpu.queue().write_buffer(&self.blocks.buffer, 0, &bytes);
        }
        let mut uniform = terrain.uniform.clone();
        uniform[16..28].copy_from_slice(
            &[
                scene.camera.position.x,
                scene.camera.position.y,
                scene.camera.position.z,
            ]
            .map(f32::to_le_bytes)
            .concat(),
        );
        let view = u32::from(scene.terrain_view == TerrainView::ShadingPath);
        uniform[VIEW_OFFSET..VIEW_OFFSET + 4].copy_from_slice(&view.to_le_bytes());
        gpu.queue().write_buffer(&self.uniform.buffer, 0, &uniform);
        let view = |t: &GpuTexture| {
            t.texture
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let (heights, holes) = (view(&terrain.heights), view(&terrain.holes));
        let (weights, third) = (view(&terrain.weights), view(&terrain.third));
        self.bind_group = Some(gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&heights),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&holes),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: self.blocks.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::TextureView(&weights),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&third),
                },
            ],
        }));
        self.layer_group = Some(self.layer_group(gpu.device(), &scene.terrain_textures, maps));
    }

    /// The bind group of the layers' textures and the color map that `textures` names, as
    /// uploaded in `maps`, with the defaults for what it doesn't name.
    fn layer_group(
        &self,
        device: &Device,
        textures: &TerrainTextures,
        maps: &MaterialMaps,
    ) -> wgpu::BindGroup {
        let d = &self.defaults;
        let kind = |pick: fn(&TerrainLayerTextures) -> TextureHandle, default| {
            (0..MAX_LAYERS)
                .map(|n| {
                    textures
                        .layers
                        .get(n)
                        .map_or(default, |l| maps.view(pick(l)))
                })
                .collect::<Vec<_>>()
        };
        let base_colors = kind(|l| l.base_color, &d.base_color);
        let normals = kind(|l| l.normal, &d.normal);
        let orms = kind(|l| l.orm, &d.orm);
        let color_map = textures.color_map.map_or(&d.color_map, |h| maps.view(h));
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain layers"),
            layout: &self.layer_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureViewArray(&base_colors),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureViewArray(&normals),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureViewArray(&orms),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(color_map),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.samplers[0]),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::Sampler(&self.samplers[1]),
                },
            ],
        })
    }

    /// Records ground cover's scatter around the camera, with the draw distance scale `scale`;
    /// called after skinning and before the shadow pass.
    pub(crate) fn record_cover(&self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, scale: f32) {
        if let Some(group) = &self.bind_group {
            self.cover.record(gpu, encoder, group, scale);
        }
    }

    /// Whether the frame's scatter runs: the terrain is uploaded and has ground cover.
    pub(crate) fn has_cover(&self) -> bool {
        self.bind_group.is_some() && self.cover.kinds() > 0
    }

    /// The kinds of ground cover of the uploaded terrain.
    pub(crate) fn cover_kinds(&self) -> usize {
        if self.bind_group.is_some() {
            self.cover.kinds()
        } else {
            0
        }
    }

    /// Sets the frame's ground cover draws (see `cover`).
    pub(crate) fn set_cover_draws(&mut self, gpu: &mut Gpu, draws: &[CoverDraw]) {
        self.cover.set_draws(gpu, draws);
    }

    /// Copies the scatter's instance counts into the frame's ground cover draws.
    pub(crate) fn copy_cover_counts(&self, encoder: &mut wgpu::CommandEncoder) {
        if self.bind_group.is_some() {
            self.cover.copy_counts(encoder);
        }
    }

    /// Draws ground cover draw `n` of the frame.
    pub(crate) fn draw_cover(&self, pass: &mut wgpu::RenderPass<'_>, n: usize) {
        self.cover.draw(pass, n);
    }

    /// Whether the main view draws terrain blocks this frame.
    pub(crate) fn draws_main(&self) -> bool {
        self.layer_group.is_some() && self.bind_group.is_some() && !self.main.is_empty()
    }

    /// Whether cascade `n` draws terrain blocks this frame.
    pub(crate) fn draws_cascade(&self, n: usize) -> bool {
        self.bind_group.is_some() && self.cascades.get(n).is_some_and(|r| !r.is_empty())
    }

    /// Appends the terrain's draw data to the opaque draw buffer's bytes, which lighting reads
    /// for it as for a draw of the standard material, and points the terrain uniform at it.
    pub(crate) fn push_draw(&self, gpu: &Gpu, draws: &mut Vec<u8>) {
        if self.bind_group.is_none() {
            return;
        }
        let index = u32::try_from(draws.len() as u64 / DRAW_BYTES).unwrap_or(u32::MAX);
        let identity = Mat4::IDENTITY.to_cols_array();
        for _ in 0..3 {
            push(draws, &identity);
        }
        // Base color, emissive and metallic, then roughness, an opaque cutoff, the normal
        // scale, and receiving decals; occlusion strength and not transparent; no custom
        // parameters. The terrain's shader makes its own surface.
        push(draws, &[0.5, 0.5, 0.5, 1.0, 0.0, 0.0, 0.0, 0.0]);
        push(draws, &[0.9, -1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0]);
        push(draws, &[0.0; 16]);
        gpu.queue()
            .write_buffer(&self.uniform.buffer, DRAW_OFFSET, &index.to_le_bytes());
    }

    /// Draws the main view's blocks with one instanced draw, in a pass whose group 0 is the
    /// opaque frame bind group.
    pub(crate) fn draw(&self, pass: &mut wgpu::RenderPass<'_>, stage: TerrainStage) {
        let Some(layers) = &self.layer_group else {
            return;
        };
        pass.set_bind_group(1, layers, &[]);
        self.draw_blocks(
            pass,
            self.main.clone(),
            match stage {
                TerrainStage::Prepass => &self.prepass,
                TerrainStage::Shade => &self.shade,
            },
        );
    }

    /// The bind group of the shadow uniform's cascade matrices, from `uniform`.
    pub(crate) fn cascade_group(&self, device: &Device, uniform: &wgpu::Buffer) -> wgpu::BindGroup {
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terrain cascades"),
            layout: &self.cascade_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: uniform,
                    offset: 0,
                    size: wgpu::BufferSize::new(CASCADE_BYTES),
                }),
            }],
        })
    }

    /// Draws cascade `n`'s blocks into its shadow map with one instanced draw.
    pub(crate) fn draw_shadow(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        cascades: &wgpu::BindGroup,
        n: usize,
    ) {
        let Some(range) = self.cascades.get(n) else {
            return;
        };
        pass.set_bind_group(0, cascades, &[]);
        self.draw_blocks(pass, range.clone(), &self.shadow);
    }

    fn draw_blocks(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        range: Range<u32>,
        pipeline: &wgpu::RenderPipeline,
    ) {
        let Some(group) = &self.bind_group else {
            return;
        };
        if range.is_empty() {
            return;
        }
        let indices = u32::try_from(self.indices.buffer.size() / 4).unwrap_or(0);
        pass.set_pipeline(pipeline);
        pass.set_bind_group(2, group, &[]);
        pass.set_index_buffer(self.indices.buffer.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..indices, 0, range);
    }

    /// The blocks drawn in the main view and in each cascade this frame.
    #[cfg(test)]
    pub(crate) fn drawn(&self) -> (Range<u32>, &[Range<u32>]) {
        (self.main.clone(), &self.cascades)
    }
}

/// Creates a terrain's textures, which its upload fills (see `upload`), and builds the uniform
/// that describes it.
fn create(gpu: &mut Gpu, t: &Arc<Terrain>) -> GpuTerrain {
    let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    // Tests read the uploaded data back.
    if cfg!(test) {
        usage |= wgpu::TextureUsages::COPY_SRC;
    }
    let mut texture = |label, size, format| create_2d(gpu, label, size, format, usage);
    let heights = texture(
        "terrain heights",
        (t.width, t.depth),
        wgpu::TextureFormat::R16Uint,
    );
    let (cx, cz) = (t.cells_x(), t.cells_z());
    let has_holes = t.has_holes();
    let size = if has_holes {
        (cx.div_ceil(32), cz)
    } else {
        (1, 1)
    };
    let holes = texture("terrain holes", size, wgpu::TextureFormat::R32Uint);
    let points = if !t.has_weights() {
        (1, 1)
    } else {
        t.weight_points()
    };
    let weights = texture("terrain weights", points, wgpu::TextureFormat::R32Uint);
    let third = texture("terrain third weights", points, wgpu::TextureFormat::R8Uint);

    let (lo, hi) = t.height_range;
    let mut uniform = Vec::with_capacity(UNIFORM_BYTES as usize);
    push(&mut uniform, &[t.origin[0], t.origin[1], t.spacing, lo]);
    push(
        &mut uniform,
        &[0.0, 0.0, 0.0, (f64::from(hi - lo) / 65535.0) as f32],
    );
    let main = Lod::new(t, 0);
    push_u32(&mut uniform, &[main.root(), 0, cx, cz]);
    push_u32(&mut uniform, &[u32::from(has_holes), 0, points.0, points.1]);
    for lod in [main, Lod::new(t, 1)] {
        let ranges: Vec<f32> = (0..RANGES).map(|l| lod.range(l)).collect();
        push(&mut uniform, &ranges);
    }
    let divisor = t.weight_resolution.divisor() as f32;
    push(
        &mut uniform,
        &[t.far_shading_distance, FAR_BLEND, divisor, 0.0],
    );
    let tiling: Vec<f32> = (0..MAX_LAYERS)
        .map(|n| t.layers.get(n).map_or(1.0, |l| l.tiling))
        .collect();
    push(&mut uniform, &tiling);
    GpuTerrain {
        source: Arc::downgrade(t),
        heights,
        holes,
        weights,
        third,
        uniform,
        #[cfg(feature = "editor")]
        patched: 0,
    }
}

#[cfg(feature = "editor")]
impl GpuTerrain {
    /// Writes the heights of the patches it doesn't hold yet into its height texture: the
    /// previews of terrain strokes (ENG-EDIT, Terrain sculpt and paint). Culling keeps the
    /// quadtree's bounds from the cook, so a block raised above them may be culled at the
    /// view's edge until the re-cooked terrain replaces the preview.
    fn patch(&mut self, gpu: &Gpu, patches: &[Arc<mudwright_terrain::HeightPatch>]) {
        if patches.len() < self.patched {
            self.patched = 0;
        }
        let texture = &self.heights.texture;
        for p in &patches[self.patched..] {
            let fits = p.width > 0
                && p.x + p.width <= texture.width()
                && p.z + p.depth <= texture.height()
                && p.heights.len() == p.width as usize * p.depth as usize;
            if !fits {
                continue;
            }
            let bytes: Vec<u8> = p.heights.iter().flat_map(|h| h.to_le_bytes()).collect();
            gpu.queue().write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: p.x,
                        y: p.z,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(2 * p.width),
                    rows_per_image: Some(p.depth),
                },
                wgpu::Extent3d {
                    width: p.width,
                    height: p.depth,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.patched = patches.len();
    }
}

/// Releases a terrain's textures once the frames in flight are done with them.
fn release(gpu: &mut Gpu, terrain: GpuTerrain) {
    for t in [
        terrain.heights,
        terrain.holes,
        terrain.weights,
        terrain.third,
    ] {
        gpu.release_texture(t);
    }
}
