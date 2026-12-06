//! The `place` and `region` content kinds (ENG-WORLD, Place content kind): their schemas,
//! the checks the cooker and a development build run on them, and area bounds.

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_content::{
    ContentKind, Entry, Field, FieldType, KindError, KindRegistry, Schema, Value, ValueKind,
};
use mudwright_core::math::{EulerRot, Quat, Vec3};
use mudwright_ecs::Transform;

use crate::bounds::{Aabb, BOUND};
use crate::ids::placed_id;

/// The place kind's name.
pub const PLACE_KIND: &str = "place";
/// The region kind's name.
pub const REGION_KIND: &str = "region";
/// The load distance of an area that names none, in meters.
pub const DEFAULT_LOAD_DISTANCE: f32 = 300.0;
/// The view distance of a region that names none, in meters.
pub const DEFAULT_VIEW_DISTANCE: f32 = 250.0;

/// Derives a placed entity's persistent ID from its entry ID and name; tests replace it to
/// force collisions (ENG-ARCH-032).
pub type IdFn = Arc<dyn Fn(&str, &str) -> u64 + Send + Sync>;

/// What the cooker knows about assets and entries: the local bounding boxes of an asset and
/// of an entity defined by an entry, such as a character or item, where unknown ones count
/// as a point; which assets' files have a collision sub-asset; and those sub-assets as cooked.
pub trait BoundsSource: Send + Sync {
    /// An asset's local box, by logical path.
    fn asset(&self, path: &str) -> Option<Aabb>;
    /// The local box of an entity that an entry defines, by entry ID.
    fn entry(&self, id: &str) -> Option<Aabb>;
    /// Whether the file of the asset at `path` has a collision sub-asset, as every glTF file
    /// has (ENG-PHYS, Collision shapes).
    fn has_collision(&self, _path: &str) -> bool {
        false
    }
    /// The cooked collision sub-asset of the file of the asset at `path`, which the route
    /// graph is cooked from (ENG-PHYS, Route graph); `None` if the file has none.
    fn collision(&self, _path: &str) -> Option<Arc<mudwright_physics::CollisionAsset>> {
        None
    }
    /// The cooked mesh at `path`, whose skeleton, sockets, and parts characters' clip sets and
    /// starting items are checked against (ENG-ANIM, Worn items); `None` if unknown.
    fn mesh(&self, _path: &str) -> Option<Arc<mudwright_render::MeshData>> {
        None
    }
    /// The cooked clip at `path`, a sub-asset reference; `None` if unknown.
    fn clip(&self, _path: &str) -> Option<Arc<crate::animation::Clip>> {
        None
    }
}

/// A source that knows no boxes, so every item counts as its position.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoBounds;

impl BoundsSource for NoBounds {
    fn asset(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
}

fn transform_fields() -> Vec<Field> {
    vec![
        Field::required("position", FieldType::List(Box::new(FieldType::Float))),
        Field::optional("rotation", FieldType::List(Box::new(FieldType::Float))),
        Field::optional("scale", FieldType::Float),
    ]
}

fn place_schema() -> Schema {
    let mut scenery = transform_fields();
    scenery.extend([
        Field::optional("asset", FieldType::AssetPath),
        Field::optional("draw_distance", FieldType::Float),
        Field::optional("sound", FieldType::Table(crate::emitter::emitter_schema())),
        Field::optional("volume", FieldType::Table(crate::volume::volume_schema())),
    ]);
    let mut entity = transform_fields();
    entity.extend([
        Field::optional("parent", FieldType::Text),
        Field::optional("defines", FieldType::Text),
        Field::optional("items", crate::define::rows()),
        Field::optional("roles", FieldType::Map(Box::new(FieldType::Text))),
        Field::optional("components", FieldType::Components),
        Field::optional(
            "transition",
            FieldType::Table(Schema::new(vec![
                Field::required("region", FieldType::EntryRef(REGION_KIND.to_owned())),
                Field::required("target", FieldType::Text),
                Field::optional("prefetch_distance", FieldType::Float),
            ])),
        ),
    ]);
    Schema::new(vec![
        Field::required("region", FieldType::EntryRef(REGION_KIND.to_owned())),
        Field::optional("load_distance", FieldType::Float),
        Field::optional("always_loaded", FieldType::Bool),
        Field::optional("when", FieldType::Condition),
        Field::optional(
            "scenery",
            FieldType::List(Box::new(FieldType::Table(Schema::new(scenery)))),
        ),
        Field::optional("entities", FieldType::SubEntries(Schema::new(entity))),
    ])
}

fn number(v: &Value) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(i) => Some(i as f32),
        _ => None,
    }
}

