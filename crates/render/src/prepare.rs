//! Frame preparation on the CPU: what each pass draws this frame. Culls against the view
//! frustum and maximum draw distances, picks levels of detail, and applies the per-frame
//! limits of ENG-REN's Render API, Lighting, and Decals.

use std::cmp::Ordering;

use mudwright_core::math::{Affine3A, Vec3};

use crate::frame::{ParticleBatch, PreviewView, RibbonBatch};
use crate::lod;
use crate::scene::{DecalHandle, InstanceHandle, LightHandle, Scene, VolumeHandle, box_sphere};
use crate::sky::{SkyState, Weather};
use crate::view::{Frustum, Sphere};
use crate::warn::warn;

/// Local lights in view at most (ENG-REN-044).
pub const MAX_LIGHTS_IN_VIEW: usize = 256;
/// Decals in view at most (ENG-REN-046).
pub const MAX_DECALS_IN_VIEW: usize = 512;
/// Interior volumes in view at most (ENG-REN-074).
pub const MAX_VOLUMES_IN_VIEW: usize = 64;
/// Skinned instances drawn in any pass at most; the rest are drawn in their bind pose
/// (ENG-REN-078).
pub const MAX_SKINNED: usize = 256;
/// The default maximum draw distance in bounding radii (ENG-REN-086).
pub const DEFAULT_DRAW_RADII: f32 = 150.0;
/// The default maximum draw distance's lower bound in meters (ENG-REN-086).
pub const MIN_DEFAULT_DRAW_DISTANCE: f32 = 30.0;

/// The graphics settings frame preparation reads (ENG-REN, Graphics settings).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphicsSettings {
    /// Scales every object's maximum draw distance; 1.0 at High.
    pub draw_distance_scale: f32,
}

impl Default for GraphicsSettings {
    fn default() -> Self {
        Self {
            draw_distance_scale: 1.0,
        }
    }
}

/// An object's maximum draw distance: its own or the default for its bounding radius, scaled
/// by the draw distance setting, and never beyond the region's view distance (ENG-REN-055,
/// ENG-REN-086).
pub fn max_draw_distance(radius: f32, own: Option<f32>, scale: f32, view_distance: f32) -> f32 {
    let base = own.unwrap_or((DEFAULT_DRAW_RADII * radius).max(MIN_DEFAULT_DRAW_DISTANCE));
    (base * scale).min(view_distance)
}

/// A light's reach at a point: intensity in candela over the squared distance, the distance
/// taken as at least 0.5 m (ENG-REN, Lighting).
pub fn reach(intensity: f32, light: Vec3, at: Vec3) -> f32 {
    intensity / light.distance_squared(at).max(0.25)
}

/// One mesh instance drawn in the main view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draw {
    /// The instance.
    pub instance: InstanceHandle,
    /// Its level of detail, 0 being the full mesh.
    pub lod: u8,
    /// Drawn in its bind pose, without skinning (ENG-REN-078).
    pub bind_pose: bool,
}

/// Render's draw statistics for one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawStats {
    /// Mesh instances drawn in the main view.
    pub main_view_draws: u32,
    /// Skinned instances drawn in their bind pose.
    pub bind_pose: u32,
    /// Local lights in view left out.
    pub lights_left_out: u32,
    /// Run-time decals removed by the decal limit.
    pub decals_removed: u32,
    /// Placed decals in view left out.
    pub decals_left_out: u32,
    /// Interior volumes in view left out.
    pub volumes_left_out: u32,
    /// Particle batches dropped.
    pub particle_batches_dropped: u32,
    /// Ribbon batches dropped.
    pub ribbon_batches_dropped: u32,
}

/// What the frame's passes draw.
#[derive(Debug, Default)]
pub struct Prepared {
    /// Mesh instances in the main view, in the scene's order.
    pub main: Vec<Draw>,
    /// Local lights in view, at most [`MAX_LIGHTS_IN_VIEW`].
    pub lights: Vec<LightHandle>,
    /// Decals in view, at most [`MAX_DECALS_IN_VIEW`].
    pub decals: Vec<DecalHandle>,
    /// Interior volumes in view, at most [`MAX_VOLUMES_IN_VIEW`].
    pub volumes: Vec<VolumeHandle>,
    /// Particle batches, in submission order.
    pub particles: Vec<ParticleBatch>,
    /// Ribbon batches, in submission order.
    pub ribbons: Vec<RibbonBatch>,
    /// Preview views, in request order.
    pub previews: Vec<PreviewView>,
    /// The sky and directional light at the scene's time.
    pub sky: SkyState,
    /// The weather parameters.
    pub weather: Weather,
    /// The frame's statistics.
    pub stats: DrawStats,
    /// The warnings this frame logged, in development builds.
    pub warnings: Vec<String>,
}

