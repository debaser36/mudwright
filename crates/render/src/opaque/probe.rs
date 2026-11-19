//! Reflection probes of interior volumes (ENG-REN, Lighting): a cubemap per volume, captured
//! from the volume's center and prefiltered for roughness like the sky cubemap, which glossy
//! and metallic surfaces reflect inside the volume (ENG-REN-057, ENG-REN-072).
//!
//! A volume added to the scene, as with its area's scenery block, queues its capture
//! (ENG-REN-058). One probe is captured at a time, one face per frame, in the reflections pass.
//! A face draws the volume's contents (see [`contents`]) with the standard material's shading,
//! custom materials by their standard factors, under the volume's ambient and its lights,
//! without shadows, decals, reflections, or the directional light; what nothing covers stays
//! black. The frame of the sixth face prefilters all six into the probe's layers of the probe
//! array, so a probe completes within 6 frames, and a probe being captured again keeps showing
//! its previous version until then. Until its first probe completes, a volume uses the sky's
//! reflections dimmed by its ambient (`shaders/opaque.wgsl`).
//!
//! In Edit ([`Scene::edit_mode`]), a probe is captured again when its contents change: the
//! volume itself, or an instance or a light that its capture draws or that newly touches it.
//! The capture starts over when they change during it. Outside Edit, a probe keeps what it
//! captured until its volume is removed.
//!
//! The probe array grows by doubling up to the device's array layer limit, 42 probes at
//! render's minimum limits; a volume that finds it full waits in the queue, with the fallback,
//! until a volume is removed.
//!
//! Cube faces are left-handed: a face's view, whose texel at (s, t) in [−1, 1] from its top
//! left looks along forward + s × right − t × up as `cube.wgsl` samples it, is a mirror image,
//! so the capture's front faces wind clockwise on screen.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};

use mudwright_core::math::{Mat4, Vec3, Vec4};

use super::{
    DEPTH_FORMAT, DRAW_BYTES, FIRST_DRAWS, FRAME_BYTES, LIGHT_BYTES, OpaquePass, Recorded, Shared,
    buffer, push, push_light, push_material, push_u32, render_pipeline, target,
};
use crate::gpu::{Gpu, GpuBuffer, GpuTexture};
use crate::maps::TextureSet;
use crate::passes::IMAGE_FORMAT;
use crate::prepare::{Draw, MAX_LIGHTS_IN_VIEW, world_sphere};
use crate::scene::{
    InstanceHandle, InteriorVolume, LightHandle, LightShape, LocalLight, MeshInstance, Scene,
    VolumeHandle,
};
use crate::sky::cube::{CUBE_LEVELS, CUBE_SIZE, LEVEL_STRIDE, SAMPLES, level_roughness};
use crate::view::Sphere;

const FILTER_SHADER: &str = concat!(
    include_str!("../shaders/probe.wgsl"),
    include_str!("../shaders/cube.wgsl")
);
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const WORKGROUP: u32 = 8;
/// The capture's near plane in meters.
const NEAR: f32 = 0.05;
/// Each face's forward, right, and up axes, in the order texture_cube samples them (see the
/// module documentation).
const FACES: [(Vec3, Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::NEG_Z, Vec3::Y),
    (Vec3::NEG_X, Vec3::Z, Vec3::Y),
    (Vec3::Y, Vec3::X, Vec3::NEG_Z),
    (Vec3::NEG_Y, Vec3::X, Vec3::Z),
    (Vec3::Z, Vec3::X, Vec3::Y),
    (Vec3::NEG_Z, Vec3::NEG_X, Vec3::Y),
];

/// A capture in progress.
#[derive(Clone, Copy)]
struct Capture {
    volume: VolumeHandle,
    /// The probe's index in the array: the volume's own when it has a complete probe.
    probe: u32,
    /// The face the next frame draws.
    face: usize,
}

