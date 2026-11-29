//! Frame preparation on the CPU: what each pass draws this frame. Culls against the view
//! frustum, the shadow views' volumes, and maximum draw distances, picks levels of detail and
//! shadowed lights, binds worn meshes to their wearers' skeletons, and applies the per-frame
//! limits of ENG-REN's Render API, Lighting, and Decals.

use std::cmp::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_core::math::{Affine3A, Vec3};

use crate::frame::{ParticleBatch, PreviewInstance, PreviewView, RibbonBatch};
use crate::lod;
use crate::scene::{
    Binding, DecalHandle, InstanceHandle, LightHandle, Scene, VolumeHandle, box_sphere,
};
use crate::settings::GraphicsSettings;
use crate::shadow::{Cascade, MAX_SHADOWED_LIGHTS, SHADOW_SWAP, ShadowedLight, cascade_slices};
use crate::skin::bind_worn;
use crate::sky::{SkyState, Weather};
use crate::terrain::TerrainBlocks;
use crate::view::{Frustum, Sphere};
use crate::warn::{error, warn};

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
/// The period in seconds after which vegetation's sway repeats and its clock wraps; its
/// oscillations complete whole cycles in it (`shaders/sway.wgsl`).
pub const WIND_PERIOD: f64 = 400.0;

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

/// One primitive of a mesh instance drawn in a pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Draw {
    /// The instance.
    pub instance: InstanceHandle,
    /// The primitive of its mesh.
    pub part: u16,
    /// Its level of detail, 0 being the full mesh.
    pub lod: u8,
    /// Drawn in its bind pose, without skinning (ENG-REN-078).
    pub bind_pose: bool,
}

/// A skinned instance that the skinning pass deforms this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkinnedInstance {
    /// The instance.
    pub instance: InstanceHandle,
    /// The instance whose skeleton and tick poses move it: itself, or a worn mesh's wearer.
    pub skeleton: InstanceHandle,
    /// For a worn mesh, the wearer's bone that each of its bones follows (ENG-REN-028).
    pub bones: Option<Arc<[u16]>>,
    /// The level of detail every pass draws it at, which the skinning pass deforms.
    pub lod: u8,
}

/// How a preview view draws one of its instances this frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewSkin {
    /// From its mesh's own vertices: a mesh without a skeleton, or a skinned mesh in its bind
    /// pose, as one without poses, or worn by one without poses, shows.
    Unskinned,
    /// Deformed by the skinning pass with the skeleton and tick poses of the view's instance at
    /// index `skeleton`: itself, or a worn mesh's wearer.
    Skinned {
        /// The index of the instance whose skeleton and poses move it.
        skeleton: usize,
        /// For a worn mesh, the wearer's bone that each of its bones follows (ENG-REN-028).
        bones: Option<Arc<[u16]>>,
    },
    /// A worn mesh not drawn: its wearer isn't another instance of the view with a skeleton, or
    /// lacks one of its bones (ENG-REN-047).
    Hidden,
}

/// Render's draw statistics for one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawStats {
    /// Primitive draws in the main view.
    pub main_view_draws: u32,
    /// Scenery clusters the main view culled as a whole.
    pub clusters_culled: u32,
    /// Primitive draws in shadow maps, cascades and local lights together.
    pub shadow_draws: u32,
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
    /// Primitives drawn in the main view, in the scene's order.
    pub main: Vec<Draw>,
    /// The directional light's cascades, near to far; none without a directional light.
    pub cascades: Vec<Cascade>,
    /// The terrain blocks the main view and the cascades draw.
    pub terrain: TerrainBlocks,
    /// The main-thread time the terrain's quadtree walk and culling took for them, which
    /// [`crate::RenderTimers::add_terrain_culling`] shows (ENG-TER, Budget).
    pub terrain_time: Duration,
    /// The shadowed local lights (ENG-REN-005).
    pub shadowed_lights: Vec<ShadowedLight>,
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
    /// How each preview view draws each of its instances, in their orders.
    pub preview_skins: Vec<Vec<PreviewSkin>>,
    /// Instances teleported this frame (ENG-REN-054).
    pub teleported: Vec<InstanceHandle>,
    /// The sky and directional light at the scene's time.
    pub sky: SkyState,
    /// The weather parameters.
    pub weather: Weather,
    /// The simulated seconds vegetation has swayed for, wrapped at [`WIND_PERIOD`], so a
    /// paused game's vegetation holds still.
    pub wind_seconds: f32,
    /// Skinned instances some pass draws skinned, in the scene's order.
    pub skinned: Vec<SkinnedInstance>,
    /// The frame's interpolation factor, which blends the skinned instances' tick poses.
    pub interpolation: f32,
    /// The frame's statistics.
    pub stats: DrawStats,
    /// The warnings this frame logged, in development builds.
    pub warnings: Vec<String>,
    /// The errors this frame logged, in every build.
    pub errors: Vec<String>,
}

