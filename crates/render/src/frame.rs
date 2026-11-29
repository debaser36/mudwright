//! Per-frame inputs: particle and ribbon batches, preview views, with their limits
//! (ENG-REN, Render API), and the instances teleported this frame (ENG-REN, Anti-aliasing). They are collected until [`Scene::prepare`] takes them.

use std::sync::Arc;

use mudwright_core::math::{Affine3A, Vec3, Vec4};

use crate::material::MaterialHandle;
use crate::scene::{InstanceHandle, MeshHandle, Scene};
use crate::skin::TickPoses;
use crate::view::Camera;

/// Particles drawn per frame at most (ENG-REN-075).
pub const MAX_PARTICLES: usize = 65_536;
/// Ribbon points drawn per frame at most (ENG-REN-079, ADR-0022).
pub const MAX_RIBBON_POINTS: usize = 8_192;
/// Preview views per frame at most (ENG-REN-049).
pub const MAX_PREVIEW_VIEWS: usize = 4;
/// Instances one preview view shows at most.
pub const MAX_PREVIEW_INSTANCES: usize = 32;
/// The largest preview view, in pixels per side.
pub const MAX_PREVIEW_SIZE: u32 = 512;

/// One particle: a square facing the camera, which its batch's material covers.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Particle {
    /// The center in world space.
    pub position: Vec3,
    /// The side in meters.
    pub size: f32,
    /// The linear color with alpha, which multiplies the material's base color and emissive.
    pub color: Vec4,
}

/// The particles of one batch, drawn or dropped whole.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParticleBatch {
    /// Its particles.
    pub particles: Vec<Particle>,
    /// The material they draw with; `None` or a stale handle draws the placeholder material.
    pub material: Option<MaterialHandle>,
}

/// One point of a ribbon strip, which render turns toward the camera: the strip is `width` wide
/// across the line through its points and the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RibbonPoint {
    /// The position in world space.
    pub position: Vec3,
    /// The strip's width here, in meters.
    pub width: f32,
    /// The linear color with alpha.
    pub color: Vec4,
}

/// Connected strips such as trails, drawn or dropped whole (ADR-0022).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RibbonBatch {
    /// Its strips, each a list of points; a strip of fewer than two points draws nothing.
    pub strips: Vec<Vec<RibbonPoint>>,
    /// The material they draw with; `None` or a stale handle draws the placeholder material.
    pub material: Option<MaterialHandle>,
}

impl RibbonBatch {
    /// The points of all its strips.
    pub fn points(&self) -> usize {
        self.strips.iter().map(Vec::len).sum()
    }
}

/// A preview view's simple light setup: one directional light and an ambient term. A preview
/// is tone-mapped at exposure 1, so a light of 1 lights a white surface it faces to about
/// white.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewLight {
    /// The direction the light shines in.
    pub direction: Vec3,
    /// The light's linear color times its intensity, as illuminance.
    pub color: Vec3,
    /// The linear ambient color times its intensity, as irradiance from every direction.
    pub ambient: Vec3,
}

/// One object a preview view shows.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewInstance {
    /// Its mesh.
    pub mesh: MeshHandle,
    /// Its transform in the preview's space.
    pub transform: Affine3A,
    /// The material of each primitive, as [`crate::MeshInstance::materials`].
    pub materials: Arc<[MaterialHandle]>,
    /// The primitives of its mesh that it doesn't draw, as [`crate::MeshInstance::hidden`].
    pub hidden: Arc<[u16]>,
    /// For a skinned mesh that isn't worn, its tick poses, as [`Scene::set_poses`] sets an
    /// instance's; without them it shows its bind pose.
    pub poses: Option<TickPoses>,
    /// For a worn mesh, the index among its view's instances of the one that wears it, whose
    /// skeleton and poses it uses, as [`crate::MeshInstance::wears`]. It isn't drawn while
    /// that index names no other instance with a skeleton.
    pub wears: Option<usize>,
    /// The scene instance it shows, such as the player's character on an equipment screen,
    /// which [`Scene::was_drawn`] then reports as drawn.
    pub shows: Option<InstanceHandle>,
}

impl PreviewInstance {
    /// An instance of `mesh` with no hidden parts, poses, or wearer.
    pub fn new(mesh: MeshHandle, transform: Affine3A, materials: Arc<[MaterialHandle]>) -> Self {
        Self {
            mesh,
            transform,
            materials,
            hidden: Arc::from([]),
            poses: None,
            wears: None,
            shows: None,
        }
    }
}

/// A small offscreen view of a few objects (ENG-REN, Cameras and views), drawn into a texture
/// that 2D draw lists show as [`crate::Texture2d::Preview`], in frames whose lists show it.
#[derive(Clone, Debug, PartialEq)]
pub struct PreviewView {
    /// Its camera.
    pub camera: Camera,
    /// Its light setup.
    pub light: PreviewLight,
    /// What it shows.
    pub instances: Vec<PreviewInstance>,
    /// Its texture's width and height in pixels.
    pub size: [u32; 2],
}

/// A preview view request beyond [`MAX_PREVIEW_VIEWS`] in one frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewRefused;

impl std::fmt::Display for PreviewRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "more than {MAX_PREVIEW_VIEWS} preview views in one frame"
        )
    }
}

impl std::error::Error for PreviewRefused {}

/// The frame's per-frame inputs so far.
#[derive(Default)]
pub(crate) struct FrameInputs {
    pub(crate) particles: Vec<ParticleBatch>,
    pub(crate) particle_count: usize,
    pub(crate) particles_full: bool,
    pub(crate) particles_dropped: u32,
    pub(crate) ribbons: Vec<RibbonBatch>,
    pub(crate) ribbon_points: usize,
    pub(crate) ribbons_full: bool,
    pub(crate) ribbons_dropped: u32,
    pub(crate) previews: Vec<PreviewView>,
    pub(crate) teleported: Vec<InstanceHandle>,
    pub(crate) warnings: Vec<String>,
}