/// The probe array, the capture's targets, and which volume has which probe.
pub(crate) struct Probes {
    array: GpuTexture,
    view: wgpu::TextureView,
    /// The probes the array holds.
    capacity: u32,
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    capture: GpuTexture,
    faces: Vec<wgpu::TextureView>,
    capture_cube: wgpu::TextureView,
    #[expect(dead_code, reason = "held so that render's memory count includes it")]
    depth: GpuTexture,
    depth_view: wgpu::TextureView,
    pipeline: wgpu::RenderPipeline,
    filter: wgpu::ComputePipeline,
    sampler: wgpu::Sampler,
    levels: GpuBuffer,
    frame: GpuBuffer,
    draws: GpuBuffer,
    lights: GpuBuffer,
    /// The probe index of each volume whose probe is complete.
    complete: HashMap<VolumeHandle, u32>,
    /// Every volume in the scene, with the signature of its contents when its last capture
    /// started, 0 before it started.
    known: HashMap<VolumeHandle, u64>,
    free: Vec<u32>,
    queue: VecDeque<VolumeHandle>,
    current: Option<Capture>,
    /// The draws of the last face, in the draw buffer's order.
    recorded: Vec<Recorded>,
}

/// The probe array for `capacity` probes and its cube array view.
fn probe_array(gpu: &mut Gpu, capacity: u32) -> (GpuTexture, wgpu::TextureView) {
    let texture = gpu.create_texture(&wgpu::TextureDescriptor {
        label: Some("reflection probes"),
        size: wgpu::Extent3d {
            width: CUBE_SIZE,
            height: CUBE_SIZE,
            depth_or_array_layers: 6 * capacity,
        },
        mip_level_count: CUBE_LEVELS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
        label: Some("reflection probes"),
        dimension: Some(wgpu::TextureViewDimension::CubeArray),
        ..wgpu::TextureViewDescriptor::default()
    });
    (texture, view)
}

impl Probes {
    /// Creates an array for one probe, the capture's targets, and its pipelines: the capture
    /// draws with `module`'s `probe_shade` in the opaque passes' `layout`.
    pub(crate) fn new(
        gpu: &mut Gpu,
        layout: &wgpu::PipelineLayout,
        module: &wgpu::ShaderModule,
    ) -> Self {
        let (array, view) = probe_array(gpu, 1);
        let side = wgpu::Extent3d {
            width: CUBE_SIZE,
            height: CUBE_SIZE,
            depth_or_array_layers: 1,
        };
        let capture = gpu.create_texture(&wgpu::TextureDescriptor {
            label: Some("reflection probe capture"),
            size: wgpu::Extent3d {
                depth_or_array_layers: 6,
                ..side
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: IMAGE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let faces = (0..6)
            .map(|face| {
                capture.texture.create_view(&wgpu::TextureViewDescriptor {
                    label: Some("reflection probe face"),
                    dimension: Some(wgpu::TextureViewDimension::D2),
                    base_array_layer: face,
                    array_layer_count: Some(1),
                    ..wgpu::TextureViewDescriptor::default()
                })
            })
            .collect();
        let capture_cube = capture.texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("reflection probe capture"),
            dimension: Some(wgpu::TextureViewDimension::Cube),
            ..wgpu::TextureViewDescriptor::default()
        });
        let depth = gpu.create_texture(&wgpu::TextureDescriptor {
            label: Some("reflection probe depth"),
            size: side,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let storage = wgpu::BufferUsages::STORAGE;
        let frame = buffer(gpu, "probe frame", FRAME_BYTES, wgpu::BufferUsages::UNIFORM);
        let draws = buffer(gpu, "probe draws", FIRST_DRAWS * DRAW_BYTES, storage);
        let lights = buffer(
            gpu,
            "probe lights",
            MAX_LIGHTS_IN_VIEW as u64 * LIGHT_BYTES,
            storage,
        );
        let levels = buffer(
            gpu,
            "probe levels",
            LEVEL_STRIDE * u64::from(CUBE_LEVELS),
            wgpu::BufferUsages::UNIFORM,
        );
        let device = gpu.device();
        let pipeline = render_pipeline(
            device,
            layout,
            module,
            ("reflection probe capture", "probe_shade"),
            &[target(IMAGE_FORMAT)],
            (Some(true), wgpu::FrontFace::Cw),
        );
        let filter_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("reflection probe filter"),
            source: wgpu::ShaderSource::Wgsl(FILTER_SHADER.into()),
        });
        let filter = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("reflection probe filter"),
            layout: None,
            module: &filter_module,
            entry_point: Some("probe_filter"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("reflection probe capture"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            array,
            view,
            capacity: 1,
            capture,
            faces,
            capture_cube,
            depth,
            depth_view,
            pipeline,
            filter,
            sampler,
            levels,
            frame,
            draws,
            lights,
            complete: HashMap::new(),
            known: HashMap::new(),
            free: vec![0],
            queue: VecDeque::new(),
            current: None,
            recorded: Vec::new(),
        }
    }

    /// The layout entry of the probe array at `binding`, for shading.
    pub(crate) fn layout_entry(binding: u32) -> wgpu::BindGroupLayoutEntry {
        wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::CubeArray,
                multisampled: false,
            },
            count: None,
        }
    }

