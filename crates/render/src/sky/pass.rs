//! The sky pass (ENG-REN, Frame and passes, pass 10; Sky and weather): the procedural sky's
//! tables, its drawing where the prepass left no geometry, and the fog over the geometry.
//!
//! Fog is drawn from the prepass's depth after the sky, so it covers every opaque material
//! alike, the standard one and custom ones (ENG-REN-008). Each pixel's geometry is blended
//! toward the sky's color in its direction, clouds included but without the discs and the
//! stars, by the distance fog, which rises from 60 % of the region's view distance to full at
//! it (ENG-REN-070), together with the weather's fog density: the light that comes through is
//! the product of what each lets through. Geometry at the view distance thus has the sky's own
//! color behind it.
//!
//! The model is single scattering in an Earth-like atmosphere (Hillaire 2020, without its
//! multiple-scattering term), lit by the sun and the moon along the paths [`SkyParams`] gives.
//! The sun's illuminance is [`SUN_ILLUMINANCE`] wherever it is, so the sky follows the sun's
//! position continuously through twilight; the directional light's fade around crossings
//! doesn't apply to it. The haze scales the Mie density, from 1 at no haze to
//! [`HAZE_MIE_SCALE`] at full haze.
//!
//! Over the sky lies a cloud layer at 1.5 km, on which the region's cloud texture repeats
//! every 4 km, fixed over the ground as the camera moves. The cloud cover sets how much of it
//! is cloud, from none at 0 to overcast at 1, and the wind drifts it at the wind's speed by
//! simulated time, so the clouds of a paused game hold still, as its vegetation does.
//! Behind the atmosphere, the stars turn once a day about the axis of the sun's circle; they
//! are faint enough that only the night sky shows them, and clouds hide them. The engine's
//! own textures stand in for a region's that are `None` (see [`super::builtin`]).
//!
//! Sky ambient is the irradiance that the sky, clouds included, gives a horizontal surface,
//! computed from the frame's sky on the GPU; opaque shading reads it from [`SkyPass::ambient`],
//! so the light on the ground follows the sky through dawn, dusk, haze, and clouds.
//!
//! The tables and sky ambient are computed in the reflections pass, before shadows, so that the
//! sky cubemap (see [`super::cube`]) is filled from this frame's sky; drawing the sky and the
//! fog waits for opaque shading.
//!
//! [`SkyParams`]: crate::sky::SkyParams

use mudwright_core::math::{Vec2, Vec3};

use super::builtin::{self, Builtin};
use super::cube::SkyCube;
use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::opaque::{DEPTH_FORMAT, MOON_ILLUMINANCE, OpaquePass, SUN_ILLUMINANCE};
use crate::passes::IMAGE_FORMAT;
use crate::prepare::Prepared;
use crate::scene::Scene;

const SHADER: &str = concat!(
    include_str!("../shaders/fullscreen.wgsl"),
    include_str!("../shaders/sky.wgsl"),
    include_str!("../shaders/cube.wgsl")
);
/// The Mie density scale at full haze.
pub(crate) const HAZE_MIE_SCALE: f32 = 10.0;
/// The distance in meters over which the cloud texture repeats; matches `CLOUD_TILE` in
/// `shaders/sky.wgsl`.
const CLOUD_TILE: f64 = 4000.0;
/// The transmittance table's size: zenith cosine across, altitude down.
const TRANSMITTANCE_SIZE: (u32, u32) = (256, 64);
/// The sky view table's size: azimuth across, zenith angle down.
const VIEW_SIZE: (u32, u32) = (256, 128);
/// The highest camera altitude the sky is seen from, in kilometers.
const MAX_ALTITUDE: f32 = 30.0;
/// The lowest, so that rays toward the horizon don't start inside the ground.
const MIN_ALTITUDE: f32 = 0.001;
const UNIFORM_BYTES: u64 = 11 * 16;
/// Sky ambient's buffer: its irradiance in lux per color channel, and a fourth float.
pub(crate) const AMBIENT_BYTES: u64 = 16;
const WORKGROUP: u32 = 8;
const TABLE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The sky's tables and pipelines; created at Boot.
pub(crate) struct SkyPass {
    uniform: GpuBuffer,
    ambient: GpuBuffer,
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    transmittance: GpuTexture,
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    view: GpuTexture,
    transmittance_pipeline: wgpu::ComputePipeline,
    view_pipeline: wgpu::ComputePipeline,
    ambient_pipeline: wgpu::ComputePipeline,
    draw_pipeline: wgpu::RenderPipeline,
    fog_pipeline: wgpu::RenderPipeline,
    transmittance_group: wgpu::BindGroup,
    view_group: wgpu::BindGroup,
    clamped: wgpu::Sampler,
    around: wgpu::Sampler,
    tiled: wgpu::Sampler,
    transmittance_view: wgpu::TextureView,
    sky_view: wgpu::TextureView,
    clouds: Builtin,
    stars: Builtin,
    /// The cloud and star textures of the frame, picked by [`SkyPass::record_tables`].
    frame: Option<(wgpu::TextureView, wgpu::TextureView)>,
    /// The cloud layer's scroll in texture repeats, each component in `[0, 1)`.
    scroll: [f64; 2],
    cube: SkyCube,
    /// The haze the transmittance table was computed with.
    haze: Option<f32>,
}