/// The sphere of a mesh's bounds under a transform.
fn world_sphere(bounds: Sphere, t: &Affine3A) -> Sphere {
    let m = t.matrix3;
    let scale = m
        .x_axis
        .length()
        .max(m.y_axis.length())
        .max(m.z_axis.length());
    Sphere {
        center: t.transform_point3(bounds.center),
        radius: bounds.radius * scale,
    }
}

/// Orders by a float key, then by handle, so that ties resolve the same way every run.
fn by<K: Ord + Copy>(a: (K, f32), b: (K, f32)) -> Ordering {
    a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))
}

impl Scene {
    /// Prepares the frame for a main view of this width-to-height ratio, and takes the
    /// frame's per-frame inputs.
    pub fn prepare(&mut self, aspect: f32, settings: &GraphicsSettings) -> Prepared {
        let frame = std::mem::take(&mut self.frame);
        let mut out = Prepared {
            particles: frame.particles,
            ribbons: frame.ribbons,
            previews: frame.previews,
            warnings: frame.warnings,
            sky: self.sky.state(self.time),
            weather: self.weather,
            ..Prepared::default()
        };
        out.stats.particle_batches_dropped = frame.particles_dropped;
        out.stats.ribbon_batches_dropped = frame.ribbons_dropped;

        let frustum = Frustum::new(&self.camera, aspect);
        let eye = self.camera.position;
        self.prepare_instances(&frustum, settings, &mut out);
        self.prepare_lights(&frustum, eye, &mut out);
        self.prepare_decals(&frustum, eye, &mut out);
        self.prepare_volumes(&frustum, eye, &mut out);

        let l = &mut self.latches;
        for latch in [
            &mut l.particles,
            &mut l.ribbons,
            &mut l.previews,
            &mut l.preview_instances,
            &mut l.preview_size,
            &mut l.skinned,
            &mut l.decals,
            &mut l.volumes,
        ] {
            latch.end_frame();
        }
        out
    }

    /// Main-view draws: frustum and draw distance culling, levels of detail, and the skinned
    /// instance limit.
    fn prepare_instances(&mut self, frustum: &Frustum, s: &GraphicsSettings, out: &mut Prepared) {
        let eye = self.camera.position;
        let fov_y = self.camera.fov_y;
        let mut skinned = Vec::new();
        for (h, state) in self.instances.iter_mut() {
            let Some(mesh) = self.meshes.get(state.desc.mesh) else {
                continue;
            };
            let sphere = world_sphere(mesh.bounds, &state.desc.transform);
            let distance = sphere.center.distance(eye);
            let max = max_draw_distance(
                sphere.radius,
                state.desc.max_draw_distance,
                s.draw_distance_scale,
                self.view_distance,
            );
            if distance > max || !frustum.intersects(sphere) {
                continue;
            }
            let fraction = lod::screen_fraction(sphere.radius, distance, fov_y);
            state.lod = lod::select(state.lod, mesh.levels, fraction);
            if state.desc.skinned {
                skinned.push((out.main.len(), distance));
            }
            out.main.push(Draw {
                instance: h,
                lod: state.lod,
                bind_pose: false,
            });
        }
        if skinned.len() > MAX_SKINNED {
            let n = skinned.len();
            skinned.sort_by(|&a, &b| by(b, a));
            for &(i, _) in &skinned[..n - MAX_SKINNED] {
                out.main[i].bind_pose = true;
            }
            out.stats.bind_pose = u32::try_from(n - MAX_SKINNED).unwrap_or(u32::MAX);
            self.latches.skinned.hit(&mut out.warnings, || {
                format!(
                    "{n} skinned instances drawn; the {} farthest are drawn in their bind pose",
                    n - MAX_SKINNED
                )
            });
        }
        out.stats.main_view_draws = u32::try_from(out.main.len()).unwrap_or(u32::MAX);
    }

