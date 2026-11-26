//! The cooker's check of how content uses collision assets (ENG-PHYS, Collision shapes): a
//! loose object, a trigger, and a water body need shapes with an inside, so a collision asset
//! with a triangle mesh among its authored shapes is invalid content for each of them
//! (ENG-PHYS-041, ENG-PHYS-065).

use std::collections::BTreeMap;

use mudwright_content::{Entry, KindError, Value, ValueKind};

use crate::define::{ITEM_KIND, MESH_FIELDS};
use crate::place::{BoundsSource, PLACE_KIND};
use crate::trigger::TRIGGER_COMPONENT;
use crate::water::WATER_COMPONENT;

/// The component that makes an entity other than an item a loose object.
const DYNAMIC_BODY: &str = "dynamic_body";

/// The file of the asset at `path`, whose collision sub-asset it has.
fn file_of(path: &str) -> &str {
    path.split_once('#').map_or(path, |(file, _)| file)
}

/// Whether the collision asset of the file of `path`, as the source knows it, can't give a
/// shape with an inside. An asset the source doesn't know isn't reported.
fn without_inside(source: &dyn BoundsSource, path: &str) -> bool {
    source
        .collision(path)
        .is_some_and(|c| c.volume_parts().is_none())
}

fn error(entry: &Entry, at: usize, message: String) -> (String, KindError) {
    (
        entry.kind.clone(),
        KindError {
            id: entry.id.clone(),
            at: Some(at),
            message,
            also: Vec::new(),
            file: None,
        },
    )
}

/// The trigger and water components in `components` whose `asset` shape has no inside.
fn volumes(
    entry: &Entry,
    owner: &str,
    components: &Value,
    source: &dyn BoundsSource,
) -> Vec<(String, KindError)> {
    let mut out = Vec::new();
    for (component, what) in [
        (TRIGGER_COMPONENT, "trigger"),
        (WATER_COMPONENT, "water body"),
    ] {
        let Some(table) = components.get(component) else {
            continue;
        };
        if table.get("shape").and_then(Value::as_str) != Some("asset") {
            continue;
        }
        let Some(asset) = table.get("asset") else {
            continue;
        };
        let Some(path) = asset.as_str() else { continue };
        if without_inside(source, path) {
            out.push(error(
                entry,
                asset.span.start,
                format!(
                    "{owner} is a {what} whose shape is the collision of `{}`, which holds a triangle mesh (`UTM_`); a {what} needs convex hulls (`UCX_`) or primitives, since a triangle mesh has no inside",
                    file_of(path)
                ),
            ));
        }
    }
    out
}

/// The report of a loose object, `owner`, whose mesh at `path` has a triangle mesh in its
/// file's collision.
fn loose_message(owner: &str, path: &str) -> String {
    format!(
        "{owner} is a loose object, but the collision of `{}` holds a triangle mesh (`UTM_`), which a dynamic body can't use; give the file convex hulls (`UCX_`) or primitives",
        file_of(path)
    )
}

fn entities(entry: &Entry) -> &[Value] {
    match entry.fields.get("entities").map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

/// Reports, naming the entry and the file: each trigger or water body whose shape is a
/// collision asset with no inside, and each loose object whose mesh's file has a triangle
/// mesh in its collision. A loose object is an item entry, or an entity whose definition or
/// placement gives it a dynamic body.
pub(crate) fn check_collision_uses(
    entries: &[&Entry],
    source: &dyn BoundsSource,
) -> Vec<(String, KindError)> {
    // Each defining entry with a mesh: the mesh's field, and whether its entities are loose.
    let mut meshes: BTreeMap<&str, (&Value, bool)> = BTreeMap::new();
    let mut out = Vec::new();
    for &entry in entries {
        let components = entry.fields.get("components");
        if let Some(c) = components {
            let owner = format!("the {} `{}`", entry.kind, entry.id);
            out.extend(volumes(entry, &owner, c, source));
        }
        let Some(mesh) = MESH_FIELDS
            .iter()
            .find(|(kind, _)| *kind == entry.kind)
            .and_then(|(_, field)| entry.fields.get(field))
        else {
            continue;
        };
        let loose =
            entry.kind == ITEM_KIND || components.is_some_and(|c| c.get(DYNAMIC_BODY).is_some());
        meshes.entry(entry.id.as_str()).or_insert((mesh, loose));
        if let Some(path) = mesh.as_str()
            && loose
            && without_inside(source, path)
        {
            let owner = format!("the {} `{}`", entry.kind, entry.id);
            out.push(error(entry, mesh.span.start, loose_message(&owner, path)));
        }
    }
    for &place in entries.iter().filter(|e| e.kind == PLACE_KIND) {
        for item in entities(place) {
            let name = item.get("id").and_then(Value::as_str).unwrap_or("");
            let owner = format!("the entity `{}#{name}`", place.id);
            let Some(components) = item.get("components") else {
                continue;
            };
            out.extend(volumes(place, &owner, components, source));
            // A placement that makes a defined entity loose; one loose by definition is
            // reported with its definition.
            let Some(body) = components.get(DYNAMIC_BODY) else {
                continue;
            };
            let defined = item
                .get("defines")
                .and_then(Value::as_str)
                .and_then(|d| meshes.get(d));
            if let Some((mesh, false)) = defined
                && let Some(path) = mesh.as_str()
                && without_inside(source, path)
            {
                out.push(error(place, body.span.start, loose_message(&owner, path)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
