//! World state as a save holds it (ENG-SAVE, World state in memory; Changed state; Area
//! and destroyed records): capture from the running world, the canonical body encoding in
//! entity sections, and installing a decoded state.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_content::RunValue;
use mudwright_core::serial::{EntryRef, FieldType, Reader, Serial, Value, encode};
use mudwright_ecs::{Transform, World, WorldTransform};

use crate::area::AreaTable;
use crate::effects::{EffectQueue, EffectTypes, SavedEffect, WorldVars};
use crate::holder::Holder;
use crate::ids::PLACED_BIT;
use crate::savefile::{SaveError, SaveProblem, SchemaCategory, SchemaEntry};
use crate::stream::{EntityState, Persistent, StoredExtra, Streaming};

/// Where an entity's section is: the player's, the region's, or an area's.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SectionKey {
    /// The player's section, first.
    Player,
    /// A region's held entities.
    Region(String),
    /// An area's entities.
    Area(String),
}

/// One entity's saved state: what differs from content.
#[derive(Debug, Clone, PartialEq)]
pub struct EntityRecord {
    /// Its persistent ID.
    pub id: u64,
    /// The entry it was spawned from, if any.
    pub entry: Option<EntryRef>,
    /// Its persistent parent.
    pub parent: Option<u64>,
    /// Its carrier.
    pub carrier: Option<u64>,
    /// Changed and gained components, by registered name, in name order.
    pub components: Vec<(String, Value)>,
    /// Components content gives it that it lost.
    pub lost: Vec<String>,
    /// The record's component bytes, kept undecoded by a check that needs no decoding;
    /// [`WorldState::materialize`] decodes them into `components` and `lost`.
    pub raw: Option<RawRecord>,
}

/// A record's component bytes as a save holds them, with the schema they were written in.
#[derive(Debug, Clone, PartialEq)]
pub struct RawRecord {
    /// The bytes.
    pub bytes: std::sync::Arc<[u8]>,
    /// The save's schema table.
    pub schema: std::sync::Arc<Vec<SchemaEntry>>,
}

/// Component values decoded from saves since the process started: a counter for tests of
/// what a check decodes (ENG-SAVE-077).
pub static COMPONENT_DECODES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// An area-record entry: an exception to "held by its own place entry's area".
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Held {
    /// An area other than its place entry's.
    Area(String),
    /// The region.
    Region,
    /// A carrier, by persistent ID.
    Carrier(u64),
    /// Nothing: the player.
    Player,
}

/// World state as a save holds it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WorldState {
    /// The active region's entry ID.
    pub region: String,
    /// The persistent-ID counter: spawned IDs below it were issued.
    pub counter: u64,
    /// World-state resources, by registered name.
    pub resources: Vec<(String, Value)>,
    /// Every world-state variable, by full name.
    pub variables: Vec<(String, RunValue)>,
    /// The deferred-effect queue, in order.
    pub effects: Vec<SavedEffect>,
    /// The area record.
    pub area_record: BTreeMap<u64, Held>,
    /// The destroyed record: placed IDs only.
    pub destroyed: BTreeSet<u64>,
    /// Entity sections, by key, each in family order.
    pub sections: BTreeMap<SectionKey, Vec<EntityRecord>>,
}

impl WorldState {
    /// Every entity record, section by section.
    pub fn entities(&self) -> impl Iterator<Item = &EntityRecord> {
        self.sections.values().flatten()
    }
}

pub(crate) fn is_placed(id: u64) -> bool {
    id & PLACED_BIT != 0
}

/// A stored entity's record and holder, as the shared table holds it: its stored transform
/// where content's differs, its stored extras, and its holder.
fn stored_record(streaming: &Streaming, id: u64) -> Option<(EntityRecord, Held)> {
    let extra = streaming.extras.get(&id).cloned();
    let (transform, holder) = match streaming.states.get(&id) {
        Some(EntityState::Stored { transform, holder }) => (Some(*transform), Some(holder.clone())),
        // A placed entity whose stored extras hold state on an unchanged transform.
        None if extra.is_some() => (None, None),
        _ => return None,
    };
    let extra = extra.unwrap_or_default();
    let mut components = extra.components.clone();
    if let Some(t) = transform
        && streaming.content_transform(id) != Some(t)
    {
        components.push(("transform".to_owned(), t.to_value()));
    }
    components.sort_by(|a, b| a.0.cmp(&b.0));
    let held = match (extra.carrier, holder) {
        (Some(c), _) => Held::Carrier(c),
        (None, Some(h)) => Held::Area(h),
        (None, None) => streaming
            .table()
            .placed
            .get(&id)
            .map_or(Held::Region, |a| Held::Area(a.clone())),
    };
    Some((
        EntityRecord {
            id,
            entry: extra.entry.clone(),
            parent: extra.parent,
            carrier: extra.carrier,
            components,
            lost: extra.lost.clone(),
            raw: None,
        },
        held,
    ))
}

