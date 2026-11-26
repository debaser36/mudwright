//! Water bodies in the world layer (ENG-PHYS, Water and swimming): the water component that
//! makes a placed entity one, its check in content, and the shapes it gives the body.

use mudwright_content::{Value, ValueKind};
use mudwright_core::math::Vec3;
use mudwright_core::serial_struct;
use mudwright_ecs::World;
use mudwright_physics::{CollisionAsset, Pose, Shape};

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

#[cfg(test)]
mod tests;
