//! Scenery blocks in the retained scene (ENG-REN, Render API, Culling and level of detail).
//!
//! The world layer hands render all scenery of one area as one [`SceneryBlock`], created and
//! removed in one call each: its meshes, grouped into spatial clusters of up to
//! [`MAX_CLUSTER_OBJECTS`] objects, and its lights, decals, and interior volumes (ADR-0018).
//! The world layer groups the meshes with [`split_clusters`] when the area loads. The main view
//! culls a cluster whose bounding sphere lies outside the view frustum as a whole, and the
//! objects of the others one by one; shadow views cull every object against their own
//! volumes, since a caster outside the main view still casts into it (ENG-REN-041).

use std::sync::Arc;

use mudwright_core::Handle;
use mudwright_core::math::{Affine3A, Vec3};

use crate::material::MaterialHandle;
use crate::scene::{
    Decal, DecalHandle, InstanceHandle, InteriorVolume, LightHandle, LocalLight, MeshHandle,
    MeshInstance, Scene, VolumeHandle,
};
use crate::view::Sphere;

/// The most objects in one scenery cluster.
pub const MAX_CLUSTER_OBJECTS: usize = 64;

/// Kind marker of [`SceneryHandle`].
pub enum SceneryKind {}
/// A scenery block in the retained scene.
pub type SceneryHandle = Handle<SceneryKind>;

/// Kind marker of a cluster's handle.
pub(crate) enum ClusterKind {}
/// A scenery cluster in the retained scene.
pub(crate) type ClusterHandle = Handle<ClusterKind>;

/// A mesh placed as a scenery item. Scenery casts shadows and hides no parts.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneryObject {
    /// The mesh it draws.
    pub mesh: MeshHandle,
    /// Its world transform.
    pub transform: Affine3A,
    /// The item's own maximum draw distance in meters, instead of the default (ENG-REN-086).
    pub max_draw_distance: Option<f32>,
    /// The material of each primitive, as [`MeshInstance::materials`] holds them.
    pub materials: Arc<[MaterialHandle]>,
}

/// All scenery of one area.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneryBlock {
    /// The meshes, in clusters as [`split_clusters`] groups them. A cluster of more than
    /// [`MAX_CLUSTER_OBJECTS`] objects is split in order.
    pub clusters: Vec<Vec<SceneryObject>>,
    /// The lights: light items and the lights the meshes' sources define, already placed
    /// (ENG-REN-050).
    pub lights: Vec<LocalLight>,
    /// The decals.
    pub decals: Vec<Decal>,
    /// The interior volumes.
    pub volumes: Vec<InteriorVolume>,
}

/// Groups objects by their bounding spheres into spatial clusters of at most
/// [`MAX_CLUSTER_OBJECTS`], as indices into `spheres`. Splits at the median along the axis in
/// which the centers spread most, until every group fits; the same input gives the same
/// clusters.
pub fn split_clusters(spheres: &[Sphere]) -> Vec<Vec<u32>> {
    let mut all: Vec<u32> = (0..spheres.len())
        .filter_map(|i| u32::try_from(i).ok())
        .collect();
    let mut out = Vec::new();
    if !all.is_empty() {
        split(spheres, &mut all, &mut out);
    }
    out
}

fn split(spheres: &[Sphere], group: &mut [u32], out: &mut Vec<Vec<u32>>) {
    if group.len() <= MAX_CLUSTER_OBJECTS {
        let mut cluster = group.to_vec();
        cluster.sort_unstable();
        out.push(cluster);
        return;
    }
    let center = |i: u32| spheres[i as usize].center;
    let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for &i in group.iter() {
        min = min.min(center(i));
        max = max.max(center(i));
    }
    let extent = max - min;
    let axis = if extent.x >= extent.y && extent.x >= extent.z {
        0
    } else if extent.y >= extent.z {
        1
    } else {
        2
    };
    group.sort_unstable_by(|&a, &b| center(a)[axis].total_cmp(&center(b)[axis]).then(a.cmp(&b)));
    let (low, high) = group.split_at_mut(group.len() / 2);
    split(spheres, low, out);
    split(spheres, high, out);
}