/// A live entity's record and holder: its serializable components as deltas against
/// content, its persistent parent and carrier. `None` for a placed entity held by its own
/// area with nothing changed.
fn live_record(
    world: &World,
    streaming: &Streaming,
    id: u64,
    e: mudwright_ecs::Entity,
) -> Option<(EntityRecord, Held)> {
    let mut components: Vec<(String, Value)> = world
        .serialize_entity(e)
        .into_iter()
        .map(|(n, v)| (n.to_owned(), v))
        .collect();
    let parent_entity = world.parent(e);
    let mut parent = parent_entity.and_then(|p| world.get::<Persistent>(p).map(|p| p.0));
    let carrier = streaming.carried.get(&id).copied();
    // A carried entity keeps its parent only if that is its carrier or one of the
    // carrier's descendants; otherwise it is saved detached (ENG-SAVE-078).
    let carrier_entity = carrier.and_then(|c| streaming.entities.get(&c).copied());
    let parent_in_carrier = match (parent_entity, carrier_entity) {
        (Some(p), Some(c)) => {
            let mut at = Some(p);
            let mut found = false;
            while let Some(x) = at {
                if x == c {
                    found = true;
                    break;
                }
                at = world.parent(x);
            }
            found
        }
        _ => true,
    };
    if !parent_in_carrier {
        parent = None;
    }
    if parent_entity.is_some() && parent.is_none() {
        // A parent without a persistent ID: saved detached at the world transform.
        if let Some(w) = world.get::<WorldTransform>(e) {
            let t = w.get();
            if let Some(c) = components.iter_mut().find(|(n, _)| n == "transform") {
                c.1 = t.to_value();
            }
        }
    }
    // What equals content's value isn't saved: the place entry's transform, and the
    // defining entry's components.
    let content = streaming.content_values(id);
    let detached = parent_entity.is_some() && parent.is_none();
    components.retain(|(n, v)| {
        detached && n == "transform" || !content.iter().any(|(c, cv)| c == n && cv == v)
    });
    let held = match streaming.holder(id) {
        Some(Holder::Player) => Held::Player,
        Some(Holder::Carried(c)) => Held::Carrier(c),
        Some(Holder::Region) => Held::Region,
        Some(Holder::Area(a)) => Held::Area(a),
        None => match parent.and_then(|p| streaming.holder(p)) {
            Some(Holder::Area(a)) => Held::Area(a),
            _ => Held::Region,
        },
    };
    let content_parent = streaming.content_parent(id);
    // Components content gives it that it lost at run time.
    let held_now = world.serialize_entity(e);
    let lost: Vec<String> = streaming
        .content_components(id)
        .into_iter()
        .filter(|n| !held_now.iter().any(|(c, _)| c == n))
        .collect();
    if components.is_empty()
        && lost.is_empty()
        && carrier == streaming.content_carrier(id)
        && parent == content_parent
        && is_placed(id)
    {
        // Held where content puts it: its own area, or, for a starting item, its carrier.
        let own = streaming.table().placed.get(&id);
        let home = match &held {
            Held::Area(a) => Some(a) == own,
            Held::Carrier(c) => streaming.content_carrier(id) == Some(*c),
            _ => false,
        };
        if home {
            return None;
        }
    }
    Some((
        EntityRecord {
            id,
            entry: streaming.spawned_entries.get(&id).cloned(),
            parent,
            carrier,
            components,
            lost,
            raw: None,
        },
        held,
    ))
}

/// Brings the shared stored records up to date with the entities that changed. Step 2
/// runs it every frame, so the work lands in the frames that stored or spawned the
/// entities, and a capture finds little left to do (ENG-SAVE, Capture and write).
pub fn refresh_stored(streaming: &Streaming) {
    let mut dirty = streaming.states.take_dirty();
    dirty.extend(streaming.extras.take_dirty());
    if dirty.is_empty() {
        return;
    }
    let mut cache = streaming.cache.borrow_mut();
    for id in dirty {
        match stored_record(streaming, id) {
            Some(r) => cache.table.set(id, r),
            None => cache.table.remove(id),
        }
        if matches!(streaming.states.get(&id), Some(EntityState::Destroyed)) && is_placed(id) {
            cache.destroyed.insert(id);
        } else {
            cache.destroyed.remove(&id);
        }
    }
}

