//! Streaming: the load set of the active region, each area's load, spawn, and unload, and
//! the state of every persistent entity (ENG-WORLD, Load set; Spawning; Persistent
//! entities).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mudwright_assets::{AssetRef, Assets, KindId, LoadGroup, Priority};
use mudwright_content::{Checked, Value, ValueKind};
use mudwright_core::math::{EulerRot, Quat, Vec3};
use mudwright_core::serial::EntryRef;
use mudwright_core::{JobClass, WorkerPool};
use mudwright_ecs::{Entity, Transform, World};

use crate::area::{AreaInfo, AreaTable, Relation};
use crate::define::Definitions;
use crate::ids::placed_id;

/// The component of a spawned persistent entity: its persistent ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Persistent(pub u64);

/// Registers the world layer's components; call before the world's startup ends.
pub fn register_components(world: &mut World) {
    world.register_transient::<Persistent>("persistent");
    world.register_transient::<crate::models::ModelAsset>("model_asset");
    world.register_transient::<crate::models::MeshShape>("mesh_shape");
    crate::items::register_item_components(world);
    crate::equipment::register_equipment(world);
    crate::npc::register_npc_components(world);
    crate::physics::register_physics_components(world);
    crate::emitter::register_emitter_components(world);
    crate::animation::register_animation_components(world);
    crate::combat::register_combat_components(world);
    crate::timeskip::register_time_skip_event(world);
    world.register_serial::<crate::dialogue::TopicsTold>("topics_told");
    world.register_transient::<crate::dialogue::Barking>("barking");
    world.register_event::<crate::item_use::ItemUsed>("item_used");
}

/// Reads a place entry, as the job of an area's first loading stage does, on a worker.
pub trait PlaceReader: Send + Sync {
    /// The place entry with this ID, or why it can't be read.
    fn read(&self, id: &str) -> Result<Checked, String>;
}

impl PlaceReader for BTreeMap<String, Checked> {
    fn read(&self, id: &str) -> Result<Checked, String> {
        self.get(id)
            .cloned()
            .ok_or_else(|| format!("no place entry `{id}`"))
    }
}

/// The place entries, shared with the jobs that read them.
pub type Places = Arc<dyn PlaceReader>;

/// Each area's place entry, read and turned into its entities and scenery by a job, with the
/// load it belongs to.
type EntryResults = Rc<RefCell<HashMap<String, (u64, Result<ReadPlace, String>)>>>;

/// A place entry as a job reads it: its entities and its scenery.
type ReadPlace = (Vec<Placed>, Arc<[SceneryItem]>);

/// One scenery item of a place entry: a mesh, a sound emitter, or an interior volume at a
/// transform (ENG-WORLD, Place content kind).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SceneryItem {
    pub(crate) transform: Transform,
    /// The mesh it draws.
    pub(crate) asset: Option<AssetRef>,
    /// Its own maximum draw distance in meters.
    pub(crate) draw_distance: Option<f32>,
    /// The sound emitter it is (ENG-AUD, Ambience).
    pub(crate) sound: Option<crate::emitter::Emitter>,
    /// The interior volume it is (ENG-REN, Lighting; ENG-AUD, Reverb).
    pub(crate) volume: Option<crate::volume::Volume>,
}

/// The scenery items of a place entry, in their order. Items whose transform or asset is
/// invalid are skipped; the check reports them.
pub(crate) fn scenery_items(entry: &Checked) -> Arc<[SceneryItem]> {
    let Some(ValueKind::Array(items)) = entry.entry.fields.get("scenery").map(|v| &v.kind) else {
        return Arc::from([]);
    };
    items
        .iter()
        .filter_map(|item| {
            Some(SceneryItem {
                transform: crate::place::transform(item).ok()?,
                asset: match item.get("asset").and_then(Value::as_str) {
                    Some(path) => Some(AssetRef::parse(path).ok()?),
                    None => None,
                },
                draw_distance: item.get("draw_distance").map(number),
                sound: item
                    .get("sound")
                    .and_then(crate::emitter::Emitter::of_content),
                volume: item
                    .get("volume")
                    .and_then(crate::volume::Volume::of_content),
            })
        })
        .collect()
}

/// How much step-2 time spawning and unloading may take in one frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slice {
    /// Up to this long, as the step-2 slice table sets for Play and Paused.
    Budget(Duration),
    /// All of it at once, as in Hold and Loading.
    Unlimited,
}

/// An area's stage (ENG-WORLD, Spawning).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AreaStage {
    /// Its entry and assets are being read.
    Loading,
    /// Its entities are spawning in slices.
    Spawning,
    /// All of it is present.
    Loaded,
    /// Its entities are despawning in slices.
    Unloading,
    /// Its data or a no-placeholder asset failed.
    Failed,
}

/// A persistent entity's state (ENG-WORLD-024). Placed entities that appear in none are
/// pristine.
#[derive(Debug, Clone, PartialEq)]
pub enum EntityState {
    /// Spawned in the world.
    Live(Entity),
    /// Not in the world, with state that differs from content, or moved elsewhere: its
    /// transform, and the area that holds it.
    Stored {
        transform: Transform,
        holder: String,
    },
    /// In the destroyed record.
    Destroyed,
}

/// A stored entity's state besides its transform: its other serializable components, the
/// components content gives it that it lost, its persistent parent, and the entry it was
/// spawned from (ENG-SAVE, Changed state).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredExtra {
    /// Serializable components other than `transform`, by registered name.
    pub components: Vec<(String, mudwright_core::serial::Value)>,
    /// Components content gives the entity that it lost at run time.
    pub lost: Vec<String>,
    /// Its persistent parent.
    pub parent: Option<u64>,
    /// The entry it was spawned from, if any.
    pub entry: Option<mudwright_core::serial::EntryRef>,
    /// Its carrier, if another entity carries it.
    pub carrier: Option<u64>,
}

/// What a reference to a persistent entity resolves to (ENG-ARCH-017).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolved {
    /// Spawned, as this entity.
    Live(Entity),
    /// It exists, but its area isn't loaded.
    NotLoaded,
    /// Destroyed, or a spawned entity no longer in the area record.
    Gone,
    /// An ID that matches nothing: a placed ID missing from the placed-ID index, or a
    /// spawned ID the counter never issued (ENG-ARCH-031).
    Unknown,
}

/// One entity of a place entry, as spawning needs it.
#[derive(Debug, Clone)]
pub(crate) struct Placed {
    pub(crate) id: u64,
    pub(crate) transform: Transform,
    pub(crate) parent: Option<u64>,
    /// The defining entry its `defines` names.
    pub(crate) defines: Option<String>,
    /// Its inline components, sorted by registered name.
    pub(crate) components: Vec<(String, mudwright_core::serial::Value)>,
    /// Its starting stacks: its defining entry's rows, then its own.
    pub(crate) items: Vec<crate::items::StartingStack>,
    /// Its own `items` rows, and its `<place>#<name>`, to derive its stacks again when the
    /// definitions change.
    pub(crate) rows: Vec<crate::items::Row>,
    pub(crate) key: String,
    /// The compiled logic of its components, such as a trigger's.
    pub(crate) logic: Option<Arc<crate::trigger::EntityLogic>>,
}

/// A starting item as content gives it: its carrier, item entry, and count.
#[derive(Debug, Clone)]
pub(crate) struct Starting {
    pub(crate) carrier: u64,
    pub(crate) item: EntryRef,
    pub(crate) count: u32,
    /// A container item's own starting stacks.
    pub(crate) contents: Vec<u64>,
    /// The slot it starts equipped in.
    pub(crate) equipped: Option<String>,
}

pub(crate) struct Area {
    pub(crate) stage: AreaStage,
    group: Option<LoadGroup>,
    /// The place entry's entities, parents before children.
    pub(crate) placed: Vec<Placed>,
    /// The place entry's scenery; a reload replaces it.
    pub(crate) scenery: Arc<[SceneryItem]>,
    /// What still has to spawn, or to despawn, in order.
    pub(crate) queue: Vec<u64>,
    /// Its live entities, by persistent ID.
    pub(crate) live: Vec<u64>,
    /// Wanted again while unloading.
    again: bool,
    /// Whether this load is a retry once required, so a failure is a load failure.
    retry: bool,
    /// Stored entities moved here while it is loaded, spawning in the next step.
    pub(crate) arrivals: Vec<u64>,
    /// Whether its live entities' holders were re-checked before unloading.
    pub(crate) rechecked: bool,
    /// Why it failed, if it did.
    error: Option<String>,
    /// The load this is, so a late entry read of an earlier load is discarded.
    generation: u64,
    /// Whether its place entry has been read.
    read: bool,
}

fn number(v: &Value) -> f32 {
    match v.kind {
        ValueKind::Float(f) => f as f32,
        ValueKind::Int(i) => i as f32,
        _ => 0.0,
    }
}

fn vec3(v: Option<&Value>) -> Option<Vec3> {
    let ValueKind::Array(items) = &v?.kind else {
        return None;
    };
    match items.as_slice() {
        [x, y, z] => Some(Vec3::new(number(x), number(y), number(z))),
        _ => None,
    }
}