/// The sphere of a mesh's bounds under a transform.
pub(crate) fn world_sphere(bounds: Sphere, t: &Affine3A) -> Sphere {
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

/// A count as a statistic.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Whether two spheres overlap.
fn overlaps(a: Sphere, b: Sphere) -> bool {
    a.center.distance(b.center) <= a.radius + b.radius
}

/// The frame's shadow views, with each shadowed light's range sphere.
struct ShadowViews {
    cascades: Vec<Cascade>,
    lights: Vec<(ShadowedLight, Sphere)>,
}

/// A mesh instance within its draw distance that some pass draws.
struct Candidate {
    instance: InstanceHandle,
    sphere: Sphere,
    distance: f32,
    lod: u8,
    parts: u16,
    hidden: Arc<[u16]>,
    skinned: bool,
    /// The instance whose skeleton moves it, and a worn mesh's bone map.
    skeleton: InstanceHandle,
    bones: Option<Arc<[u16]>>,
    /// In the main view's frustum.
    main: bool,
    /// Casting into some shadow view.
    casts: bool,
    bind_pose: bool,
}

impl Candidate {
    /// One draw per primitive that isn't hidden (ENG-REN-076).
    fn push_draws(&self, list: &mut Vec<Draw>) {
        for part in (0..self.parts).filter(|p| !self.hidden.contains(p)) {
            list.push(Draw {
                instance: self.instance,
                part,
                lod: self.lod,
                bind_pose: self.bind_pose,
            });
        }
    }
}

/// Orders by a float key, then by handle, so that ties resolve the same way every run.
fn by<K: Ord + Copy>(a: (K, f32), b: (K, f32)) -> Ordering {
    a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))
}

impl Scene {
    /// Advances vegetation's wind by the frame's simulated time.
    pub(crate) fn advance_wind(&mut self) {
        self.wind_seconds =
            (self.wind_seconds + f64::from(self.simulated_seconds.max(0.0))) % WIND_PERIOD;
    }

