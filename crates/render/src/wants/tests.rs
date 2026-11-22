use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};

use super::*;
use crate::frame::{PreviewInstance, PreviewLight, PreviewView};
use crate::material::Material;
use crate::residency::TextureInfo;
use crate::scene::{MeshInfo, MeshInstance};
use crate::sky::ColorGrading;
use crate::view::Sphere;

const ASPECT: f32 = 16.0 / 9.0;
const FOV: f32 = std::f32::consts::FRAC_PI_3;

/// A scene of 2 m quads whose texture coordinates span them once, each with a 2048×2048
/// texture of its own.
struct Quads {
    scene: Scene,
    mesh: MeshHandle,
    textures: Vec<TextureHandle>,
    materials: Vec<MaterialHandle>,
}

impl Quads {
    fn new() -> Self {
        let mut scene = Scene::new();
        let mesh = scene.add_mesh(MeshInfo {
            bounds: Sphere {
                center: Vec3::ZERO,
                radius: 2f32.sqrt(),
            },
            levels: 1,
            parts: 1,
            uv_density: 0.5,
        });
        Self {
            scene,
            mesh,
            textures: Vec::new(),
            materials: Vec::new(),
        }
    }

    /// Adds a quad facing +Z at `at`, scaled by `scale`; returns its texture.
    fn quad(&mut self, at: Vec3, scale: f32) -> TextureHandle {
        let texture = self
            .scene
            .add_texture(TextureInfo::from_size(2048, 2048, 8));
        let mut material = Material::default();
        material.textures.base_color = Some(texture);
        let material = self.scene.add_material(material);
        self.scene.add_instance(MeshInstance {
            mesh: self.mesh,
            transform: Affine3A::from_scale_rotation_translation(
                Vec3::splat(scale),
                Quat::IDENTITY,
                at,
            ),
            max_draw_distance: None,
            casts_shadows: false,
            skinned: false,
            wears: None,
            hidden: Arc::from([]),
            materials: Arc::from([material]),
        });
        self.textures.push(texture);
        self.materials.push(material);
        texture
    }

    /// One frame's estimate at 1080p: the wants taken after it.
    fn frame(&mut self, settings: &GraphicsSettings) -> Vec<TextureWant> {
        let prepared = self.scene.prepare(ASPECT, settings);
        self.scene.estimate_wants(&prepared, 1080, settings);
        self.scene.take_wants()
    }

    /// Four frames' wants, which every visible object estimates in once.
    fn rotation(&mut self, settings: &GraphicsSettings) -> Vec<Vec<TextureWant>> {
        (0..WANT_FRAMES).map(|_| self.frame(settings)).collect()
    }
}

/// The distance at which a 2 m quad fills the screen's height.
fn filling() -> f32 {
    1.0 / (FOV * 0.5).tan()
}

/// The distance of the nearest point of the quad's bounds from a camera `d` meters away.
fn nearest(d: f32, scale: f32) -> f32 {
    d - 2f32.sqrt() * scale
}

// req: ENG-REN-016
#[test]
fn a_quad_filling_the_screen_wants_its_top_level_within_4_frames() {
    let mut q = Quads::new();
    let t = q.quad(Vec3::new(0.0, 0.0, -filling()), 1.0);
    let settings = GraphicsSettings::default();
    let frames = q.rotation(&settings);
    let wants: Vec<_> = frames.iter().flatten().collect();
    assert_eq!(wants.len(), 1, "one frame of the four estimates the quad");
    assert_eq!(wants[0].texture, t);
    assert_eq!(wants[0].level, 0, "the top level of its 2048×2048 texture");
    assert!((wants[0].distance - nearest(filling(), 1.0)).abs() < 1e-4);

    // The same quad farther away wants coarser levels, by the wanted-level formula.
    for d in [8.0, 16.0, 30.0] {
        let mut far = Quads::new();
        far.quad(Vec3::new(0.0, 0.0, -d), 1.0);
        let level = far.rotation(&settings).concat()[0].level;
        assert_eq!(level, wanted_level(nearest(d, 1.0), FOV, 1080, 1.0, 1024.0));
        assert!(level > 0, "{d} m");
    }
}

// req: ENG-REN-016
#[test]
fn below_full_render_scale_the_estimate_is_finer_per_halving() {
    let half = GraphicsSettings {
        render_scale: 50,
        ..GraphicsSettings::default()
    };
    let mut q = Quads::new();
    q.quad(Vec3::new(0.0, 0.0, -16.0), 1.0);
    let full = q.rotation(&GraphicsSettings::default()).concat()[0].level;
    let at_half = q.rotation(&half).concat()[0].level;
    // Half the pixels would want one level coarser; the upscaler gets that level back.
    assert_eq!(at_half, full);
    assert_eq!(
        wanted_level(nearest(16.0, 1.0), FOV, 540, 1.0, 1024.0),
        full + 1
    );
}