/// The entities of a place entry with their transforms, parents first.
pub(crate) fn placed_entities(entry: &Checked, defs: &Definitions) -> Vec<Placed> {
    let id = &entry.entry.id;
    let Some(ValueKind::Array(items)) = entry.entry.fields.get("entities").map(|v| &v.kind) else {
        return Vec::new();
    };
    let mut out: Vec<(Placed, usize)> = Vec::new();
    let mut depth_of: HashMap<String, Option<String>> = HashMap::new();
    for item in items {
        if let Some(name) = item.get("id").and_then(Value::as_str) {
            depth_of.insert(
                name.to_owned(),
                item.get("parent")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            );
        }
    }
    let depth = |name: &str| {
        let mut d = 0;
        let mut at = name.to_owned();
        while let Some(Some(p)) = depth_of.get(&at) {
            d += 1;
            at = p.clone();
            if d > depth_of.len() {
                break;
            }
        }
        d
    };
    for item in items {
        let Some(name) = item.get("id").and_then(Value::as_str) else {
            continue;
        };
        let r = vec3(item.get("rotation")).unwrap_or(Vec3::ZERO);
        let transform = Transform {
            translation: vec3(item.get("position")).unwrap_or(Vec3::ZERO),
            rotation: Quat::from_euler(
                EulerRot::YXZ,
                r.y.to_radians(),
                r.x.to_radians(),
                r.z.to_radians(),
            ),
            scale: item.get("scale").map_or(1.0, number),
        };
        let parent = item
            .get("parent")
            .and_then(Value::as_str)
            .map(|p| placed_id(id, p));
        out.push((
            Placed {
                id: placed_id(id, name),
                transform,
                parent,
                defines: item
                    .get("defines")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                components: item
                    .get("components")
                    .and_then(|t| defs.types().values(t).ok())
                    .unwrap_or_default(),
                items: Vec::new(),
                rows: crate::items::rows(item.get("items")),
                key: if item.get("defines").is_some() || item.get("items").is_some() {
                    format!("{id}#{name}")
                } else {
                    String::new()
                },
                logic: crate::trigger::EntityLogic::of_placed(entry, name),
            },
            depth(name),
        ));
    }
    out.sort_by_key(|(_, d)| *d);
    // Starting stacks, and the key they derive from, only for entities that can have them:
    // a defining entry's rows, or rows of their own.
    out.into_iter()
        .map(|(mut p, _)| {
            if !p.key.is_empty() {
                let mut rows: Vec<crate::items::Row> = p
                    .defines
                    .as_deref()
                    .map(|d| defs.items().rows_of(d).to_vec())
                    .unwrap_or_default();
                rows.extend(p.rows.iter().cloned());
                if !rows.is_empty() {
                    p.items = defs.items().stacks(&p.key, &rows);
                }
            }
            p
        })
        .collect()
}

/// The streaming state of the active region.
pub struct Streaming {
    pub(crate) table: AreaTable,
    active: BTreeSet<String>,
    pub(crate) areas: BTreeMap<String, Area>,
    pub(crate) states: crate::tracked::Tracked<EntityState>,
    pub(crate) entities: HashMap<u64, Entity>,
    pub(crate) focus: Vec3,
    load_failures: Vec<String>,
    /// Live entities the region holds, with no loaded area to go to.
    pub(crate) region_live: Vec<u64>,
    /// Live entities carried by another, with their carriers.
    pub(crate) carried: HashMap<u64, u64>,
    /// Each live entity's position at its last holder check.
    pub(crate) last_pos: HashMap<u64, Vec3>,
    /// The player's persistent ID.
    pub(crate) player: Option<u64>,
    /// Place entries read by jobs, by area, with the load they belong to.
    entry_results: EntryResults,
    generation: u64,
    /// Each area's entities as last read, for a reload while it isn't loaded.
    placed_cache: HashMap<String, Vec<Placed>>,
    /// Where each cached placed entity is: its area and its index there.
    placed_at: HashMap<u64, (String, usize)>,
    /// The state of stored entities besides their transforms.
    pub(crate) extras: crate::tracked::Tracked<StoredExtra>,
    known_placed: Option<BTreeSet<u64>>,
    counter: u64,
    /// The stored records as capture shares them, brought up to date from the changes
    /// since the last capture.
    pub(crate) cache: RefCell<StoredCache>,
    /// The definitions of the defining entries (ENG-ENT, Entity definitions).
    definitions: Arc<Definitions>,
    /// The defining entries of live entities spawned during play.
    pub(crate) spawned_entries: HashMap<u64, EntryRef>,
    /// The starting items of the place entries read so far, and of named entities.
    pub(crate) starting: HashMap<u64, Starting>,
    /// The carried index: each carrier's carried entities, except starting items still
    /// with the carrier content gives them (ENG-ENT, Entities that aren't loaded).
    pub(crate) carried_index: HashMap<u64, BTreeSet<u64>>,
    /// Counts that queued uses will remove from each stack (ENG-ENT, Item use).
    pub(crate) pending_use: HashMap<u64, u32>,
    /// Set while a plan's condition is evaluated, so position reads inside it give stored
    /// positions (ENG-SIM, Unloaded NPCs).
    pub(crate) in_plan: std::cell::Cell<bool>,
    /// The last NPC the rolling check derived.
    rolling_cursor: u64,
    derivations: u64,
    /// The active region's terrain (ENG-WORLD, Terrain).
    terrain: crate::terrain::RegionTerrain,
    /// Whether routines move no entity when it spawns, as in the edit-mode world.
    placed_positions: bool,
    column_focus: bool,
}

/// Most derivations the rolling check runs per tick.
pub const ROLLING_PER_TICK: usize = 5;
/// Most NPCs a time skip's slice moves or derives per tick (ENG-SIM, Time skip).
pub const SETTLE_PER_TICK: usize = 25;
/// How far past the view distance an unloaded NPC arrives, in meters.
pub const ARRIVAL_MARGIN: f32 = 10.0;

/// What capture keeps between captures: the stored records, the destroyed record, and the
/// placed-ID index, so a capture visits only what changed.
#[derive(Default)]
pub(crate) struct StoredCache {
    pub(crate) table: crate::tracked::Chunked<(crate::state::EntityRecord, crate::state::Held)>,
    pub(crate) destroyed: BTreeSet<u64>,
    pub(crate) placed: Option<Arc<BTreeMap<u64, String>>>,
}

impl Streaming {
    /// Streaming for a region's area table, with the areas whose conditions held at the last
    /// check active (ENG-WORLD, Conditional areas).
    pub fn new(table: AreaTable, active: BTreeSet<String>) -> Self {
        Self {
            table,
            active,
            areas: BTreeMap::new(),
            states: crate::tracked::Tracked::default(),
            entities: HashMap::new(),
            focus: Vec3::ZERO,
            load_failures: Vec::new(),
            region_live: Vec::new(),
            carried: HashMap::new(),
            last_pos: HashMap::new(),
            player: None,
            entry_results: Rc::default(),
            generation: 0,
            placed_cache: HashMap::new(),
            placed_at: HashMap::new(),
            extras: crate::tracked::Tracked::default(),
            known_placed: None,
            counter: u64::MAX,
            cache: RefCell::default(),
            definitions: Arc::default(),
            spawned_entries: HashMap::new(),
            starting: HashMap::new(),
            carried_index: HashMap::new(),
            pending_use: HashMap::new(),
            in_plan: std::cell::Cell::new(false),
            rolling_cursor: 0,
            derivations: 0,
            terrain: crate::terrain::RegionTerrain::default(),
            placed_positions: false,
            column_focus: false,
        }
    }

    /// Makes every entity spawn where its place entry puts it, whatever its routine says
    /// (ENG-EDIT, The edit-mode world). Set before the first load.
    pub fn set_placed_positions(&mut self, on: bool) {
        self.placed_positions = on;
    }

    /// The pristine starting stacks content gives a carrier directly: a placed carrier's
    /// rows, or a starting container item's own.
    pub(crate) fn starting_of(&self, carrier: u64) -> Vec<u64> {
        if let Some(st) = self.starting.get(&carrier) {
            return st.contents.clone();
        }
        self.content_placed(carrier)
            .map(|p| p.items.iter().map(|s| s.id).collect())
            .unwrap_or_default()
    }

    /// Records the starting items of the named-entity table's entities, so they are known
    /// before their place entries are read.
    fn note_named(&mut self) {
        let named: Vec<u64> = self
            .table
            .named
            .keys()
            .chain(self.table.sim.npcs.keys())
            .copied()
            .collect();
        let placed: Vec<Placed> = named
            .into_iter()
            .filter_map(|id| self.content_placed(id))
            .collect();
        self.note_starting(&placed);
    }

    /// Keeps an area's placed entities as last read, indexed by persistent ID, so content's
    /// view of a placed entity is one lookup. Returns the list it replaces.
    pub(crate) fn cache_placed(&mut self, area: &str, list: Vec<Placed>) -> Option<Vec<Placed>> {
        let old = self.placed_cache.remove(area);
        for p in old.iter().flatten() {
            self.placed_at.remove(&p.id);
        }
        for (i, p) in list.iter().enumerate() {
            self.placed_at.insert(p.id, (area.to_owned(), i));
        }
        self.placed_cache.insert(area.to_owned(), list);
        old
    }

    /// Records the starting items of placed entities just read.
    pub(crate) fn note_starting(&mut self, placed: &[Placed]) {
        for p in placed {
            let mut flat = Vec::new();
            for st in &p.items {
                st.flatten(p.id, &mut flat);
            }
            for (carrier, st) in flat {
                self.starting.insert(
                    st.id,
                    Starting {
                        carrier,
                        item: EntryRef {
                            kind: crate::define::ITEM_KIND.to_owned(),
                            id: st.item.clone(),
                        },
                        count: st.count,
                        contents: st.contents.iter().map(|c| c.id).collect(),
                        equipped: st.equipped.clone(),
                    },
                );
            }
        }
    }

    /// Gives a new entity what content gives it beyond its transform: its definition's
    /// components, its inline ones, and a starting item's count.
    pub(crate) fn apply_content(&self, world: &mut World, id: u64, e: Entity) {
        for (name, value) in self.content_values(id) {
            if name == "transform" {
                continue;
            }
            if let Err(err) = world.deserialize_component(e, &name, &value) {
                log::warn!("{id:#x}: {err}");
            }
        }
        if let Some(logic) = self.content_placed(id).and_then(|p| p.logic) {
            world.insert(e, crate::trigger::PlacedLogic(logic));
        }
        let entry = self.entry_of(id);
        // The mesh it draws, which the world layer's models attach once loaded.
        if let Some(mesh) = entry
            .as_ref()
            .and_then(|e| self.definitions.mesh_of(e))
            .and_then(|m| AssetRef::parse(m).ok())
        {
            world.insert(e, crate::models::ModelAsset(mesh));
        }
        // The looping visual effects its entry lists start with it (ENG-ANIM, Visual effects).
        if let Some(entry) = &entry {
            let effects = self.definitions.effects_of(entry);
            crate::animation::start_entity_effects(world, e, effects, |id| {
                self.definitions.visual_effect(id).cloned()
            });
        }
        // An item is a loose object while it has world presence (ENG-PHYS, Loose objects).
        if entry
            .as_ref()
            .is_some_and(|e| e.kind == crate::define::ITEM_KIND)
        {
            world.insert(e, crate::physics::LooseObject);
        }
        // An entity from a character entry, other than the player, is an NPC; a placed one
        // with a routine follows it.
        if self.player != Some(id) && entry.is_some_and(|e| e.kind == crate::define::CHARACTER_KIND)
        {
            world.insert(e, crate::npc::Npc);
            if self.table.sim.npcs.contains_key(&id) {
                world.insert(e, crate::npc::RoutineState::default());
            }
        }
    }

