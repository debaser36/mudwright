//! Water bodies in the world layer (ENG-PHYS, Water and swimming): the water component that
//! makes a placed entity one, its check in content, the shapes it gives the body, and the
//! bodies Sync in keeps for water entities.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_assets::AssetId;
use mudwright_content::{Value, ValueKind};
use mudwright_core::math::Vec3;
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::{BodyId, CollisionAsset, Owner, PhysicsWorld, Pose, Shape, WaterDesc};

use crate::physics::{CollisionLoads, VolumeShape, volume_asset};
use crate::stream::Persistent;

/// The water component's registered name.
pub const WATER_COMPONENT: &str = "water";

serial_struct! {
    /// A water body (ENG-PHYS, Water and swimming): its shape, centred on the entity, and the
    /// height of its surface in region space. `shape` is `box` (`size`, the full size) or
    /// `asset` (`asset`, a model whose file's collision asset gives the shape).
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct Water {
        pub shape: String,
        pub size: Vec3,
        pub asset: String,
        pub surface: f32,
    }
}

impl Water {
    /// Its shapes, in the entity's space: the box, or the volume parts of `collision`, the
    /// collision asset of its `asset`'s file. `None` if it has no valid shape.
    pub fn parts(&self, collision: Option<&CollisionAsset>) -> Option<Vec<(Pose, Shape)>> {
        match self.shape.as_str() {
            "box" if self.size.min_element() > 0.0 => Some(vec![(
                Pose::IDENTITY,
                Shape::Box {
                    half_extents: self.size * 0.5,
                },
            )]),
            "asset" => collision?.volume_parts(),
            _ => None,
        }
    }
}

/// Registers the water component.
pub(crate) fn register_water_components(world: &mut World) {
    world.register_serial::<Water>(WATER_COMPONENT);
}

fn number(v: &Value) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(n) => Some(n as f32),
        _ => None,
    }
}

/// The problem of an `asset` shape in a trigger or water component in content: it names no
/// model. Which collision that model's file has, the cooker checks across entries.
pub(crate) fn check_asset_shape(
    what: &str,
    component: &str,
    table: &Value,
) -> Vec<(usize, String)> {
    let named = table
        .get("asset")
        .and_then(Value::as_str)
        .is_some_and(|a| !a.is_empty());
    if named {
        return Vec::new();
    }
    let at = table
        .get("asset")
        .map_or(table.span.start, |v| v.span.start);
    vec![(
        at,
        format!(
            "{what}'s {component} of shape `asset` needs an `asset`: a model whose collision gives the shape"
        ),
    )]
}

/// The problems of a water component's shape and surface in content, each with its byte
/// offset.
pub(crate) fn check_water(what: &str, table: &Value) -> Vec<(usize, String)> {
    let at = |field: &str| table.get(field).map_or(table.span.start, |v| v.span.start);
    let mut out = Vec::new();
    match table.get("shape").and_then(Value::as_str) {
        Some("box") => {
            let size = match table.get("size").map(|v| &v.kind) {
                Some(ValueKind::Array(items)) if items.len() == 3 => {
                    items.iter().all(|i| number(i).is_some_and(|n| n > 0.0))
                }
                _ => false,
            };
            if !size {
                out.push((
                    at("size"),
                    format!("{what}'s box of water needs a `size` of three lengths above 0 m"),
                ));
            }
        }
        Some("asset") => out.extend(check_asset_shape(what, WATER_COMPONENT, table)),
        _ => out.push((
            at("shape"),
            format!("{what}'s water needs a `shape`: `box` or `asset`"),
        )),
    }
    if table.get("surface").and_then(number).is_none() {
        out.push((
            at("surface"),
            format!("{what}'s water needs a `surface`: the height of its surface in region space"),
        ));
    }
    out
}

/// A water entity's body, and the component and transform it was made from; no body if its
/// shape is invalid.
pub(crate) struct WaterState {
    water: Water,
    written: Transform,
    body: Option<BodyId>,
}

