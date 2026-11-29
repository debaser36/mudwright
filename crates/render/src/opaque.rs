//! The main view's prepass and opaque shading (ENG-REN, Frame and passes, Materials,
//! Lighting), and the meshes they draw.
//!
//! The prepass draws opaque and alpha-masked primitives into the depth buffer, the view-space
//! normal target, and the motion vector target. Opaque shading draws them again with an equal
//! depth test, so each pixel is shaded once, by glTF 2.0's metallic-roughness BRDF under the
//! directional light, the ambient light, and the local lights of the pixel's cluster
//! (ADR-0017). Glossy and metallic surfaces reflect the sky cubemap (see [`crate::sky::cube`])
//! by the split-sum approximation, with Karis's analytic fit of its BRDF integral. The interior
//! volumes of the pixel's cluster replace sky ambient with their own and sky reflections with
//! their reflection probes (see [`probe`]), and can switch the directional light off, by the
//! rules of [`crate::interior`]; until its probe is complete, a volume dims sky reflections by
//! its ambient as a share of sky ambient's. Depth is reversed: 1 at the near plane, 0 at the
//! far plane. The region's terrain draws in both passes after the meshes (see
//! [`crate::terrain`]), and its ground cover after the terrain (see [`cover`]).
//!
//! With TAA, both passes draw with the frame's sub-pixel jitter, which the motion vectors
//! leave out. An instance teleported this frame writes no motion vectors; the reactive mask
//! marks where it was and where it is, so TAA's resolve uses no history there (ENG-REN-054).
//!
//! Shading darkens the directional light and the shadowed local lights by their shadow maps
//! (see [`crate::shadow::pass`]). Before lighting, it applies the decals of the pixel's
//! cluster to the surface's base color, normal, and roughness, unless its material opts out
//! (ENG-REN, Decals). The weather's wetness then darkens and glosses it, faded out by the
//! interior volumes like their ambient. Vegetation sways in the vertex shader, which both passes
//! and the shadow maps share (`shaders/sway.wgsl`). A material with a custom material shader
//! draws with that shader's two pipelines, which share the vertex shader and call the same
//! lighting function (see [`crate::custom`]); draws are grouped by pipeline, and within a
//! pipeline by the set of textures their material binds (see [`crate::maps`]). A normal
//! texture tilts the normal in the tangent frame that the position's and texture
//! coordinates' screen-space derivatives give, as the Khronos sample viewer does for a mesh
//! without tangents. Sky ambient is the irradiance the sky pass computes from the frame's sky
//! (see [`crate::sky::pass`]), copied into the frame uniform on the GPU before shading. Blended
//! materials draw in the transparent pass instead (see [`transparent`]).
//!
//! The skinning pass runs first in the frame (see [`crate::skin`]). Every pass that draws a
//! skinned instance's deformed primitive, the shadow maps included, binds the frame's skinned
//! vertex buffer in its mesh's place; the prepass's motion vectors start from the primitive's
//! skinned positions of the previous frame, kept in the other skinned vertex buffer. A
//! skinned primitive's node doesn't place it, as in glTF; its bones do.

use std::collections::HashMap;

use mudwright_core::math::{Affine3A, Mat4, Vec2, Vec3, Vec4};

use crate::cluster::ClusterPass;
use crate::custom::{self, CustomMaterialId, MaterialShader, ShaderError};
use crate::frame::MAX_PREVIEW_VIEWS;
use crate::gpu::{Gpu, GpuBuffer};
use crate::interior::ranks;
use crate::maps::{DEFAULT_SET, MaterialMaps, TextureSet, texture_set};
use crate::material::{AlphaMode, CUSTOM_PARAMS, Material, MaterialHandle};
use crate::mesh::{MeshData, Vertex};
use crate::prepare::{Draw, MAX_DECALS_IN_VIEW, MAX_LIGHTS_IN_VIEW, MAX_VOLUMES_IN_VIEW, Prepared};
use crate::residency::TextureHandle;
use crate::scene::{InstanceHandle, LightShape, MeshHandle, Scene};
use crate::shadow::pass::ShadowPass;
use crate::skin::{MeshSkin, SkinInput, Skinning};
use crate::sky::Body;
use crate::sky::cube::SkyCube;
use crate::terrain::{TerrainPass, TerrainStage};
use crate::texture::{TextureData, TextureLevel};
use crate::timing::{GpuPass, GpuTimer, TerrainShare};
use crate::view::Camera;
use preview::Previews;
use probe::Probes;
use transparent::TransparentPass;

/// The directional light's illuminance in lux with the sun at full strength.
pub const SUN_ILLUMINANCE: f32 = 100_000.0;
/// The directional light's illuminance in lux with a full moon at full strength.
pub const MOON_ILLUMINANCE: f32 = 0.3;
/// The byte offset of sky ambient's irradiance in the frame uniform.
const AMBIENT_OFFSET: u64 = 3 * 64 + 3 * 16;

pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub(crate) const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
pub(crate) const MOTION_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg16Float;
/// The reactive mask's format: 1 uses no history, 0 the full history weight.
pub(crate) const REACTIVE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R8Unorm;

/// The engine's shading code, which custom material shaders build on.
pub(crate) const SHADER: &str = concat!(
    include_str!("shaders/sway.wgsl"),
    include_str!("shaders/tonemap.wgsl"),
    include_str!("shaders/opaque.wgsl"),
    include_str!("shaders/transparent.wgsl")
);
const FRAME_BYTES: u64 = 3 * 64 + 10 * 16;
pub(crate) const DRAW_BYTES: u64 = 3 * 64 + (4 + CUSTOM_PARAMS as u64) * 16;
const LIGHT_BYTES: u64 = 64;
const VOLUME_BYTES: u64 = 64;
const DECAL_BYTES: u64 = 64 + 5 * 16;
/// A vertex in a mesh's vertex buffer: position, normal, texture coordinates, sway weight.
pub(crate) const VERTEX_BYTES: u64 = 36;
/// The draw buffer's first capacity, in draws; it doubles when a frame needs more.
const FIRST_DRAWS: u64 = 1024;

/// One level of one primitive in a mesh's buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Range {
    base_vertex: i32,
    first_index: u32,
    indices: u32,
    /// Its vertices, from `base_vertex` on.
    vertices: u32,
}

/// A primitive of a mesh on the GPU.
#[derive(Debug)]
struct GpuPrimitive {
    /// Its node's transform within the mesh; the identity for a skinned primitive, whose
    /// bones place it, as glTF ignores a skinned mesh's node.
    node: Affine3A,
    /// Its levels, finest first.
    levels: Vec<Range>,
    /// Whether its vertices carry bone influences, which the skinning pass deforms.
    skinned: bool,
}

/// A mesh's vertex and index buffers.
#[derive(Debug)]
struct GpuMesh {
    vertices: GpuBuffer,
    indices: GpuBuffer,
    primitives: Vec<GpuPrimitive>,
    /// A skinned mesh's inverse bind matrices and bone influences.
    skin: Option<MeshSkin>,
}

