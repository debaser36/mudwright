//! The skinning pass (ENG-REN, Frame and passes, step 2): a compute pass that blends each
//! skinned skeleton's tick poses by the frame's fraction and builds its bone transforms, then
//! deforms the vertices of the meshes that skeleton moves, its own and its worn meshes', once
//! per frame for every pass that draws them.
//!
//! The input is built on the CPU from what render already holds: poses as they arrived and
//! the meshes' bones, with no per-bone math. Until meshes have GPU vertex buffers, which come
//! with the scene passes later in M11, the input carries the vertices to deform with it.

use super::{BonePose, TickPoses};
use crate::gpu::{Gpu, GpuBuffer};
use crate::mesh::{Bone, Vertex};

const SHADER: &str = include_str!("../shaders/skinning.wgsl");
/// Invocations per workgroup, as the shader declares.
const WORKGROUP: u32 = 64;
/// The words of a bone: its parent, padding, then the previous and current translation,
/// rotation, and scale, a `vec4` each.
const BONE_WORDS: usize = 4 + 6 * 4;
/// The words of a bone reference: an inverse bind matrix and the bone's index.
const REF_WORDS: usize = 16 + 4;
/// The words of a vertex: position, normal, joints, weights, a `vec4` each.
const VERTEX_WORDS: usize = 16;
/// The words of a skinned vertex: position and normal, a `vec4` each.
const SKINNED_WORDS: usize = 8;
/// A root bone's parent in the shader.
const NO_PARENT: u32 = u32::MAX;

/// The skinning pass's input for one frame.
#[derive(Clone, Debug, Default)]
pub struct SkinInput {
    bones: Vec<u32>,
    pose_jobs: Vec<u32>,
    refs: Vec<u32>,
    deform_jobs: Vec<u32>,
    vertices: Vec<u32>,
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
    pub fn bones(&self) -> u32 {
        index(self.bones.len() / BONE_WORDS)
    }

    /// The vertices added so far, which is the index of the next mesh's first skinned vertex.
    pub fn vertices(&self) -> u32 {
        index(self.vertices.len() / VERTEX_WORDS)
    }

    /// Adds a skeleton and the poses to blend at interpolation factor `alpha`; without poses it
    /// shows its bind pose. Returns the index of its first bone in the pass's bone transforms.
    pub fn add_skeleton(&mut self, bones: &[Bone], poses: Option<&TickPoses>, alpha: f32) -> u32 {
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
            let parent = bone.parent.map_or(NO_PARENT, |p| first + u32::from(p));
            self.bones.extend([parent, 0, 0, 0]);
            push_pose(&mut self.bones, &previous);
            push_pose(&mut self.bones, &current);
        }
        self.pose_jobs
            .extend([first, index(bones.len()), fraction.to_bits(), 0]);
        first
    }

    /// Adds a skinned mesh's vertices, deformed by the skeleton added at `skeleton`. `map`
    /// gives each of the mesh's bones the skeleton's bone index, for a worn mesh; without it
    /// the mesh's bones are the skeleton's. Returns the index of its first skinned vertex.
    pub fn add_mesh(
        &mut self,
        vertices: &[Vertex],
        bones: &[Bone],
        skeleton: u32,
        map: Option<&[u16]>,
    ) -> u32 {
        let first_ref = index(self.refs.len() / REF_WORDS);
        for (j, bone) in bones.iter().enumerate() {
            let target = map.map_or(Some(index(j)), |m| m.get(j).map(|&i| u32::from(i)));
            self.refs
                .extend(bone.inverse_bind.to_cols_array().map(f32::to_bits));
            self.refs
                .extend([target.map_or(NO_PARENT, |t| skeleton + t), 0, 0, 0]);
        }
        let first = self.vertices();
        for v in vertices {
            push_vec(&mut self.vertices, v.position.extend(1.0).to_array());
            push_vec(&mut self.vertices, v.normal.extend(0.0).to_array());
            self.vertices.extend(v.joints.map(u32::from));
            push_vec(&mut self.vertices, v.weights);
        }
        self.deform_jobs
            .extend([first, index(vertices.len()), first_ref, first]);
        first
    }
}

/// A grow-only storage buffer.
struct Storage {
    label: &'static str,
    buffer: Option<GpuBuffer>,
    extra: wgpu::BufferUsages,
}