    /// Spawns a carrier's pristine starting items, carried by it, and what container items
    /// among them hold (ENG-ENT, Starting items). One that has changed spawns from its
    /// stored state with its carrier; one that left or was destroyed doesn't spawn.
    pub(crate) fn spawn_starting(
        &mut self,
        world: &mut World,
        carrier: u64,
        carrier_entity: Entity,
        stacks: &[crate::items::StartingStack],
    ) {
        for st in stacks {
            if self.states.contains_key(&st.id) || self.extras.contains_key(&st.id) {
                continue;
            }
            let e = world.spawn();
            world.insert(e, Persistent(st.id));
            world.insert(e, Transform::IDENTITY);
            self.apply_content(world, st.id, e);
            world.attach(e, carrier_entity);
            self.states.insert(st.id, EntityState::Live(e));
            self.entities.insert(st.id, e);
            self.carried.insert(st.id, carrier);
            self.spawn_starting(world, st.id, e, &st.contents);
        }
    }

    /// The carrier content gives a starting item.
    pub fn content_carrier(&self, id: u64) -> Option<u64> {
        self.starting.get(&id).map(|s| s.carrier)
    }

    /// Sets the definitions that spawning reads.
    pub fn set_definitions(&mut self, definitions: Arc<Definitions>) {
        self.definitions = definitions;
        self.note_named();
    }

    /// The definitions that spawning reads.
    pub fn definitions(&self) -> &Arc<Definitions> {
        &self.definitions
    }

    /// Spawns an entity from a defining entry during play, as [`spawn_at`] does, with its
    /// definition's components and its starting items (ENG-ENT-001, ENG-ENT, Starting
    /// items). `ids` issues fresh spawned IDs from the world state's counter: the entity's
    /// first, then one per starting stack. `None` if no such entry is defined.
    ///
    /// [`spawn_at`]: Self::spawn_at
    pub fn spawn_defined(
        &mut self,
        world: &mut World,
        ids: &mut dyn FnMut() -> u64,
        entry: &EntryRef,
        transform: Transform,
    ) -> Option<(u64, Entity)> {
        self.definitions.get(entry)?;
        let id = ids();
        let e = self.spawn_at(world, id, transform);
        self.spawned_entries.insert(id, entry.clone());
        self.apply_content(world, id, e);
        let rows = self.definitions.items().rows_of(&entry.id).to_vec();
        let stacks = self.definitions.items().stacks("", &rows);
        self.spawn_given(world, ids, id, e, &stacks);
        Some((id, e))
    }

    /// Gives a live entity spawned during play, such as the player, its defining entry: the
    /// entry's components and starting items, which take spawned IDs from the counter.
    pub fn define_spawned(&mut self, world: &mut World, id: u64, entry: &EntryRef) {
        let Some(&e) = self.entities.get(&id) else {
            return;
        };
        self.spawned_entries.insert(id, entry.clone());
        self.apply_content(world, id, e);
        let rows = self.definitions.items().rows_of(&entry.id).to_vec();
        let stacks = self.definitions.items().stacks("", &rows);
        let mut next = self.counter;
        let mut ids = || {
            let n = next;
            next += 1;
            n
        };
        self.spawn_given(world, &mut ids, id, e, &stacks);
        self.counter = next;
    }

    /// Spawns the starting stacks of a carrier spawned during play, each with a spawned ID
    /// and carried by it, so each has an area-record entry.
    fn spawn_given(
        &mut self,
        world: &mut World,
        ids: &mut dyn FnMut() -> u64,
        carrier: u64,
        carrier_entity: Entity,
        stacks: &[crate::items::StartingStack],
    ) {
        use mudwright_core::serial::Serial;
        for st in stacks {
            let id = ids();
            let e = world.spawn();
            world.insert(e, Persistent(id));
            world.insert(e, Transform::IDENTITY);
            self.spawned_entries.insert(
                id,
                EntryRef {
                    kind: crate::define::ITEM_KIND.to_owned(),
                    id: st.item.clone(),
                },
            );
            self.apply_content(world, id, e);
            if let Err(err) = world.deserialize_component(
                e,
                "stack",
                &crate::items::Stack { count: st.count }.to_value(),
            ) {
                log::warn!("{id:#x}: {err}");
            }
            // A row that starts equipped: no event, since content says so.
            if let Some(slot) = &st.equipped
                && let Err(err) = world.deserialize_component(
                    e,
                    "equipped",
                    &crate::equipment::Equipped { slot: slot.clone() }.to_value(),
                )
            {
                log::warn!("{id:#x}: {err}");
            }
            world.attach(e, carrier_entity);
            self.states.insert(id, EntityState::Live(e));
            self.entities.insert(id, e);
            self.carried.insert(id, carrier);
            self.index_carrier(id, Some(carrier));
            self.spawn_given(world, ids, id, e, &st.contents);
        }
    }

    /// The defining entry of an entity: a placed entity's `defines`, or the entry a spawned
    /// one came from.
    pub fn entry_of(&self, id: u64) -> Option<EntryRef> {
        if let Some(p) = self.content_placed(id) {
            return p
                .defines
                .as_deref()
                .and_then(|d| self.definitions.named(d))
                .map(|d| d.entry.clone());
        }
        if let Some(st) = self.starting.get(&id) {
            return Some(st.item.clone());
        }
        self.spawned_entries
            .get(&id)
            .cloned()
            .or_else(|| self.extras.get(&id).and_then(|x| x.entry.clone()))
    }

    /// The area table.
    pub fn table(&self) -> &AreaTable {
        &self.table
    }

    /// The focus of the last update.
    pub fn focus(&self) -> Vec3 {
        self.focus
    }

    /// An area's stage, or `None` if it is out of the load set.
    pub fn stage(&self, area: &str) -> Option<AreaStage> {
        self.areas.get(area).map(|a| a.stage)
    }

    /// Replaces the set of active areas, as a condition check does; the next update applies
    /// it.
    pub fn set_active(&mut self, active: BTreeSet<String>) {
        self.active = active;
    }

    pub(crate) fn activate(&mut self, area: &str) {
        self.active.insert(area.to_owned());
    }

    /// What capture and content's view of named entities keep from the area table, after it
    /// changed.
    pub(crate) fn table_changed(&mut self) {
        self.cache.get_mut().placed = None;
        self.note_named();
    }

    fn relation(&self, info: &AreaInfo, focus: Vec3) -> Relation {
        let focus = match (self.column_focus, info.bounds) {
            // The point of the vertical line through the focus nearest the area.
            (true, Some(b)) => Vec3::new(focus.x, focus.y.clamp(b.min.y, b.max.y), focus.z),
            _ => focus,
        };
        info.relation(focus, self.active.contains(&info.id))
    }

    /// Measures from the vertical line through the focus instead of the focus itself, so the
    /// load set and the surroundings the player needs are those at its horizontal position,
    /// whatever the ground's height there: a play test waits for them below the editor
    /// camera (ENG-EDIT, Play tests).
    pub fn set_column_focus(&mut self, on: bool) {
        self.column_focus = on;
    }

    /// Updates the load set from the focus: new areas are requested before old ones are
    /// released, so assets they share stay loaded (ENG-WORLD, Load set).
    pub fn update(
        &mut self,
        focus: Vec3,
        assets: &mut Assets,
        pool: &mut WorkerPool<Assets>,
        places: &Places,
    ) {
        self.focus = focus;
        let infos: Vec<AreaInfo> = self.table.areas.values().cloned().collect();
        // Requests first.
        for info in &infos {
            let relation = self.relation(info, focus);
            match self.areas.get_mut(&info.id) {
                None if relation != Relation::Unwanted => {
                    let area = self.start(info, assets, pool, places, false);
                    self.note_failure(&area, relation);
                    self.areas.insert(info.id.clone(), area);
                }
                Some(a) if a.stage == AreaStage::Unloading && relation != Relation::Unwanted => {
                    a.again = true;
                }
                Some(a)
                    if a.stage == AreaStage::Failed
                        && relation == Relation::Required
                        && !a.retry =>
                {
                    // A failed area loads again once required, reading its assets afresh.
                    let area = self.start(info, assets, pool, places, true);
                    self.note_failure(&area, relation);
                    self.areas.insert(info.id.clone(), area);
                }
                _ => {}
            }
        }
        // The region's terrain loads whole with the region and stays until it unloads.
        if let Some(failure) =
            self.terrain
                .request(&self.table.region, self.table.terrain.as_deref(), assets)
        {
            self.load_failures.push(failure);
        }
        // Then releases.
        for info in &infos {
            if !self.active.contains(&info.id) || info.past_margin(focus) {
                self.release(&info.id);
            }
        }
    }

    /// Takes an area out of the load set: it unloads, or, if nothing of it spawned yet, is
    /// dropped at once.
    fn release(&mut self, id: &str) {
        let Some(a) = self.areas.get_mut(id) else {
            return;
        };
        match a.stage {
            AreaStage::Loading | AreaStage::Failed => {
                // The group drops, and late results are discarded.
                self.areas.remove(id);
            }
            AreaStage::Spawning | AreaStage::Loaded => {
                a.stage = AreaStage::Unloading;
                a.queue = a.live.iter().rev().copied().collect();
                a.again = false;
                a.rechecked = false;
            }
            AreaStage::Unloading => a.again = false,
        }
    }

    /// A required area that failed at once, its entry unreadable, is a load failure.
    fn note_failure(&mut self, area: &Area, relation: Relation) {
        if area.stage == AreaStage::Failed
            && relation == Relation::Required
            && let Some(e) = &area.error
        {
            self.load_failures.push(e.clone());
        }
    }