/// Whether a body made from `old` still fits `new`: the same shape. A changed surface alone
/// moves the surface.
fn same_shape(old: &Water, new: &Water) -> bool {
    old.shape == new.shape && old.size == new.size && old.asset == new.asset
}

/// Part of P1: gives each water entity its body once its shape is known, in persistent ID
/// order, and removes those of water entities that despawned. One whose transform code changed
/// is placed there, one whose surface changed gets the new surface, as an effect lowering it
/// does (ENG-PHYS, Water and swimming), and one whose shape or scale changed is made again.
/// One whose shape is the collision of a model that is still loading gets its body once it is
/// loaded; one with no valid shape has none, with one warning.
pub(crate) fn sync_waters(
    world: &World,
    physics: &mut PhysicsWorld,
    waters: &mut BTreeMap<Entity, WaterState>,
    loads: &CollisionLoads,
) {
    let mut wanted: Vec<(u64, Entity, Transform, Water)> = world
        .query::<(Entity, &Persistent, &Transform, &Water)>()
        .map(|(e, p, t, w)| (p.0, e, *t, w.clone()))
        .collect();
    wanted.sort_unstable_by_key(|(id, ..)| *id);
    let keep: BTreeSet<Entity> = wanted.iter().map(|(_, e, ..)| *e).collect();
    waters.retain(|e, s| {
        let kept = keep.contains(e);
        if !kept && let Some(body) = s.body {
            physics.remove_body(body);
        }
        kept
    });
    for (id, e, t, water) in wanted {
        if let Some(s) = waters.get_mut(&e)
            && same_shape(&s.water, &water)
            && s.written.scale == t.scale
        {
            if let Some(body) = s.body {
                if s.written != t {
                    physics.set_pose(body, pose_of(&t));
                }
                if s.water.surface != water.surface {
                    physics.set_water_surface(body, water.surface);
                }
            }
            s.water = water;
            s.written = t;
            continue;
        }
        if let Some(body) = waters.remove(&e).and_then(|s| s.body) {
            physics.remove_body(body);
        }
        let parts = match water.shape.as_str() {
            "asset" => loads.volume(&water.asset),
            _ => water
                .parts(None)
                .map_or(VolumeShape::Invalid, VolumeShape::Parts),
        };
        let body = match parts {
            VolumeShape::Loading => continue,
            VolumeShape::Invalid => {
                log::warn!("the water body {id:#x} has no valid shape; it holds no water");
                None
            }
            VolumeShape::Parts(parts) => {
                let desc = WaterDesc {
                    pose: pose_of(&t),
                    parts,
                    scale: t.scale,
                    surface: water.surface,
                    owner: Owner::Entity(e.to_bits()),
                };
                match physics.add_water(desc) {
                    Ok(body) => Some(body),
                    Err(err) => {
                        log::warn!("the water body {id:#x} holds no water: {err}");
                        None
                    }
                }
            }
        };
        waters.insert(
            e,
            WaterState {
                water,
                written: t,
                body,
            },
        );
    }
}

/// Removes the bodies of the water bodies whose shape is the collision asset `asset`, so the
/// next P1 makes them again from its hot-reloaded shape (ENG-PHYS, Hot reload).
pub(crate) fn reshape_waters(
    physics: &mut PhysicsWorld,
    waters: &mut BTreeMap<Entity, WaterState>,
    asset: AssetId,
) {
    waters.retain(|_, s| {
        let stale = s.water.shape == "asset" && volume_asset(&s.water.asset) == Some(asset);
        if stale && let Some(body) = s.body {
            physics.remove_body(body);
        }
        !stale
    });
}

impl WaterState {
    pub(crate) fn body(&self) -> Option<BodyId> {
        self.body
    }
}

fn pose_of(t: &Transform) -> Pose {
    Pose {
        position: t.translation,
        rotation: t.rotation,
    }
}

#[cfg(test)]
mod tests;