/// A capture as the save point takes it: the live entities serialized, and the stored
/// records shared, not copied, with the stored table (ENG-SAVE, Capture and write). The
/// write turns it into a [`WorldState`] on its worker.
pub struct Captured {
    /// A state built whole, as tests and snapshots hand over.
    whole: Option<WorldState>,
    live: BTreeMap<u64, (EntityRecord, Held)>,
    stored: crate::tracked::SharedChunks<(EntityRecord, Held)>,
    placed: std::sync::Arc<BTreeMap<u64, String>>,
    base: WorldState,
}

/// Captures at a save point. Its main-thread work grows with the loaded world and with what
/// changed since the last capture, not with all stored state (ENG-SAVE-004, ENG-SAVE-022).
pub fn capture_shared(
    world: &World,
    streaming: &Streaming,
    region: &str,
    counter: u64,
) -> Captured {
    // Bring the shared stored records up to date with what changed since step 2.
    refresh_stored(streaming);
    let mut cache = streaming.cache.borrow_mut();
    let placed = cache
        .placed
        .get_or_insert_with(|| std::sync::Arc::new(streaming.table().placed.clone()))
        .clone();
    let stored = cache.table.share();
    let destroyed = cache.destroyed.clone();
    drop(cache);
    let mut live = BTreeMap::new();
    for (&id, &e) in &streaming.entities {
        if let Some(r) = live_record(world, streaming, id, e) {
            live.insert(id, r);
        }
    }
    Captured {
        whole: None,
        live,
        stored,
        placed,
        base: WorldState {
            region: region.to_owned(),
            counter,
            resources: world
                .serialize_resources()
                .into_iter()
                .map(|(n, v)| (n.to_owned(), v))
                .collect(),
            variables: world
                .try_resource::<WorldVars>()
                .map(|v| v.0.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default(),
            effects: world
                .try_resource::<EffectQueue>()
                .map(|q| q.saved_deferred())
                .unwrap_or_default(),
            destroyed,
            ..WorldState::default()
        },
    }
}

/// A weak handle to one chunk of stored records.
pub type StoredChunkWatch = std::sync::Weak<Vec<Option<(EntityRecord, Held)>>>;

impl Captured {
    /// Weak handles to the stored-record chunks this capture holds, for tests of when
    /// their memory is freed (ENG-SAVE-081).
    pub fn watch_stored(&self) -> Vec<StoredChunkWatch> {
        self.stored.watch()
    }

    /// The world state: live and stored records in their sections, with the area record of
    /// exceptions. Runs on the write's worker.
    pub fn into_state(self) -> WorldState {
        if let Some(whole) = self.whole {
            return whole;
        }
        let mut records = self.live;
        for (r, h) in self.stored.iter() {
            records
                .entry(r.id)
                .or_insert_with(|| (r.clone(), h.clone()));
        }
        let mut state = self.base;
        for (id, (_, held)) in &records {
            let own = self.placed.get(id);
            let exception = match held {
                Held::Area(a) => !is_placed(*id) || Some(a) != own,
                _ => true,
            };
            if exception {
                state.area_record.insert(*id, held.clone());
            }
        }
        state.sections = sections(records);
        state
    }
}

impl From<WorldState> for Captured {
    fn from(state: WorldState) -> Self {
        Self {
            whole: Some(state),
            live: BTreeMap::new(),
            stored: crate::tracked::SharedChunks::default(),
            placed: std::sync::Arc::default(),
            base: WorldState::default(),
        }
    }
}

/// Captures the world state at a save point, as one value (ENG-SAVE, Capture and write).
pub fn capture(world: &World, streaming: &Streaming, region: &str, counter: u64) -> WorldState {
    capture_shared(world, streaming, region, counter).into_state()
}

/// Groups records into sections, families together: a child goes with its parent, a carried
/// entity after its carrier, roots in ascending ID order.
fn sections(
    mut records: BTreeMap<u64, (EntityRecord, Held)>,
) -> BTreeMap<SectionKey, Vec<EntityRecord>> {
    let link = |r: &EntityRecord| r.carrier.or(r.parent);
    let ids: Vec<u64> = records.keys().copied().collect();
    let mut children: BTreeMap<u64, Vec<u64>> = BTreeMap::new();
    let mut roots = Vec::new();
    for id in &ids {
        let up = records.get(id).and_then(|(r, _)| link(r));
        match up.filter(|u| records.contains_key(u)) {
            Some(u) => children.entry(u).or_default().push(*id),
            None => roots.push(*id),
        }
    }
    let mut out: BTreeMap<SectionKey, Vec<EntityRecord>> = BTreeMap::new();
    for root in roots {
        let key = match records.get(&root).map(|(_, h)| h.clone()) {
            Some(Held::Player) => SectionKey::Player,
            Some(Held::Region) | Some(Held::Carrier(_)) | None => SectionKey::Region(String::new()),
            Some(Held::Area(a)) => SectionKey::Area(a),
        };
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some((r, _)) = records.remove(&id) {
                out.entry(key.clone()).or_default().push(r);
            }
            if let Some(kids) = children.get(&id) {
                stack.extend(kids.iter().rev());
            }
        }
    }
    out
}