impl std::fmt::Debug for SkyPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkyPass")
            .field("haze", &self.haze)
            .field("scroll", &self.scroll)
            .finish_non_exhaustive()
    }
}

fn table(gpu: &mut Gpu, label: &str, (width, height): (u32, u32)) -> GpuTexture {
    gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: TABLE_FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    })
}

fn push(out: &mut Vec<u8>, values: [f32; 4]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

fn entry(binding: u32, resource: wgpu::BindingResource<'_>) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry { binding, resource }
}

fn bind_group(
    device: &crate::gpu::Device,
    label: &str,
    layout: &wgpu::BindGroupLayout,
    entries: &[wgpu::BindGroupEntry<'_>],
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries,
    })
}

/// What every pass that shows the sky with its clouds binds: the uniform, both tables, the
/// cloud texture, and their samplers.
struct Shared<'a> {
    uniform: &'a wgpu::Buffer,
    transmittance: &'a wgpu::TextureView,
    clamped: &'a wgpu::Sampler,
    table: &'a wgpu::TextureView,
    around: &'a wgpu::Sampler,
    clouds: &'a wgpu::TextureView,
    tiled: &'a wgpu::Sampler,
}

impl<'a> Shared<'a> {
    fn entries(&self) -> Vec<wgpu::BindGroupEntry<'a>> {
        use wgpu::BindingResource::{Sampler, TextureView};
        vec![
            entry(0, self.uniform.as_entire_binding()),
            entry(2, TextureView(self.transmittance)),
            entry(3, Sampler(self.clamped)),
            entry(5, TextureView(self.table)),
            entry(6, Sampler(self.around)),
            entry(10, TextureView(self.clouds)),
            entry(12, Sampler(self.tiled)),
        ]
    }
}