/// A skinned instance's primitive as the skinning pass deformed it this frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct SkinRange {
    /// The level it deformed.
    range: Range,
    /// Its first vertex in the frame's skinned vertex buffer.
    pub(crate) first: u32,
    /// Its first vertex in the previous frame's, when that frame deformed the same level and
    /// the instance didn't teleport since.
    pub(crate) previous: Option<u32>,
}

/// The views of the frame's targets that the two passes draw into.
pub(crate) struct Targets<'a> {
    pub(crate) depth: &'a wgpu::Texture,
    pub(crate) normals: &'a wgpu::Texture,
    pub(crate) motion: &'a wgpu::Texture,
    pub(crate) reactive: &'a wgpu::Texture,
    pub(crate) image: &'a wgpu::Texture,
    /// SSAO's occlusion, which shading reads (see [`crate::ssao`]).
    pub(crate) ao: &'a wgpu::Texture,
}

/// A primitive drawn this frame: the mesh and level range; its index in the list is its
/// index in the draw buffer.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Recorded {
    pub(crate) mesh: MeshHandle,
    pub(crate) range: Range,
    /// The material pipelines it draws with: 0 for the standard material's, `n + 1` for
    /// custom material shader `n`'s.
    pub(crate) pipelines: u16,
    /// The textures its material binds.
    pub(crate) textures: TextureSet,
    /// Drawn from the frame's skinned vertex buffer, `range.base_vertex` being its first
    /// vertex there.
    pub(crate) skinned: bool,
}

/// A material's pipelines for the prepass, opaque shading, and the transparent pass, and its
/// ground cover pipelines for the prepass and opaque shading.
struct MaterialPipelines {
    prepass: wgpu::RenderPipeline,
    shade: wgpu::RenderPipeline,
    transparent: wgpu::RenderPipeline,
    cover_prepass: wgpu::RenderPipeline,
    cover_shade: wgpu::RenderPipeline,
}

/// A registered custom material shader: its current source and pipelines.
struct CustomPipelines {
    shader: MaterialShader,
    pipelines: MaterialPipelines,
}

/// Which of a material's pipelines a pass draws with.
#[derive(Clone, Copy)]
enum Stage {
    Prepass,
    Shade,
}

/// A draw resolved to the mesh level it draws and the values its material gives it.
pub(crate) struct Resolved<'a> {
    /// The mesh level to draw.
    pub(crate) recorded: Recorded,
    /// The instance's transform.
    pub(crate) transform: Affine3A,
    /// The primitive's node transform within the mesh.
    pub(crate) node: Affine3A,
    /// The material, or `None` for the placeholder.
    pub(crate) material: Option<&'a Material>,
    /// The alpha cutoff of a masked material, negative for an opaque one.
    pub(crate) cutoff: f32,
}

/// The prepass, opaque shading, and the GPU meshes.
pub(crate) struct OpaquePass {
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    /// The ground cover pipelines' layout: the opaque groups, then the cover draws' group.
    cover_layout: wgpu::PipelineLayout,
    standard: MaterialPipelines,
    custom: Vec<CustomPipelines>,
    reset: wgpu::RenderPipeline,
    frame: GpuBuffer,
    draws: GpuBuffer,
    lights: GpuBuffer,
    volumes: GpuBuffer,
    decals: GpuBuffer,
    meshes: HashMap<MeshHandle, GpuMesh>,
    maps: MaterialMaps,
    /// The transforms instances were drawn with last frame.
    previous: HashMap<InstanceHandle, Affine3A>,
    previous_view_proj: Option<Mat4>,
    /// The wind vegetation swayed in last frame.
    previous_wind: Option<[f32; 4]>,
    recorded: Vec<Recorded>,
    /// Teleported instances at their old and new transforms, after the recorded draws in the
    /// draw buffer.
    resets: Vec<Recorded>,
    bind_group: Option<wgpu::BindGroup>,
    all_lights: bool,
    probes: Probes,
    previews: Previews,
    transparent: TransparentPass,
    skinning: Skinning,
    /// The region's terrain (see [`crate::terrain`]).
    terrain: TerrainPass,
    /// This frame's ground cover draws, in the order of the scatter's draws (see [`cover`]).
    cover: Vec<Recorded>,
    /// This frame's deformed primitives of skinned instances.
    skin_ranges: HashMap<(InstanceHandle, u16), SkinRange>,
}

impl std::fmt::Debug for OpaquePass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpaquePass")
            .field("meshes", &self.meshes.len())
            .finish_non_exhaustive()
    }
}