/// The schema table of a world: its serializable components and resources.
pub fn schema_of(world: &World) -> Vec<SchemaEntry> {
    let mut out: Vec<SchemaEntry> = world
        .serial_components()
        .into_iter()
        .map(|(n, ty)| SchemaEntry {
            category: SchemaCategory::Component,
            name: n.to_owned(),
            ty,
        })
        .collect();
    out.extend(
        world
            .serial_resources()
            .into_iter()
            .map(|(n, ty)| SchemaEntry {
                category: SchemaCategory::Resource,
                name: n.to_owned(),
                ty,
            }),
    );
    if let Some(types) = world.try_resource::<EffectTypes>() {
        out.extend(types.schema().into_iter().map(|(n, ty)| SchemaEntry {
            category: SchemaCategory::Effect,
            name: n,
            ty,
        }));
    }
    out
}

struct Out(Vec<u8>);

impl Out {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: usize) {
        self.0
            .extend_from_slice(&u32::try_from(v).unwrap_or(u32::MAX).to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn str(&mut self, s: &str) {
        self.u32(s.len());
        self.0.extend_from_slice(s.as_bytes());
    }
    fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            Some(x) => {
                self.u8(1);
                self.u64(x);
            }
            None => self.u8(0),
        }
    }
}

fn type_of<'a>(
    schema: &'a [SchemaEntry],
    category: SchemaCategory,
    name: &str,
) -> Option<&'a FieldType> {
    schema
        .iter()
        .find(|e| e.category == category && e.name == name)
        .map(|e| &e.ty)
}

fn encode_run_value(out: &mut Out, v: &RunValue) {
    match v {
        RunValue::Bool(b) => {
            out.u8(0);
            out.u8(u8::from(*b));
        }
        RunValue::Int(i) => {
            out.u8(1);
            out.u64(*i as u64);
        }
        RunValue::Float(f) => {
            out.u8(2);
            out.u64(f.to_bits());
        }
        RunValue::Entry(k, id) => {
            out.u8(3);
            out.str(k);
            out.str(id);
        }
        RunValue::SubEntry(k, e, s) => {
            out.u8(4);
            out.str(k);
            out.str(e);
            out.str(s);
        }
        RunValue::Asset(a) => {
            out.u8(5);
            out.str(a);
        }
        RunValue::Entity(e) => {
            out.u8(6);
            out.u64(*e);
        }
        RunValue::Collection(_) => out.u8(7),
    }
}

