//! The skinning pass (ENG-REN, Frame and passes, step 2): a compute pass that blends each
//! skinned skeleton's tick poses by the frame's fraction and builds its bone transforms, then
//! deforms the vertices of the meshes that skeleton moves, its own and its worn meshes', once
//! per frame for every pass that draws them.
//!
//! The input is built on the CPU from what render already holds: poses as they arrived, and
//! for each mesh only its bones' places in the frame's skeletons, with no per-bone math. The
//! vertices come from the meshes' own vertex buffers, beside which a skinned mesh keeps its
//! inverse bind matrices and its vertices' bone influences ([`MeshSkin`]). The pass writes
//! vertices of the meshes' layout into the frame's skinned vertex buffer, which the passes
//! bind in place of a mesh's own. The previous frame's buffer is kept, so the prepass finds a
//! vertex's skinned position of the previous frame for its motion vector.

use super::{BonePose, TickPoses};
use crate::gpu::{Gpu, GpuBuffer};
use crate::mesh::{Bone, MeshData};
use crate::scene::MeshHandle;

const SHADER: &str = include_str!("../shaders/skinning.wgsl");
/// Invocations per workgroup, as the shader declares.
const WORKGROUP: u32 = 64;
/// The words of a bone: its parent, padding, then the previous and current translation,
/// rotation, and scale, a `vec4` each.
const BONE_WORDS: usize = 4 + 6 * 4;
/// The words of a deform job.
const JOB_WORDS: usize = 8;
/// The bytes between two dispatches' uniforms: the minimum dynamic offset alignment.
const DISPATCH_STRIDE: u64 = 256;
/// The bytes of a skinned vertex, the layout of a mesh's vertex buffer.
const VERTEX_BYTES: u64 = crate::opaque::VERTEX_BYTES;
/// A root bone's parent, and a mesh bone that follows no bone, in the shader.
const NO_BONE: u32 = u32::MAX;

/// The skinning pass's input for one frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct SkinInput {
    bones: Vec<u32>,
    pose_jobs: Vec<u32>,
    refs: Vec<u32>,
    /// Deform jobs with the mesh whose vertices each reads.
    deforms: Vec<(MeshHandle, [u32; JOB_WORDS])>,
    vertices: u32,
}

fn push_vec(words: &mut Vec<u32>, v: [f32; 4]) {
    words.extend(v.map(f32::to_bits));
}

fn push_pose(words: &mut Vec<u32>, p: &BonePose) {
    push_vec(words, p.translation.extend(0.0).to_array());
    push_vec(words, p.rotation.to_array());
    push_vec(words, p.scale.extend(0.0).to_array());
}