    /// Lights in view, ranked by reach at the camera beyond the limit (ENG-REN-044).
    fn prepare_lights(&mut self, frustum: &Frustum, eye: Vec3, out: &mut Prepared) {
        let mut in_view: Vec<_> = self
            .lights
            .iter()
            .filter(|(_, l)| {
                frustum.intersects(Sphere {
                    center: l.position,
                    radius: l.range,
                })
            })
            .map(|(h, l)| (h, reach(l.intensity, l.position, eye)))
            .collect();
        if in_view.len() > MAX_LIGHTS_IN_VIEW {
            in_view.sort_by(|&a, &b| by(b, a));
            let left_out = in_view.split_off(MAX_LIGHTS_IN_VIEW);
            out.stats.lights_left_out = u32::try_from(left_out.len()).unwrap_or(u32::MAX);
            for (h, _) in left_out {
                let Some(light) = self.lights.get(h) else {
                    continue;
                };
                if !self.light_areas_warned.contains(&light.area) {
                    self.light_areas_warned.push(light.area.clone());
                    warn(
                        &mut out.warnings,
                        format!(
                            "more than {MAX_LIGHTS_IN_VIEW} local lights in view; lights of area `{}` are left out",
                            light.area
                        ),
                    );
                }
            }
        }
        out.lights = in_view.into_iter().map(|(h, _)| h).collect();
    }

    /// Decals in view: beyond the limit, run-time decals are removed earliest first, then
    /// placed decals farthest from the camera are left out (ENG-REN-046).
    fn prepare_decals(&mut self, frustum: &Frustum, eye: Vec3, out: &mut Prepared) {
        let mut runtime = Vec::new();
        let mut placed = Vec::new();
        for (h, d) in self.decals.iter() {
            let sphere = box_sphere(d.decal.position, d.decal.size);
            if !frustum.intersects(sphere) {
                continue;
            }
            match d.spawned {
                Some((order, _)) => runtime.push((h, order)),
                None => placed.push((h, sphere.center.distance(eye))),
            }
        }
        let mut excess = (runtime.len() + placed.len()).saturating_sub(MAX_DECALS_IN_VIEW);
        if excess > 0 {
            runtime.sort_by_key(|&(_, order)| order);
            let removed = excess.min(runtime.len());
            for (h, _) in runtime.drain(..removed) {
                self.decals.remove(h);
            }
            out.stats.decals_removed = u32::try_from(removed).unwrap_or(u32::MAX);
            excess -= removed;
        }
        if excess > 0 {
            placed.sort_by(|&a, &b| by(a, b));
            placed.truncate(placed.len() - excess);
            out.stats.decals_left_out = u32::try_from(excess).unwrap_or(u32::MAX);
            self.latches.decals.hit(&mut out.warnings, || {
                format!(
                    "more than {MAX_DECALS_IN_VIEW} decals in view; the {excess} farthest placed decals are left out"
                )
            });
        }
        out.decals = placed.into_iter().map(|(h, _)| h).collect();
        out.decals.extend(runtime.into_iter().map(|(h, _)| h));
    }

    /// Interior volumes in view: beyond the limit, the farthest are left out (ENG-REN-074).
    fn prepare_volumes(&mut self, frustum: &Frustum, eye: Vec3, out: &mut Prepared) {
        let mut in_view: Vec<_> = self
            .volumes
            .iter()
            .map(|(h, v)| (h, box_sphere(v.position, v.size)))
            .filter(|&(_, s)| frustum.intersects(s))
            .map(|(h, s)| (h, s.center.distance(eye)))
            .collect();
        if in_view.len() > MAX_VOLUMES_IN_VIEW {
            in_view.sort_by(|&a, &b| by(a, b));
            let n = in_view.len() - MAX_VOLUMES_IN_VIEW;
            in_view.truncate(MAX_VOLUMES_IN_VIEW);
            out.stats.volumes_left_out = u32::try_from(n).unwrap_or(u32::MAX);
            self.latches.volumes.hit(&mut out.warnings, || {
                format!(
                    "more than {MAX_VOLUMES_IN_VIEW} interior volumes in view; the {n} farthest are left out"
                )
            });
        }
        out.volumes = in_view.into_iter().map(|(h, _)| h).collect();
    }
}

#[cfg(test)]
mod tests;