/// Encodes a world state as a save body: canonical, so equal states give equal bytes.
/// Everything keyed by an ID or a name is written in ascending order.
pub fn encode_body(state: &WorldState, schema: &[SchemaEntry]) -> Result<Vec<u8>, SaveError> {
    let mut out = Out(Vec::new());
    let fail = |e: mudwright_core::serial::DecodeError| SaveError::new(SaveProblem::Internal, e.0);
    out.str(&state.region);
    out.u64(state.counter);
    let mut resources = state.resources.clone();
    resources.sort_by(|a, b| a.0.cmp(&b.0));
    out.u32(resources.len());
    for (name, v) in &resources {
        let ty = type_of(schema, SchemaCategory::Resource, name).ok_or_else(|| {
            SaveError::new(
                SaveProblem::Internal,
                format!("the resource `{name}` has no schema"),
            )
        })?;
        out.str(name);
        encode(v, ty, &mut out.0).map_err(fail)?;
    }
    let mut vars = state.variables.clone();
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    out.u32(vars.len());
    for (name, v) in &vars {
        out.str(name);
        encode_run_value(&mut out, v);
    }
    // The deferred effects, in queue order.
    out.u32(state.effects.len());
    for e in &state.effects {
        let ty = type_of(schema, SchemaCategory::Effect, &e.name).ok_or_else(|| {
            SaveError::new(
                SaveProblem::Internal,
                format!("the effect type `{}` has no schema", e.name),
            )
        })?;
        out.str(&e.name);
        out.str(&e.entry);
        encode(&e.params, ty, &mut out.0).map_err(fail)?;
    }
    out.u32(state.destroyed.len());
    for id in &state.destroyed {
        out.u64(*id);
    }
    out.u32(state.area_record.len());
    for (id, held) in &state.area_record {
        out.u64(*id);
        match held {
            Held::Area(a) => {
                out.u8(0);
                out.str(a);
            }
            Held::Region => out.u8(1),
            Held::Carrier(c) => {
                out.u8(2);
                out.u64(*c);
            }
            Held::Player => out.u8(3),
        }
    }
    out.u32(state.sections.len());
    for (key, records) in &state.sections {
        match key {
            SectionKey::Player => out.u8(0),
            SectionKey::Region(r) => {
                out.u8(1);
                out.str(r);
            }
            SectionKey::Area(a) => {
                out.u8(2);
                out.str(a);
            }
        }
        // The directory, then the records' bytes; the directory gives each byte range.
        let mut data = Out(Vec::new());
        let mut directory = Out(Vec::new());
        directory.u32(records.len());
        for r in records {
            let start = data.0.len();
            let mut components = r.components.clone();
            components.sort_by(|a, b| a.0.cmp(&b.0));
            data.u32(components.len());
            for (name, v) in &components {
                let ty = type_of(schema, SchemaCategory::Component, name).ok_or_else(|| {
                    SaveError::new(
                        SaveProblem::Internal,
                        format!("the component `{name}` has no schema"),
                    )
                })?;
                data.str(name);
                encode(v, ty, &mut data.0).map_err(fail)?;
            }
            let mut lost = r.lost.clone();
            lost.sort();
            data.u32(lost.len());
            for l in &lost {
                data.str(l);
            }
            directory.u64(r.id);
            match &r.entry {
                Some(e) => {
                    directory.u8(1);
                    directory.str(&e.kind);
                    directory.str(&e.id);
                }
                None => directory.u8(0),
            }
            directory.opt_u64(r.parent);
            directory.opt_u64(r.carrier);
            directory.u32(start);
            directory.u32(data.0.len() - start);
        }
        out.0.extend_from_slice(&directory.0);
        out.u32(data.0.len());
        out.0.extend_from_slice(&data.0);
    }
    Ok(out.0)
}

struct In<'a> {
    b: &'a [u8],
}

impl<'a> In<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SaveError> {
        if self.b.len() < n {
            return Err(SaveError::damaged("the save's body ends early".to_owned()));
        }
        let (h, r) = self.b.split_at(n);
        self.b = r;
        Ok(h)
    }
    fn u8(&mut self) -> Result<u8, SaveError> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<usize, SaveError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
    fn count(&mut self) -> Result<usize, SaveError> {
        let n = self.u32()?;
        if n > self.b.len() {
            return Err(SaveError::damaged(format!(
                "the save's body declares {n} items, more than it holds"
            )));
        }
        Ok(n)
    }
    fn u64(&mut self) -> Result<u64, SaveError> {
        let mut a = [0u8; 8];
        a.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(a))
    }
    fn str(&mut self) -> Result<String, SaveError> {
        let n = self.count()?;
        String::from_utf8(self.take(n)?.to_vec())
            .map_err(|_| SaveError::damaged("bad text in the save's body".to_owned()))
    }
    fn opt_u64(&mut self) -> Result<Option<u64>, SaveError> {
        Ok(match self.u8()? {
            0 => None,
            _ => Some(self.u64()?),
        })
    }
    fn value(&mut self, ty: &FieldType) -> Result<Value, SaveError> {
        let mut r = Reader::new(self.b);
        let v = r.value(ty).map_err(|e| SaveError::damaged(e.0))?;
        self.b = r.rest();
        Ok(v)
    }
}

fn decode_run_value(r: &mut In<'_>) -> Result<RunValue, SaveError> {
    Ok(match r.u8()? {
        0 => RunValue::Bool(r.u8()? != 0),
        1 => RunValue::Int(r.u64()? as i64),
        2 => RunValue::Float(f64::from_bits(r.u64()?)),
        3 => RunValue::Entry(r.str()?, r.str()?),
        4 => RunValue::SubEntry(r.str()?, r.str()?, r.str()?),
        5 => RunValue::Asset(r.str()?),
        6 => RunValue::Entity(r.u64()?),
        7 => RunValue::Collection(Vec::new()),
        t => return Err(SaveError::damaged(format!("unknown variable tag {t}"))),
    })
}