impl SkyPass {
    /// Creates the tables, the built-in textures, and the pipelines.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let uniform = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let ambient = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky ambient"),
            size: AMBIENT_BYTES,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let transmittance = table(gpu, "sky transmittance", TRANSMITTANCE_SIZE);
        let view = table(gpu, "sky view", VIEW_SIZE);
        let clouds = builtin::clouds(gpu);
        let stars = builtin::stars(gpu);
        let module = gpu
            .device()
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("sky"),
                source: wgpu::ShaderSource::Wgsl(SHADER.into()),
            });
        let cube = SkyCube::new(gpu, &module);
        let device = gpu.device();
        let compute = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: None,
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let transmittance_pipeline = compute("transmittance_table");
        let view_pipeline = compute("sky_view_table");
        let ambient_pipeline = compute("sky_ambient");
        let fullscreen = |label, entry, depth_test, blend| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: None,
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some("fullscreen"),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: depth_test,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: IMAGE_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        // The fullscreen triangle lies at depth 0, the far plane of reversed depth, so the
        // equal test passes only where the prepass left no geometry.
        let draw_pipeline = fullscreen(
            "sky",
            "sky_pass",
            Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Equal),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            None,
        );
        // Over the shaded color by the fog's opacity; the image's alpha stays.
        let fog_pipeline = fullscreen(
            "fog",
            "fog_pass",
            None,
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
        );
        let sampler = |label, u, v, mipmap| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: u,
                address_mode_v: v,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: mipmap,
                ..wgpu::SamplerDescriptor::default()
            })
        };
        let (clamp, repeat) = (wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat);
        let nearest = wgpu::MipmapFilterMode::Nearest;
        let clamped = sampler("sky clamped", clamp, clamp, nearest);
        let around = sampler("sky around", repeat, clamp, nearest);
        let tiled = sampler("sky tiled", repeat, repeat, wgpu::MipmapFilterMode::Linear);
        let texture_view = |t: &GpuTexture| {
            t.texture
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let (transmittance_view, sky_view) = (texture_view(&transmittance), texture_view(&view));
        use wgpu::BindingResource::{Sampler, TextureView};
        let transmittance_group = bind_group(
            device,
            "sky transmittance",
            &transmittance_pipeline.get_bind_group_layout(0),
            &[
                entry(0, uniform.buffer.as_entire_binding()),
                entry(1, TextureView(&transmittance_view)),
            ],
        );
        let view_group = bind_group(
            device,
            "sky view",
            &view_pipeline.get_bind_group_layout(0),
            &[
                entry(0, uniform.buffer.as_entire_binding()),
                entry(2, TextureView(&transmittance_view)),
                entry(3, Sampler(&clamped)),
                entry(4, TextureView(&sky_view)),
            ],
        );
        Self {
            uniform,
            ambient,
            transmittance,
            view,
            transmittance_pipeline,
            view_pipeline,
            ambient_pipeline,
            draw_pipeline,
            fog_pipeline,
            transmittance_group,
            view_group,
            clamped,
            around,
            tiled,
            transmittance_view,
            sky_view,
            clouds,
            stars,
            frame: None,
            scroll: [0.0; 2],
            cube,
            haze: None,
        }
    }

    /// The reflections pass's part: computes the tables and sky ambient for the frame, for an
    /// `image` of the 3D image's size, and fills the sky cubemap from them. A region's cloud
    /// and star textures come from `opaque`'s uploads.
    pub(crate) fn record_tables(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        (scene, prepared): (&Scene, &Prepared),
        image: &wgpu::Texture,
        opaque: &OpaquePass,
    ) {
        let haze = prepared.weather.haze.clamp(0.0, 1.0);
        self.scroll_clouds(scene);
        let pick = |own: &Builtin, region| match region {
            Some(h) => opaque.texture_view(h).clone(),
            None => own.view.clone(),
        };
        let clouds = pick(&self.clouds, scene.sky.clouds);
        let stars = pick(&self.stars, scene.sky.stars);
        let bytes = uniform(scene, prepared, image, self.scroll);
        gpu.queue().write_buffer(&self.uniform.buffer, 0, &bytes);
        let shared = Shared {
            uniform: &self.uniform.buffer,
            transmittance: &self.transmittance_view,
            clamped: &self.clamped,
            table: &self.sky_view,
            around: &self.around,
            clouds: &clouds,
            tiled: &self.tiled,
        }
        .entries();
        let mut entries = shared.clone();
        entries.push(entry(13, self.ambient.buffer.as_entire_binding()));
        let layout = self.ambient_pipeline.get_bind_group_layout(0);
        let ambient_group = bind_group(gpu.device(), "sky ambient", &layout, &entries);

        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("reflections"),
            timestamp_writes: None,
        });
        if self.haze != Some(haze) {
            pass.set_pipeline(&self.transmittance_pipeline);
            pass.set_bind_group(0, &self.transmittance_group, &[]);
            let (w, h) = TRANSMITTANCE_SIZE;
            pass.dispatch_workgroups(w.div_ceil(WORKGROUP), h.div_ceil(WORKGROUP), 1);
            self.haze = Some(haze);
        }
        pass.set_pipeline(&self.view_pipeline);
        pass.set_bind_group(0, &self.view_group, &[]);
        let (w, h) = VIEW_SIZE;
        pass.dispatch_workgroups(w.div_ceil(WORKGROUP), h.div_ceil(WORKGROUP), 1);
        pass.set_pipeline(&self.ambient_pipeline);
        pass.set_bind_group(0, &ambient_group, &[]);
        pass.dispatch_workgroups(1, 1, 1);
        self.cube.record(gpu, &mut pass, &shared);
        drop(pass);
        drop(shared);
        self.frame = Some((clouds, stars));
    }

    /// Moves the cloud layer along the wind by the frame's simulated time.
    fn scroll_clouds(&mut self, scene: &Scene) {
        let w = &scene.weather;
        let along = Vec2::new(w.wind_direction.x, w.wind_direction.z).normalize_or_zero();
        let seconds = f64::from(scene.simulated_seconds.max(0.0));
        let meters = f64::from(w.wind_strength.max(0.0)) * seconds;
        if !meters.is_finite() {
            return;
        }
        // A texture coordinate moving against the wind moves the clouds with it.
        for (s, d) in self.scroll.iter_mut().zip([along.x, along.y]) {
            *s = (*s - meters * f64::from(d) / CLOUD_TILE).rem_euclid(1.0);
        }
    }

    /// The sky cubemap.
    pub(crate) fn cube(&self) -> &SkyCube {
        &self.cube
    }

    /// Sky ambient's buffer of [`AMBIENT_BYTES`], which [`SkyPass::record_tables`] fills each
    /// frame.
    pub(crate) fn ambient(&self) -> &wgpu::Buffer {
        &self.ambient.buffer
    }

    /// Draws the sky into `image` where `depth` holds no geometry, then the fog, from the
    /// tables [`SkyPass::record_tables`] computed this frame.
    pub(crate) fn record(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        image: &wgpu::Texture,
        depth: &wgpu::Texture,
    ) {
        let Some((clouds, stars)) = &self.frame else {
            return;
        };
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (image, depth) = (view(image), view(depth));
        let shared = Shared {
            uniform: &self.uniform.buffer,
            transmittance: &self.transmittance_view,
            clamped: &self.clamped,
            table: &self.sky_view,
            around: &self.around,
            clouds,
            tiled: &self.tiled,
        }
        .entries();
        let device = gpu.device();
        let mut entries = shared.clone();
        entries.push(entry(11, wgpu::BindingResource::TextureView(stars)));
        let layout = self.draw_pipeline.get_bind_group_layout(0);
        let draw_group = bind_group(device, "sky", &layout, &entries);
        let mut entries = shared;
        entries.push(entry(7, wgpu::BindingResource::TextureView(&depth)));
        let layout = self.fog_pipeline.get_bind_group_layout(0);
        let fog_group = bind_group(device, "fog", &layout, &entries);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("sky"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &image,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.draw_pipeline);
        pass.set_bind_group(0, &draw_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("fog"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &image,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.fog_pipeline);
        pass.set_bind_group(0, &fog_group, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// The sky uniform: the bodies, the camera's altitude and the haze, the camera's axes, the
/// fog, the cloud layer, and the stars' rotation.
fn uniform(scene: &Scene, prepared: &Prepared, image: &wgpu::Texture, scroll: [f64; 2]) -> Vec<u8> {
    let sky = &prepared.sky;
    let camera = &scene.camera;
    let mut bytes = Vec::with_capacity(UNIFORM_BYTES as usize);
    push(&mut bytes, sky.sun.extend(SUN_ILLUMINANCE).to_array());
    push(
        &mut bytes,
        sky.moon
            .extend(MOON_ILLUMINANCE * sky.moon_illumination)
            .to_array(),
    );
    let haze = prepared.weather.haze.clamp(0.0, 1.0);
    push(
        &mut bytes,
        [
            (camera.position.y / 1000.0).clamp(MIN_ALTITUDE, MAX_ALTITUDE),
            1.0 + (HAZE_MIE_SCALE - 1.0) * haze,
            sky.moon_age,
            0.0,
        ],
    );
    let ty = (camera.fov_y * 0.5).tan();
    let tx = ty * image.width() as f32 / image.height().max(1) as f32;
    let axis = |v: Vec3, scale: f32| (camera.rotation * v * scale).extend(0.0).to_array();
    push(&mut bytes, axis(Vec3::NEG_Z, 1.0));
    push(&mut bytes, axis(Vec3::X, tx));
    push(&mut bytes, axis(Vec3::Y, ty));
    let edge = if scene.view_distance.is_finite() {
        scene.view_distance.max(0.0)
    } else {
        0.0
    };
    let a = camera.near / (camera.far - camera.near);
    push(
        &mut bytes,
        [edge, prepared.weather.fog_density, a, a * camera.far],
    );
    let pixel = 2.0 * ty / image.height().max(1) as f32;
    let cover = prepared.weather.cloud_cover;
    let cover = if cover.is_finite() {
        cover.clamp(0.0, 1.0)
    } else {
        0.0
    };
    // The layer stays in place in the world as the camera moves over it.
    let at =
        |scroll: f64, camera: f32| (scroll + f64::from(camera) / CLOUD_TILE).rem_euclid(1.0) as f32;
    let offset = [
        at(scroll[0], camera.position.x),
        at(scroll[1], camera.position.z),
    ];
    push(&mut bytes, [offset[0], offset[1], cover, pixel]);
    let stars = scene.sky.star_rotation(scene.time.fraction);
    for column in [stars.x_axis, stars.y_axis, stars.z_axis] {
        push(&mut bytes, column.extend(0.0).to_array());
    }
    bytes
}

#[cfg(test)]
mod tests;