/// A scenery cluster: the sphere around its objects.
pub(crate) struct ClusterState {
    pub(crate) sphere: Sphere,
    /// Whether the main view's frustum intersects the sphere, set by each frame's preparation.
    pub(crate) in_view: bool,
}

/// What a scenery block put into the retained scene.
pub(crate) struct BlockState {
    clusters: Vec<ClusterHandle>,
    instances: Vec<InstanceHandle>,
    lights: Vec<LightHandle>,
    decals: Vec<DecalHandle>,
    volumes: Vec<VolumeHandle>,
}

/// The smallest sphere found around `spheres` by growing the first one; an empty list gives a
/// point at the origin.
fn enclosing(spheres: &[Sphere]) -> Sphere {
    let mut out = spheres.first().copied().unwrap_or(Sphere {
        center: Vec3::ZERO,
        radius: 0.0,
    });
    for s in spheres.iter().skip(1) {
        let d = s.center.distance(out.center);
        if d + s.radius <= out.radius {
            continue;
        }
        if d + out.radius <= s.radius {
            out = *s;
            continue;
        }
        let radius = (d + out.radius + s.radius) * 0.5;
        let toward = (s.center - out.center) / d;
        out = Sphere {
            center: out.center + toward * (radius - out.radius),
            radius,
        };
    }
    out
}

impl Scene {
    /// Adds an area's scenery block: from the next frame on its meshes are drawn and its
    /// lights, decals, and interior volumes take effect (ENG-REN-051). Register the block's
    /// meshes first: a cluster with a mesh render doesn't know is never culled as a whole.
    pub fn add_scenery(&mut self, block: SceneryBlock) -> SceneryHandle {
        let mut state = BlockState {
            clusters: Vec::new(),
            instances: Vec::new(),
            lights: Vec::new(),
            decals: Vec::new(),
            volumes: Vec::new(),
        };
        for objects in &block.clusters {
            for chunk in objects.chunks(MAX_CLUSTER_OBJECTS) {
                let mut spheres = Vec::with_capacity(chunk.len());
                let mut unknown = false;
                for o in chunk {
                    match self.meshes.get(o.mesh) {
                        Some(m) => {
                            spheres.push(crate::prepare::world_sphere(m.bounds, &o.transform))
                        }
                        None => unknown = true,
                    }
                }
                let mut sphere = enclosing(&spheres);
                if unknown {
                    sphere.radius = f32::INFINITY;
                }
                let cluster = self.clusters.insert(ClusterState {
                    sphere,
                    in_view: true,
                });
                state.clusters.push(cluster);
                for o in chunk {
                    let h = self.insert_instance(
                        MeshInstance {
                            mesh: o.mesh,
                            transform: o.transform,
                            max_draw_distance: o.max_draw_distance,
                            casts_shadows: true,
                            skinned: false,
                            wears: None,
                            hidden: Arc::from([]),
                            materials: Arc::clone(&o.materials),
                        },
                        Some(cluster),
                    );
                    state.instances.push(h);
                }
            }
        }
        state.lights = block
            .lights
            .into_iter()
            .map(|l| self.add_light(l))
            .collect();
        state.decals = block
            .decals
            .into_iter()
            .map(|d| self.add_decal(d))
            .collect();
        state.volumes = block
            .volumes
            .into_iter()
            .map(|v| self.add_volume(v))
            .collect();
        self.scenery.insert(state)
    }

    /// Removes a scenery block with everything it added: from the next frame on none of it is
    /// drawn or takes effect (ENG-REN-051). False for a stale handle.
    pub fn remove_scenery(&mut self, h: SceneryHandle) -> bool {
        let Some(state) = self.scenery.remove(h) else {
            return false;
        };
        for i in state.instances {
            self.instances.remove(i);
        }
        for c in state.clusters {
            self.clusters.remove(c);
        }
        for l in state.lights {
            self.remove_light(l);
        }
        for d in state.decals {
            self.remove_decal(d);
        }
        for v in state.volumes {
            self.remove_volume(v);
        }
        true
    }

    /// Whether a scenery block is in the scene.
    pub fn has_scenery(&self, h: SceneryHandle) -> bool {
        self.scenery.get(h).is_some()
    }
}

#[cfg(test)]
mod tests;