fn index(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl SkinInput {
    /// The bones added so far, which is the index of the next skeleton's first bone.
    pub(crate) fn bones(&self) -> u32 {
        index(self.bones.len() / BONE_WORDS)
    }

    /// Whether nothing was added.
    pub(crate) fn is_empty(&self) -> bool {
        self.pose_jobs.is_empty()
    }

    /// Adds a skeleton and the poses to blend at interpolation factor `alpha`; without poses it
    /// shows its bind pose. Returns the index of its first bone in the pass's bone transforms.
    pub(crate) fn add_skeleton(
        &mut self,
        bones: &[Bone],
        poses: Option<&TickPoses>,
        alpha: f32,
    ) -> u32 {
        let first = self.bones();
        let fraction = poses.map_or(1.0, |p| p.fraction(alpha));
        for (i, bone) in bones.iter().enumerate() {
            let bind = BonePose::bind(bone);
            let pose = |list: &[BonePose]| list.get(i).copied().unwrap_or(bind);
            let (previous, current) = poses.map_or((bind, bind), |p| {
                let current = pose(&p.current);
                let previous = if fraction >= 1.0 {
                    current
                } else {
                    pose(&p.previous)
                };
                (previous, current)
            });
            let parent = bone.parent.map_or(NO_BONE, |p| first + u32::from(p));
            self.bones.extend([parent, 0, 0, 0]);
            push_pose(&mut self.bones, &previous);
            push_pose(&mut self.bones, &current);
        }
        self.pose_jobs
            .extend([first, index(bones.len()), fraction.to_bits(), 0]);
        first
    }

    /// Adds a skinned mesh instance's `bones` bones, moved by the skeleton added at
    /// `skeleton`. `map` gives each of them the skeleton's bone index, for a worn mesh;
    /// without it the mesh's bones are the skeleton's. Returns the first, which
    /// [`Self::add_range`] takes.
    pub(crate) fn add_refs(&mut self, bones: u32, skeleton: u32, map: Option<&[u16]>) -> u32 {
        let first = index(self.refs.len());
        for j in 0..bones {
            let target = match map {
                None => Some(j),
                Some(m) => m.get(j as usize).map(|&i| u32::from(i)),
            };
            self.refs.push(target.map_or(NO_BONE, |t| skeleton + t));
        }
        first
    }

    /// Adds `count` vertices of `mesh`'s vertex buffer from `first_vertex`, skinned by the
    /// bones added at `refs`. Returns the index of its first skinned vertex.
    pub(crate) fn add_range(
        &mut self,
        mesh: MeshHandle,
        skin: &MeshSkin,
        refs: u32,
        first_vertex: u32,
        count: u32,
    ) -> u32 {
        let first = self.vertices;
        self.deforms.push((
            mesh,
            [first_vertex, count, refs, first, skin.bones, 0, 0, 0],
        ));
        self.vertices = self.vertices.saturating_add(count);
        first
    }
}

/// A skinned mesh's data beside its vertex buffer: its inverse bind matrices and its
/// vertices' bone influences, with the bind group that reads both buffers.
#[derive(Debug)]
pub(crate) struct MeshSkin {
    buffer: GpuBuffer,
    group: wgpu::BindGroup,
    /// Its bones.
    pub(crate) bones: u32,
}

impl MeshSkin {
    /// Frees its buffer once the frames in flight that use it have finished.
    pub(crate) fn release(self, gpu: &mut Gpu) {
        gpu.release_buffer(self.buffer);
    }
}

/// A grow-only buffer.
struct Storage {
    label: &'static str,
    buffer: Option<GpuBuffer>,
    usage: wgpu::BufferUsages,
}

impl Storage {
    fn new(label: &'static str, usage: wgpu::BufferUsages) -> Self {
        Self {
            label,
            buffer: None,
            usage: usage | wgpu::BufferUsages::COPY_DST,
        }
    }

    /// Makes room for `bytes`, releasing a smaller buffer after its frames in flight.
    fn reserve(&mut self, gpu: &mut Gpu, bytes: u64) -> &wgpu::Buffer {
        let bytes = bytes.max(256).next_power_of_two();
        if self
            .buffer
            .as_ref()
            .is_some_and(|b| b.buffer.size() < bytes)
            && let Some(old) = self.buffer.take()
        {
            gpu.release_buffer(old);
        }
        let (label, usage) = (self.label, self.usage);
        &self
            .buffer
            .get_or_insert_with(|| {
                gpu.create_buffer(&wgpu::BufferDescriptor {
                    label: Some(label),
                    size: bytes,
                    usage,
                    mapped_at_creation: false,
                })
            })
            .buffer
    }

    /// Makes room for `bytes` and writes them.
    fn write(&mut self, gpu: &mut Gpu, bytes: &[u8]) {
        let buffer = self.reserve(gpu, bytes.len() as u64).clone();
        if !bytes.is_empty() {
            gpu.queue().write_buffer(&buffer, 0, bytes);
        }
    }

    /// Makes room for `words` and writes them.
    fn write_words(&mut self, gpu: &mut Gpu, words: &[u32]) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        self.write(gpu, &bytes);
    }

    fn buffer(&self) -> Option<&wgpu::Buffer> {
        self.buffer.as_ref().map(|b| &b.buffer)
    }
}

/// A bind group layout entry for a compute shader's buffer.
fn entry(binding: u32, ty: wgpu::BufferBindingType, dynamic: bool) -> wgpu::BindGroupLayoutEntry {
    wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty,
            has_dynamic_offset: dynamic,
            min_binding_size: None,
        },
        count: None,
    }
}

fn bind<'a>(binding: u32, buffer: &'a wgpu::Buffer) -> wgpu::BindGroupEntry<'a> {
    wgpu::BindGroupEntry {
        binding,
        resource: buffer.as_entire_binding(),
    }
}