fn buffer(gpu: &mut Gpu, label: &str, size: u64, usage: wgpu::BufferUsages) -> GpuBuffer {
    gpu.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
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

/// The reversed-depth projection of a camera for a view of this width-to-height ratio.
pub(crate) fn view_proj(camera: &Camera, aspect: f32) -> Mat4 {
    let (near, far) = (camera.near, camera.far);
    let f = 1.0 / (camera.fov_y * 0.5).tan();
    let a = near / (far - near);
    let projection = Mat4::from_cols(
        Vec4::new(f / aspect, 0.0, 0.0, 0.0),
        Vec4::new(0.0, f, 0.0, 0.0),
        Vec4::new(0.0, 0.0, a, -1.0),
        Vec4::new(0.0, 0.0, a * far, 0.0),
    );
    projection * view_matrix(camera)
}

fn view_matrix(camera: &Camera) -> Mat4 {
    Mat4::from_rotation_translation(camera.rotation, camera.position).inverse()
}

impl OpaquePass {
    /// Creates the two pipelines and the per-frame buffers.
    pub(crate) fn new(gpu: &mut Gpu) -> Self {
        let storage = wgpu::BufferUsages::STORAGE;
        let frame = buffer(
            gpu,
            "opaque frame",
            FRAME_BYTES,
            wgpu::BufferUsages::UNIFORM,
        );
        let draws = buffer(gpu, "opaque draws", FIRST_DRAWS * DRAW_BYTES, storage);
        let lights = buffer(
            gpu,
            "opaque lights",
            MAX_LIGHTS_IN_VIEW as u64 * LIGHT_BYTES,
            storage,
        );
        let volumes = buffer(
            gpu,
            "opaque volumes",
            MAX_VOLUMES_IN_VIEW as u64 * VOLUME_BYTES,
            storage,
        );
        let decals = buffer(
            gpu,
            "opaque decals",
            MAX_DECALS_IN_VIEW as u64 * DECAL_BYTES,
            storage,
        );
        let maps = MaterialMaps::new(gpu);
        let both = wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT;
        let fragment = wgpu::ShaderStages::FRAGMENT;
        let entry = |binding, ty, visibility| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let cube = SkyCube::layout_entries(13);
        let device = gpu.device();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("opaque"),
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform, both),
                entry(1, read, both),
                // Only fragment shaders read the lights, clusters, volumes, and decals, which
                // keeps the vertex stage within its storage buffer limit.
                entry(2, read, fragment),
                entry(3, read, fragment),
                entry(4, read, fragment),
                entry(5, wgpu::BufferBindingType::Uniform, both),
                ShadowPass::map_entry(6),
                ShadowPass::map_entry(7),
                ShadowPass::map_entry(8),
                ShadowPass::sampler_entry(9),
                entry(10, read, fragment),
                entry(11, read, fragment),
                wgpu::BindGroupLayoutEntry {
                    binding: 12,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                cube[0],
                cube[1],
                Probes::layout_entry(15),
                // The previous frame's skinned vertices, for skinned draws' motion vectors.
                wgpu::BindGroupLayoutEntry {
                    binding: 16,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: read,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("opaque"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("opaque"),
            bind_group_layouts: &[Some(&layout), Some(maps.layout())],
            immediate_size: 0,
        });
        let cover_draws = crate::terrain::cover_draw_layout(device);
        let cover_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ground cover"),
            bind_group_layouts: &[Some(&layout), Some(maps.layout()), Some(&cover_draws)],
            immediate_size: 0,
        });
        let transparent = TransparentPass::new(gpu, &layout, maps.layout(), &module);
        let device = gpu.device();
        let layouts = (&pipeline_layout, &cover_layout);
        let standard = main_pipelines(
            device,
            layouts,
            &module,
            ("", "prepass", "shade"),
            transparent.surface_pipeline(device, &module, "transparent"),
        );
        let probes = Probes::new(gpu, &pipeline_layout, &module);
        let previews = Previews::new(gpu, &pipeline_layout, &module);
        let skinning = Skinning::new(gpu);
        let terrain = TerrainPass::new(gpu, &layout, &cover_draws);
        let device = gpu.device();
        let reset = render_pipeline(
            device,
            &pipeline_layout,
            &module,
            ("teleport reset", "reset"),
            &[target(REACTIVE_FORMAT)],
            (None, wgpu::FrontFace::Ccw),
        );
        Self {
            layout,
            pipeline_layout,
            cover_layout,
            standard,
            custom: Vec::new(),
            reset,
            frame,
            draws,
            lights,
            volumes,
            decals,
            meshes: HashMap::new(),
            maps,
            previous: HashMap::new(),
            previous_view_proj: None,
            previous_wind: None,
            recorded: Vec::new(),
            resets: Vec::new(),
            bind_group: None,
            all_lights: false,
            probes,
            previews,
            transparent,
            skinning,
            terrain,
            cover: Vec::new(),
            skin_ranges: HashMap::new(),
        }
    }

    /// Registers a custom material shader and creates its pipelines.
    pub(crate) fn register_custom(
        &mut self,
        gpu: &mut Gpu,
        shader: &MaterialShader,
    ) -> Result<CustomMaterialId, ShaderError> {
        let Ok(id) = u16::try_from(self.custom.len()) else {
            return Err(ShaderError {
                file: shader.file.clone(),
                line: 1,
                column: 1,
                message: "too many custom material shaders".into(),
            });
        };
        let pipelines = self.custom_pipelines(gpu, shader)?;
        self.custom.push(CustomPipelines {
            shader: shader.clone(),
            pipelines,
        });
        Ok(CustomMaterialId(id))
    }

    /// Recompiles a custom material shader from new source and replaces its pipelines. On an
    /// error, the previous version stays. `None` for an unknown shader.
    pub(crate) fn reload_custom(
        &mut self,
        gpu: &mut Gpu,
        id: CustomMaterialId,
        source: &str,
    ) -> Option<Result<(), ShaderError>> {
        let file = self.custom.get(usize::from(id.0))?.shader.file.clone();
        let shader = MaterialShader {
            file,
            source: source.to_owned(),
        };
        Some(self.custom_pipelines(gpu, &shader).map(|pipelines| {
            if let Some(c) = self.custom.get_mut(usize::from(id.0)) {
                *c = CustomPipelines { shader, pipelines };
            }
        }))
    }

    /// Checks a custom material shader and creates its pipelines.
    fn custom_pipelines(
        &self,
        gpu: &Gpu,
        shader: &MaterialShader,
    ) -> Result<MaterialPipelines, ShaderError> {
        custom::validate(SHADER, shader)?;
        let device = gpu.device();
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(&shader.file),
            source: wgpu::ShaderSource::Wgsl(custom::compose(SHADER, &shader.source).into()),
        });
        let layouts = (&self.pipeline_layout, &self.cover_layout);
        Ok(main_pipelines(
            device,
            layouts,
            &module,
            ("custom ", "custom_prepass", "custom_shade"),
            self.transparent
                .surface_pipeline(device, &module, "custom_transparent"),
        ))
    }

    /// Test hook for ENG-REN-002: shades with every light in view instead of the cluster's.
    pub(crate) fn sum_all_lights(&mut self, on: bool) {
        self.all_lights = on;
    }

    /// Uploads a mesh's levels; a mesh uploaded before is replaced, and its old buffers freed
    /// once the frames in flight that use them have finished (ENG-REN-061).
    pub(crate) fn upload_mesh(&mut self, gpu: &mut Gpu, h: MeshHandle, data: &MeshData) {
        let mut vertices: Vec<u8> = Vec::new();
        let mut indices: Vec<u8> = Vec::new();
        let mut primitives = Vec::with_capacity(data.primitives.len());
        for p in &data.primitives {
            let mut levels = Vec::with_capacity(p.levels.len());
            for level in &p.levels {
                let range = Range {
                    base_vertex: i32::try_from(vertices.len() as u64 / VERTEX_BYTES)
                        .unwrap_or(i32::MAX),
                    first_index: u32::try_from(indices.len() / 4).unwrap_or(u32::MAX),
                    indices: u32::try_from(level.indices.len()).unwrap_or(u32::MAX),
                    vertices: u32::try_from(level.vertices.len()).unwrap_or(u32::MAX),
                };
                for v in &level.vertices {
                    push_vertex(&mut vertices, v);
                }
                push_u32(&mut indices, &level.indices);
                levels.push(range);
            }
            let skinned = p.skinned && !data.bones.is_empty();
            primitives.push(GpuPrimitive {
                node: if skinned {
                    Affine3A::IDENTITY
                } else {
                    data.node_transform(p.node)
                },
                levels,
                skinned,
            });
        }
        // Buffers can't be empty; a mesh without geometry gets one unused vertex.
        vertices.resize(vertices.len().max(VERTEX_BYTES as usize), 0);
        indices.resize(indices.len().max(4), 0);
        let mut upload = |label, bytes: &[u8], usage| {
            let b = buffer(gpu, label, bytes.len() as u64, usage);
            gpu.queue().write_buffer(&b.buffer, 0, bytes);
            b
        };
        // The skinning pass reads a skinned mesh's vertices.
        let mut usage = wgpu::BufferUsages::VERTEX;
        if primitives.iter().any(|p| p.skinned) {
            usage |= wgpu::BufferUsages::STORAGE;
        }
        let vertices = upload("mesh vertices", &vertices, usage);
        let indices = upload("mesh indices", &indices, wgpu::BufferUsages::INDEX);
        let skin = self.skinning.upload_mesh(gpu, &vertices.buffer, data);
        let mesh = GpuMesh {
            vertices,
            indices,
            primitives,
            skin,
        };
        if let Some(old) = self.meshes.insert(h, mesh) {
            release_mesh(gpu, old);
        }
    }

    /// Frees a mesh's buffers once the frames in flight that use them have finished.
    pub(crate) fn remove_mesh(&mut self, gpu: &mut Gpu, h: MeshHandle) {
        if let Some(old) = self.meshes.remove(&h) {
            release_mesh(gpu, old);
        }
    }

    /// Uploads a texture's base part for materials to draw with, replacing an earlier upload
    /// under the same handle.
    pub(crate) fn upload_texture(&mut self, gpu: &mut Gpu, h: TextureHandle, data: &TextureData) {
        self.maps.upload(gpu, h, data);
    }

    /// Uploads a texture with its loaded detail levels; false when the allocation failed.
    pub(crate) fn upload_texture_detail(
        &mut self,
        gpu: &mut Gpu,
        h: TextureHandle,
        data: &TextureData,
        details: &[&TextureLevel],
    ) -> bool {
        self.maps.upload_detail(gpu, h, data, details)
    }

    /// The bytes of the uploaded material textures.
    pub(crate) fn texture_bytes(&self) -> u64 {
        self.maps.bytes()
    }

    /// Frees a texture once the frames in flight that use it have finished.
    pub(crate) fn remove_texture(&mut self, gpu: &mut Gpu, h: TextureHandle) {
        self.maps.remove(gpu, h);
    }

    /// The view of an uploaded texture, or of the checkerboard placeholder.
    pub(crate) fn texture_view(&self, h: TextureHandle) -> &wgpu::TextureView {
        self.maps.view(h)
    }

    /// The texture uploaded under `h` as a color grading table.
    pub(crate) fn grading_table(&self, h: TextureHandle) -> crate::maps::Table<'_> {
        self.maps.table(h)
    }

    /// Uploads the frame's draws and lights and records the prepass and the teleported
    /// instances' reactive mask, binding the cluster assignment and the shadow maps for
    /// shading. `jitter` is TAA's sub-pixel offset in normalized device coordinates.
    #[expect(
        clippy::too_many_arguments,
        reason = "the frame's passes, each by reference"
    )]
    pub(crate) fn record_prepass(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        prepared: &Prepared,
        clusters: &ClusterPass,
        shadows: &ShadowPass,
        sky: &SkyCube,
        targets: &Targets<'_>,
        (jitter, timer): (Vec2, &mut GpuTimer),
    ) {
        let (width, height) = (targets.image.width(), targets.image.height());
        let aspect = width as f32 / height.max(1) as f32;
        let camera = &scene.camera;
        let view_proj = view_proj(camera, aspect);
        let jittered = Mat4::from_translation(jitter.extend(0.0)) * view_proj;
        let previous_view_proj = match self.previous_view_proj {
            Some(m) if !camera.cut => m,
            _ => view_proj,
        };
        self.previous_view_proj = Some(view_proj);
        let wind = wind(prepared);
        let previous_wind = match self.previous_wind {
            Some(w) if !camera.cut => w,
            _ => wind,
        };
        self.previous_wind = Some(wind);

        let mut draws = self.gather_draws(scene, prepared);
        self.gather_transparent(scene, prepared, &mut draws);
        self.terrain.push_draw(gpu, &mut draws);
        self.gather_cover(gpu, scene, &mut draws);
        for r in self.recorded.iter().chain(&self.cover) {
            self.maps.prepare(gpu.device(), &r.textures);
        }
        for run in &self.transparent.runs {
            self.maps.prepare(gpu.device(), run.textures());
        }
        self.transparent.upload(gpu);
        self.maps.prepare(gpu.device(), &DEFAULT_SET);
        let needed = (draws.len() as u64).max(DRAW_BYTES);
        if self.draws.buffer.size() < needed {
            let size = needed.next_power_of_two().max(FIRST_DRAWS * DRAW_BYTES);
            let old = std::mem::replace(
                &mut self.draws,
                buffer(gpu, "opaque draws", size, wgpu::BufferUsages::STORAGE),
            );
            gpu.release_buffer(old);
        }
        if !draws.is_empty() {
            gpu.queue().write_buffer(&self.draws.buffer, 0, &draws);
        }
        let lights = gather_lights(scene, prepared, shadows.local_slots());
        let light_count = lights.len() as u64 / LIGHT_BYTES;
        if !lights.is_empty() {
            gpu.queue().write_buffer(&self.lights.buffer, 0, &lights);
        }
        let volumes = gather_volumes(scene, prepared, &self.probes);
        if !volumes.is_empty() {
            gpu.queue().write_buffer(&self.volumes.buffer, 0, &volumes);
        }
        let decals = gather_decals(scene, prepared);
        if !decals.is_empty() {
            gpu.queue().write_buffer(&self.decals.buffer, 0, &decals);
        }
        let frame = self.frame_data(scene, prepared, jittered, previous_view_proj, targets);
        let mut frame = frame;
        push_u32(
            &mut frame,
            &[
                u32::try_from(light_count).unwrap_or(0),
                u32::from(self.all_lights),
                prepared.weather.wetness.to_bits(),
                0,
            ],
        );
        push(&mut frame, &wind);
        push(&mut frame, &previous_wind);
        push(&mut frame, &[jitter.x, jitter.y, 0.0, 0.0]);
        let edge = if scene.view_distance.is_finite() {
            scene.view_distance.max(0.0)
        } else {
            0.0
        };
        push(&mut frame, &[edge, prepared.weather.fog_density, 0.0, 0.0]);
        gpu.queue().write_buffer(&self.frame.buffer, 0, &frame);

        let own = [&self.frame, &self.draws, &self.lights].map(|b| &b.buffer);
        let shared = Shared {
            clusters,
            shadows,
            sky,
            ao: targets.ao,
        };
        let bind_group = self.bind_group(gpu, "opaque", own, &shared);
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (normals, motion, depth) = (
            view(targets.normals),
            view(targets.motion),
            view(targets.depth),
        );
        let color = |view| {
            Some(wgpu::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })
        };
        self.terrain.copy_cover_counts(encoder);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("prepass"),
            color_attachments: &[color(&normals), color(&motion)],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(0.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        self.draw_all(&mut pass, &bind_group, Stage::Prepass);
        if self.terrain.draws_main() {
            let share = Some(TerrainShare::Prepass);
            timer.mark_share(&mut pass, GpuPass::Prepass, share);
            self.terrain.draw(&mut pass, TerrainStage::Prepass);
        }
        // Ground cover's prepass draws count against opaque shading (ENG-TER, Budget).
        self.draw_cover(&mut pass, &bind_group, Stage::Prepass, timer);
        timer.mark_share(&mut pass, GpuPass::Prepass, None);
        drop(pass);

        let reactive = view(targets.reactive);
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("teleport reset"),
            color_attachments: &[color(&reactive)],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        pass.set_pipeline(&self.reset);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_bind_group(1, self.maps.group(&DEFAULT_SET), &[]);
        let first = u32::try_from(self.recorded.len()).unwrap_or(u32::MAX);
        self.draw_list(&mut pass, &self.resets, first);
        drop(pass);
        self.bind_group = Some(bind_group);
    }

    /// The bind group of a view's draws: `own` are its frame uniform, draws, and lights.
    fn bind_group(
        &self,
        gpu: &Gpu,
        label: &str,
        own: [&wgpu::Buffer; 3],
        shared: &Shared<'_>,
    ) -> wgpu::BindGroup {
        let (headers, indices) = shared.clusters.assignment();
        let buffers = [
            (0, own[0]),
            (1, own[1]),
            (2, own[2]),
            (3, headers),
            (4, indices),
            (10, &self.volumes.buffer),
            (11, &self.decals.buffer),
        ]
        .map(|(binding, b)| wgpu::BindGroupEntry {
            binding,
            resource: b.as_entire_binding(),
        });
        let ao = shared
            .ao
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut entries = buffers.to_vec();
        entries.extend(shared.shadows.bindings(5));
        entries.push(wgpu::BindGroupEntry {
            binding: 12,
            resource: wgpu::BindingResource::TextureView(&ao),
        });
        entries.extend(shared.sky.bindings(13));
        entries.push(self.probes.binding(15));
        // A frame without skinned vertices before binds a buffer no draw reads.
        let previous = self.skinning.previous().unwrap_or(&self.draws.buffer);
        entries.push(wgpu::BindGroupEntry {
            binding: 16,
            resource: previous.as_entire_binding(),
        });
        gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: &self.layout,
            entries: &entries,
        })
    }

    /// Copies sky ambient from the sky pass's `ambient` buffer into the frame uniform, after the
    /// prepass wrote the uniform and before shading reads it.
    pub(crate) fn take_sky_ambient(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        ambient: &wgpu::Buffer,
    ) {
        encoder.copy_buffer_to_buffer(
            ambient,
            0,
            &self.frame.buffer,
            AMBIENT_OFFSET,
            crate::sky::pass::AMBIENT_BYTES,
        );
    }

    /// Records opaque shading into the 3D image, after the prepass and the cluster assignment.
    pub(crate) fn record_shading(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        targets: &Targets<'_>,
        timer: &mut GpuTimer,
    ) {
        let Some(bind_group) = self.bind_group.as_ref() else {
            return;
        };
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (image, depth) = (view(targets.image), view(targets.depth));
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("opaque shading"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &image,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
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
        self.draw_all(&mut pass, bind_group, Stage::Shade);
        if self.terrain.draws_main() {
            let share = Some(TerrainShare::Shading);
            timer.mark_share(&mut pass, GpuPass::OpaqueShading, share);
            self.terrain.draw(&mut pass, TerrainStage::Shade);
        }
        self.draw_cover(&mut pass, bind_group, Stage::Shade, timer);
        timer.mark_share(&mut pass, GpuPass::OpaqueShading, None);
    }

    /// Follows the scene's terrain and writes the frame's terrain blocks, in the Uploads pass.
    pub(crate) fn sync_terrain(&mut self, gpu: &mut Gpu, scene: &Scene, prepared: &Prepared) {
        self.terrain.sync(gpu, scene, prepared, &self.maps);
    }

    /// The frame's terrain upload step, in a frame drawn without the world.
    pub(crate) fn upload_terrain(&mut self, gpu: &mut Gpu, scene: &Scene) {
        self.terrain.upload(gpu, scene);
    }

    /// Records ground cover's scatter, with the draw distance scale `scale` (ENG-TER, Ground
    /// cover).
    pub(crate) fn record_cover(&self, gpu: &Gpu, encoder: &mut wgpu::CommandEncoder, scale: f32) {
        self.terrain.record_cover(gpu, encoder, scale);
    }

    /// The terrain's pipelines and GPU data, which the shadow pass draws the cascades with.
    pub(crate) fn terrain(&self) -> &TerrainPass {
        &self.terrain
    }

    /// The main view's draws issued in the last frame.
    pub(crate) fn draws(&self) -> usize {
        self.recorded.len()
    }

    /// Draws the frame's draws, each run of draws with the same material pipelines and
    /// textures after setting them.
    fn draw_all(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        bind_group: &wgpu::BindGroup,
        stage: Stage,
    ) {
        pass.set_bind_group(0, bind_group, &[]);
        let mut first = 0;
        for run in self.recorded.chunk_by(|a, b| a.pipelines == b.pipelines) {
            let pipelines = match run[0].pipelines.checked_sub(1) {
                None => Some(&self.standard),
                Some(n) => self.custom.get(usize::from(n)).map(|c| &c.pipelines),
            };
            let Some(p) = pipelines else {
                first += u32::try_from(run.len()).unwrap_or(u32::MAX);
                continue;
            };
            pass.set_pipeline(match stage {
                Stage::Prepass => &p.prepass,
                Stage::Shade => &p.shade,
            });
            for set in run.chunk_by(|a, b| a.textures == b.textures) {
                if let Some(group) = self.maps.group(&set[0].textures) {
                    pass.set_bind_group(1, group, &[]);
                    self.draw_list(pass, set, first);
                }
                first += u32::try_from(set.len()).unwrap_or(u32::MAX);
            }
        }
    }

    /// Draws mesh levels, the n-th with instance index `first + n`, which shaders use to find
    /// its draw data.
    pub(crate) fn draw_list(&self, pass: &mut wgpu::RenderPass<'_>, list: &[Recorded], first: u32) {
        let mut bound = None;
        for (n, r) in (first..).zip(list) {
            if !self.bind_mesh(pass, r, &mut bound) {
                continue;
            }
            let first = r.range.first_index;
            pass.draw_indexed(
                first..first + r.range.indices,
                r.range.base_vertex,
                n..n + 1,
            );
        }
    }

    /// Binds the vertex and index buffers a draw reads, its mesh's own or, for a skinned draw,
    /// the frame's skinned vertices, unless `bound` says they are bound; false when its mesh
    /// isn't uploaded.
    pub(crate) fn bind_mesh(
        &self,
        pass: &mut wgpu::RenderPass<'_>,
        r: &Recorded,
        bound: &mut Option<(MeshHandle, bool)>,
    ) -> bool {
        let Some(mesh) = self.meshes.get(&r.mesh) else {
            return false;
        };
        let key = (r.mesh, r.skinned);
        if *bound != Some(key) {
            let vertices = if r.skinned {
                self.skinning.output()
            } else {
                Some(&mesh.vertices.buffer)
            };
            let Some(vertices) = vertices else {
                return false;
            };
            pass.set_vertex_buffer(0, vertices.slice(..));
            pass.set_index_buffer(mesh.indices.buffer.slice(..), wgpu::IndexFormat::Uint32);
            *bound = Some(key);
        }
        true
    }

    /// Records the skinning pass (ENG-REN, Frame and passes, step 2) for the frame's skinned
    /// instances, ahead of every pass that draws them: blends each skeleton's tick poses by
    /// the frame's interpolation factor, and deforms each instance's skinned primitives at
    /// its level of detail, except its hidden parts, and so for the skinned instances of the
    /// preview views that `shown` marks. A skinned instance whose mesh or skeleton render
    /// doesn't have draws in its bind pose.
    pub(crate) fn record_skinning(
        &mut self,
        gpu: &mut Gpu,
        encoder: &mut wgpu::CommandEncoder,
        scene: &Scene,
        prepared: &Prepared,
        shown: [bool; MAX_PREVIEW_VIEWS],
    ) {
        let last = std::mem::take(&mut self.skin_ranges);
        let mut input = SkinInput::default();
        let mut skeletons: HashMap<InstanceHandle, u32> = HashMap::new();
        for s in &prepared.skinned {
            let Some(state) = scene.instances.get(s.instance) else {
                continue;
            };
            let Some(mesh) = self.meshes.get(&state.desc.mesh) else {
                continue;
            };
            let Some(skin) = &mesh.skin else {
                continue;
            };
            let Some(wearer) = scene.instances.get(s.skeleton) else {
                continue;
            };
            let Some(skeleton) = scene.skeletons.get(&wearer.desc.mesh) else {
                continue;
            };
            let first_bone = *skeletons.entry(s.skeleton).or_insert_with(|| {
                input.add_skeleton(
                    &skeleton.bones,
                    wearer.poses.as_ref(),
                    prepared.interpolation,
                )
            });
            let refs = input.add_refs(skin.bones, first_bone, s.bones.as_deref());
            let teleported = [s.instance, s.skeleton]
                .iter()
                .any(|h| prepared.teleported.contains(h));
            for (part, p) in (0u16..).zip(&mesh.primitives) {
                if !p.skinned || state.desc.hidden.contains(&part) {
                    continue;
                }
                let lod = usize::from(s.lod);
                let Some(&range) = p.levels.get(lod).or_else(|| p.levels.last()) else {
                    continue;
                };
                let base = u32::try_from(range.base_vertex).unwrap_or(0);
                let first = input.add_range(state.desc.mesh, skin, refs, base, range.vertices);
                let previous = last
                    .get(&(s.instance, part))
                    .filter(|l| !teleported && l.range == range)
                    .map(|l| l.first);
                self.skin_ranges.insert(
                    (s.instance, part),
                    SkinRange {
                        range,
                        first,
                        previous,
                    },
                );
            }
        }
        self.add_preview_skinning(&mut input, scene, prepared, shown);
        let meshes = &self.meshes;
        self.skinning.record(gpu, encoder, &input, |h| {
            meshes.get(&h).and_then(|m| m.skin.as_ref())
        });
    }

    /// A skinned instance's primitive as this frame's skinning pass deformed it.
    #[cfg(test)]
    pub(crate) fn skin_range(&self, instance: InstanceHandle, part: u16) -> Option<SkinRange> {
        self.skin_ranges.get(&(instance, part)).copied()
    }

    /// The skinning pass.
    #[cfg(test)]
    pub(crate) fn skinning(&self) -> &Skinning {
        &self.skinning
    }

    /// What a draw draws, or `None` when its mesh isn't uploaded or its material is blended.
    pub(crate) fn resolve<'a>(&self, scene: &'a Scene, d: &Draw) -> Option<Resolved<'a>> {
        self.resolve_any(scene, d)
            .and_then(|(r, blended)| (!blended).then_some(r))
    }

    /// What a draw draws, and whether its material is blended; `None` when its mesh isn't
    /// uploaded. A primitive the skinning pass deformed this frame draws its skinned vertices.
    fn resolve_any<'a>(&self, scene: &'a Scene, d: &Draw) -> Option<(Resolved<'a>, bool)> {
        let desc = &scene.instances.get(d.instance)?.desc;
        let what = (desc.mesh, &*desc.materials, desc.transform);
        let (mut resolved, blended) = self.resolve_mesh(scene, what, d.part, d.lod)?;
        let skinned = self
            .skin_ranges
            .get(&(d.instance, d.part))
            .filter(|s| !d.bind_pose && s.range == resolved.recorded.range);
        if let Some(s) = skinned {
            let r = &mut resolved.recorded;
            r.skinned = true;
            r.range.base_vertex = i32::try_from(s.first).unwrap_or(i32::MAX);
        }
        Some((resolved, blended))
    }

    /// What primitive `part` of a mesh with these materials and this transform draws at level
    /// `lod`, and whether its material is blended; `None` when the mesh isn't uploaded.
    fn resolve_mesh<'a>(
        &self,
        scene: &'a Scene,
        (mesh, materials, transform): (MeshHandle, &[MaterialHandle], Affine3A),
        part: u16,
        lod: u8,
    ) -> Option<(Resolved<'a>, bool)> {
        let primitive = self.meshes.get(&mesh)?.primitives.get(usize::from(part))?;
        let levels = &primitive.levels;
        let range = *levels.get(usize::from(lod)).or_else(|| levels.last())?;
        let material = scene.material_of(materials, part);
        let pipelines = material
            .and_then(|m| m.custom)
            .filter(|c| usize::from(c.shader.0) < self.custom.len())
            .map_or(0, |c| c.shader.0 + 1);
        let (cutoff, blended) = match material.map(|m| m.alpha) {
            Some(AlphaMode::Blend) => (-1.0, true),
            Some(AlphaMode::Mask { cutoff }) => (cutoff, false),
            Some(AlphaMode::Opaque) | None => (-1.0, false),
        };
        let resolved = Resolved {
            recorded: Recorded {
                mesh,
                range,
                pipelines,
                textures: texture_set(material),
                skinned: false,
            },
            transform,
            node: primitive.node,
            material,
            cutoff,
        };
        Some((resolved, blended))
    }

    /// Collects the main view's opaque and masked draws whose meshes are uploaded, grouped by
    /// their material pipelines and then their textures, and returns their draw buffer
    /// contents.
    fn gather_draws(&mut self, scene: &Scene, prepared: &Prepared) -> Vec<u8> {
        self.recorded.clear();
        self.resets.clear();
        let mut bytes = Vec::new();
        let mut reset_bytes = Vec::new();
        let mut current = HashMap::with_capacity(self.previous.len());
        let mut resolved: Vec<_> = prepared
            .main
            .iter()
            .filter_map(|d| Some((d, self.resolve(scene, d)?)))
            .collect();
        let mut sets: HashMap<TextureSet, usize> = HashMap::new();
        resolved.sort_by_cached_key(|(_, r)| {
            let n = sets.len();
            let set = *sets.entry(r.recorded.textures).or_insert(n);
            (r.recorded.pipelines, set)
        });
        for (d, r) in resolved {
            let Resolved {
                recorded,
                transform,
                node,
                material,
                cutoff,
            } = r;
            let model = transform * node;
            let before = self.previous.get(&d.instance).copied();
            current.insert(d.instance, transform);
            let normal = Mat4::from_mat3a(model.matrix3.inverse().transpose());
            if prepared.teleported.contains(&d.instance) {
                for t in [before.unwrap_or(transform), transform] {
                    let m = Mat4::from(t * node);
                    for m in [m, m, normal] {
                        push(&mut reset_bytes, &m.to_cols_array());
                    }
                    // Base color, emissive, and the parameters: no cutoff.
                    push(&mut reset_bytes, &[0.0; 8]);
                    push(&mut reset_bytes, &[0.0, -1.0, 0.0, 0.0]);
                    push(&mut reset_bytes, &[0.0; 4]);
                    push(&mut reset_bytes, &[0.0; 4 * CUSTOM_PARAMS]);
                    self.resets.push(recorded);
                }
            }
            let previous = match before {
                Some(b) if !prepared.teleported.contains(&d.instance) => b * node,
                _ => model,
            };
            for m in [Mat4::from(model), Mat4::from(previous), normal] {
                push(&mut bytes, &m.to_cols_array());
            }
            push_material(&mut bytes, material, cutoff, false);
            let skin = self.skin_ranges.get(&(d.instance, d.part));
            if let Some(&SkinRange {
                first,
                previous: Some(previous),
                ..
            }) = skin.filter(|_| recorded.skinned)
            {
                set_previous_skin(&mut bytes, previous, first);
            }
            self.recorded.push(recorded);
        }
        self.previous = current;
        bytes.extend_from_slice(&reset_bytes);
        bytes
    }

    /// The frame uniform up to its light counts.
    fn frame_data(
        &self,
        scene: &Scene,
        prepared: &Prepared,
        view_proj: Mat4,
        previous_view_proj: Mat4,
        targets: &Targets<'_>,
    ) -> Vec<u8> {
        let camera = &scene.camera;
        let mut bytes = Vec::with_capacity(FRAME_BYTES as usize);
        for m in [view_proj, previous_view_proj, view_matrix(camera)] {
            push(&mut bytes, &m.to_cols_array());
        }
        push(&mut bytes, &camera.position.extend(1.0).to_array());
        let (toward, sun) = match prepared.sky.light {
            Some(light) => {
                let full = match light.body {
                    Body::Sun => SUN_ILLUMINANCE,
                    Body::Moon => MOON_ILLUMINANCE,
                };
                (light.toward, Vec3::splat(full * light.strength))
            }
            None => (Vec3::Y, Vec3::ZERO),
        };
        push(&mut bytes, &toward.extend(0.0).to_array());
        push(&mut bytes, &sun.extend(0.0).to_array());
        // Sky ambient, which the sky pass's buffer replaces on the GPU.
        push(&mut bytes, &[0.0; 4]);
        push(
            &mut bytes,
            &[
                camera.near,
                camera.far,
                targets.image.width() as f32,
                targets.image.height() as f32,
            ],
        );
        bytes
    }
}