pub(crate) fn vec3(v: &Value) -> Option<Vec3> {
    let ValueKind::Array(items) = &v.kind else {
        return None;
    };
    match items.as_slice() {
        [x, y, z] => Some(Vec3::new(number(x)?, number(y)?, number(z)?)),
        _ => None,
    }
}

/// An item's transform: `position`, `rotation` as degrees about Y, X, and Z, applied in
/// that order, and a uniform `scale`. All relative to the region's origin.
pub(crate) fn transform(item: &Value) -> Result<Transform, (usize, String)> {
    let at = |key: &str| item.get(key).map_or(item.span.start, |v| v.span.start);
    let position = item.get("position").and_then(vec3).ok_or_else(|| {
        (
            at("position"),
            "`position` is three numbers, `[x, y, z]`".to_owned(),
        )
    })?;
    let rotation = match item.get("rotation") {
        None => Quat::IDENTITY,
        Some(v) => {
            let r = vec3(v).ok_or_else(|| {
                (
                    v.span.start,
                    "`rotation` is three angles in degrees, `[x, y, z]`".to_owned(),
                )
            })?;
            Quat::from_euler(
                EulerRot::YXZ,
                r.y.to_radians(),
                r.x.to_radians(),
                r.z.to_radians(),
            )
        }
    };
    let scale = match item.get("scale") {
        None => 1.0,
        Some(v) => match number(v) {
            Some(s) if s > 0.0 => s,
            _ => return Err((v.span.start, "`scale` is a number above 0".to_owned())),
        },
    };
    Ok(Transform {
        translation: position,
        rotation,
        scale,
    })
}

fn list<'a>(entry: &'a Entry, field: &str) -> &'a [Value] {
    match entry.fields.get(field).map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

/// The bounds of an area: the union of its scenery's and entities' transformed boxes, or
/// `None` if it holds nothing (ENG-WORLD, Area model). Items whose transform is invalid
/// are skipped; the check reports them.
pub fn area_bounds(entry: &Entry, source: &dyn BoundsSource) -> Option<Aabb> {
    let mut out: Option<Aabb> = None;
    let mut add = |item: &Value, local: Option<Aabb>| {
        if let Ok(t) = transform(item) {
            let b = local.unwrap_or(Aabb::point(Vec3::ZERO)).transformed(&t);
            out = Some(out.map_or(b, |o| o.union(b)));
        }
    };
    for item in list(entry, "scenery") {
        add(
            item,
            item.get("asset")
                .and_then(Value::as_str)
                .and_then(|a| source.asset(a)),
        );
    }
    for item in list(entry, "entities") {
        add(
            item,
            item.get("defines")
                .and_then(Value::as_str)
                .and_then(|d| source.entry(d)),
        );
    }
    out
}