    /// Prepares the frame for a main view of this width-to-height ratio, and takes the
    /// frame's per-frame inputs.
    pub fn prepare(&mut self, aspect: f32, settings: &GraphicsSettings) -> Prepared {
        let frame = std::mem::take(&mut self.frame);
        self.advance_wind();
        let mut out = Prepared {
            particles: frame.particles,
            ribbons: frame.ribbons,
            previews: frame.previews,
            teleported: frame.teleported,
            warnings: frame.warnings,
            sky: self.sky.state(self.time),
            weather: self.weather,
            wind_seconds: self.wind_seconds as f32,
            interpolation: self.interpolation,
            ..Prepared::default()
        };
        out.stats.particle_batches_dropped = frame.particles_dropped;
        out.stats.ribbon_batches_dropped = frame.ribbons_dropped;

        let frustum = Frustum::new(&self.camera, aspect);
        let eye = self.camera.position;
        self.prepare_lights(&frustum, eye, &mut out);
        let mut shadows = ShadowViews {
            cascades: self.cascades(aspect, settings, &out.sky),
            lights: self.shadowed_lights(eye, settings.shadowed_local_lights, &out.lights),
        };
        self.bind_worn_meshes(&mut out);
        self.prepare_previews(&mut out);
        self.prepare_instances(&frustum, &mut shadows, settings, &mut out);
        out.cascades = shadows.cascades;
        let walk = Instant::now();
        out.terrain = self.prepare_terrain(aspect, &out.cascades);
        out.terrain_time = walk.elapsed();
        out.shadowed_lights = shadows.lights.into_iter().map(|(l, _)| l).collect();
        self.age_decals();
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

    /// Every pass's mesh draws: draw distance culling, the main view's frustum, the shadow
    /// views' own volumes, levels of detail, hidden parts, and the skinned instance limit over
    /// all passes.
    fn prepare_instances(
        &mut self,
        frustum: &Frustum,
        shadows: &mut ShadowViews,
        s: &GraphicsSettings,
        out: &mut Prepared,
    ) {
        let eye = self.camera.position;
        let fov_y = self.camera.fov_y;
        let mut clusters_culled = 0;
        for (_, c) in self.clusters.iter_mut() {
            c.in_view = frustum.intersects(c.sphere);
            clusters_culled += usize::from(!c.in_view);
        }
        out.stats.clusters_culled = count(clusters_culled);
        let mut candidates = Vec::new();
        for (h, state) in self.instances.iter_mut() {
            let Some(mesh) = self.meshes.get(state.desc.mesh) else {
                continue;
            };
            let bones = match (&state.desc.wears, &state.binding) {
                (None, _) => None,
                (Some(_), Binding::Bound(map)) => Some(Arc::clone(map)),
                // Not drawn until its bones match its wearer's (ENG-REN-047).
                (Some(_), Binding::Unchecked | Binding::Missing) => continue,
            };
            let sphere = world_sphere(mesh.bounds, &state.desc.transform);
            let distance = sphere.center.distance(eye);
            let max = max_draw_distance(
                sphere.radius,
                state.desc.max_draw_distance,
                s.draw_distance_scale(),
                self.view_distance,
            );
            if distance > max {
                continue;
            }
            let cluster_in_view = state
                .cluster
                .and_then(|c| self.clusters.get(c))
                .is_none_or(|c| c.in_view);
            let main = cluster_in_view && frustum.intersects(sphere);
            let casts = state.desc.casts_shadows
                && (shadows.cascades.iter().any(|c| c.reaches(sphere))
                    || shadows.lights.iter().any(|&(_, l)| overlaps(l, sphere)));
            if !main && !casts {
                continue;
            }
            let fraction = lod::screen_fraction(sphere.radius, distance, fov_y);
            state.lod = lod::select(state.lod, mesh.levels, fraction);
            candidates.push(Candidate {
                instance: h,
                sphere,
                distance,
                lod: state.lod,
                parts: mesh.parts.max(1),
                hidden: state.desc.hidden.clone(),
                skinned: state.desc.skinned,
                skeleton: state.desc.wears.unwrap_or(h),
                bones,
                main,
                casts,
                bind_pose: false,
            });
        }
        self.limit_skinned(&mut candidates, out);

        // What animation reads as in view: every candidate is drawn in the main view or a
        // shadow map, a worn mesh with its wearer, and what the preview views show.
        let mut drawn = std::mem::take(&mut self.drawn);
        drawn.clear();
        drawn.extend(candidates.iter().flat_map(|c| [c.instance, c.skeleton]));
        drawn.extend(
            out.previews
                .iter()
                .flat_map(|v| v.instances.iter().filter_map(|i| i.shows)),
        );
        drawn.sort_unstable();
        drawn.dedup();
        self.drawn = drawn;

        for c in &candidates {
            if c.skinned && !c.bind_pose {
                out.skinned.push(SkinnedInstance {
                    instance: c.instance,
                    skeleton: c.skeleton,
                    bones: c.bones.clone(),
                    lod: c.lod,
                });
            }
            if c.main {
                c.push_draws(&mut out.main);
            }
            if !c.casts {
                continue;
            }
            for cascade in &mut shadows.cascades {
                if cascade.reaches(c.sphere) {
                    cascade.add_caster(c.sphere);
                    c.push_draws(&mut cascade.draws);
                }
            }
            for (light, range) in &mut shadows.lights {
                if overlaps(*range, c.sphere) {
                    c.push_draws(&mut light.draws);
                }
            }
        }
        out.stats.main_view_draws = count(out.main.len());
        let shadow_draws = shadows
            .cascades
            .iter()
            .map(|c| c.draws.len())
            .sum::<usize>()
            + shadows
                .lights
                .iter()
                .map(|(l, _)| l.draws.len())
                .sum::<usize>();
        out.stats.shadow_draws = count(shadow_draws);
    }

    /// Matches the bones of worn meshes not yet bound to their wearers' skeletons. A worn mesh
    /// with a bone its wearer lacks logs one error and isn't drawn (ENG-REN-047); one whose
    /// wearer or skeletons aren't known yet waits.
    fn bind_worn_meshes(&mut self, out: &mut Prepared) {
        let pending: Vec<_> = self
            .instances
            .iter()
            .filter(|(_, s)| matches!(s.binding, Binding::Unchecked))
            .filter_map(|(h, s)| Some((h, s.desc.mesh, s.desc.wears?)))
            .collect();
        for (h, mesh, wearer) in pending {
            let Some(wearer_mesh) = self.instances.get(wearer).map(|w| w.desc.mesh) else {
                continue;
            };
            let (Some(worn), Some(skeleton)) =
                (self.skeletons.get(&mesh), self.skeletons.get(&wearer_mesh))
            else {
                continue;
            };
            let binding = match bind_worn(worn, skeleton) {
                Ok(map) => Binding::Bound(map),
                Err(missing) => {
                    error(&mut out.errors, missing.to_string());
                    Binding::Missing
                }
            };
            if let Some(s) = self.instances.get_mut(h) {
                s.binding = binding;
            }
        }
    }

    /// Decides how each preview view draws each of its instances: a skinned mesh with tick
    /// poses, and a worn mesh whose wearer has them, are skinned; a worn mesh's bones are
    /// matched to its wearer's once per pair of meshes, and one with a missing bone logs one
    /// error and isn't drawn (ENG-REN-047).
    fn prepare_previews(&mut self, out: &mut Prepared) {
        let mut skins = Vec::with_capacity(out.previews.len());
        for view in &out.previews {
            let instances = &view.instances;
            let list = (0..instances.len())
                .map(|i| self.preview_skin(instances, i, &mut out.errors))
                .collect();
            skins.push(list);
        }
        out.preview_skins = skins;
    }

    /// How a preview view of `instances` draws its instance `i`.
    fn preview_skin(
        &mut self,
        instances: &[PreviewInstance],
        i: usize,
        errors: &mut Vec<String>,
    ) -> PreviewSkin {
        let posed = |i: usize| {
            instances
                .get(i)
                .is_some_and(|p| p.poses.is_some() && self.skeletons.contains_key(&p.mesh))
        };
        let Some(p) = instances.get(i) else {
            return PreviewSkin::Hidden;
        };
        let Some(w) = p.wears else {
            return if posed(i) {
                PreviewSkin::Skinned {
                    skeleton: i,
                    bones: None,
                }
            } else {
                PreviewSkin::Unskinned
            };
        };
        let Some(wearer) = instances.get(w).filter(|_| w != i) else {
            return PreviewSkin::Hidden;
        };
        let key = (p.mesh, wearer.mesh);
        let binding = match self.preview_bindings.get(&key) {
            Some(b) => b.clone(),
            None => {
                let (Some(worn), Some(skeleton)) = (
                    self.skeletons.get(&p.mesh),
                    self.skeletons.get(&wearer.mesh),
                ) else {
                    return PreviewSkin::Hidden;
                };
                let b = bind_worn(worn, skeleton)
                    .map_err(|missing| error(errors, missing.to_string()))
                    .ok();
                self.preview_bindings.insert(key, b.clone());
                b
            }
        };
        match binding {
            None => PreviewSkin::Hidden,
            Some(map) if posed(w) => PreviewSkin::Skinned {
                skeleton: w,
                bones: Some(map),
            },
            Some(_) => PreviewSkin::Unskinned,
        }
    }

    /// Beyond [`MAX_SKINNED`] skinned instances drawn in any pass, the farthest from the
    /// camera are drawn in their bind pose in every pass (ENG-REN-078). The preview views'
    /// skinned instances count first: at most 128, they are always skinned.
    fn limit_skinned(&mut self, candidates: &mut [Candidate], out: &mut Prepared) {
        let mut skinned: Vec<_> = candidates
            .iter()
            .enumerate()
            .filter(|(_, c)| c.skinned)
            .map(|(i, c)| (i, c.distance))
            .collect();
        let previews = out
            .preview_skins
            .iter()
            .flatten()
            .filter(|s| matches!(s, PreviewSkin::Skinned { .. }))
            .count();
        let n = skinned.len() + previews;
        if n <= MAX_SKINNED {
            return;
        }
        let over = (n - MAX_SKINNED).min(skinned.len());
        skinned.sort_by(|&a, &b| by(b, a));
        for &(i, _) in &skinned[..over] {
            candidates[i].bind_pose = true;
        }
        out.stats.bind_pose = count(over);
        self.latches.skinned.hit(&mut out.warnings, || {
            format!("{n} skinned instances drawn; the {over} farthest are drawn in their bind pose")
        });
    }

    /// The directional light's cascades, or none without a directional light.
    fn cascades(&self, aspect: f32, s: &GraphicsSettings, sky: &SkyState) -> Vec<Cascade> {
        let Some(light) = sky.light else {
            return Vec::new();
        };
        let n = s.shadow_cascades.clamp(1, 4);
        cascade_slices(n, self.camera.near, self.camera.far)
            .into_iter()
            .map(|slice| Cascade::new(&self.camera, aspect, slice, light.toward))
            .collect()
    }

    /// The shadowed local lights: of the marked lights in view, the N nearest to the camera,
    /// where a light that cast shadows last frame keeps them until another is nearer than
    /// [`SHADOW_SWAP`] of its distance (ENG-REN-005).
    fn shadowed_lights(
        &mut self,
        eye: Vec3,
        n: u8,
        lights: &[LightHandle],
    ) -> Vec<(ShadowedLight, Sphere)> {
        let mut marked: Vec<_> = lights
            .iter()
            .filter_map(|&h| {
                let l = self.lights.get(h).filter(|l| l.casts_shadows)?;
                let d = l.position.distance(eye);
                let key = if self.shadowed.contains(&h) {
                    d * SHADOW_SWAP
                } else {
                    d
                };
                Some((h, key))
            })
            .collect();
        marked.sort_by(|&a, &b| by(a, b));
        marked.truncate(usize::from(n.min(MAX_SHADOWED_LIGHTS)));
        self.shadowed = marked.iter().map(|&(h, _)| h).collect();
        marked
            .into_iter()
            .filter_map(|(h, _)| {
                let l = self.lights.get(h)?;
                let range = Sphere {
                    center: l.position,
                    radius: l.range,
                };
                Some((
                    ShadowedLight {
                        light: h,
                        draws: Vec::new(),
                    },
                    range,
                ))
            })
            .collect()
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

    /// Ages the run-time decals by the frame's simulated time and removes those that have
    /// faded out (ENG-REN-036).
    fn age_decals(&mut self) {
        let seconds = self.simulated_seconds.max(0.0);
        let mut faded = Vec::new();
        for (h, d) in self.decals.iter_mut() {
            if let Some(s) = &mut d.spawned {
                if s.new {
                    s.new = false;
                } else {
                    s.age += seconds;
                }
                if s.age >= s.fade_out {
                    faded.push(h);
                }
            }
        }
        for h in faded {
            self.decals.remove(h);
        }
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
                Some(s) => runtime.push((h, s.order)),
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