    /// The bind group entry that [`Probes::layout_entry`] describes.
    pub(crate) fn binding(&self, binding: u32) -> wgpu::BindGroupEntry<'_> {
        wgpu::BindGroupEntry {
            binding,
            resource: wgpu::BindingResource::TextureView(&self.view),
        }
    }

    /// The array index of a volume's complete probe, which shading samples as a cube array
    /// layer; `None` until its first probe completes.
    pub(crate) fn layer(&self, h: VolumeHandle) -> Option<u32> {
        self.complete.get(&h).copied()
    }

    /// Follows the scene's volumes: a removed volume frees its probe, an added one queues its
    /// capture, and in Edit, one whose contents changed queues it again.
    fn sync(&mut self, scene: &Scene) {
        let removed: Vec<_> = self
            .known
            .keys()
            .copied()
            .filter(|&h| scene.volumes.get(h).is_none())
            .collect();
        for h in removed {
            self.known.remove(&h);
            let complete = self.complete.remove(&h);
            self.free.extend(complete);
            if let Some(c) = self.current.filter(|c| c.volume == h) {
                self.current = None;
                if complete.is_none() {
                    self.free.push(c.probe);
                }
            }
            self.queue.retain(|&q| q != h);
        }
        for (h, _) in scene.volumes.iter() {
            if let std::collections::hash_map::Entry::Vacant(e) = self.known.entry(h) {
                e.insert(0);
                self.queue.push_back(h);
            }
        }
        if !scene.edit_mode {
            return;
        }
        for (h, v) in scene.volumes.iter() {
            // A queued capture takes its signature when it starts.
            if self.queue.contains(&h) {
                continue;
            }
            let signature = signature(scene, v);
            let Some(known) = self.known.get_mut(&h).filter(|k| **k != signature) else {
                continue;
            };
            *known = signature;
            match &mut self.current {
                Some(c) if c.volume == h => c.face = 0,
                _ => self.queue.push_back(h),
            }
        }
    }

    /// Starts the next queued capture, if a probe is free for it.
    fn start(&mut self, gpu: &mut Gpu, encoder: &mut wgpu::CommandEncoder, scene: &Scene) {
        while let Some(&h) = self.queue.front() {
            let Some(v) = scene.volumes.get(h) else {
                self.queue.pop_front();
                continue;
            };
            let probe = match self.complete.get(&h) {
                Some(&p) => p,
                None => match self.allocate(gpu, encoder) {
                    Some(p) => p,
                    None => return,
                },
            };
            self.queue.pop_front();
            self.known.insert(h, signature(scene, v));
            self.current = Some(Capture {
                volume: h,
                probe,
                face: 0,
            });
            return;
        }
    }

    /// A free probe index, growing the array if none is free; `None` at the device's limit.
    fn allocate(&mut self, gpu: &mut Gpu, encoder: &mut wgpu::CommandEncoder) -> Option<u32> {
        if let Some(p) = self.free.pop() {
            return Some(p);
        }
        let most = gpu.device().limits().max_texture_array_layers / 6;
        if self.capacity >= most {
            return None;
        }
        let capacity = (self.capacity * 2).min(most);
        let (array, view) = probe_array(gpu, capacity);
        for level in 0..CUBE_LEVELS {
            let size = (CUBE_SIZE >> level).max(1);
            let at = |texture| wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            };
            encoder.copy_texture_to_texture(
                at(&self.array.texture),
                at(&array.texture),
                wgpu::Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: 6 * self.capacity,
                },
            );
        }
        let old = std::mem::replace(&mut self.array, array);
        gpu.release_texture(old);
        self.view = view;
        let first = self.capacity;
        self.free.extend((first + 1..capacity).rev());
        self.capacity = capacity;
        Some(first)
    }

    /// Prefilters the capture's six faces into probe `probe`'s layers, every level.
    fn filter(&self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, probe: u32) {
        let mut uniforms = vec![0u8; (LEVEL_STRIDE * u64::from(CUBE_LEVELS)) as usize];
        for level in 0..CUBE_LEVELS {
            let samples = if level == 0 { 1 } else { SAMPLES };
            let values = [
                (6 * probe) as f32,
                level_roughness(level),
                samples as f32,
                0.0,
            ];
            let at = (LEVEL_STRIDE * u64::from(level)) as usize;
            for (i, v) in values.iter().enumerate() {
                uniforms[at + 4 * i..at + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
        gpu.queue().write_buffer(&self.levels.buffer, 0, &uniforms);
        let layout = self.filter.get_bind_group_layout(0);
        let groups: Vec<_> = (0..CUBE_LEVELS)
            .map(|level| {
                let storage = self
                    .array
                    .texture
                    .create_view(&wgpu::TextureViewDescriptor {
                        label: Some("reflection probe level"),
                        dimension: Some(wgpu::TextureViewDimension::D2Array),
                        base_mip_level: level,
                        mip_level_count: Some(1),
                        ..wgpu::TextureViewDescriptor::default()
                    });
                gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("reflection probe level"),
                    layout: &layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&self.capture_cube),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&self.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&storage),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                                buffer: &self.levels.buffer,
                                offset: LEVEL_STRIDE * u64::from(level),
                                size: wgpu::BufferSize::new(16),
                            }),
                        },
                    ],
                })
            })
            .collect();
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("reflection probe filter"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.filter);
        for (level, group) in (0..CUBE_LEVELS).zip(&groups) {
            let size = (CUBE_SIZE >> level).max(1);
            pass.set_bind_group(0, group, &[]);
            let n = size.div_ceil(WORKGROUP);
            pass.dispatch_workgroups(n, n, 6);
        }
    }
}