fn target(format: wgpu::TextureFormat) -> Option<wgpu::ColorTargetState> {
    Some(wgpu::ColorTargetState {
        format,
        blend: None,
        write_mask: wgpu::ColorWrites::ALL,
    })
}

/// A material's pipelines: its prepass and opaque shading pipelines and its ground cover ones,
/// of fragment entry points `prepass` and `shade` of `module`, with the opaque and the ground
/// cover pipeline layouts and labels that start with `prefix`, and its `transparent` one.
fn main_pipelines(
    device: &crate::gpu::Device,
    (layout, cover): (&wgpu::PipelineLayout, &wgpu::PipelineLayout),
    module: &wgpu::ShaderModule,
    (prefix, prepass, shade): (&str, &str, &str),
    transparent: wgpu::RenderPipeline,
) -> MaterialPipelines {
    let prepass_targets = [target(NORMAL_FORMAT), target(MOTION_FORMAT)];
    let shade_targets = [target(crate::passes::IMAGE_FORMAT)];
    let pipeline = |layout, label: String, entries, prepass: bool| {
        let targets: &[_] = if prepass {
            &prepass_targets
        } else {
            &shade_targets
        };
        pipeline_of(
            device,
            layout,
            module,
            (&label, entries),
            targets,
            (Some(prepass), wgpu::FrontFace::Ccw),
        )
    };
    MaterialPipelines {
        prepass: pipeline(
            layout,
            format!("{prefix}prepass"),
            ("vertex", prepass),
            true,
        ),
        shade: pipeline(
            layout,
            format!("{prefix}opaque shading"),
            ("vertex", shade),
            false,
        ),
        transparent,
        cover_prepass: pipeline(
            cover,
            format!("{prefix}ground cover prepass"),
            ("cover_vertex", prepass),
            true,
        ),
        cover_shade: pipeline(
            cover,
            format!("{prefix}ground cover shading"),
            ("cover_vertex", shade),
            false,
        ),
    }
}