impl Scene {
    /// Marks an instance as teleported in this frame: it writes no motion vectors, and TAA's
    /// history is reset where it was and where it is (ENG-REN-054). False for a stale handle.
    pub fn teleport_instance(&mut self, h: InstanceHandle) -> bool {
        if self.instances.get(h).is_none() {
            return false;
        }
        self.frame.teleported.push(h);
        true
    }

    /// Submits a particle batch for this frame. Once a batch doesn't fit in
    /// [`MAX_PARTICLES`], it and every later batch of the frame are dropped (ENG-REN-075).
    /// Returns whether the batch will be drawn.
    pub fn submit_particles(&mut self, batch: ParticleBatch) -> bool {
        let f = &mut self.frame;
        let n = batch.particles.len();
        if f.particles_full || f.particle_count + n > MAX_PARTICLES {
            f.particles_full = true;
            f.particles_dropped += 1;
            self.latches.particles.hit(&mut f.warnings, || {
                format!(
                    "more than {MAX_PARTICLES} particles this frame; the batches submitted last are dropped"
                )
            });
            return false;
        }
        f.particle_count += n;
        f.particles.push(batch);
        true
    }

    /// Submits a ribbon batch for this frame, under [`MAX_RIBBON_POINTS`] as particles are
    /// under theirs (ENG-REN-079). Returns whether the batch will be drawn.
    pub fn submit_ribbons(&mut self, batch: RibbonBatch) -> bool {
        let f = &mut self.frame;
        let n = batch.points();
        if f.ribbons_full || f.ribbon_points + n > MAX_RIBBON_POINTS {
            f.ribbons_full = true;
            f.ribbons_dropped += 1;
            self.latches.ribbons.hit(&mut f.warnings, || {
                format!(
                    "more than {MAX_RIBBON_POINTS} ribbon points this frame; the batches submitted last are dropped"
                )
            });
            return false;
        }
        f.ribbon_points += n;
        f.ribbons.push(batch);
        true
    }

    /// Requests a preview view for this frame. A fifth request is refused; instances beyond
    /// the 32nd are dropped and a larger size is clamped, each with a warning (ENG-REN-049).
    /// Returns the view's index among this frame's preview views.
    pub fn request_preview(&mut self, mut view: PreviewView) -> Result<usize, PreviewRefused> {
        let f = &mut self.frame;
        if f.previews.len() >= MAX_PREVIEW_VIEWS {
            self.latches.previews.hit(&mut f.warnings, || {
                format!(
                    "more than {MAX_PREVIEW_VIEWS} preview views in one frame; the rest are refused"
                )
            });
            return Err(PreviewRefused);
        }
        if view.instances.len() > MAX_PREVIEW_INSTANCES {
            let n = view.instances.len();
            view.instances.truncate(MAX_PREVIEW_INSTANCES);
            self.latches.preview_instances.hit(&mut f.warnings, || {
                format!(
                    "a preview view shows {n} instances; the last {} submitted are dropped",
                    n - MAX_PREVIEW_INSTANCES
                )
            });
        }
        if view.size.iter().any(|&s| s > MAX_PREVIEW_SIZE) {
            let [w, h] = view.size;
            view.size = view.size.map(|s| s.min(MAX_PREVIEW_SIZE));
            self.latches.preview_size.hit(&mut f.warnings, || {
                format!(
                    "a preview view of {w}x{h} is clamped to at most {MAX_PREVIEW_SIZE}x{MAX_PREVIEW_SIZE}"
                )
            });
        }
        f.previews.push(view);
        Ok(f.previews.len() - 1)
    }

    /// Ends a frame that draws no world, in place of [`Scene::prepare`]: the frame's
    /// particles, ribbons, preview views, and teleport marks are dropped, vegetation's wind
    /// still advances by the frame's simulated time, and the warnings the frame's submissions
    /// gave are returned, as [`crate::Prepared`] would hold them.
    pub fn skip_frame(&mut self) -> Vec<String> {
        let frame = std::mem::take(&mut self.frame);
        self.advance_wind();
        frame.warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(particles: usize) -> ParticleBatch {
        ParticleBatch {
            particles: vec![
                Particle {
                    position: Vec3::ZERO,
                    size: 1.0,
                    color: Vec4::ONE,
                };
                particles
            ],
            material: None,
        }
    }

    #[test]
    fn a_skipped_frame_drops_its_inputs_so_the_next_frame_starts_empty() {
        let mut scene = Scene::new();
        assert!(scene.submit_particles(batch(MAX_PARTICLES)));
        assert!(!scene.submit_particles(batch(1)));
        let warnings = scene.skip_frame();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        // The next frame's batches fit again, and only they are drawn.
        assert!(scene.submit_particles(batch(10)));
        let prepared = scene.prepare(1.0, &crate::GraphicsSettings::default());
        assert_eq!(prepared.particles.len(), 1);
        assert_eq!(prepared.particles[0].particles.len(), 10);
    }

    #[test]
    fn a_skipped_frame_advances_the_wind_like_a_drawn_one() {
        let settings = crate::GraphicsSettings::default();
        let mut drawn = Scene::new();
        let mut skipped = Scene::new();
        for scene in [&mut drawn, &mut skipped] {
            scene.simulated_seconds = 0.25;
        }
        for _ in 0..4 {
            drawn.prepare(1.0, &settings);
            skipped.skip_frame();
        }
        assert_eq!(drawn.wind_seconds, skipped.wind_seconds);
        assert_eq!(skipped.wind_seconds, 1.0);
    }
}