impl OpaquePass {
    /// The reflections pass's probe work: follows the scene's volumes, and draws this frame's
    /// face of the probe being captured, prefiltering the probe after its sixth face.
    pub(crate) fn record_probes(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        shared: &Shared<'_>,
    ) {
        self.probes.sync(scene);
        if self.probes.current.is_none() {
            self.probes.start(gpu, encoder, scene);
        }
        let Some(capture) = self.probes.current else {
            return;
        };
        let Some(volume) = scene.volumes.get(capture.volume) else {
            return;
        };
        let (instances, lights) = contents(scene, volume);
        let far = instances
            .iter()
            .map(|(_, _, s)| s.center.distance(volume.position) + s.radius)
            .fold(2.0 * NEAR, f32::max);

        let mut resolved = Vec::new();
        for &(h, desc, _) in &instances {
            let parts = scene.meshes.get(desc.mesh).map_or(0, |m| m.parts);
            for part in (0..parts).filter(|p| !desc.hidden.contains(p)) {
                let draw = Draw {
                    instance: h,
                    part,
                    lod: 0,
                    bind_pose: false,
                };
                resolved.extend(self.resolve(scene, &draw));
            }
        }
        let mut sets: HashMap<TextureSet, usize> = HashMap::new();
        resolved.sort_by_cached_key(|r| {
            let n = sets.len();
            *sets.entry(r.recorded.textures).or_insert(n)
        });
        let mut draws = Vec::with_capacity(resolved.len() * DRAW_BYTES as usize);
        let mut recorded = Vec::with_capacity(resolved.len());
        for r in &resolved {
            let model = r.transform * r.node;
            let normal = Mat4::from_mat3a(model.matrix3.inverse().transpose());
            for m in [Mat4::from(model), Mat4::from(model), normal] {
                push(&mut draws, &m.to_cols_array());
            }
            push_material(&mut draws, r.material, r.cutoff, false);
            recorded.push(r.recorded);
        }
        for r in &recorded {
            self.maps.prepare(gpu.device(), &r.textures);
        }
        let probes = &mut self.probes;
        let needed = (draws.len() as u64).max(DRAW_BYTES);
        if probes.draws.buffer.size() < needed {
            let size = needed.next_power_of_two();
            let old = std::mem::replace(
                &mut probes.draws,
                buffer(gpu, "probe draws", size, wgpu::BufferUsages::STORAGE),
            );
            gpu.release_buffer(old);
        }
        if !draws.is_empty() {
            gpu.queue().write_buffer(&probes.draws.buffer, 0, &draws);
        }
        probes.recorded = recorded;
        let mut light_bytes = Vec::new();
        for (_, light) in lights.iter().take(MAX_LIGHTS_IN_VIEW) {
            push_light(&mut light_bytes, light, -1.0);
        }
        if !light_bytes.is_empty() {
            gpu.queue()
                .write_buffer(&probes.lights.buffer, 0, &light_bytes);
        }
        let count = (light_bytes.len() as u64 / LIGHT_BYTES) as u32;
        let frame = face_frame(volume, capture.face, far, count);
        gpu.queue().write_buffer(&probes.frame.buffer, 0, &frame);

        let own = [&self.probes.frame, &self.probes.draws, &self.probes.lights].map(|b| &b.buffer);
        let bind_group = self.bind_group(gpu, "reflection probe", own, shared);
        let probes = &self.probes;
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("reflection probe capture"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &probes.faces[capture.face],
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &probes.depth_view,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&probes.pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        let mut first = 0;
        for set in probes.recorded.chunk_by(|a, b| a.textures == b.textures) {
            if let Some(group) = self.maps.group(&set[0].textures) {
                pass.set_bind_group(1, group, &[]);
                self.draw_list(&mut pass, set, first);
            }
            first += u32::try_from(set.len()).unwrap_or(u32::MAX);
        }
        drop(pass);

        if capture.face + 1 < FACES.len() {
            self.probes.current = Some(Capture {
                face: capture.face + 1,
                ..capture
            });
            return;
        }
        self.probes.filter(gpu, encoder, capture.probe);
        self.probes.complete.insert(capture.volume, capture.probe);
        self.probes.current = None;
    }
}

/// The frame uniform of a face: its view from the volume's center, the volume's ambient, and
/// `lights` local lights.
fn face_frame(volume: &InteriorVolume, face: usize, far: f32, lights: u32) -> Vec<u8> {
    let (forward, right, up) = FACES[face];
    let back = -forward;
    let p = volume.position;
    let view = Mat4::from_cols(
        Vec4::new(right.x, up.x, back.x, 0.0),
        Vec4::new(right.y, up.y, back.y, 0.0),
        Vec4::new(right.z, up.z, back.z, 0.0),
        Vec4::new(-right.dot(p), -up.dot(p), -back.dot(p), 1.0),
    );
    // A 90° field of view and reversed depth, as crate::opaque::view_proj.
    let a = NEAR / (far - NEAR);
    let projection = Mat4::from_cols(
        Vec4::X,
        Vec4::Y,
        Vec4::new(0.0, 0.0, a, -1.0),
        Vec4::new(0.0, 0.0, a * far, 0.0),
    );
    let view_proj = projection * view;
    let mut bytes = Vec::with_capacity(FRAME_BYTES as usize);
    for m in [view_proj, view_proj, view] {
        push(&mut bytes, &m.to_cols_array());
    }
    push(&mut bytes, &p.extend(1.0).to_array());
    // No directional light.
    push(&mut bytes, &[0.0, 1.0, 0.0, 0.0]);
    push(&mut bytes, &[0.0; 4]);
    let ambient = volume.ambient_color * volume.ambient_intensity;
    push(&mut bytes, &ambient.extend(0.0).to_array());
    let side = CUBE_SIZE as f32;
    push(&mut bytes, &[NEAR, far, side, side]);
    push_u32(&mut bytes, &[lights, 1, 0, 0]);
    // No wind, no previous wind, no jitter, no fog.
    push(&mut bytes, &[0.0; 16]);
    bytes
}

/// Whether a sphere touches a volume's box.
fn touches(v: &InteriorVolume, s: Sphere) -> bool {
    let local = v.rotation.inverse() * (s.center - v.position);
    let outside = (local.abs() - v.size * 0.5).max(Vec3::ZERO);
    outside.length_squared() <= s.radius * s.radius
}

type Instances<'a> = Vec<(InstanceHandle, &'a MeshInstance, Sphere)>;