/// A mesh's vertex buffer as the shared vertex shader reads it.
pub(crate) const VERTEX_LAYOUT: wgpu::VertexBufferLayout<'static> = wgpu::VertexBufferLayout {
    array_stride: VERTEX_BYTES,
    step_mode: wgpu::VertexStepMode::Vertex,
    attributes: &wgpu::vertex_attr_array![
        0 => Float32x3, 1 => Float32x3, 2 => Float32x2, 3 => Float32
    ],
};

/// A pipeline of the shared vertex shader and fragment entry point `entry.1`. `depth` writes
/// depth with a greater test, tests it for equality without writing, or, `None`, leaves depth
/// and culling off. With culling, `front_face` is the winding of front faces on screen.
pub(crate) fn render_pipeline(
    device: &crate::gpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    (label, fragment): (&str, &str),
    targets: &[Option<wgpu::ColorTargetState>],
    depth: (Option<bool>, wgpu::FrontFace),
) -> wgpu::RenderPipeline {
    pipeline_of(
        device,
        layout,
        module,
        (label, ("vertex", fragment)),
        targets,
        depth,
    )
}

/// A pipeline like [`render_pipeline`]'s, of vertex entry point `entries.0` and fragment entry
/// point `entries.1`.
fn pipeline_of(
    device: &crate::gpu::Device,
    layout: &wgpu::PipelineLayout,
    module: &wgpu::ShaderModule,
    (label, (vertex, fragment)): (&str, (&str, &str)),
    targets: &[Option<wgpu::ColorTargetState>],
    (depth, front_face): (Option<bool>, wgpu::FrontFace),
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module,
            entry_point: Some(vertex),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[Some(VERTEX_LAYOUT)],
        },
        primitive: wgpu::PrimitiveState {
            front_face,
            cull_mode: depth.map(|_| wgpu::Face::Back),
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: depth.map(|write| wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(write),
            depth_compare: Some(if write {
                wgpu::CompareFunction::Greater
            } else {
                wgpu::CompareFunction::Equal
            }),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module,
            entry_point: Some(fragment),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// The frame's resources that every view's bind group shares.
pub(crate) struct Shared<'a> {
    pub(crate) clusters: &'a ClusterPass,
    pub(crate) shadows: &'a ShadowPass,
    pub(crate) sky: &'a SkyCube,
    /// SSAO's occlusion.
    pub(crate) ao: &'a wgpu::Texture,
}

/// A draw's material values, after its matrices in the draw buffer. SSAO doesn't darken a
/// `transparent` draw.
fn push_material(bytes: &mut Vec<u8>, material: Option<&Material>, cutoff: f32, transparent: bool) {
    let transparent = if transparent { 1.0 } else { 0.0 };
    match material {
        Some(m) => {
            push(bytes, &m.base_color.to_array());
            push(bytes, &m.emissive.extend(m.metallic).to_array());
            let decals = if m.receives_decals { 1.0 } else { 0.0 };
            push(bytes, &[m.roughness, cutoff, m.normal_scale, decals]);
            push(bytes, &[m.occlusion_strength, transparent, 0.0, 0.0]);
            match m.custom {
                Some(c) => {
                    for p in c.params {
                        push(bytes, &p.to_array());
                    }
                }
                None => push(bytes, &[0.0; 4 * CUSTOM_PARAMS]),
            }
        }
        None => {
            push(bytes, &[1.0; 4]);
            push(bytes, &[0.0; 4]);
            push(bytes, &[1.0, cutoff, 1.0, 1.0]);
            push(bytes, &[1.0, transparent, 0.0, 0.0]);
            push(bytes, &[0.0; 4 * CUSTOM_PARAMS]);
        }
    }
}

/// Points the vertex shader of the skinned draw just pushed at the previous frame's skinned
/// positions, for its motion vectors: its `maps.zw` hold one past the first vertex of its
/// primitive in the previous frame's skinned vertex buffer, and the first in this frame's
/// (`shaders/opaque.wgsl`).
fn set_previous_skin(bytes: &mut [u8], previous: u32, first: u32) {
    let custom = 16 * CUSTOM_PARAMS;
    let Some(at) = bytes.len().checked_sub(custom + 8) else {
        return;
    };
    bytes[at..at + 4].copy_from_slice(&previous.saturating_add(1).to_le_bytes());
    bytes[at + 4..at + 8].copy_from_slice(&first.to_le_bytes());
}

fn release_mesh(gpu: &mut Gpu, mesh: GpuMesh) {
    gpu.release_buffer(mesh.vertices);
    gpu.release_buffer(mesh.indices);
    if let Some(skin) = mesh.skin {
        skin.release(gpu);
    }
}

fn push_vertex(out: &mut Vec<u8>, v: &Vertex) {
    push(out, &v.position.to_array());
    push(out, &v.normal.to_array());
    push(out, &v.uv.to_array());
    push(out, &[v.sway]);
}

/// The wind as the sway shader takes it: the horizontal direction as world x and z, the
/// strength, and the sway clock (`shaders/sway.wgsl`).
pub(crate) fn wind(prepared: &Prepared) -> [f32; 4] {
    let w = &prepared.weather;
    let direction = Vec3::new(w.wind_direction.x, 0.0, w.wind_direction.z).normalize_or_zero();
    [
        direction.x,
        direction.z,
        w.wind_strength.max(0.0),
        prepared.wind_seconds,
    ]
}

/// The decals in view, in the order of the cluster assignment's inputs, as shading reads them:
/// the world-to-box transform onto the unit box centered at the origin, the box's axes with
/// the roughness and the faded opacity, the base color, and the normal.
fn gather_decals(scene: &Scene, prepared: &Prepared) -> Vec<u8> {
    let mut bytes = Vec::new();
    for state in prepared
        .decals
        .iter()
        .filter_map(|&h| scene.decals.get(h))
        .take(MAX_DECALS_IN_VIEW)
    {
        let d = &state.decal;
        let to_box = Mat4::from_scale_rotation_translation(
            d.size.max(Vec3::splat(1e-4)),
            d.rotation,
            d.position,
        )
        .inverse();
        push(&mut bytes, &to_box.to_cols_array());
        let opacity = d.base_color.w.clamp(0.0, 1.0) * state.fade();
        push(
            &mut bytes,
            &(d.rotation * Vec3::X).extend(d.roughness).to_array(),
        );
        push(
            &mut bytes,
            &(d.rotation * Vec3::Y).extend(opacity).to_array(),
        );
        push(&mut bytes, &(d.rotation * Vec3::Z).extend(0.0).to_array());
        push(&mut bytes, &d.base_color.to_array());
        push(
            &mut bytes,
            &d.normal.normalize_or(Vec3::Z).extend(0.0).to_array(),
        );
    }
    bytes
}

/// The lights in view, in the order of the cluster assignment's inputs, as shading reads them.
/// `slots` are the lights with shadow maps, in the order of their slots.
fn gather_lights(
    scene: &Scene,
    prepared: &Prepared,
    slots: &[crate::scene::LightHandle],
) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (h, light) in prepared
        .lights
        .iter()
        .filter_map(|&h| Some((h, scene.lights.get(h)?)))
        .take(MAX_LIGHTS_IN_VIEW)
    {
        let slot = slots
            .iter()
            .position(|&s| s == h)
            .map_or(-1.0, |s| s as f32);
        push_light(&mut bytes, light, slot);
    }
    bytes
}

