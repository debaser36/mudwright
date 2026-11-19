//! The sky pass (ENG-REN, Frame and passes, pass 10; Sky and weather): the procedural sky's
//! tables, its drawing where the prepass left no geometry, and the fog over the geometry.
//!
//! Fog is drawn from the prepass's depth after the sky, so it covers every opaque material
//! alike, the standard one and custom ones (ENG-REN-008). Each pixel's geometry is blended
//! toward the sky's color in its direction, without the discs, by the distance fog, which
//! rises from 60 % of the region's view distance to full at it (ENG-REN-070), together with
//! the weather's fog density: the light that comes through is the product of what each lets
//! through. Geometry at the view distance thus has the sky's own color behind it.
//!
//! The model is single scattering in an Earth-like atmosphere (Hillaire 2020, without its
//! multiple-scattering term), lit by the sun and the moon along the paths [`SkyParams`] gives.
//! The sun's illuminance is [`SUN_ILLUMINANCE`] wherever it is, so the sky follows the sun's
//! position continuously through twilight; the directional light's fade around crossings
//! doesn't apply to it. The haze scales the Mie density, from 1 at no haze to
//! [`HAZE_MIE_SCALE`] at full haze. The tables are computed in the reflections pass, before
//! shadows, so that the sky cubemap (see [`super::cube`]) is filled from this frame's sky;
//! drawing the sky and the fog waits for opaque shading. Clouds, stars, and the sky's share of
//! ambient come in later units.
//!
//! [`SkyParams`]: crate::sky::SkyParams

use mudwright_core::math::Vec3;

use super::cube::SkyCube;
use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::opaque::{DEPTH_FORMAT, MOON_ILLUMINANCE, SUN_ILLUMINANCE};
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
/// The transmittance table's size: zenith cosine across, altitude down.
const TRANSMITTANCE_SIZE: (u32, u32) = (256, 64);
/// The sky view table's size: azimuth across, zenith angle down.
const VIEW_SIZE: (u32, u32) = (256, 128);
/// The highest camera altitude the sky is seen from, in kilometers.
const MAX_ALTITUDE: f32 = 30.0;
/// The lowest, so that rays toward the horizon don't start inside the ground.
const MIN_ALTITUDE: f32 = 0.001;
const UNIFORM_BYTES: u64 = 7 * 16;
const WORKGROUP: u32 = 8;
const TABLE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;

/// The sky's tables and pipelines; created at Boot.
pub(crate) struct SkyPass {
    uniform: GpuBuffer,
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    transmittance: GpuTexture,
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    view: GpuTexture,
    transmittance_pipeline: wgpu::ComputePipeline,
    view_pipeline: wgpu::ComputePipeline,
    draw_pipeline: wgpu::RenderPipeline,
    fog_pipeline: wgpu::RenderPipeline,
    transmittance_group: wgpu::BindGroup,
    view_group: wgpu::BindGroup,
    draw_group: wgpu::BindGroup,
    around: wgpu::Sampler,
    sky_view: wgpu::TextureView,
    cube: SkyCube,
    /// The haze the transmittance table was computed with.
    haze: Option<f32>,
}

impl std::fmt::Debug for SkyPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SkyPass")
            .field("haze", &self.haze)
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

impl SkyPass {
    /// Creates the tables, the two compute pipelines, and the drawing pipeline.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let uniform = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sky"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let transmittance = table(gpu, "sky transmittance", TRANSMITTANCE_SIZE);
        let view = table(gpu, "sky view", VIEW_SIZE);
        let device = gpu.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("sky"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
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
        let sampler = |label, u| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: u,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..wgpu::SamplerDescriptor::default()
            })
        };
        let clamped = sampler("sky clamped", wgpu::AddressMode::ClampToEdge);
        let around = sampler("sky around", wgpu::AddressMode::Repeat);
        let texture_view = |t: &GpuTexture| {
            t.texture
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let (transmittance_view, sky_view) = (texture_view(&transmittance), texture_view(&view));
        let group = |label,
                     pipeline: wgpu::BindGroupLayout,
                     resources: &[(u32, wgpu::BindingResource<'_>)]| {
            let entries: Vec<_> = resources
                .iter()
                .map(|(binding, resource)| wgpu::BindGroupEntry {
                    binding: *binding,
                    resource: resource.clone(),
                })
                .collect();
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &pipeline,
                entries: &entries,
            })
        };
        let uniform_binding = || (0, uniform.buffer.as_entire_binding());
        let transmittance_group = group(
            "sky transmittance",
            transmittance_pipeline.get_bind_group_layout(0),
            &[
                uniform_binding(),
                (1, wgpu::BindingResource::TextureView(&transmittance_view)),
            ],
        );
        let view_group = group(
            "sky view",
            view_pipeline.get_bind_group_layout(0),
            &[
                uniform_binding(),
                (2, wgpu::BindingResource::TextureView(&transmittance_view)),
                (3, wgpu::BindingResource::Sampler(&clamped)),
                (4, wgpu::BindingResource::TextureView(&sky_view)),
            ],
        );
        let draw_group = group(
            "sky",
            draw_pipeline.get_bind_group_layout(0),
            &[
                uniform_binding(),
                (2, wgpu::BindingResource::TextureView(&transmittance_view)),
                (3, wgpu::BindingResource::Sampler(&clamped)),
                (5, wgpu::BindingResource::TextureView(&sky_view)),
                (6, wgpu::BindingResource::Sampler(&around)),
            ],
        );
        let cube = SkyCube::new(gpu, &module, &uniform.buffer, &sky_view, &around);
        Self {
            uniform,
            transmittance,
            view,
            transmittance_pipeline,
            view_pipeline,
            draw_pipeline,
            fog_pipeline,
            transmittance_group,
            view_group,
            draw_group,
            around,
            sky_view,
            cube,
            haze: None,
        }
    }

    /// The reflections pass's part: computes the tables for the frame, for an `image` of the
    /// 3D image's size, and fills the sky cubemap from them.
    pub(crate) fn record_tables(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        prepared: &Prepared,
        image: &wgpu::Texture,
    ) {
        let haze = prepared.weather.haze.clamp(0.0, 1.0);
        gpu.queue()
            .write_buffer(&self.uniform.buffer, 0, &uniform(scene, prepared, image));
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
        self.cube.record(gpu, &mut pass);
    }

    /// The sky cubemap.
    pub(crate) fn cube(&self) -> &SkyCube {
        &self.cube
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
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (image, depth) = (view(image), view(depth));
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
        pass.set_bind_group(0, &self.draw_group, &[]);
        pass.draw(0..3, 0..1);
        drop(pass);

        let fog_group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fog"),
            layout: &self.fog_pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: self.uniform.buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: wgpu::BindingResource::TextureView(&self.sky_view),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: wgpu::BindingResource::Sampler(&self.around),
                },
                wgpu::BindGroupEntry {
                    binding: 7,
                    resource: wgpu::BindingResource::TextureView(&depth),
                },
            ],
        });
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

/// The sky uniform: the bodies, the camera's altitude and the haze, and the camera's axes.
fn uniform(scene: &Scene, prepared: &Prepared, image: &wgpu::Texture) -> Vec<u8> {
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
    bytes
}

#[cfg(test)]
mod tests;