impl Storage {
    fn new(label: &'static str, extra: wgpu::BufferUsages) -> Self {
        Self {
            label,
            buffer: None,
            extra,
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
        let label = self.label;
        let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | self.extra;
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

    /// Makes room for `words` and writes them.
    fn write(&mut self, gpu: &mut Gpu, words: &[u32]) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let buffer = self.reserve(gpu, bytes.len() as u64).clone();
        if !bytes.is_empty() {
            gpu.queue().write_buffer(&buffer, 0, &bytes);
        }
    }

    fn buffer(&self) -> Option<&wgpu::Buffer> {
        self.buffer.as_ref().map(|b| &b.buffer)
    }
}

/// The skinning pass, with its pipelines and buffers.
pub struct Skinning {
    layout: wgpu::BindGroupLayout,
    pose: wgpu::ComputePipeline,
    deform: wgpu::ComputePipeline,
    counts: GpuBuffer,
    bones: Storage,
    pose_jobs: Storage,
    globals: Storage,
    refs: Storage,
    deform_jobs: Storage,
    vertices: Storage,
    skinned: Storage,
}

impl std::fmt::Debug for Skinning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Skinning").finish_non_exhaustive()
    }
}

impl Skinning {
    /// Creates the pass's pipelines, at Boot.
    pub fn new(gpu: &mut Gpu) -> Self {
        let counts = gpu.create_buffer(&wgpu::BufferDescriptor {
            label: Some("skinning counts"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let device = gpu.device();
        let storage = |binding, read_only| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("skinning"),
            entries: &[
                storage(0, true),
                storage(1, true),
                storage(2, false),
                storage(3, true),
                storage(4, true),
                storage(5, true),
                storage(6, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("skinning"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("skinning"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                cache: None,
            })
        };
        let (pose, deform) = (pipeline("pose"), pipeline("deform"));
        let none = wgpu::BufferUsages::empty();
        let read = wgpu::BufferUsages::COPY_SRC;
        Self {
            layout,
            pose,
            deform,
            counts,
            bones: Storage::new("skinning bones", none),
            pose_jobs: Storage::new("skinning pose jobs", none),
            globals: Storage::new("bone transforms", read),
            refs: Storage::new("skinning bone references", none),
            deform_jobs: Storage::new("skinning deform jobs", none),
            vertices: Storage::new("skinning vertices", none),
            skinned: Storage::new("skinned vertices", read),
        }
    }

    /// Runs the pass on the frame's input: uploads it and dispatches both steps, ahead of the
    /// passes that draw the skinned vertices.
    pub fn run(&mut self, gpu: &mut Gpu, input: &SkinInput) {
        let skeletons = index(input.pose_jobs.len() / 4);
        let meshes = index(input.deform_jobs.len() / 4);
        if skeletons == 0 {
            return;
        }
        let most = input
            .deform_jobs
            .as_chunks::<4>()
            .0
            .iter()
            .map(|j| j[1])
            .max()
            .unwrap_or(0);
        self.bones.write(gpu, &input.bones);
        self.pose_jobs.write(gpu, &input.pose_jobs);
        self.globals.reserve(gpu, u64::from(input.bones()) * 64);
        self.refs.write(gpu, &input.refs);
        self.deform_jobs.write(gpu, &input.deform_jobs);
        self.vertices.write(gpu, &input.vertices);
        self.skinned.reserve(
            gpu,
            u64::from(input.vertices()) * (SKINNED_WORDS as u64) * 4,
        );
        let counts: Vec<u8> = [skeletons, meshes, 0, 0]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        gpu.queue().write_buffer(&self.counts.buffer, 0, &counts);

        let buffers = [
            &self.bones,
            &self.pose_jobs,
            &self.globals,
            &self.refs,
            &self.deform_jobs,
            &self.vertices,
            &self.skinned,
        ];
        let mut entries: Vec<wgpu::BindGroupEntry<'_>> = Vec::with_capacity(8);
        for (binding, storage) in (0..).zip(buffers) {
            let Some(buffer) = storage.buffer() else {
                return;
            };
            entries.push(wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            });
        }
        entries.push(wgpu::BindGroupEntry {
            binding: 7,
            resource: self.counts.buffer.as_entire_binding(),
        });
        let device = gpu.device();
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("skinning"),
            layout: &self.layout,
            entries: &entries,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("skinning"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("skinning"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &group, &[]);
            pass.set_pipeline(&self.pose);
            pass.dispatch_workgroups(skeletons.div_ceil(WORKGROUP), 1, 1);
            if meshes > 0 && most > 0 {
                pass.set_pipeline(&self.deform);
                pass.dispatch_workgroups(most.div_ceil(WORKGROUP), meshes, 1);
            }
        }
        gpu.queue().submit([encoder.finish()]);
    }

    /// The bone transforms in mesh space, one `mat4x4<f32>` per bone of the last input.
    #[cfg(test)]
    pub(crate) fn globals(&self) -> Option<&wgpu::Buffer> {
        self.globals.buffer()
    }

    /// The skinned vertices, a position and a normal `vec4<f32>` each, of the last input.
    #[cfg(test)]
    pub(crate) fn skinned(&self) -> Option<&wgpu::Buffer> {
        self.skinned.buffer()
    }
}