/// The skinning pass, with its pipelines and buffers.
pub(crate) struct Skinning {
    pose_layout: wgpu::BindGroupLayout,
    deform_layout: wgpu::BindGroupLayout,
    mesh_layout: wgpu::BindGroupLayout,
    pose: wgpu::ComputePipeline,
    deform: wgpu::ComputePipeline,
    counts: GpuBuffer,
    dispatches: Storage,
    bones: Storage,
    pose_jobs: Storage,
    globals: Storage,
    refs: Storage,
    deform_jobs: Storage,
    /// The skinned vertex buffers of this frame and the previous one.
    outputs: [Storage; 2],
    /// Which of [`Self::outputs`] the last run wrote.
    current: usize,
}

impl std::fmt::Debug for Skinning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Skinning").finish_non_exhaustive()
    }
}

impl Skinning {
    /// Creates the pass's pipelines, at Boot.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let counts = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skinning counts"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let device = gpu.device();
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let write = wgpu::BufferBindingType::Storage { read_only: false };
        let uniform = wgpu::BufferBindingType::Uniform;
        let layout = |label, entries: &[wgpu::BindGroupLayoutEntry]| {
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some(label),
                entries,
            })
        };
        let pose_layout = layout(
            "skinning poses",
            &[
                entry(0, read, false),
                entry(1, read, false),
                entry(2, write, false),
                entry(3, uniform, false),
            ],
        );
        let deform_layout = layout(
            "skinning deform",
            &[
                entry(4, read, false),
                entry(5, read, false),
                entry(6, read, false),
                entry(7, write, false),
                entry(8, uniform, true),
            ],
        );
        let mesh_layout = layout(
            "skinned mesh",
            &[entry(0, read, false), entry(1, read, false)],
        );
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("skinning"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline = |entry, groups: &[Option<&wgpu::BindGroupLayout>]| {
            let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some(entry),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let pose = pipeline("pose", &[Some(&pose_layout)]);
        let deform = pipeline("deform", &[Some(&deform_layout), Some(&mesh_layout)]);
        let storage = wgpu::BufferUsages::STORAGE;
        let read_back = wgpu::BufferUsages::COPY_SRC;
        let output = storage | wgpu::BufferUsages::VERTEX | read_back;
        Self {
            pose_layout,
            deform_layout,
            mesh_layout,
            pose,
            deform,
            counts,
            dispatches: Storage::new("skinning dispatches", wgpu::BufferUsages::UNIFORM),
            bones: Storage::new("skinning bones", storage),
            pose_jobs: Storage::new("skinning pose jobs", storage),
            globals: Storage::new("bone transforms", storage | read_back),
            refs: Storage::new("skinning bone references", storage),
            deform_jobs: Storage::new("skinning deform jobs", storage),
            outputs: [
                Storage::new("skinned vertices", output),
                Storage::new("skinned vertices", output),
            ],
            current: 0,
        }
    }

    /// The skin of a mesh whose vertex buffer `vertices` holds its levels' vertices in order,
    /// or `None` for a mesh without skinned primitives. The vertex buffer must allow storage
    /// use.
    pub(crate) fn upload_mesh(
        &self,
        gpu: &mut Gpu,
        vertices: &wgpu::Buffer,
        data: &MeshData,
    ) -> Option<MeshSkin> {
        if data.bones.is_empty() || !data.primitives.iter().any(|p| p.skinned) {
            return None;
        }
        let mut words: Vec<u32> = Vec::new();
        for b in &data.bones {
            words.extend(b.inverse_bind.to_cols_array().map(f32::to_bits));
        }
        for p in &data.primitives {
            for v in p.levels.iter().flat_map(|l| &l.vertices) {
                let (joints, weights) = if p.skinned {
                    (v.joints, v.weights)
                } else {
                    ([0; 4], [0.0; 4])
                };
                words.extend(joints.map(u32::from));
                words.extend(weights.map(f32::to_bits));
            }
        }
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let buffer = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("mesh skin"),
            size: bytes.len() as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue().write_buffer(&buffer.buffer, 0, &bytes);
        let group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("skinned mesh"),
            layout: &self.mesh_layout,
            entries: &[bind(0, vertices), bind(1, &buffer.buffer)],
        });
        Some(MeshSkin {
            buffer,
            group,
            bones: index(data.bones.len()),
        })
    }

    /// Records the pass on the frame's input into `encoder`, ahead of the passes that draw the
    /// skinned vertices; `skins` gives a mesh's skin. A frame with input writes the other
    /// skinned vertex buffer than the frame before, which stays readable as
    /// [`Self::previous`].
    pub(crate) fn record<'a>(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        input: &SkinInput,
        skins: impl Fn(MeshHandle) -> Option<&'a MeshSkin>,
    ) {
        if input.is_empty() {
            return;
        }
        self.current ^= 1;
        let skeletons = index(input.pose_jobs.len() / 4);
        // The deform jobs grouped by mesh, each group one dispatch.
        let mut groups: Vec<(MeshHandle, Vec<[u32; JOB_WORDS]>)> = Vec::new();
        for &(mesh, job) in &input.deforms {
            match groups.iter_mut().find(|(m, _)| *m == mesh) {
                Some((_, jobs)) => jobs.push(job),
                None => groups.push((mesh, vec![job])),
            }
        }
        let mut jobs: Vec<u32> = Vec::with_capacity(input.deforms.len() * JOB_WORDS);
        let mut uniforms: Vec<u8> = Vec::with_capacity(groups.len() * DISPATCH_STRIDE as usize);
        for (_, group) in &groups {
            let first = index(jobs.len() / JOB_WORDS);
            uniforms.resize(uniforms.len() + DISPATCH_STRIDE as usize, 0);
            let at = uniforms.len() - DISPATCH_STRIDE as usize;
            uniforms[at..at + 4].copy_from_slice(&first.to_le_bytes());
            jobs.extend(group.iter().flatten());
        }
        self.bones.write_words(gpu, &input.bones);
        self.pose_jobs.write_words(gpu, &input.pose_jobs);
        self.globals.reserve(gpu, u64::from(input.bones()) * 64);
        self.refs.write_words(gpu, &input.refs);
        self.deform_jobs.write_words(gpu, &jobs);
        self.dispatches.write(gpu, &uniforms);
        self.outputs[self.current].reserve(gpu, u64::from(input.vertices) * VERTEX_BYTES);
        let counts: Vec<u8> = [skeletons, 0, 0, 0]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        gpu.queue().write_buffer(&self.counts.buffer, 0, &counts);

        let (
            Some(bones),
            Some(pose_jobs),
            Some(globals),
            Some(refs),
            Some(deform_jobs),
            Some(dispatches),
            Some(output),
        ) = (
            self.bones.buffer(),
            self.pose_jobs.buffer(),
            self.globals.buffer(),
            self.refs.buffer(),
            self.deform_jobs.buffer(),
            self.dispatches.buffer(),
            self.outputs[self.current].buffer(),
        )
        else {
            return;
        };
        let device = gpu.device();
        let pose_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("skinning poses"),
            layout: &self.pose_layout,
            entries: &[
                bind(0, bones),
                bind(1, pose_jobs),
                bind(2, globals),
                bind(3, &self.counts.buffer),
            ],
        });
        let deform_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("skinning deform"),
            layout: &self.deform_layout,
            entries: &[
                bind(4, globals),
                bind(5, refs),
                bind(6, deform_jobs),
                bind(7, output),
                wgpu::BindGroupEntry {
                    binding: 8,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: dispatches,
                        offset: 0,
                        size: wgpu::BufferSize::new(16),
                    }),
                },
            ],
        });
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("skinning"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.pose);
        pass.set_bind_group(0, &pose_group, &[]);
        pass.dispatch_workgroups(skeletons.div_ceil(WORKGROUP), 1, 1);
        pass.set_pipeline(&self.deform);
        for (n, (mesh, group)) in (0u32..).zip(&groups) {
            let most = group.iter().map(|j| j[1]).max().unwrap_or(0);
            let Some(skin) = skins(*mesh).filter(|_| most > 0) else {
                continue;
            };
            let offset = n * DISPATCH_STRIDE as u32;
            pass.set_bind_group(0, &deform_group, &[offset]);
            pass.set_bind_group(1, &skin.group, &[]);
            pass.dispatch_workgroups(most.div_ceil(WORKGROUP), index(group.len()), 1);
        }
    }

    /// The skinned vertex buffer the last run wrote.
    pub(crate) fn output(&self) -> Option<&wgpu::Buffer> {
        self.outputs[self.current].buffer()
    }

    /// The skinned vertex buffer the run before the last wrote, which holds the previous
    /// frame's skinned positions.
    pub(crate) fn previous(&self) -> Option<&wgpu::Buffer> {
        self.outputs[self.current ^ 1].buffer()
    }

    /// The bone transforms in mesh space, one `mat4x4<f32>` per bone of the last input.
    #[cfg(test)]
    pub(crate) fn globals(&self) -> Option<&wgpu::Buffer> {
        self.globals.buffer()
    }
}