/// Decodes a save body under the save's own schema table, checking it for consistency as
/// it reads (ENG-SAVE, Save check and loading): a count past the data, a byte range outside
/// its section, a persistent ID that appears twice, and a cycle among parents or carriers
/// each fail.
pub fn decode_body(bytes: &[u8], schema: &[SchemaEntry]) -> Result<WorldState, SaveError> {
    decode_body_with(bytes, schema, false)
}

/// A record's components and the names of the components it lost.
type RecordParts = (Vec<(String, Value)>, Vec<String>);

/// One record's components and lost components.
fn decode_record(bytes: &[u8], schema: &[SchemaEntry]) -> Result<RecordParts, SaveError> {
    let mut d = In { b: bytes };
    let mut components = Vec::new();
    for _ in 0..d.count()? {
        let name = d.str()?;
        let ty = type_of(schema, SchemaCategory::Component, &name)
            .ok_or_else(|| {
                SaveError::damaged(format!("the component `{name}` isn't in the schema table"))
            })?
            .clone();
        components.push((name, d.value(&ty)?));
        COMPONENT_DECODES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let mut lost = Vec::new();
    for _ in 0..d.count()? {
        lost.push(d.str()?);
    }
    Ok((components, lost))
}

impl WorldState {
    /// Decodes every record whose component bytes were kept undecoded.
    pub fn materialize(&mut self) -> Result<(), SaveError> {
        for r in self.sections.values_mut().flatten() {
            if let Some(raw) = r.raw.take() {
                let (c, l) = decode_record(&raw.bytes, &raw.schema)?;
                r.components = c;
                r.lost = l;
            }
        }
        Ok(())
    }
}

/// Decodes a save body; with `keep_raw`, each record's component bytes stay undecoded
/// until [`WorldState::materialize`], as a check that needs no decoding does
/// (ENG-SAVE-077).
pub fn decode_body_with(
    bytes: &[u8],
    schema: &[SchemaEntry],
    keep_raw: bool,
) -> Result<WorldState, SaveError> {
    let shared_schema = std::sync::Arc::new(schema.to_vec());
    let mut r = In { b: bytes };
    let mut state = WorldState {
        region: r.str()?,
        counter: r.u64()?,
        ..WorldState::default()
    };
    for _ in 0..r.count()? {
        let name = r.str()?;
        let ty = type_of(schema, SchemaCategory::Resource, &name)
            .ok_or_else(|| {
                SaveError::damaged(format!("the resource `{name}` isn't in the schema table"))
            })?
            .clone();
        state.resources.push((name, r.value(&ty)?));
    }
    for _ in 0..r.count()? {
        let name = r.str()?;
        state.variables.push((name, decode_run_value(&mut r)?));
    }
    for _ in 0..r.count()? {
        let name = r.str()?;
        let entry = r.str()?;
        let ty = type_of(schema, SchemaCategory::Effect, &name)
            .ok_or_else(|| {
                SaveError::damaged(format!(
                    "the effect type `{name}` isn't in the schema table"
                ))
            })?
            .clone();
        state.effects.push(SavedEffect {
            name,
            entry,
            params: r.value(&ty)?,
        });
    }
    for _ in 0..r.count()? {
        state.destroyed.insert(r.u64()?);
    }
    for _ in 0..r.count()? {
        let id = r.u64()?;
        let held = match r.u8()? {
            0 => Held::Area(r.str()?),
            1 => Held::Region,
            2 => Held::Carrier(r.u64()?),
            3 => Held::Player,
            t => return Err(SaveError::damaged(format!("unknown holder tag {t}"))),
        };
        state.area_record.insert(id, held);
    }
    let mut seen = BTreeSet::new();
    for _ in 0..r.count()? {
        let key = match r.u8()? {
            0 => SectionKey::Player,
            1 => SectionKey::Region(r.str()?),
            2 => SectionKey::Area(r.str()?),
            t => return Err(SaveError::damaged(format!("unknown section tag {t}"))),
        };
        let n = r.count()?;
        let mut directory = Vec::with_capacity(n);
        for _ in 0..n {
            let id = r.u64()?;
            let entry = match r.u8()? {
                0 => None,
                _ => Some(EntryRef {
                    kind: r.str()?,
                    id: r.str()?,
                }),
            };
            let parent = r.opt_u64()?;
            let carrier = r.opt_u64()?;
            let start = r.u32()?;
            let len = r.u32()?;
            if !seen.insert(id) {
                return Err(SaveError::damaged(format!(
                    "the persistent ID {id:#x} appears twice in the save"
                )));
            }
            directory.push((id, entry, parent, carrier, start, len));
        }
        let data_len = r.count()?;
        let data = r.take(data_len)?;
        let mut records = Vec::with_capacity(n);
        for (id, entry, parent, carrier, start, len) in directory {
            let bytes = start
                .checked_add(len)
                .and_then(|end| data.get(start..end))
                .ok_or_else(|| {
                    SaveError::damaged(format!(
                        "the byte range of {id:#x} lies outside its section"
                    ))
                })?;
            let (components, lost, raw) = if keep_raw {
                (
                    Vec::new(),
                    Vec::new(),
                    Some(RawRecord {
                        bytes: bytes.into(),
                        schema: shared_schema.clone(),
                    }),
                )
            } else {
                let (c, l) = decode_record(bytes, schema)?;
                (c, l, None)
            };
            records.push(EntityRecord {
                id,
                entry,
                parent,
                carrier,
                components,
                lost,
                raw,
            });
        }
        state.sections.insert(key, records);
    }
    if !r.b.is_empty() {
        return Err(SaveError::damaged(
            "the save's body has bytes after its last section".to_owned(),
        ));
    }
    check_cycles(&state)?;
    Ok(state)
}

fn check_cycles(state: &WorldState) -> Result<(), SaveError> {
    let up: BTreeMap<u64, u64> = state
        .entities()
        .filter_map(|r| r.carrier.or(r.parent).map(|u| (r.id, u)))
        .collect();
    for &start in up.keys() {
        let mut at = start;
        for _ in 0..=up.len() {
            match up.get(&at) {
                Some(&next) if next == start => {
                    return Err(SaveError::damaged(format!(
                        "the save's parents or carriers form a cycle through {start:#x}"
                    )));
                }
                Some(&next) => at = next,
                None => break,
            }
        }
    }
    Ok(())
}

/// Matches a decoded state's components and resources to the build's types, field by
/// field; types the build doesn't register are dropped (ENG-SAVE, Versioning and
/// migration). Returns the warnings, one per type.
pub fn match_to_build(
    state: &mut WorldState,
    saved: &[SchemaEntry],
    build: &[SchemaEntry],
) -> Vec<String> {
    let mut warnings = BTreeSet::new();
    let mut fit = |category: SchemaCategory, name: &str, value: Value| -> Option<Value> {
        let Some(bty) = type_of(build, category, name) else {
            warnings.insert(
                format!(
                    "the save's {category:?} `{name}` isn't registered in this build; it is dropped"
                )
                .to_lowercase(),
            );
            return None;
        };
        let sty = type_of(saved, category, name)?;
        let (v, m) = mudwright_core::serial::match_fields(value, sty, bty);
        for path in m.reset {
            warnings.insert(format!(
                "`{name}`: the field {path} changed its type; it resets"
            ));
        }
        Some(v)
    };
    state.resources = std::mem::take(&mut state.resources)
        .into_iter()
        .filter_map(|(n, v)| fit(SchemaCategory::Resource, &n, v).map(|v| (n, v)))
        .collect();
    for records in state.sections.values_mut() {
        for r in records {
            r.components = std::mem::take(&mut r.components)
                .into_iter()
                .filter_map(|(n, v)| fit(SchemaCategory::Component, &n, v).map(|v| (n, v)))
                .collect();
        }
    }
    // An effect type's parameters have no defaults: changed ones drop the effect.
    state.effects.retain(|e| {
        let saved = type_of(saved, SchemaCategory::Effect, &e.name);
        let now = type_of(build, SchemaCategory::Effect, &e.name);
        match (saved, now) {
            (Some(a), Some(b)) if a == b => true,
            (_, None) => {
                warnings.insert(format!("the effect type `{}` isn't registered in this build; its queued effects are dropped", e.name));
                false
            }
            _ => {
                warnings.insert(format!("the effect type `{}` changed its parameters; its queued effects are dropped", e.name));
                false
            }
        }
    });
    warnings.into_iter().collect()
}

/// Installs a world state into a fresh world and streaming of its region, as Loading does
/// on enter: resources, records, and every entity as stored state; then the player and the
/// region-held entities spawn (ENG-SAVE, Save check and loading). Areas spawn as the load
/// set brings them.
pub fn install(
    state: &WorldState,
    world: &mut World,
    streaming: &mut Streaming,
    table: &AreaTable,
) -> Vec<String> {
    let mut warnings = Vec::new();
    // Records the check left undecoded are decoded now, as Loading installs them.
    let owned;
    let state = if state.entities().any(|r| r.raw.is_some()) {
        let mut copy = state.clone();
        if let Err(e) = copy.materialize() {
            warnings.push(e.detail);
        }
        owned = copy;
        &owned
    } else {
        state
    };
    for (name, v) in &state.resources {
        if let Err(e) = world.deserialize_resource(name, v) {
            warnings.push(e);
        }
    }
    world.insert_resource(WorldVars(state.variables.iter().cloned().collect()));
    // Quest states and the journal resolve against current content (ENG-DLG, Saves and hot
    // reload).
    warnings.extend(crate::quest::resolve_quests(world));
    warnings.extend(crate::dialogue::resolve_dialogue(world));
    // The deferred effects, rebuilt from their registered types.
    let types = world
        .try_resource::<EffectTypes>()
        .map(|t| t.clone())
        .unwrap_or_default();
    let mut effects = Vec::new();
    for e in &state.effects {
        match types.rebuild(e) {
            Some(effect) => effects.push(effect),
            None => warnings.push(format!(
                "the deferred effect `{}` can't be rebuilt; it is dropped",
                e.name
            )),
        }
    }
    if let Some(mut q) = world.try_resource_mut::<EffectQueue>() {
        q.restore(effects);
    }
    for id in &state.destroyed {
        streaming.states.insert(*id, EntityState::Destroyed);
    }
    let mut spawn_now: Vec<(u64, bool)> = Vec::new();
    for r in state.entities() {
        let held = state.area_record.get(&r.id).cloned().unwrap_or_else(|| {
            table
                .placed
                .get(&r.id)
                .map_or(Held::Region, |a| Held::Area(a.clone()))
        });
        let transform = r
            .components
            .iter()
            .find(|(n, _)| n == "transform")
            .and_then(|(_, v)| Transform::from_value(v));
        let extra = StoredExtra {
            components: r
                .components
                .iter()
                .filter(|(n, _)| n != "transform")
                .cloned()
                .collect(),
            lost: r.lost.clone(),
            parent: r.parent,
            entry: r.entry.clone(),
            carrier: r.carrier,
        };
        let mut extra = extra;
        // An equipped mark whose slot is gone, or that its item no longer fits, is removed
        // with one warning and no event (ENG-ENT-057).
        if let Some(i) = extra.components.iter().position(|(n, _)| n == "equipped") {
            let slot = crate::equipment::Equipped::from_value(&extra.components[i].1)
                .map(|e| e.slot)
                .unwrap_or_default();
            let item = r
                .entry
                .as_ref()
                .map(|e| e.id.clone())
                .or_else(|| streaming.item_entry(r.id))
                .unwrap_or_default();
            if !streaming.definitions().fits(&item, &slot) {
                extra.components.remove(i);
                warnings.push(format!(
                    "the item `{item}` ({:#x}) is no longer equipped: the slot `{slot}` is gone or no longer fits it",
                    r.id
                ));
            }
        }
        let carrier = extra.carrier;
        streaming.extras.insert(r.id, extra);
        // A wield mark without an equipped mark goes too (ENG-ANIM, Worn items).
        let wielded = crate::animation::WIELDED;
        if streaming.stored_component(r.id, wielded).is_some()
            && streaming.stored_component(r.id, "equipped").is_none()
        {
            streaming.remove_stored_component(r.id, wielded);
            let item = streaming.item_entry(r.id).unwrap_or_default();
            warnings.push(format!(
                "the item `{item}` ({:#x}) is no longer wielded: it isn't equipped",
                r.id
            ));
        }
        if carrier.is_some() {
            streaming.index_carrier(r.id, carrier);
        }
        match (&held, transform) {
            (Held::Player, _) => spawn_now.push((r.id, true)),
            (Held::Region, _) => spawn_now.push((r.id, false)),
            (Held::Area(a), Some(t)) => {
                streaming.states.insert(
                    r.id,
                    EntityState::Stored {
                        transform: t,
                        holder: a.clone(),
                    },
                );
            }
            // A placed entity in its own area whose transform is content's: it spawns from
            // the place entry, with its extra state.
            (Held::Area(_), None) => {}
            (Held::Carrier(_), _) => {}
        }
    }
    // The player and the region-held entities spawn now, before the load set.
    for (id, player) in spawn_now {
        let t = state
            .entities()
            .find(|r| r.id == id)
            .and_then(|r| r.components.iter().find(|(n, _)| n == "transform"))
            .and_then(|(_, v)| Transform::from_value(v))
            .unwrap_or_default();
        let e = if player {
            streaming.spawn_player(world, id, t)
        } else {
            streaming.spawn_at(world, id, t)
        };
        streaming.apply_extra(world, id, e);
    }
    warnings
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod effect_tests;