    fn start(
        &mut self,
        info: &AreaInfo,
        assets: &mut Assets,
        pool: &mut WorkerPool<Assets>,
        places: &Places,
        retry: bool,
    ) -> Area {
        self.generation += 1;
        let generation = self.generation;
        let mut area = Area {
            stage: AreaStage::Loading,
            group: None,
            placed: Vec::new(),
            scenery: Arc::from([]),
            queue: Vec::new(),
            live: Vec::new(),
            again: false,
            retry,
            arrivals: Vec::new(),
            rechecked: false,
            error: None,
            generation,
            read: false,
        };
        let mut refs = Vec::new();
        for path in &info.assets {
            match AssetRef::parse(path) {
                Ok(r) => refs.push(r),
                Err(e) => {
                    let message = format!("the area `{}` failed to load: `{path}`: {e}", info.id);
                    log::error!("{message}");
                    area.stage = AreaStage::Failed;
                    area.error = Some(message);
                    return area;
                }
            }
        }
        // The assets of the stored entities this area holds from other areas, so they are
        // loaded before the area counts as loaded (ENG-WORLD-043).
        let mut extra: BTreeSet<String> = BTreeSet::new();
        for (id, state) in self.states.iter() {
            if let EntityState::Stored { holder, .. } = state
                && *holder == info.id
                && let Some(entry) = self.entry_of(*id)
            {
                extra.extend(self.definitions.assets_of(&entry).iter().cloned());
            }
        }
        for path in extra.into_iter().filter(|p| !info.assets.contains(p)) {
            if let Ok(r) = AssetRef::parse(&path) {
                refs.push(r);
            }
        }
        let (priority, class) = if retry {
            (Priority::Urgent, JobClass::Urgent)
        } else {
            (Priority::Background, JobClass::Background)
        };
        area.group = Some(LoadGroup::request(assets, &refs, priority));
        // Stage 1: a job reads the place entry; step 2 hands its result over.
        self.submit_read(info.id.clone(), generation, class, pool, places);
        area
    }

    fn submit_read(
        &self,
        id: String,
        generation: u64,
        class: JobClass,
        pool: &mut WorkerPool<Assets>,
        places: &Places,
    ) {
        let (reader, slot) = (places.clone(), self.entry_results.clone());
        let key = id.clone();
        let defs = self.definitions.clone();
        pool.submit(
            class,
            // The job parses the entities too, so the main thread only takes them over.
            move || {
                reader
                    .read(&id)
                    .map(|entry| (placed_entities(&entry, &defs), scenery_items(&entry)))
            },
            move |result, _: &mut Assets| {
                // A read that hot reload replaced may finish after its replacement.
                let mut slot = slot.borrow_mut();
                if slot.get(&key).is_none_or(|(g, _)| *g < generation) {
                    slot.insert(key, (generation, result));
                }
            },
        );
    }

    /// Submits the read of every area whose place entry is still being read once more, after
    /// hot reload changed what the reads go by; the earlier reads' results are discarded.
    pub fn reread(&mut self, pool: &mut WorkerPool<Assets>, places: &Places) {
        let unread: Vec<(String, bool)> = self
            .areas
            .iter()
            .filter(|(_, a)| a.stage == AreaStage::Loading && !a.read)
            .map(|(id, a)| (id.clone(), a.retry))
            .collect();
        for (id, retry) in unread {
            self.generation += 1;
            let generation = self.generation;
            if let Some(a) = self.areas.get_mut(&id) {
                a.generation = generation;
            }
            let class = if retry {
                JobClass::Urgent
            } else {
                JobClass::Background
            };
            self.submit_read(id, generation, class, pool, places);
        }
    }

    /// Raises the groups of the areas the player waits for, and the terrain, as entering Hold
    /// does.
    pub fn raise_required(&mut self, assets: &mut Assets) {
        self.terrain.raise(assets);
        for info in self.table.areas.values() {
            if self.relation(info, self.focus) == Relation::Required
                && let Some(group) = self.areas.get(&info.id).and_then(|a| a.group.as_ref())
            {
                group.raise(assets, Priority::Urgent);
            }
        }
    }

    /// Whether every required area and the region's terrain are loaded: the surroundings the
    /// player needs (ENG-WORLD, Surroundings the player needs).
    pub fn surroundings_loaded(&self) -> bool {
        self.surroundings_loaded_at(self.focus)
    }

    /// The same, measured from where the focus is now: the Hold check runs every tick and
    /// doesn't wait for the next load-set update (ENG-WORLD, Surroundings the player needs).
    pub fn surroundings_loaded_at(&self, focus: Vec3) -> bool {
        let terrain = self.table.terrain.is_none()
            || self.terrain_stage() == Some(crate::terrain::TerrainStage::Loaded);
        terrain
            && self.table.areas.values().all(|info| {
                self.relation(info, focus) != Relation::Required
                    || self.stage(&info.id) == Some(AreaStage::Loaded)
            })
    }

    /// Previews a terrain stroke on the region's loaded terrain, in collision and drawing at
    /// once, until a re-cook that includes it replaces the terrain (ENG-EDIT, Terrain sculpt
    /// and paint). False if no terrain is loaded.
    #[cfg(feature = "editor")]
    pub fn preview_terrain(
        &mut self,
        world: &mut World,
        patch: mudwright_terrain::HeightPatch,
    ) -> bool {
        self.terrain.preview(world, patch)
    }

    /// Previews a hole stroke on the region's loaded terrain, in collision and drawing at
    /// once, until a re-cook that includes it replaces the terrain (ENG-EDIT, Terrain sculpt
    /// and paint). False if no terrain is loaded.
    #[cfg(feature = "editor")]
    pub fn preview_terrain_holes(
        &mut self,
        world: &mut World,
        patch: mudwright_terrain::HolePatch,
    ) -> bool {
        self.terrain.preview_holes(world, patch)
    }

    /// Previews a paint stroke on the region's loaded terrain, in drawing at once, until a
    /// re-cook that includes it replaces the terrain (ENG-EDIT, Terrain sculpt and paint).
    /// False if no terrain is loaded.
    #[cfg(feature = "editor")]
    pub fn preview_terrain_weights(
        &mut self,
        world: &mut World,
        patch: mudwright_terrain::WeightPatch,
    ) -> bool {
        self.terrain.preview_weights(world, patch)
    }

    /// The version of the region's terrain in use, once it is loaded: its grid is released,
    /// but its size, spacing, origin, and height range stay.
    #[cfg(feature = "editor")]
    pub fn loaded_terrain(&self) -> Option<Arc<mudwright_terrain::Terrain>> {
        self.terrain.in_use()
    }

    /// The region's terrain stage, or `None` before the first load-set update requests it and
    /// for a region without terrain.
    pub fn terrain_stage(&self) -> Option<crate::terrain::TerrainStage> {
        self.terrain.held().map(|(_, stage)| stage)
    }

    /// The region's terrain asset while it is held.
    pub fn terrain_asset(&self) -> Option<mudwright_assets::AssetId> {
        self.terrain.held().map(|(id, _)| id)
    }

    /// The height field of the held terrain, once physics holds it: the ground particles
    /// are removed below (ENG-ANIM, Visual effects), since the terrain's grid is released.
    pub(crate) fn ground_field(&self) -> Option<&mudwright_physics::TerrainField> {
        self.terrain.field()
    }

    /// What render draws of the held terrain, once its asset is loaded.
    pub(crate) fn terrain_ready(&self) -> Option<crate::terrain::ShownTerrain> {
        self.terrain.ready()
    }

    /// The jobs of the last height field build of the region's terrain, in the order they
    /// finished: a per-job log (ENG-TER-034).
    pub fn terrain_jobs(&self) -> &[crate::terrain::TerrainJob] {
        self.terrain.jobs()
    }