/// A light as shading reads it, with its shadow slot, negative without one.
fn push_light(bytes: &mut Vec<u8>, light: &crate::scene::LocalLight, slot: f32) {
    {
        push(bytes, &light.position.extend(light.range).to_array());
        let (spot, direction, scale, offset) = match light.shape {
            LightShape::Point => (0.0, Vec3::NEG_Z, 0.0, 1.0),
            LightShape::Spot {
                direction,
                inner,
                outer,
            } => {
                let scale = 1.0 / (inner.cos() - outer.cos()).max(0.001);
                (
                    1.0,
                    direction.normalize_or_zero(),
                    scale,
                    -outer.cos() * scale,
                )
            }
        };
        push(
            bytes,
            &(light.color * light.intensity).extend(spot).to_array(),
        );
        push(bytes, &direction.extend(scale).to_array());
        push(bytes, &[offset, slot, 0.0, 0.0]);
    }
}

/// The interior volumes in view, in the order of the cluster assignment's inputs, as shading
/// reads them: the box's inverse rotation, its center and rank (see [`ranks`]), its half size
/// and the directional light's factor inside, and its ambient irradiance with the layer of its
/// complete reflection probe.
fn gather_volumes(scene: &Scene, prepared: &Prepared, probes: &Probes) -> Vec<u8> {
    let (handles, volumes): (Vec<_>, Vec<_>) = prepared
        .volumes
        .iter()
        .filter_map(|&h| Some((h, scene.volumes.get(h)?)))
        .take(MAX_VOLUMES_IN_VIEW)
        .unzip();
    let mut bytes = Vec::with_capacity(volumes.len() * VOLUME_BYTES as usize);
    for ((v, rank), h) in volumes.iter().zip(ranks(&volumes)).zip(handles) {
        push(&mut bytes, &v.rotation.inverse().normalize().to_array());
        push(&mut bytes, &v.position.extend(rank as f32).to_array());
        let directional = if v.directional_off { 0.0 } else { 1.0 };
        push(&mut bytes, &(v.size * 0.5).extend(directional).to_array());
        push(
            &mut bytes,
            &(v.ambient_color * v.ambient_intensity)
                .extend(probes.layer(h).map_or(-1.0, |l| l as f32))
                .to_array(),
        );
    }
    bytes
}

mod cover;
#[cfg(test)]
pub(crate) mod cover_tests;
mod preview;
#[cfg(test)]
mod preview_tests;
mod probe;
#[cfg(test)]
mod probe_tests;
#[cfg(test)]
mod reflection_tests;
#[cfg(test)]
pub(crate) mod tests;
mod transparent;
#[cfg(test)]
mod transparent_tests;
#[cfg(test)]
mod volume_tests;
#[cfg(test)]
mod weather_tests;