/// What a volume's probe draws: the mesh instances whose bounds touch its box, except skinned
/// and worn ones, with their world bounds; and the local lights whose range reaches it.
fn contents<'a>(
    scene: &'a Scene,
    v: &InteriorVolume,
) -> (Instances<'a>, Vec<(LightHandle, &'a LocalLight)>) {
    let instances = scene
        .instances
        .iter()
        .filter_map(|(h, state)| {
            let desc = &state.desc;
            if desc.skinned || desc.wears.is_some() {
                return None;
            }
            let bounds = world_sphere(scene.meshes.get(desc.mesh)?.bounds, &desc.transform);
            touches(v, bounds).then_some((h, desc, bounds))
        })
        .collect();
    let lights = scene
        .lights
        .iter()
        .filter(|(_, l)| {
            let reach = Sphere {
                center: l.position,
                radius: l.range,
            };
            touches(v, reach)
        })
        .collect();
    (instances, lights)
}

/// A hash of a volume and of everything its probe draws.
fn signature(scene: &Scene, v: &InteriorVolume) -> u64 {
    let mut hasher = DefaultHasher::new();
    let h = &mut hasher;
    hash_floats(h, &v.position.to_array());
    hash_floats(h, &v.rotation.to_array());
    hash_floats(h, &v.size.to_array());
    hash_floats(h, &(v.ambient_color * v.ambient_intensity).to_array());
    let (instances, lights) = contents(scene, v);
    for (handle, desc, _) in instances {
        handle.hash(h);
        hash_floats(h, &desc.transform.to_cols_array());
        desc.mesh.hash(h);
        desc.materials.hash(h);
        desc.hidden.hash(h);
    }
    for (handle, l) in lights {
        handle.hash(h);
        hash_floats(h, &l.position.to_array());
        hash_floats(h, &(l.color * l.intensity).extend(l.range).to_array());
        if let LightShape::Spot {
            direction,
            inner,
            outer,
        } = l.shape
        {
            hash_floats(h, &[direction.x, direction.y, direction.z, inner, outer]);
        }
    }
    hasher.finish()
}

fn hash_floats(hasher: &mut DefaultHasher, values: &[f32]) {
    for x in values {
        x.to_bits().hash(hasher);
    }
}