    /// Frame step 2's terrain work, after [`Self::step`]: builds the physics height field of
    /// the region's loaded terrain with jobs on `pool` and inserts it, and takes the body of a
    /// terrain no longer held out of physics (ENG-TER, Collision). A field that can't be
    /// built is a load failure. The terrain is loaded once physics holds its field and, with
    /// a renderer drawing the scene, render's upload of it is complete (ENG-TER, Uploads). In
    /// development builds, a hot reload of the terrain builds the new version's field by the
    /// same jobs while the old one stays in use, then swaps it in (ENG-TER, Hot reload); the
    /// models, whose step runs after this one, swap the scene's terrain in the same frame.
    pub fn step_terrain<C: 'static>(
        &mut self,
        world: &mut World,
        assets: &mut Assets,
        pool: &mut mudwright_core::WorkerPool<C>,
    ) {
        self.terrain.take_reload(assets);
        let memory = assets
            .memory(KindId::of(crate::terrain::TERRAIN_KIND))
            .cloned()
            .unwrap_or_default();
        if let Some(failure) = self.terrain.collide(
            &self.table.region,
            self.table.terrain.as_deref(),
            world,
            &memory,
            pool,
        ) {
            self.load_failures.push(failure);
        }
        self.terrain.swap(world, assets, pool);
        self.terrain.finish(world, assets);
    }

    /// Load failures since the last call: required areas whose data or no-placeholder asset
    /// failed.
    pub fn take_load_failures(&mut self) -> Vec<String> {
        std::mem::take(&mut self.load_failures)
    }

    /// Step 2's work: finished groups start spawning, and spawning and unloading run within
    /// the slice. One entity with its descendants is the smallest unit.
    pub fn step(&mut self, world: &mut World, assets: &Assets, slice: Slice) {
        let collides = world.contains_resource::<crate::physics::Physics>();
        let rendered = world
            .try_resource::<mudwright_render::Scene>()
            .is_some_and(|s| s.rendered);
        if let Some(failure) = self.terrain.step(
            &self.table.region,
            self.table.terrain.as_deref(),
            assets,
            (collides, rendered),
        ) {
            self.load_failures.push(failure);
        }
        self.step_areas(world, assets, slice);
        // The stored records follow what this step stored and spawned.
        crate::state::refresh_stored(self);
    }

    fn step_areas(&mut self, world: &mut World, assets: &Assets, slice: Slice) {
        let start = Instant::now();
        let over = |start: Instant| match slice {
            Slice::Budget(b) => start.elapsed() >= b,
            Slice::Unlimited => false,
        };
        self.store_far_region_entities(world);
        let mut scenery = crate::physics::ColliderSlice::new(slice);
        let focus = self.focus;
        let ids: Vec<String> = self.areas.keys().cloned().collect();
        for id in ids {
            let required = self
                .table
                .areas
                .get(&id)
                .is_some_and(|info| self.relation(info, focus) == Relation::Required);
            let Some(mut area) = self.areas.remove(&id) else {
                continue;
            };
            if area.stage == AreaStage::Loading && !area.read {
                let arrived = self.entry_results.borrow_mut().remove(&id);
                match arrived {
                    Some((generation, Ok((placed, scenery)))) if generation == area.generation => {
                        area.placed = placed;
                        area.scenery = scenery;
                        self.note_starting(&area.placed);
                        self.cache_placed(&id, area.placed.clone());
                        area.read = true;
                    }
                    Some((generation, Err(e))) if generation == area.generation => {
                        let message = format!("the area `{id}` failed to load: {e}");
                        log::error!("{message}");
                        if required || area.retry {
                            self.load_failures.push(message.clone());
                        }
                        area.error = Some(message);
                        area.group = None;
                        area.stage = AreaStage::Failed;
                    }
                    _ => {}
                }
            }
            if area.stage == AreaStage::Loading
                && area.read
                && let Some(group) = &area.group
            {
                let (done, total) = group.progress(assets);
                if done == total {
                    let fatal: Vec<String> = group
                        .failures(assets)
                        .into_iter()
                        .filter(|(_, _, placeholder)| !placeholder)
                        .map(|(_, e, _)| e)
                        .collect();
                    if fatal.is_empty() {
                        area.stage = AreaStage::Spawning;
                        area.queue = self.spawn_order(&id, &area);
                    } else {
                        let message =
                            format!("the area `{id}` failed to load: {}", fatal.join("; "));
                        log::error!("{message}");
                        if required || area.retry {
                            self.load_failures.push(message);
                        }
                        // The group drops, so a retry reads the assets afresh.
                        area.group = None;
                        area.stage = AreaStage::Failed;
                    }
                }
            }
            if area.stage == AreaStage::Spawning {
                // Scenery colliders go in first, in the same frames as the entities.
                let colliders =
                    crate::physics::insert_scenery(world, assets, &id, &area.scenery, &mut scenery);
                while let Some(&next) = area.queue.first() {
                    if over(start) {
                        break;
                    }
                    area.queue.remove(0);
                    self.spawn_one(world, &id, &mut area, next);
                }
                if area.queue.is_empty() && colliders {
                    area.stage = AreaStage::Loaded;
                }
            }
            if area.stage == AreaStage::Loaded {
                // A reloaded entry's scenery replaces the colliders of the one before it.
                crate::physics::insert_scenery(world, assets, &id, &area.scenery, &mut scenery);
                let id_area = id.clone();
                for id in std::mem::take(&mut area.arrivals) {
                    let name = id_area.clone();
                    self.spawn_one(world, &name, &mut area, id);
                }
            }
            if area.stage == AreaStage::Unloading && !area.rechecked {
                // Just before it unloads, its live entities may pass to another loaded area.
                area.rechecked = true;
                let live = area.live.clone();
                for e in live {
                    self.recheck(world, e, Some((&id, &mut area)));
                }
                area.queue = area.live.iter().rev().copied().collect();
            }
            if area.stage == AreaStage::Unloading {
                while let Some(&next) = area.queue.first() {
                    if over(start) {
                        break;
                    }
                    area.queue.remove(0);
                    self.unload_one(world, &id, &mut area, next);
                }
                if area.queue.is_empty() {
                    if area.again {
                        // Wanted again while unloading: it loads afresh.
                        if let Some(info) = self.table.areas.get(&id) {
                            let placed = std::mem::take(&mut area.placed);
                            area = Area {
                                stage: AreaStage::Spawning,
                                placed,
                                scenery: Arc::clone(&area.scenery),
                                queue: Vec::new(),
                                live: Vec::new(),
                                again: false,
                                retry: false,
                                group: area.group.take(),
                                arrivals: Vec::new(),
                                rechecked: false,
                                error: None,
                                generation: 0,
                                read: true,
                            };
                            area.queue = self.spawn_order(&info.id.clone(), &area);
                            self.areas.insert(id, area);
                        }
                    }
                    continue;
                }
            }
            self.areas.insert(id, area);
        }
        // The colliders of areas that have unloaded go, in slices too.
        let present: BTreeSet<&str> = self.present_scenery().map(|(id, _)| id).collect();
        crate::physics::sweep_scenery(world, &present, scenery);
    }

    /// What an area spawns: its placed entities that are pristine or stored here, and
    /// entities stored here from elsewhere; none in the destroyed record.
    fn spawn_order(&self, area: &str, a: &Area) -> Vec<u64> {
        let mut out: Vec<u64> = a
            .placed
            .iter()
            .filter(|p| match self.states.get(&p.id) {
                None => true,
                Some(EntityState::Stored { holder, .. }) => holder == area,
                Some(_) => false,
            })
            .map(|p| p.id)
            .collect();
        let mut moved: Vec<u64> = self
            .states
            .iter()
            .filter(|(id, s)| {
                matches!(s, EntityState::Stored { holder, .. } if holder == area)
                    && !a.placed.iter().any(|p| p.id == **id)
            })
            .map(|(id, _)| *id)
            .collect();
        moved.sort_unstable();
        out.extend(moved);
        // The area's visitors that aren't live: derivation decides at their turn whether
        // they belong here (ENG-SIM, Unloaded NPCs).
        if let Some(info) = self.table.areas.get(area) {
            let listed: HashSet<u64> = out.iter().copied().collect();
            out.extend(info.visitors.iter().copied().filter(|id| {
                !listed.contains(id)
                    && !matches!(
                        self.states.get(id),
                        Some(EntityState::Live(_) | EntityState::Destroyed)
                    )
            }));
        }
        // A parent spawns before the children stored with it (ENG-SAVE-057).
        let placed_parent: HashMap<u64, u64> = a
            .placed
            .iter()
            .filter_map(|p| p.parent.map(|q| (p.id, q)))
            .collect();
        let parent_of = |id: u64| {
            placed_parent
                .get(&id)
                .copied()
                .or_else(|| self.extras.get(&id).and_then(|x| x.parent))
        };
        let listed: HashSet<u64> = out.iter().copied().collect();
        let mut done: HashSet<u64> = HashSet::with_capacity(out.len());
        let mut ordered = Vec::with_capacity(out.len());
        for id in out {
            if !parent_of(id).is_some_and(|p| listed.contains(&p) && !done.contains(&p)) {
                if done.insert(id) {
                    ordered.push(id);
                }
                continue;
            }
            let mut chain = vec![id];
            while let Some(p) = chain.last().and_then(|&c| parent_of(c))
                && listed.contains(&p)
                && !done.contains(&p)
                && !chain.contains(&p)
            {
                chain.push(p);
            }
            for c in chain.into_iter().rev() {
                if done.insert(c) {
                    ordered.push(c);
                }
            }
        }
        ordered
    }

    pub(crate) fn spawn_one(&mut self, world: &mut World, area: &str, a: &mut Area, id: u64) {
        // A routine NPC spawns where its routine places it, if that is here; one that
        // belongs elsewhere doesn't spawn, and its holder and state stay unchanged.
        if !self.placed_positions
            && self.table.sim.npcs.contains_key(&id)
            && !matches!(
                self.states.get(&id),
                Some(EntityState::Live(_) | EntityState::Destroyed)
            )
        {
            match self.derive_for(world, id) {
                Some((transform, belongs)) => {
                    if belongs != area {
                        return;
                    }
                    self.states.insert(
                        id,
                        EntityState::Stored {
                            transform,
                            holder: area.to_owned(),
                        },
                    );
                }
                // Suspended, inert, or held by a saved fight: it stays where it was stored, or
                // where content puts it.
                None => {
                    let here = match self.states.get(&id) {
                        Some(EntityState::Stored { holder, .. }) => holder == area,
                        _ => a.placed.iter().any(|p| p.id == id),
                    };
                    if !here {
                        return;
                    }
                }
            }
        }
        let placed = a.placed.iter().find(|p| p.id == id);
        let transform = match self.states.get(&id) {
            Some(EntityState::Stored { transform, .. }) => *transform,
            Some(EntityState::Live(_) | EntityState::Destroyed) => return,
            None => match placed {
                Some(p) => p.transform,
                None => return,
            },
        };
        let stacks = placed.map(|p| p.items.clone()).unwrap_or_default();
        let e = world.spawn();
        world.insert(e, Persistent(id));
        world.insert(e, transform);
        // Spawned with its area, or from a save: no trigger it is already inside runs enter.
        world.insert(e, crate::trigger::QuietArrival);
        self.apply_content(world, id, e);
        if let Some(parent) = placed.and_then(|p| p.parent)
            && let Some(&pe) = self.entities.get(&parent)
        {
            world.attach(e, pe);
        }
        world.teleport(e, transform);
        self.states.insert(id, EntityState::Live(e));
        self.entities.insert(id, e);
        self.last_pos.insert(id, transform.translation);
        a.live.push(id);
        // Stored state beyond the transform comes back too, and what it carries.
        self.apply_extra(world, id, e);
        self.spawn_starting(world, id, e, &stacks);
        log::trace!("spawned {id:#x} in `{area}`");
    }

    pub(crate) fn unload_one(&mut self, world: &mut World, area: &str, a: &mut Area, id: u64) {
        // A persistent child of a live entity goes with its parent (ENG-SAVE-057): it passes
        // to the parent's holder and stores when the parent does.
        if let Some(&e) = self.entities.get(&id)
            && !self.carried.contains_key(&id)
            && let Some(parent) = world
                .parent(e)
                .and_then(|p| world.get::<Persistent>(p).map(|p| p.0))
            && self.entities.contains_key(&parent)
        {
            match self.holder(parent) {
                Some(crate::holder::Holder::Area(other)) if other != area => {
                    a.live.retain(|l| *l != id);
                    if let Some(o) = self.areas.get_mut(&other) {
                        o.live.push(id);
                    }
                }
                // The parent is this area's, out of the map: its unload takes the child.
                None => {}
                Some(_) => {
                    a.live.retain(|l| *l != id);
                    self.region_live.push(id);
                }
            }
            return;
        }
        self.store_one(world, area, a, id);
    }

    /// Despawns a live entity into the stored state, held by `area`, with its persistent
    /// children.
    fn store_one(&mut self, world: &mut World, area: &str, a: &mut Area, id: u64) {
        a.live.retain(|l| *l != id);
        self.last_pos.remove(&id);
        let Some(e) = self.entities.remove(&id) else {
            return;
        };
        // Carried entities parented here stay with their carrier (ENG-SAVE-078); other
        // persistent children store with it, held by its area, wherever they were held
        // (ENG-SAVE-057).
        for child in world.children(e) {
            let Some(cid) = world.get::<Persistent>(child).map(|p| p.0) else {
                continue;
            };
            match self.carried.get(&cid) {
                // What it carries stores with it.
                Some(&c) if c == id => {
                    self.store_one(world, area, a, cid);
                    continue;
                }
                Some(_) => {
                    world.detach(child);
                    continue;
                }
                None => {}
            }
            for other in self.areas.values_mut() {
                other.live.retain(|l| *l != cid);
            }
            self.region_live.retain(|l| *l != cid);
            self.store_one(world, area, a, cid);
        }
        // An NPC that unloads returns to Calm and forgets its opponents (ENG-CMB, Combat AI).
        crate::combat::release(world, e);
        let transform = world.get::<Transform>(e).map(|t| *t);
        let content = self.content_values(id);
        let extra = StoredExtra {
            components: world
                .serialize_entity(e)
                .into_iter()
                .filter(|(n, v)| {
                    *n != "transform" && !content.iter().any(|(c, cv)| c == n && cv == v)
                })
                .map(|(n, v)| (n.to_owned(), v))
                .collect(),
            lost: Vec::new(),
            parent: world
                .parent(e)
                .and_then(|p| world.get::<Persistent>(p).map(|p| p.0)),
            entry: self.spawned_entries.remove(&id),
            carrier: None,
        };
        let present: Vec<&str> = world.serialize_entity(e).iter().map(|(n, _)| *n).collect();
        let lost: Vec<String> = self
            .content_components(id)
            .into_iter()
            .filter(|n| !present.contains(&n.as_str()))
            .collect();
        let carrier = self.carried.remove(&id);
        let extra = StoredExtra {
            lost,
            carrier,
            ..extra
        };
        world.despawn(e);
        if let Some(c) = carrier {
            // A carried entity has no stored state of its own; its extras name its carrier,
            // and a starting item still with its carrier, unchanged, is pristine again.
            self.states.remove(&id);
            let pristine = extra.components.is_empty()
                && extra.lost.is_empty()
                && self.content_carrier(id) == Some(c);
            if !pristine {
                self.extras.insert(id, extra);
            }
            return;
        }
        let placed = a.placed.iter().find(|p| p.id == id);
        let unchanged_extra = extra.components.is_empty()
            && extra.lost.is_empty()
            && extra.parent == placed.and_then(|p| p.parent);
        if !unchanged_extra || placed.is_none() {
            self.extras.insert(id, extra);
        }
        match (transform, placed) {
            // Unchanged placed entities return to pristine.
            (Some(t), Some(p)) if t == p.transform && unchanged_extra => {
                self.states.remove(&id);
            }
            (Some(t), _) => {
                self.states.insert(
                    id,
                    EntityState::Stored {
                        transform: t,
                        holder: area.to_owned(),
                    },
                );
            }
            (None, _) => {
                self.states.remove(&id);
            }
        }
    }

    /// Spawns an entity during play, live at once in the simulation whether or not its
    /// assets are loaded, and gives it a holder by the area-record rules (ENG-WORLD-041,
    /// ENG-WORLD-044).
    pub fn spawn_at(&mut self, world: &mut World, id: u64, transform: Transform) -> Entity {
        let e = world.spawn();
        world.insert(e, Persistent(id));
        world.insert(e, transform);
        world.teleport(e, transform);
        self.states.insert(id, EntityState::Live(e));
        self.entities.insert(id, e);
        self.region_live.push(id);
        self.recheck(world, id, None);
        e
    }

    /// Records a stored entity held by `holder`, as a loaded save or plausible simulation
    /// does; it spawns when that area loads.
    pub fn store(&mut self, id: u64, holder: &str, transform: Transform) {
        self.states.insert(
            id,
            EntityState::Stored {
                transform,
                holder: holder.to_owned(),
            },
        );
    }

    /// Checks every area's condition, as at a world load, a region entry, or the refresh
    /// effect; the result stands until the next check (ENG-WORLD, Conditional areas).
    pub fn check_conditions(
        &mut self,
        holds: &dyn Fn(&mudwright_content::CompiledCondition) -> bool,
    ) {
        self.active = self
            .table
            .areas
            .values()
            .filter(|a| a.condition.as_ref().is_none_or(holds))
            .map(|a| a.id.clone())
            .collect();
    }

    /// The refresh effect: re-checks conditions and updates the load set at once, so areas
    /// no longer active unload and newly active ones that are wanted load.
    pub fn refresh(
        &mut self,
        holds: &dyn Fn(&mudwright_content::CompiledCondition) -> bool,
        assets: &mut Assets,
        pool: &mut WorkerPool<Assets>,
        places: &Places,
    ) {
        self.check_conditions(holds);
        let focus = self.focus;
        self.update(focus, assets, pool, places);
    }

    /// Unloads the whole region, as leaving it does: every area leaves the load set and
    /// unloads at once, and region-held entities are stored. The player and what is carried
    /// stay.
    pub fn unload_region(
        &mut self,
        world: &mut World,
        assets: &mut Assets,
        pool: &mut WorkerPool<Assets>,
        places: &Places,
    ) {
        self.active.clear();
        let focus = self.focus;
        self.update(focus, assets, pool, places);
        let far = Vec3::splat(f32::INFINITY);
        self.focus = far;
        self.store_far_region_entities(world);
        self.step(world, assets, Slice::Unlimited);
        self.focus = focus;
        self.terrain.release();
    }

    /// Makes another region active, after [`Streaming::unload_region`]: its area table and
    /// active areas replace the old ones; persistent entity states carry over.
    pub fn switch_region(&mut self, table: AreaTable, active: BTreeSet<String>) {
        self.areas.clear();
        self.cache.get_mut().placed = None;
        self.table = table;
        self.active = active;
        self.terrain.reset();
        self.note_named();
    }

    /// Applies a hot-reloaded place entry (ENG-WORLD, Hot reload): a loaded area's scenery is
    /// replaced, and the world layer's models swap its scenery block once its meshes are
    /// ready (ENG-WORLD-032); entities are matched by name and only changed components apply, to live and stored entities alike; a removed
    /// name despawns or drops its entity with a warning, destroyed stays destroyed, and a new
    /// name spawns if the area is loaded. The area's bounds and load distance take effect at
    /// the next load-set update. Returns the warnings.
    pub fn reload_place(
        &mut self,
        world: &mut World,
        entry: &Checked,
        info: AreaInfo,
    ) -> Vec<String> {
        let id = entry.entry.id.clone();
        self.table.areas.insert(id.clone(), info);
        let new = placed_entities(entry, &self.definitions);
        self.note_starting(&new);
        self.apply_placed(world, &id, new, scenery_items(entry))
    }

    /// Applies the removal of a place entry: its entities go as removed names do, and its
    /// area leaves the load set and the area table. Returns the warnings.
    pub(crate) fn remove_place(&mut self, world: &mut World, id: &str) -> Vec<String> {
        let warnings = self.apply_placed(world, id, Vec::new(), Arc::from([]));
        self.release(id);
        self.table.areas.remove(id);
        self.active.remove(id);
        warnings
    }

    fn apply_placed(
        &mut self,
        world: &mut World,
        id: &str,
        new: Vec<Placed>,
        scenery: Arc<[SceneryItem]>,
    ) -> Vec<String> {
        let mut warnings = Vec::new();
        // An area whose entry is still being read has spawned nothing: it goes as one that
        // isn't loaded, and its read delivers the new entry.
        let unread = self
            .areas
            .get(id)
            .is_some_and(|a| a.stage == AreaStage::Loading && !a.read);
        let Some(mut area) = (if unread { None } else { self.areas.remove(id) }) else {
            // Not loaded: its stored entities follow the same rules, diffed against the
            // entry as last read.
            let old = self.cache_placed(id, new.clone()).unwrap_or_default();
            for o in &old {
                if let Some(n) = new.iter().find(|n| n.id == o.id) {
                    self.apply_components(world, o, n, &mut warnings);
                }
                match (
                    new.iter().find(|n| n.id == o.id),
                    self.states.get(&o.id).cloned(),
                ) {
                    (Some(n), Some(EntityState::Stored { holder, .. }))
                        if n.transform != o.transform =>
                    {
                        self.states.insert(
                            o.id,
                            EntityState::Stored {
                                transform: n.transform,
                                holder,
                            },
                        );
                    }
                    (None, Some(EntityState::Stored { .. })) => {
                        self.states.remove(&o.id);
                        warnings.push(format!(
                            "the stored entity {:#x} was removed from `{id}`; its state is dropped",
                            o.id
                        ));
                    }
                    _ => {}
                }
            }
            for w in &warnings {
                log::warn!("{w}");
            }
            return warnings;
        };
        self.cache_placed(id, new.clone());
        area.scenery = scenery;
        let old = std::mem::replace(&mut area.placed, new.clone());
        for o in &old {
            let Some(n) = new.iter().find(|n| n.id == o.id) else {
                match self.states.get(&o.id).cloned() {
                    Some(EntityState::Live(e)) => {
                        world.despawn(e);
                        self.entities.remove(&o.id);
                        self.states.remove(&o.id);
                        area.live.retain(|l| *l != o.id);
                        warnings.push(format!("the entity {:#x} was removed from `{id}`; it despawns and its running state ends", o.id));
                    }
                    Some(EntityState::Stored { .. }) => {
                        self.states.remove(&o.id);
                        warnings.push(format!(
                            "the stored entity {:#x} was removed from `{id}`; its state is dropped",
                            o.id
                        ));
                    }
                    _ => {}
                }
                continue;
            };
            // The changed components apply; everything else stays.
            self.apply_components(world, o, n, &mut warnings);
            if n.parent != o.parent
                && let Some(EntityState::Live(e)) = self.states.get(&o.id).cloned()
            {
                match n.parent.and_then(|p| self.entities.get(&p).copied()) {
                    Some(pe) => world.attach(e, pe),
                    None => world.detach(e),
                }
            }
            if n.transform == o.transform {
                continue;
            }
            match self.states.get_mut(&o.id) {
                Some(EntityState::Live(e)) => {
                    world.teleport(*e, n.transform);
                }
                Some(EntityState::Stored { transform, .. }) => *transform = n.transform,
                _ => {}
            }
        }
        for n in &new {
            let known = old.iter().any(|o| o.id == n.id);
            if known || self.states.contains_key(&n.id) {
                continue;
            }
            match area.stage {
                AreaStage::Loaded => self.spawn_one(world, id, &mut area, n.id),
                // Still spawning: it joins the queue.
                AreaStage::Spawning => area.queue.push(n.id),
                _ => {}
            }
        }
        for w in &warnings {
            log::warn!("{w}");
        }
        self.areas.insert(id.to_owned(), area);
        warnings
    }

    /// Applies the changes to a placed entity's inline components, after its new entry is
    /// cached: a live entity takes content's new value, over one the game gave it, and a
    /// stored one forgets its own so that content's applies when it spawns (ENG-WORLD, Hot
    /// reload).
    fn apply_components(
        &mut self,
        world: &mut World,
        old: &Placed,
        new: &Placed,
        warnings: &mut Vec<String>,
    ) {
        let of = |p: &'_ Placed, name: &str| {
            p.components
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        let changed: BTreeSet<&String> = old
            .components
            .iter()
            .chain(&new.components)
            .map(|(name, _)| name)
            .filter(|name| of(old, name) != of(new, name))
            .collect();
        if changed.is_empty() {
            return;
        }
        // The definition's components with the inline ones over them.
        let content = self.content_values(new.id);
        for name in changed {
            match self.states.get(&new.id) {
                Some(EntityState::Live(e)) => match content.iter().find(|(n, _)| n == name) {
                    Some((_, v)) => {
                        if let Err(err) = world.deserialize_component(*e, name, v) {
                            warnings.push(format!("{:#x}: {err}", new.id));
                        }
                    }
                    None => world.remove_component_named(*e, name),
                },
                Some(EntityState::Stored { .. }) => {
                    if let Some(x) = self.extras.get_mut(&new.id) {
                        x.components.retain(|(n, _)| n != name);
                        x.lost.retain(|n| n != name);
                    }
                }
                _ => {}
            }
        }
    }

    /// The transform content gives a placed entity, from its place entry as last read.
    pub fn content_transform(&self, id: u64) -> Option<Transform> {
        self.content_placed(id).map(|p| p.transform)
    }

    /// The serializable components content gives an entity, with their values: a placed
    /// entity's transform, and its defining entry's components.
    pub fn content_values(&self, id: u64) -> Vec<(String, mudwright_core::serial::Value)> {
        use mudwright_core::serial::Serial;
        let mut out: Vec<(String, mudwright_core::serial::Value)> = Vec::new();
        let placed = self.content_placed(id);
        let starting = self.starting.get(&id);
        if let Some(p) = &placed {
            out.push(("transform".to_owned(), p.transform.to_value()));
        } else if starting.is_some() {
            out.push(("transform".to_owned(), Transform::IDENTITY.to_value()));
        }
        if let Some(def) = self.entry_of(id).and_then(|e| self.definitions.get(&e)) {
            out.extend(def.components.iter().cloned());
        }
        // A placed entity's inline components replace its definition's of the same name.
        for (name, value) in placed.iter().flat_map(|p| p.components.iter()) {
            out.retain(|(n, _)| n != name);
            out.push((name.clone(), value.clone()));
        }
        // Every item is a stack: a starting item's count, otherwise one.
        let count = match starting {
            Some(st) => Some(st.count),
            None => self
                .entry_of(id)
                .filter(|e| e.kind == crate::define::ITEM_KIND)
                .map(|_| 1),
        };
        if let Some(count) = count {
            out.push(("stack".to_owned(), crate::items::Stack { count }.to_value()));
        }
        if let Some(slot) = starting.and_then(|st| st.equipped.clone()) {
            out.push((
                "equipped".to_owned(),
                crate::equipment::Equipped { slot }.to_value(),
            ));
        }
        // An entity whose entry names a clip set animates, with nothing playing yet (ENG-ANIM,
        // Animation logic).
        if let Some(set) = self
            .entry_of(id)
            .and_then(|e| self.definitions.clip_set_of(&e).map(str::to_owned))
        {
            out.push((
                crate::animation::ANIMATOR.to_owned(),
                crate::animation::Animator::new(&set).to_value(),
            ));
        }
        out
    }

    /// The names of the serializable components content gives an entity.
    pub fn content_components(&self, id: u64) -> Vec<String> {
        self.content_values(id)
            .into_iter()
            .map(|(n, _)| n)
            .collect()
    }

    /// The persistent parent content gives a placed entity.
    pub fn content_parent(&self, id: u64) -> Option<u64> {
        self.content_placed(id)
            .and_then(|p| p.parent)
            .or_else(|| self.content_carrier(id))
    }

    /// A placed entity as content gives it: from its area's place entry while that is in
    /// memory, otherwise from the named-entity table.
    fn content_placed(&self, id: u64) -> Option<Placed> {
        self.placed_at
            .get(&id)
            .and_then(|(area, i)| self.placed_cache.get(area)?.get(*i))
            .cloned()
            .or_else(|| self.routine_placed(id))
            .or_else(|| {
                self.table.named.get(&id).map(|n| {
                    let defs = &self.definitions;
                    let mut rows: Vec<crate::items::Row> = n
                        .defines
                        .as_deref()
                        .map(|d| defs.items().rows_of(d).to_vec())
                        .unwrap_or_default();
                    rows.extend(n.items.iter().cloned());
                    Placed {
                        id,
                        transform: n.transform,
                        parent: n.parent,
                        defines: n.defines.clone(),
                        components: n
                            .components
                            .as_ref()
                            .and_then(|t| defs.types().values(t).ok())
                            .unwrap_or_default(),
                        items: defs
                            .items()
                            .stacks(&format!("{}#{}", n.place, n.name), &rows),
                        rows: n.items.clone(),
                        key: format!("{}#{}", n.place, n.name),
                        logic: None,
                    }
                })
            })
    }

    /// A placed routine NPC as content gives it, from the routine table, which is in
    /// memory whichever place entries are (ENG-SIM, Unloaded NPCs).
    fn routine_placed(&self, id: u64) -> Option<Placed> {
        let n = self.table.sim.npcs.get(&id)?;
        let defs = &self.definitions;
        let mut rows: Vec<crate::items::Row> = defs.items().rows_of(&n.character).to_vec();
        rows.extend(n.items.iter().cloned());
        Some(Placed {
            id,
            transform: n.transform,
            parent: None,
            defines: Some(n.character.clone()),
            components: n
                .components
                .as_ref()
                .and_then(|t| defs.types().values(t).ok())
                .unwrap_or_default(),
            items: defs.items().stacks(&n.name, &rows),
            rows: n.items.clone(),
            key: n.name.clone(),
            logic: None,
        })
    }

    /// Whether content's definition of an entity is in memory: a placed entity's from its
    /// place entry or the named-entity table, a spawned one's from its defining entry.
    pub fn definition_in_memory(&self, id: u64) -> bool {
        if crate::state::is_placed(id) {
            self.content_placed(id).is_some()
        } else {
            true
        }
    }

    /// A component of an entity that isn't live, by registered name: its stored value,
    /// none if it lost the component, or content's value (ENG-ENT, Entities that aren't
    /// loaded). Reads no file.
    pub fn stored_component(&self, id: u64, name: &str) -> Option<mudwright_core::serial::Value> {
        use mudwright_core::serial::Serial;
        if name == "transform"
            && let Some(EntityState::Stored { transform, .. }) = self.states.get(&id)
        {
            return Some(transform.to_value());
        }
        if let Some(x) = self.extras.get(&id) {
            if let Some((_, v)) = x.components.iter().find(|(n, _)| n == name) {
                return Some(v.clone());
            }
            if x.lost.iter().any(|n| n == name) {
                return None;
            }
        }
        self.content_values(id)
            .into_iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }

    /// Removes a component of an entity that isn't live, by registered name; one content
    /// gives it is recorded as lost.
    pub fn remove_stored_component(&mut self, id: u64, name: &str) {
        let content = self.content_values(id).iter().any(|(n, _)| n == name);
        if !self.extras.contains_key(&id) {
            if !content {
                return;
            }
            let (parent, carrier) = (self.content_parent(id), self.content_carrier(id));
            self.extras.insert(
                id,
                StoredExtra {
                    parent,
                    carrier,
                    ..StoredExtra::default()
                },
            );
        }
        if let Some(x) = self.extras.get_mut(&id) {
            x.components.retain(|(n, _)| n != name);
            if content && !x.lost.iter().any(|n| n == name) {
                x.lost.push(name.to_owned());
            }
        }
    }

    /// Sets a component of an entity that isn't live, by registered name: a pristine
    /// entity becomes stored, held where content puts it. An error if its definition isn't
    /// in memory (ENG-ENT-045).
    pub fn set_stored_component(
        &mut self,
        id: u64,
        name: &str,
        value: mudwright_core::serial::Value,
    ) -> Result<(), String> {
        use mudwright_core::serial::Serial;
        if self.states.get(&id).is_none()
            && !self.extras.contains_key(&id)
            && !self.definition_in_memory(id)
        {
            return Err(format!(
                "the entity {id:#x} is pristine and its definition isn't in memory"
            ));
        }
        if name == "transform" {
            let t = Transform::from_value(&value)
                .ok_or_else(|| "the value of `transform` doesn't fit its type".to_owned())?;
            let holder = match self.states.get(&id) {
                Some(EntityState::Stored { holder, .. }) => holder.clone(),
                _ => self
                    .table
                    .placed
                    .get(&id)
                    .cloned()
                    .or_else(|| self.table.named.get(&id).map(|n| n.place.clone()))
                    .ok_or_else(|| format!("the entity {id:#x} has no holder"))?,
            };
            self.states.insert(
                id,
                EntityState::Stored {
                    transform: t,
                    holder,
                },
            );
            return Ok(());
        }
        if !self.extras.contains_key(&id) {
            // A pristine entity's extras start as content gives it.
            let parent = self.content_parent(id);
            let carrier = self.content_carrier(id);
            self.extras.insert(
                id,
                StoredExtra {
                    parent,
                    carrier,
                    ..StoredExtra::default()
                },
            );
        }
        let x = self.extras.get_or_default(id);
        x.lost.retain(|n| n != name);
        match x.components.iter_mut().find(|(n, _)| n == name) {
            Some(c) => c.1 = value,
            None => {
                x.components.push((name.to_owned(), value));
                x.components.sort_by(|a, b| a.0.cmp(&b.0));
            }
        }
        Ok(())
    }

    /// Applies a spawned entity's stored state beyond its transform: its components, the
    /// ones it lost, its parent, and then the entities it carries, which spawn with it.
    pub(crate) fn apply_extra(&mut self, world: &mut World, id: u64, e: Entity) {
        // What content gives comes first; the stored components override it.
        if let Some(entry) = self.extras.get(&id).and_then(|x| x.entry.clone())
            && !crate::state::is_placed(id)
        {
            self.spawned_entries.insert(id, entry);
        }
        self.apply_content(world, id, e);
        if let Some(extra) = self.extras.remove(&id) {
            for (name, value) in &extra.components {
                // A field the save lacks takes content's value, or the field's default
                // where content gives none.
                let filled;
                let value = if value.has_absent() {
                    let mut v = value.clone();
                    let content = world
                        .serialize_entity(e)
                        .into_iter()
                        .find(|(n, _)| n == name)
                        .map(|(_, v)| v);
                    let default = world
                        .serial_default(name)
                        .unwrap_or(mudwright_core::serial::Value::Absent);
                    v.fill_absent(content.as_ref(), &default);
                    filled = v;
                    &filled
                } else {
                    value
                };
                if let Err(err) = world.deserialize_component(e, name, value) {
                    log::warn!("{id:#x}: {err}");
                }
            }
            for name in &extra.lost {
                world.remove_component_named(e, name);
            }
            if let Some(pe) = extra.parent.and_then(|p| self.entities.get(&p).copied()) {
                world.attach(e, pe);
            }
            // A saved fight goes on, engaging the NPC again.
            crate::combat::restore(world, self, e);
        }
        // What it carries, found through the carried index and its starting items, not
        // by scanning stored state (ENG-ENT-046).
        let mut candidates: BTreeSet<u64> =
            self.carried_index.get(&id).cloned().unwrap_or_default();
        candidates.extend(self.starting_of(id));
        let carried: Vec<u64> = candidates
            .into_iter()
            .filter(|c| {
                self.extras.get(c).and_then(|x| x.carrier) == Some(id)
                    && !matches!(self.states.get(c), Some(EntityState::Live(_)))
            })
            .collect();
        for c in carried {
            let t = self
                .extras
                .get(&c)
                .and_then(|x| x.components.iter().find(|(n, _)| n == "transform"))
                .and_then(|(_, v)| <Transform as mudwright_core::serial::Serial>::from_value(v))
                .or_else(|| self.content_transform(c))
                .unwrap_or_default();
            let ce = world.spawn();
            world.insert(ce, Persistent(c));
            world.insert(ce, t);
            world.teleport(ce, t);
            self.states.insert(c, EntityState::Live(ce));
            self.entities.insert(c, ce);
            self.carried.insert(c, id);
            world.attach(ce, e);
            self.apply_extra(world, c, ce);
        }
    }

    /// Whether an area is active: its condition held at the last check, or it has none.
    pub fn is_active(&self, area: &str) -> bool {
        self.active.contains(area)
    }

    /// A persistent entity's state; `None` for a pristine placed entity.
    pub fn state_of(&self, id: u64) -> Option<&EntityState> {
        self.states.get(&id)
    }

    /// Resolves a reference to a persistent entity.
    pub fn resolve(&self, id: u64) -> Resolved {
        match self.states.get(&id) {
            Some(EntityState::Live(e)) => Resolved::Live(*e),
            Some(EntityState::Destroyed) => Resolved::Gone,
            Some(EntityState::Stored { .. }) => Resolved::NotLoaded,
            None if id & crate::ids::PLACED_BIT != 0 => match &self.known_placed {
                Some(index) if !index.contains(&id) => Resolved::Unknown,
                _ => Resolved::NotLoaded,
            },
            // A spawned ID: an entity that exists has an area-record entry, so one with no
            // state below the counter is gone, and one at or above it was never issued.
            None if id >= self.counter => Resolved::Unknown,
            None if self.extras.contains_key(&id) => Resolved::NotLoaded,
            None => Resolved::Gone,
        }
    }

    /// Sets the placed-ID index of every region, so a placed ID that matches nothing
    /// resolves to "unknown".
    pub fn set_placed_index(&mut self, index: BTreeSet<u64>) {
        self.known_placed = Some(index);
    }

    /// Replaces the placed IDs content holds, if they are tracked, after hot reload.
    pub(crate) fn refresh_placed_index(&mut self, ids: impl Iterator<Item = u64>) {
        if let Some(known) = &mut self.known_placed {
            *known = ids.collect();
        }
    }

    /// The derived transform of an unloaded routine NPC and the area that holds it there:
    /// at rest, the area of its marker; on the way, the nearest area in the area table.
    /// `None` where [`crate::npc::derived_now`] gives none, such as for a suspended, inert, or
    /// live NPC. The streaming state is lent to the world while its plans' conditions are
    /// evaluated.
    pub(crate) fn derive_for(&mut self, world: &mut World, id: u64) -> Option<(Transform, String)> {
        self.derivations += 1;
        let d = crate::access::lend(world, self, |world| {
            let s = world.try_resource::<Streaming>()?;
            crate::npc::derived_now(world, &s, id)
        })?;
        let area = if d.at_rest {
            d.marker_area.clone()
        } else {
            self.nearest_area(d.position)
                .unwrap_or_else(|| d.marker_area.clone())
        };
        let mut t = Transform::from_translation(d.position);
        t.rotation = d.facing;
        Some((t, area))
    }

    /// The rolling check (ENG-SIM, Unloaded NPCs): derives up to 5 of the unloaded NPCs in
    /// loaded areas' visitor lists per tick. One whose derived position has come within
    /// the arrival distance of the focus, the view distance plus 10 m, spawns there and
    /// walks on. Returns how many it derived.
    pub fn rolling_check(&mut self, world: &mut World) -> usize {
        let listed = self.listed();
        if listed.is_empty() {
            return 0;
        }
        let start = listed.partition_point(|id| *id <= self.rolling_cursor);
        let mut done = 0;
        for i in 0..listed.len().min(ROLLING_PER_TICK) {
            let id = listed[(start + i) % listed.len()];
            self.rolling_cursor = id;
            done += 1;
            self.arrive_if_near(world, id);
        }
        done
    }

    /// The listed NPCs: the unloaded ones on loaded areas' visitor lists, in ID order.
    pub(crate) fn listed(&self) -> Vec<u64> {
        let mut listed: Vec<u64> = self
            .areas
            .iter()
            .filter(|(_, a)| a.stage == AreaStage::Loaded)
            .filter_map(|(id, _)| self.table.areas.get(id))
            .flat_map(|info| info.visitors.iter().copied())
            .filter(|id| {
                !matches!(
                    self.states.get(id),
                    Some(EntityState::Live(_) | EntityState::Destroyed)
                )
            })
            .collect();
        listed.sort_unstable();
        listed.dedup();
        listed
    }

    /// Derives one unloaded NPC; if its derived position is within the arrival distance of
    /// the focus, the view distance plus 10 m, it spawns there.
    pub(crate) fn arrive_if_near(&mut self, world: &mut World, id: u64) {
        if !matches!(self.resolve(id), Resolved::NotLoaded) {
            return;
        }
        let arrival = self.table.view_distance + ARRIVAL_MARGIN;
        if let Some((transform, _)) = self.derive_for(world, id)
            && transform.translation.distance(self.focus) <= arrival
        {
            self.arrive(world, id, transform);
        }
    }

    /// Whether an area is loaded: all of it is present.
    pub fn is_loaded(&self, area: &str) -> bool {
        self.stage(area) == Some(AreaStage::Loaded)
    }

    /// The scenery of every area whose scenery is present: from the step its load group is
    /// ready, through spawning, until it has unloaded (ENG-WORLD, Spawning).
    pub(crate) fn present_scenery(&self) -> impl Iterator<Item = (&str, &Arc<[SceneryItem]>)> {
        self.areas
            .iter()
            .filter(|(_, a)| {
                matches!(
                    a.stage,
                    AreaStage::Spawning | AreaStage::Loaded | AreaStage::Unloading
                )
            })
            .map(|(id, a)| (id.as_str(), &a.scenery))
    }

    /// Stores a live entity at a transform, held by `area`, which isn't loaded, as a time
    /// skip does for an NPC whose derived position lies there. Its state besides the
    /// transform is kept, and its persistent children store with it.
    pub(crate) fn store_at(
        &mut self,
        world: &mut World,
        id: u64,
        area: &str,
        transform: Transform,
    ) {
        let Some(&e) = self.entities.get(&id) else {
            return;
        };
        if let Some(mut t) = world.get_mut::<Transform>(e) {
            *t = transform;
        }
        for a in self.areas.values_mut() {
            a.live.retain(|l| *l != id);
        }
        self.region_live.retain(|l| *l != id);
        let present = self.areas.remove(area);
        let had = present.is_some();
        let mut a = present.unwrap_or_else(|| Area {
            stage: AreaStage::Loading,
            group: None,
            placed: Vec::new(),
            scenery: Arc::from([]),
            queue: Vec::new(),
            live: Vec::new(),
            again: false,
            retry: false,
            arrivals: Vec::new(),
            rechecked: false,
            error: None,
            generation: 0,
            read: false,
        });
        self.store_one(world, area, &mut a, id);
        if had {
            self.areas.insert(area.to_owned(), a);
        }
    }

    /// Spawns an unloaded NPC at a transform, live at once, with its stored state and
    /// what it carries; its holder follows the rules for a moving live entity.
    fn arrive(&mut self, world: &mut World, id: u64, transform: Transform) {
        let stacks = self.content_placed(id).map(|p| p.items).unwrap_or_default();
        let e = world.spawn();
        world.insert(e, Persistent(id));
        world.insert(e, transform);
        world.teleport(e, transform);
        self.states.insert(id, EntityState::Live(e));
        self.entities.insert(id, e);
        self.region_live.push(id);
        self.apply_extra(world, id, e);
        self.spawn_starting(world, id, e, &stacks);
        self.recheck(world, id, None);
    }

    /// Derivations run so far, for tests and timers.
    pub fn derivations(&self) -> u64 {
        self.derivations
    }

    /// Sets the persistent-ID counter: spawned IDs below it were issued.
    pub fn set_counter(&mut self, counter: u64) {
        self.counter = counter;
    }

    /// The persistent-ID counter: the next spawned ID it issues.
    pub fn counter(&self) -> u64 {
        self.counter
    }

    /// The live entities of an area.
    pub fn live_in(&self, area: &str) -> Vec<u64> {
        self.areas
            .get(area)
            .map(|a| a.live.clone())
            .unwrap_or_default()
    }

    /// The areas in the load set, failed ones included.
    pub fn in_load_set(&self) -> Vec<String> {
        self.areas.keys().cloned().collect()
    }
}

#[cfg(test)]
mod tests;
