//! The shadow pass (ENG-REN, Shadows): the depth maps of the directional light's cascades and
//! of the shadowed local lights, which opaque shading samples.
//!
//! Each cascade's map is an orthographic view along the light, centered on the cascade's
//! sphere and snapped to whole texels so its shadows don't shimmer as the camera moves; its
//! depth range starts at the farthest caster toward the light ([`Cascade::reach`]). A point
//! light draws 6 perspective faces of 90°, and a spot light one face as wide as its cone, each
//! as deep as the light's range. A shadow map draws its casters with both faces, so a
//! single-sided wall casts from either side. Depth runs from 0 at the light to 1.
//!
//! Shading looks a receiver's shadow up half a texel along its normal and toward the light by
//! the depth its filter spans, so lit surfaces don't shadow themselves.

use std::f32::consts::FRAC_PI_2;

use mudwright_core::math::{Mat4, Vec3, Vec4};

use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::opaque::{OpaquePass, Recorded};
use crate::prepare::{Draw, Prepared};
use crate::scene::{LightHandle, LightShape, Scene};
use crate::settings::GraphicsSettings;
use crate::shadow::{Cascade, MAX_SHADOWED_LIGHTS};
use crate::timing::{GpuPass, GpuTimer, TerrainShare};

/// The side of a cascade's shadow map, in texels.
pub(crate) const CASCADE_SIZE: u32 = 2048;
/// The side of a point light's cube face, in texels.
pub(crate) const POINT_SIZE: u32 = 512;
/// The side of a spot light's shadow map, in texels.
pub(crate) const SPOT_SIZE: u32 = 1024;
/// The near plane of a local light's shadow maps, in meters.
const NEAR: f32 = 0.05;
/// The widest spot light cone a shadow map covers, in radians.
const MAX_SPOT_FOV: f32 = 170.0 * std::f32::consts::PI / 180.0;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const SHADER: &str = concat!(
    include_str!("../shaders/sway.wgsl"),
    include_str!("../shaders/shadow.wgsl")
);
const DRAW_BYTES: u64 = 2 * 64 + 2 * 16;
const LOCAL_MATRICES: usize = 6 * MAX_SHADOWED_LIGHTS as usize;
/// The uniform that shading reads: 4 cascade and 24 local matrices, then 4 vectors.
const UNIFORM_BYTES: u64 = (4 + LOCAL_MATRICES as u64) * 64 + 4 * 16;
const FIRST_DRAWS: u64 = 1024;
/// Where a vertex's sway weight sits in a mesh's vertex buffer.
const SWAY_OFFSET: u64 = 32;

/// The view direction and up vector of each cube face, in the order shading picks them:
/// +X, -X, +Y, -Y, +Z, -Z.
const FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::NEG_Y),
    (Vec3::NEG_X, Vec3::NEG_Y),
    (Vec3::Y, Vec3::Z),
    (Vec3::NEG_Y, Vec3::NEG_Z),
    (Vec3::Z, Vec3::NEG_Y),
    (Vec3::NEG_Z, Vec3::NEG_Y),
];

/// A depth array texture and a view of each layer.
struct Maps {
    texture: GpuTexture,
    array: wgpu::TextureView,
    layers: Vec<wgpu::TextureView>,
    size: u32,
}

impl Maps {
    fn new(gpu: &mut Gpu, label: &str, size: u32, layers: u32) -> Self {
        let texture = gpu.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: layers,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let array = texture.texture.create_view(&wgpu::TextureViewDescriptor {
            dimension: Some(wgpu::TextureViewDimension::D2Array),
            ..wgpu::TextureViewDescriptor::default()
        });
        let layers = (0..layers)
            .map(|layer| {
                texture.texture.create_view(&wgpu::TextureViewDescriptor {
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..wgpu::TextureViewDescriptor::default()
                })
            })
            .collect();
        Self {
            texture,
            array,
            layers,
            size,
        }
    }

    /// Replaces the maps with ones of this size and layer count, if they differ; the old ones
    /// are freed once the frames in flight have finished.
    fn fit(&mut self, gpu: &mut Gpu, label: &str, size: u32, layers: u32) {
        if self.size != size || self.layers.len() != layers as usize {
            let old = std::mem::replace(self, Self::new(gpu, label, size, layers));
            gpu.release_texture(old.texture);
        }
    }
}

/// Which maps a shadow view draws into.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Cascade,
    Point,
    Spot,
}

/// One shadow view of the frame: its layer and its range in the draw list.
struct View {
    target: Target,
    layer: usize,
    draws: std::ops::Range<u32>,
}

