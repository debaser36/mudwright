//! Surface tags and the `surface_sound` content kind (ENG-AUD, Sounds from animation,
//! surfaces, and effects): the tag of what a query hit, and a table from surface tag to sound
//! event, with a default for untagged or unknown surfaces.

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_content::{ContentKind, Entry, Field, FieldType as T, Schema, Value, ValueKind};
use mudwright_ecs::{Entity, World};
use mudwright_physics::{Hit, Owner};
use mudwright_terrain::Terrain;

use crate::physics::{BodyCollision, Physics};
use crate::sound_event::SOUND_EVENT_KIND;

/// The surface sound kind's name.
pub const SURFACE_SOUND_KIND: &str = "surface_sound";
/// The surface tag of every hit on water.
pub const WATER_SURFACE: &str = "water";

/// The surface tag of a query hit in the world's physics: `water` for a water body, the
/// collision asset's tag for scenery and for an entity, the hit layer's `surface` field for
/// the terrain; `None` for a hit without one.
pub fn surface_tag(world: &World, hit: &Hit) -> Option<Arc<str>> {
    let physics = world.try_resource::<Physics>()?;
    if physics.world.water_surface(hit.body).is_some() {
        return Some(Arc::from(WATER_SURFACE));
    }
    match &hit.owner {
        Owner::Scenery { asset, .. } => physics.scenery.surface(*asset).cloned(),
        Owner::Terrain => physics
            .terrain_surfaces
            .get(usize::from(hit.terrain_layer?))?
            .clone(),
        Owner::Entity(bits) => world
            .get::<BodyCollision>(Entity::from_bits(*bits))?
            .surface
            .clone(),
    }
}

/// The `surface` field of each of a terrain's layers.
pub(crate) fn layer_surfaces(terrain: &Terrain) -> Arc<[Option<Arc<str>>]> {
    terrain
        .layers
        .iter()
        .map(|l| l.surface.as_deref().map(Arc::from))
        .collect()
}

/// The `surface_sound` kind; the cooker checks its sound events like any entry reference.
pub fn surface_sound_kind() -> ContentKind {
    let sound = || T::EntryRef(SOUND_EVENT_KIND.to_owned());
    ContentKind {
        name: SURFACE_SOUND_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::optional("surfaces", T::Map(Box::new(sound()))),
            Field::required("default", sound()),
        ]),
        cook_version: 1,
        check: None,
    }
}

/// A surface sound entry, compiled.
#[derive(Clone, Debug, PartialEq)]
pub struct SurfaceSound {
    /// The sound event of each surface tag.
    pub surfaces: BTreeMap<String, Arc<str>>,
    /// The sound event of an untagged or unknown surface.
    pub default: Arc<str>,
}

impl SurfaceSound {
    /// The surface sound of a validated entry.
    pub fn of_entry(entry: &Entry) -> Option<Self> {
        let fields = &entry.fields;
        let surfaces = match fields.get("surfaces").map(|v| &v.kind) {
            Some(ValueKind::Table(rows)) => rows
                .iter()
                .filter_map(|(tag, _, v)| Some((tag.clone(), Arc::from(v.as_str()?))))
                .collect(),
            _ => BTreeMap::new(),
        };
        Some(Self {
            surfaces,
            default: Arc::from(fields.get("default").and_then(Value::as_str)?),
        })
    }

    /// The surface sounds among validated entries, by entry ID.
    pub fn of_entries<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> BTreeMap<String, Self> {
        entries
            .into_iter()
            .filter(|e| e.kind == SURFACE_SOUND_KIND)
            .filter_map(|e| Some((e.id.clone(), Self::of_entry(e)?)))
            .collect()
    }

    /// The sound event for a surface tag: its row, or the default for no tag or one without a
    /// row.
    pub fn sound_for(&self, tag: Option<&str>) -> &Arc<str> {
        tag.and_then(|t| self.surfaces.get(t))
            .unwrap_or(&self.default)
    }
}