// req: ENG-REN-016
#[test]
fn objects_out_of_view_want_nothing_and_preview_objects_do() {
    let mut q = Quads::new();
    let behind = q.quad(Vec3::new(0.0, 0.0, 10.0), 1.0);
    let settings = GraphicsSettings::default();
    assert!(q.rotation(&settings).concat().is_empty());

    // A preview view shows the same mesh 3 m from its camera, 512 pixels high.
    let preview_texture = q.quad(Vec3::new(0.0, 0.0, 10.0), 1.0);
    let preview = PreviewView {
        camera: Camera::default(),
        light: PreviewLight {
            direction: Vec3::NEG_Y,
            color: Vec3::ONE,
            ambient: Vec3::splat(0.1),
        },
        instances: vec![PreviewInstance {
            mesh: q.mesh,
            transform: Affine3A::from_translation(Vec3::new(0.0, 0.0, -3.0)),
            materials: Arc::from([q.materials[1]]),
        }],
        size: [512, 512],
    };
    let mut wants = Vec::new();
    for _ in 0..WANT_FRAMES {
        q.scene.request_preview(preview.clone()).unwrap();
        wants.extend(q.frame(&settings));
    }
    assert_eq!(wants.len(), 1);
    assert_eq!(wants[0].texture, preview_texture);
    assert_ne!(wants[0].texture, behind);
    assert_eq!(
        wants[0].level,
        wanted_level(nearest(3.0, 1.0), FOV, 512, 1.0, 1024.0)
    );
}

#[test]
fn each_frame_a_quarter_of_the_visible_objects_estimates() {
    let mut q = Quads::new();
    for i in 0..8 {
        q.quad(Vec3::new(i as f32 * 3.0 - 10.0, 0.0, -20.0), 1.0);
    }
    let frames = q.rotation(&GraphicsSettings::default());
    for f in &frames {
        assert_eq!(f.len(), 2);
    }
    let mut seen: Vec<_> = frames.concat().iter().map(|w| w.texture).collect();
    seen.sort();
    let mut all = q.textures.clone();
    all.sort();
    assert_eq!(seen, all, "every object once in four frames");
}

#[test]
fn a_scaled_up_object_wants_a_coarser_level_and_wants_merge_per_texture() {
    let mut q = Quads::new();
    let t = q.quad(Vec3::new(0.0, 0.0, -20.0), 2.0);
    let level = q.rotation(&GraphicsSettings::default()).concat()[0].level;
    // Twice the size: half the texels per meter, from the nearest point of larger bounds.
    assert_eq!(
        level,
        wanted_level(nearest(20.0, 2.0), FOV, 1080, 1.0, 512.0)
    );

    // Two frames' estimates before a take keep the finest level and nearest distance.
    let settings = GraphicsSettings::default();
    q.scene.wants.insert(t, (9, 100.0));
    for _ in 0..WANT_FRAMES {
        let prepared = q.scene.prepare(ASPECT, &settings);
        q.scene.estimate_wants(&prepared, 1080, &settings);
    }
    let wants = q.scene.take_wants();
    assert_eq!(wants.len(), 1);
    assert_eq!(wants[0].level, level);
    assert!((wants[0].distance - nearest(20.0, 2.0)).abs() < 1e-4);
    assert!(q.scene.take_wants().is_empty());
}

#[test]
fn a_mesh_without_texture_coordinates_wants_nothing() {
    let mut q = Quads::new();
    q.quad(Vec3::new(0.0, 0.0, -5.0), 1.0);
    let mut info = *q.scene.meshes.get(q.mesh).unwrap();
    info.uv_density = 0.0;
    q.scene.update_mesh(q.mesh, info);
    assert!(q.rotation(&GraphicsSettings::default()).concat().is_empty());
}

// req: ENG-REN-022
#[test]
fn a_region_s_cloud_and_star_textures_and_grading_tables_want_their_top_level_every_frame() {
    let mut q = Quads::new();
    let clouds = q.scene.add_texture(TextureInfo::from_size(1024, 1024, 8));
    let stars = q.scene.add_texture(TextureInfo::from_size(4096, 2048, 8));
    let from = q.scene.add_texture(TextureInfo::from_size(1024, 32, 32));
    let to = q.scene.add_texture(TextureInfo::from_size(1024, 32, 32));
    q.scene.sky.clouds = Some(clouds);
    q.scene.sky.stars = Some(stars);
    q.scene.weather.grading = ColorGrading {
        from: Some(from),
        to: Some(to),
        blend: 0.5,
    };
    let settings = GraphicsSettings::default();
    for frame in q.rotation(&settings) {
        let wanted: Vec<_> = frame.iter().map(|w| (w.texture, w.level)).collect();
        assert_eq!(wanted, [(clouds, 0), (stars, 0), (from, 0), (to, 0)]);
    }
}