/// The shadow maps and the pipeline that draws them.
pub(crate) struct ShadowPass {
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::RenderPipeline,
    uniform: GpuBuffer,
    draws: GpuBuffer,
    cascades: Maps,
    points: Maps,
    spots: Maps,
    sampler: wgpu::Sampler,
    /// The lights with shadow maps this frame, by slot.
    slots: Vec<LightHandle>,
    records: Vec<Recorded>,
    views: Vec<View>,
    /// The wind vegetation sways in this frame, as the sway shader takes it.
    wind: [f32; 4],
}

impl std::fmt::Debug for ShadowPass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShadowPass")
            .field("slots", &self.slots)
            .finish_non_exhaustive()
    }
}

fn push(out: &mut Vec<u8>, values: &[f32]) {
    for v in values {
        out.extend_from_slice(&v.to_le_bytes());
    }
}

/// An up vector for a view along `dir` that isn't parallel to it.
fn up_for(dir: Vec3) -> Vec3 {
    if dir.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y }
}

/// The right-handed view matrix of an eye looking along `dir`.
fn look_to(eye: Vec3, dir: Vec3, up: Vec3) -> Mat4 {
    let f = dir.normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    Mat4::from_cols(
        Vec4::new(s.x, u.x, -f.x, 0.0),
        Vec4::new(s.y, u.y, -f.y, 0.0),
        Vec4::new(s.z, u.z, -f.z, 0.0),
        Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

/// An orthographic projection of view space's box to depth 0 at `near` and 1 at `far`.
fn orthographic(left: f32, right: f32, bottom: f32, top: f32, near: f32, far: f32) -> Mat4 {
    let (w, h, d) = (right - left, top - bottom, far - near);
    Mat4::from_cols(
        Vec4::new(2.0 / w, 0.0, 0.0, 0.0),
        Vec4::new(0.0, 2.0 / h, 0.0, 0.0),
        Vec4::new(0.0, 0.0, -1.0 / d, 0.0),
        Vec4::new(-(right + left) / w, -(top + bottom) / h, -near / d, 1.0),
    )
}

/// A square perspective projection to depth 0 at `near` and 1 at `far`.
fn perspective(fov: f32, near: f32, far: f32) -> Mat4 {
    let h = 1.0 / (fov * 0.5).tan();
    let a = far / (near - far);
    Mat4::from_cols(
        Vec4::new(h, 0.0, 0.0, 0.0),
        Vec4::new(0.0, h, 0.0, 0.0),
        Vec4::new(0.0, 0.0, a, -1.0),
        Vec4::new(0.0, 0.0, a * near, 0.0),
    )
}

/// The depth test and bias that every caster draws into a shadow map with.
pub(crate) fn caster_depth() -> wgpu::DepthStencilState {
    wgpu::DepthStencilState {
        format: FORMAT,
        depth_write_enabled: Some(true),
        depth_compare: Some(wgpu::CompareFunction::Less),
        stencil: wgpu::StencilState::default(),
        bias: wgpu::DepthBiasState {
            constant: 0,
            slope_scale: 1.5,
            clamp: 0.0,
        },
    }
}

/// A cascade's light view-projection and the world size of one of its texels.
pub(crate) fn cascade_matrix(c: &Cascade, size: u32) -> (Mat4, f32) {
    let view = look_to(Vec3::ZERO, -c.toward, up_for(c.toward));
    let center = view.transform_point3(c.center);
    let texel = 2.0 * c.radius / (size.max(2) - 1) as f32;
    let half = c.radius + texel;
    let snap = |v: f32| (v / texel).floor() * texel;
    let (x, y) = (snap(center.x), snap(center.y));
    // View space looks down -Z: a point's depth along the light is minus its z.
    let near = -(center.z + c.reach) - texel;
    let far = -(center.z - c.radius) + texel;
    let projection = orthographic(x - half, x + half, y - half, y + half, near, far);
    (projection * view, texel)
}

/// The view-projection of a point light's cube face `face`.
pub(crate) fn face_matrix(position: Vec3, range: f32, face: usize) -> Mat4 {
    let (dir, up) = FACES[face % 6];
    perspective(FRAC_PI_2, NEAR, range.max(2.0 * NEAR)) * look_to(position, dir, up)
}

/// A spot light's view-projection and the field of view it covers.
pub(crate) fn spot_matrix(position: Vec3, range: f32, direction: Vec3, outer: f32) -> (Mat4, f32) {
    let dir = direction.normalize_or(Vec3::NEG_Y);
    let fov = (2.0 * outer).clamp(0.01, MAX_SPOT_FOV);
    let m = perspective(fov, NEAR, range.max(2.0 * NEAR)) * look_to(position, dir, up_for(dir));
    (m, fov)
}

impl ShadowPass {
    /// Creates the pipeline and placeholder maps; [`ShadowPass::record`] sizes the maps by the
    /// settings.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let uniform = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow uniform"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let draws = Self::draw_buffer(gpu, FIRST_DRAWS * DRAW_BYTES);
        let cascades = Maps::new(gpu, "cascade shadow maps", 1, 1);
        let points = Maps::new(gpu, "point light shadow maps", 1, 1);
        let spots = Maps::new(gpu, "spot light shadow maps", 1, 1);
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("shadow"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("shadow"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shadow"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("shadow"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vertex"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: crate::opaque::VERTEX_BYTES,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x3,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32,
                            offset: SWAY_OFFSET,
                            shader_location: 1,
                        },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: Some(caster_depth()),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("masked"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("shadow"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            layout,
            pipeline,
            uniform,
            draws,
            cascades,
            points,
            spots,
            sampler,
            slots: Vec::new(),
            records: Vec::new(),
            views: Vec::new(),
            wind: [0.0; 4],
        }
    }

    fn draw_buffer(gpu: &mut Gpu, size: u64) -> GpuBuffer {
        gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("shadow draws"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// The layout entry of a shadow map array that shading samples.
    pub(crate) fn map_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Depth,
                view_dimension: wgpu::TextureViewDimension::D2Array,
                multisampled: false,
            },
            count: None,
        }
    }

    /// The layout entry of the comparison sampler that shading samples the maps with.
    pub(crate) fn sampler_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison),
            count: None,
        }
    }

    /// Shading's bindings from `first` on: the uniform, the cascade, point, and spot maps,
    /// and the sampler.
    pub(crate) fn bindings(&self, first: u32) -> [wgpu::BindGroupEntry<'_>; 5] {
        [
            wgpu::BindGroupEntry {
                binding: first,
                resource: self.uniform.buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: first + 1,
                resource: wgpu::BindingResource::TextureView(&self.cascades.array),
            },
            wgpu::BindGroupEntry {
                binding: first + 2,
                resource: wgpu::BindingResource::TextureView(&self.points.array),
            },
            wgpu::BindGroupEntry {
                binding: first + 3,
                resource: wgpu::BindingResource::TextureView(&self.spots.array),
            },
            wgpu::BindGroupEntry {
                binding: first + 4,
                resource: wgpu::BindingResource::Sampler(&self.sampler),
            },
        ]
    }

    /// The local lights with shadow maps in the last frame recorded, by slot.
    pub(crate) fn local_slots(&self) -> &[LightHandle] {
        &self.slots
    }

    /// Sizes the maps by the settings, uploads the frame's shadow views, and records a pass per
    /// shadow map.
    pub(crate) fn record(
        &mut self,
        gpu: &mut Gpu,
        (encoder, timer): (&mut wgpu::CommandEncoder, &mut GpuTimer),
        scene: &Scene,
        prepared: &Prepared,
        opaque: &OpaquePass,
        settings: &GraphicsSettings,
    ) {
        self.wind = crate::opaque::wind(prepared);
        let cascade_count = settings.shadow_cascades.clamp(1, 4);
        let local = settings.shadowed_local_lights.min(MAX_SHADOWED_LIGHTS);
        let local_size = |size| if local == 0 { 1 } else { size };
        self.cascades.fit(
            gpu,
            "cascade shadow maps",
            CASCADE_SIZE,
            u32::from(cascade_count),
        );
        self.points.fit(
            gpu,
            "point light shadow maps",
            local_size(POINT_SIZE),
            6 * u32::from(local.max(1)),
        );
        self.spots.fit(
            gpu,
            "spot light shadow maps",
            local_size(SPOT_SIZE),
            u32::from(local.max(1)),
        );

        self.records.clear();
        self.views.clear();
        self.slots.clear();
        let mut draws = Vec::new();
        let mut cascades = [Mat4::ZERO; 4];
        let mut splits = [0.0f32; 4];
        let mut texels = [0.0f32; 4];
        let used = prepared.cascades.len().min(usize::from(cascade_count));
        for (i, c) in prepared.cascades.iter().take(used).enumerate() {
            let (m, texel) = cascade_matrix(c, CASCADE_SIZE);
            cascades[i] = m;
            splits[i] = c.far;
            texels[i] = texel;
            self.add_view(opaque, scene, &c.draws, m, Target::Cascade, i, &mut draws);
        }
        let mut locals = [Mat4::ZERO; LOCAL_MATRICES];
        let mut local_texels = [0.0f32; 4];
        for shadowed in prepared.shadowed_lights.iter().take(usize::from(local)) {
            let Some(light) = scene.lights.get(shadowed.light) else {
                continue;
            };
            self.slots.push(shadowed.light);
            let slot = self.slots.len() - 1;
            match light.shape {
                LightShape::Point => {
                    local_texels[slot] = 2.0 / POINT_SIZE as f32;
                    for face in 0..6 {
                        let m = face_matrix(light.position, light.range, face);
                        locals[slot * 6 + face] = m;
                        let layer = slot * 6 + face;
                        self.add_view(
                            opaque,
                            scene,
                            &shadowed.draws,
                            m,
                            Target::Point,
                            layer,
                            &mut draws,
                        );
                    }
                }
                LightShape::Spot {
                    direction, outer, ..
                } => {
                    let (m, fov) = spot_matrix(light.position, light.range, direction, outer);
                    local_texels[slot] = 2.0 * (fov * 0.5).tan() / SPOT_SIZE as f32;
                    locals[slot * 6] = m;
                    self.add_view(
                        opaque,
                        scene,
                        &shadowed.draws,
                        m,
                        Target::Spot,
                        slot,
                        &mut draws,
                    );
                }
            }
        }

        let mut uniform = Vec::with_capacity(UNIFORM_BYTES as usize);
        for m in cascades.iter().chain(&locals) {
            push(&mut uniform, &m.to_cols_array());
        }
        push(&mut uniform, &splits);
        push(&mut uniform, &texels);
        push(&mut uniform, &local_texels);
        push(&mut uniform, &[used as f32, 0.0, 0.0, 0.0]);
        gpu.queue().write_buffer(&self.uniform.buffer, 0, &uniform);

        let needed = (draws.len() as u64).max(DRAW_BYTES);
        if self.draws.buffer.size() < needed {
            let size = needed.next_power_of_two();
            let old = std::mem::replace(&mut self.draws, Self::draw_buffer(gpu, size));
            gpu.release_buffer(old);
        }
        if !draws.is_empty() {
            gpu.queue().write_buffer(&self.draws.buffer, 0, &draws);
        }
        let bind_group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("shadow"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: self.draws.buffer.as_entire_binding(),
            }],
        });
        let terrain = opaque.terrain();
        let cascade_group = terrain.cascade_group(gpu.device(), &self.uniform.buffer);
        for view in &self.views {
            let maps = match view.target {
                Target::Cascade => &self.cascades,
                Target::Point => &self.points,
                Target::Spot => &self.spots,
            };
            let Some(layer) = maps.layers.get(view.layer) else {
                continue;
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("shadow map"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: layer,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            let range = view.draws.start as usize..view.draws.end as usize;
            opaque.draw_list(&mut pass, &self.records[range], view.draws.start);
            // Terrain casts into the cascades only (ENG-TER, Drawing and level of detail),
            // timed as its own share of the shadow pass (ENG-TER, Budget).
            if view.target == Target::Cascade && terrain.draws_cascade(view.layer) {
                let share = Some(TerrainShare::Shadows);
                timer.mark_share(&mut pass, GpuPass::Shadows, share);
                terrain.draw_shadow(&mut pass, &cascade_group, view.layer);
                timer.mark_share(&mut pass, GpuPass::Shadows, None);
            }
        }
    }

    /// Adds a shadow view and the draw data of its casters.
    #[expect(clippy::too_many_arguments, reason = "one call site per kind of map")]
    fn add_view(
        &mut self,
        opaque: &OpaquePass,
        scene: &Scene,
        casters: &[Draw],
        view_proj: Mat4,
        target: Target,
        layer: usize,
        bytes: &mut Vec<u8>,
    ) {
        let first = u32::try_from(self.records.len()).unwrap_or(u32::MAX);
        for d in casters {
            let Some(r) = opaque.resolve(scene, d) else {
                continue;
            };
            let alpha = r.material.map_or(1.0, |m| m.base_color.w);
            push(bytes, &Mat4::from(r.transform * r.node).to_cols_array());
            push(bytes, &view_proj.to_cols_array());
            push(bytes, &[alpha, r.cutoff, 0.0, 0.0]);
            push(bytes, &self.wind);
            self.records.push(r.recorded);
        }
        let end = u32::try_from(self.records.len()).unwrap_or(u32::MAX);
        self.views.push(View {
            target,
            layer,
            draws: first..end,
        });
    }
}