fn check_place(entry: &Entry, source: &dyn BoundsSource) -> Vec<(usize, String)> {
    let mut problems = Vec::new();
    let id_at = entry
        .fields
        .get("id")
        .map_or(entry.fields.span.start, |v| v.span.start);
    let names: Vec<&str> = list(entry, "entities")
        .iter()
        .filter_map(|e| e.get("id").and_then(Value::as_str))
        .collect();
    for (field, items) in [
        ("scenery", list(entry, "scenery")),
        ("entities", list(entry, "entities")),
    ] {
        for (i, item) in items.iter().enumerate() {
            let what = item
                .get("id")
                .and_then(Value::as_str)
                .map_or_else(|| format!("{field}[{i}]"), |n| format!("the entity `{n}`"));
            match transform(item) {
                Err(p) => problems.push(p),
                Ok(t) => {
                    let p = t.translation;
                    if let Some(axis) = [("x", p.x), ("y", p.y), ("z", p.z)]
                        .into_iter()
                        .find(|(_, v)| v.abs() > BOUND)
                    {
                        let at = item
                            .get("position")
                            .map_or(item.span.start, |v| v.span.start);
                        problems.push((
                            at,
                            format!(
                                "{what} is placed at {} = {} m, outside the region bound of ±{BOUND} m",
                                axis.0, axis.1
                            ),
                        ));
                    }
                }
            }
            if field == "entities"
                && let Some(trigger) = item
                    .get("components")
                    .and_then(|c| c.get(crate::trigger::TRIGGER_COMPONENT))
            {
                problems.extend(crate::trigger::check_trigger(&what, trigger));
            }
            let kinds: Vec<&Value> = ["asset", "sound", "volume"]
                .iter()
                .filter_map(|k| item.get(k))
                .collect();
            if let [_, second, ..] = kinds.as_slice() {
                problems.push((
                    second.span.start,
                    format!("{what} is a scenery item of more than one kind; it is one of an `asset`, a `sound`, or a `volume`"),
                ));
            }
            if let Some(sound) = item.get("sound") {
                problems.extend(crate::emitter::check_emitter(&what, sound));
            }
            if let Some(volume) = item.get("volume") {
                problems.extend(crate::volume::check_volume(&what, volume));
            }
            if field == "entities"
                && let Some(emitter) = item
                    .get("components")
                    .and_then(|c| c.get(crate::emitter::SOUND_EMITTER_COMPONENT))
            {
                problems.extend(crate::emitter::check_emitter(&what, emitter));
            }
            if field == "entities"
                && let Some(water) = item
                    .get("components")
                    .and_then(|c| c.get(crate::water::WATER_COMPONENT))
            {
                problems.extend(crate::water::check_water(&what, water));
            }
            if let Some(parent) = item.get("parent")
                && let Some(name) = parent.as_str()
            {
                let own = item.get("id").and_then(Value::as_str);
                if own == Some(name) || !names.contains(&name) {
                    problems.push((
                        parent.span.start,
                        format!("{what} names `{name}` as its parent, which isn't another entity of this place"),
                    ));
                }
            }
        }
    }
    let always = entry.fields.get("always_loaded").and_then(Value::as_bool) == Some(true);
    if let Some(d) = entry.fields.get("load_distance") {
        if always {
            problems.push((
                d.span.start,
                "an always-loaded area has no load distance".to_owned(),
            ));
        } else if !number(d).is_some_and(|d| d > 0.0) {
            problems.push((
                d.span.start,
                "`load_distance` is a distance above 0 m".to_owned(),
            ));
        }
    }
    if !always && area_bounds(entry, source).is_none() {
        problems.push((
            id_at,
            format!(
                "the place `{}` holds nothing, so it has no bounds; an empty place must be always-loaded",
                entry.id
            ),
        ));
    }
    problems
}

/// The `place` kind, whose bounds the source's boxes decide.
pub fn place_kind(source: Arc<dyn BoundsSource>) -> ContentKind {
    ContentKind {
        name: PLACE_KIND.to_owned(),
        schema: place_schema(),
        cook_version: 1,
        check: Some(Arc::new(move |entry| check_place(entry, source.as_ref()))),
    }
}

/// A region's view distance (ENG-WORLD-046).
pub fn view_distance(region: &Entry) -> f32 {
    region
        .fields
        .get("view_distance")
        .and_then(number)
        .unwrap_or(DEFAULT_VIEW_DISTANCE)
}

/// The `region` kind.
pub fn region_kind() -> ContentKind {
    ContentKind {
        name: REGION_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::optional("terrain", FieldType::AssetPath),
            Field::optional("view_distance", FieldType::Float),
            Field::optional("reverb", FieldType::Text),
        ]),
        cook_version: 1,
        check: Some(Arc::new(|entry| {
            let mut out = Vec::new();
            if let Some(v) = entry.fields.get("view_distance")
                && !number(v).is_some_and(|d| d > 0.0 && d <= BOUND)
            {
                out.push((
                    v.span.start,
                    format!(
                        "the region `{}` has a view distance that isn't above 0 m and at most {BOUND} m",
                        entry.id
                    ),
                ));
            }
            if let Some(v) = entry.fields.get("reverb") {
                out.extend(crate::volume::check_preset(
                    &format!("the region `{}`", entry.id),
                    v,
                ));
            }
            out
        })),
    }
}

/// Reports placed persistent IDs that collide across all place entries, naming both
/// entities on each (ENG-ARCH-032).
fn check_ids(entries: &[&Entry], derive: &IdFn) -> Vec<KindError> {
    let mut seen: BTreeMap<u64, (String, String, usize)> = BTreeMap::new();
    let mut out = Vec::new();
    for entry in entries {
        for item in list(entry, "entities") {
            let Some(name) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            let id = derive(&entry.id, name);
            let at = item.get("id").map_or(item.span.start, |v| v.span.start);
            match seen.get(&id) {
                Some((other_entry, other_name, other_at)) => {
                    let message = |a: &str, b: &str| {
                        format!(
                            "the placed entities `{a}` and `{b}` have the same persistent ID {id:#018x}; rename one"
                        )
                    };
                    let this = format!("{}#{name}", entry.id);
                    let that = format!("{other_entry}#{other_name}");
                    out.push(KindError {
                        id: entry.id.clone(),
                        at: Some(at),
                        message: message(&this, &that),
                        also: Vec::new(),
                        file: None,
                    });
                    out.push(KindError {
                        id: other_entry.clone(),
                        at: Some(*other_at),
                        message: message(&that, &this),
                        also: Vec::new(),
                        file: None,
                    });
                }
                None => {
                    seen.insert(id, (entry.id.clone(), name.to_owned(), at));
                }
            }
        }
    }
    out
}

/// Reports transition points whose target isn't a placed entity of a place in the target
/// region, written `<place>#<name>`.
fn check_transitions(entries: &[&Entry]) -> Vec<KindError> {
    let mut out = Vec::new();
    for entry in entries {
        for item in list(entry, "entities") {
            let Some(t) = item.get("transition") else {
                continue;
            };
            let region = t.get("region").and_then(Value::as_str).unwrap_or("");
            let target = t.get("target").and_then(Value::as_str).unwrap_or("");
            let found = target.split_once('#').is_some_and(|(place, name)| {
                entries.iter().any(|e| {
                    e.id == place
                        && e.fields.get("region").and_then(Value::as_str) == Some(region)
                        && list(e, "entities")
                            .iter()
                            .any(|i| i.get("id").and_then(Value::as_str) == Some(name))
                })
            });
            if !found {
                out.push(KindError {
                    id: entry.id.clone(),
                    at: Some(t.span.start),
                    message: format!(
                        "the transition targets `{target}`, which is no placed entity of a place in the region `{region}`"
                    ),
                    also: Vec::new(),
                    file: None,
                });
            }
        }
    }
    out
}

/// Registers the world layer's content kinds, with the collision check on placed IDs
/// derived by `derive`; the engine passes [`placed_id`] unless a test forces collisions.
pub fn register_world_kinds_with(
    kinds: &mut KindRegistry,
    source: Arc<dyn BoundsSource>,
    derive: IdFn,
) {
    kinds.register(region_kind());
    kinds.register(place_kind(Arc::clone(&source)));
    kinds.register(crate::music::music_track_kind());
    kinds.register(crate::music::ambience_bed_kind());
    kinds.register(crate::sound_event::sound_event_kind());
    kinds.register(crate::surface_sound::surface_sound_kind());
    let assets = Arc::clone(&source);
    kinds.register_check_kinds(Arc::new(move |entries| {
        crate::animation::check_skeletons(entries, assets.as_ref())
    }));
    kinds.register_check_kinds(Arc::new(move |entries| {
        crate::collision_use::check_collision_uses(entries, source.as_ref())
    }));
    kinds.register_component_logic(
        crate::trigger::TRIGGER_COMPONENT,
        crate::trigger::trigger_logic(),
    );
    kinds.register_component_logic(
        crate::emitter::SOUND_EMITTER_COMPONENT,
        crate::emitter::emitter_logic(),
    );
    kinds.register_check_across(
        PLACE_KIND,
        Arc::new(move |entries| check_ids(entries, &derive)),
    );
    kinds.register_check_across(PLACE_KIND, Arc::new(check_transitions));
    crate::dialogue::register_dialogue_kind(kinds);
    crate::quest::register_quest_kind(kinds);
}

/// Registers the world layer's content kinds.
pub fn register_world_kinds(kinds: &mut KindRegistry, source: Arc<dyn BoundsSource>) {
    register_world_kinds_with(kinds, source, Arc::new(placed_id));
}

#[cfg(test)]
mod tests;
