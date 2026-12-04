//! Entity definitions (ENG-ENT, Entity definitions): the defining kinds `character` and
//! `item`, the `slot` kind, components set by registered name (ENG-ARCH-015), unique
//! entries, and the definitions that spawning reads.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_content::{
    Checked, ContentKind, Entry, Field, FieldType as ContentType, KindError, KindRegistry, Schema,
    Value as Content, ValueKind,
};
use mudwright_core::math::{Quat, Vec2, Vec3, Vec4};
use mudwright_core::serial::{AssetPath, EntryRef, FieldType, Value};
use mudwright_ecs::World;

use crate::animation::SlotSockets;
use crate::place::PLACE_KIND;

/// The character kind's name.
pub const CHARACTER_KIND: &str = "character";
/// The item kind's name.
pub const ITEM_KIND: &str = "item";
/// The field naming the mesh that a defining kind's entities draw.
pub(crate) const MESH_FIELDS: [(&str, &str); 2] = [(CHARACTER_KIND, "body"), (ITEM_KIND, "mesh")];
/// The slot kind's name.
pub const SLOT_KIND: &str = "slot";
/// Names that logic binds, which no unique entry may take as its ID (ENG-ENT, Entity
/// definitions).
pub const BOUND_NAMES: [&str; 2] = ["user", "item"];
/// The bare name of the player's entity in an entity parameter.
pub const PLAYER_NAME: &str = "player";

/// The serializable component types, by registered name, with their defaults: what a
/// `components` table may set.
#[derive(Debug, Clone, Default)]
pub struct ComponentTypes(BTreeMap<String, (FieldType, Value)>);

impl ComponentTypes {
    /// The serializable components a world registers.
    pub fn of(world: &World) -> Self {
        Self(
            world
                .serial_components()
                .into_iter()
                .map(|(name, ty)| {
                    let default = world.serial_default(name).unwrap_or_else(|| zero(&ty));
                    (name.to_owned(), (ty, default))
                })
                .collect(),
        )
    }

    /// A component's type and default.
    pub fn get(&self, name: &str) -> Option<&(FieldType, Value)> {
        self.0.get(name)
    }

    /// The value a `components` table gives a component, with the default's fields where
    /// the table leaves them out; an error with its byte offset otherwise.
    pub fn value(&self, name: &str, v: &Content) -> Result<Value, (usize, String)> {
        let Some((ty, default)) = self.0.get(name) else {
            return Err((
                v.span.start,
                format!("`{name}` isn't a registered component"),
            ));
        };
        convert(v, ty, default, name)
    }

    /// Every component of a `components` table, sorted by name, or the first error.
    pub fn values(&self, table: &Content) -> Result<Vec<(String, Value)>, (usize, String)> {
        let ValueKind::Table(items) = &table.kind else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for (name, span, v) in items {
            if !self.0.contains_key(name) {
                return Err((span.start, format!("`{name}` isn't a registered component")));
            }
            out.push((name.clone(), self.value(name, v)?));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }
}

/// A type's zero value: false, 0, empty, or the identity rotation.
fn zero(ty: &FieldType) -> Value {
    match ty {
        FieldType::Bool => Value::Bool(false),
        FieldType::I8 => Value::I8(0),
        FieldType::I16 => Value::I16(0),
        FieldType::I32 => Value::I32(0),
        FieldType::I64 => Value::I64(0),
        FieldType::U8 => Value::U8(0),
        FieldType::U16 => Value::U16(0),
        FieldType::U32 => Value::U32(0),
        FieldType::U64 => Value::U64(0),
        FieldType::F32 => Value::F32(0.0),
        FieldType::F64 => Value::F64(0.0),
        FieldType::String => Value::String(String::new()),
        FieldType::PersistentId => Value::PersistentId(Default::default()),
        FieldType::EntryRef => Value::EntryRef(EntryRef::default()),
        FieldType::AssetPath => Value::AssetPath(AssetPath::default()),
        FieldType::Vec2 => Value::Vec2(Vec2::ZERO),
        FieldType::Vec3 => Value::Vec3(Vec3::ZERO),
        FieldType::Vec4 => Value::Vec4(Vec4::ZERO),
        FieldType::Quat => Value::Quat(Quat::IDENTITY),
        FieldType::List(_) => Value::List(Vec::new()),
        FieldType::Struct(fields) => {
            Value::Struct(fields.iter().map(|(n, t)| (n.clone(), zero(t))).collect())
        }
    }
}

fn numbers<const N: usize>(v: &Content, path: &str) -> Result<[f32; N], (usize, String)> {
    let bad = || {
        (
            v.span.start,
            format!(
                "`{path}` is {N} numbers, `[{}]`",
                ["x", "y", "z", "w"][..N].join(", ")
            ),
        )
    };
    let ValueKind::Array(items) = &v.kind else {
        return Err(bad());
    };
    if items.len() != N {
        return Err(bad());
    }
    let mut out = [0.0; N];
    for (o, i) in out.iter_mut().zip(items) {
        *o = match i.kind {
            ValueKind::Float(f) => f as f32,
            ValueKind::Int(n) => n as f32,
            _ => return Err(bad()),
        };
    }
    Ok(out)
}

/// Converts content's value of a component field by the field's type.
fn convert(
    v: &Content,
    ty: &FieldType,
    default: &Value,
    path: &str,
) -> Result<Value, (usize, String)> {
    let at = v.span.start;
    let wrong = |what: &str| {
        Err((
            at,
            format!("`{path}` must be {what}, not {}", v.kind.type_name()),
        ))
    };
    macro_rules! int {
        ($variant:ident, $t:ty) => {
            match v.kind {
                ValueKind::Int(n) => <$t>::try_from(n).map(Value::$variant).map_err(|_| {
                    (
                        at,
                        format!("`{path}` is {n}, outside {}..={}", <$t>::MIN, <$t>::MAX),
                    )
                }),
                _ => wrong("an integer"),
            }
        };
    }
    let float = || match v.kind {
        ValueKind::Float(f) => Some(f),
        ValueKind::Int(n) => Some(n as f64),
        _ => None,
    };
    match ty {
        FieldType::Bool => match v.kind {
            ValueKind::Bool(b) => Ok(Value::Bool(b)),
            _ => wrong("a boolean"),
        },
        FieldType::I8 => int!(I8, i8),
        FieldType::I16 => int!(I16, i16),
        FieldType::I32 => int!(I32, i32),
        FieldType::I64 => int!(I64, i64),
        FieldType::U8 => int!(U8, u8),
        FieldType::U16 => int!(U16, u16),
        FieldType::U32 => int!(U32, u32),
        FieldType::U64 => int!(U64, u64),
        FieldType::F32 => float().map_or_else(|| wrong("a number"), |f| Ok(Value::F32(f as f32))),
        FieldType::F64 => float().map_or_else(|| wrong("a number"), |f| Ok(Value::F64(f))),
        FieldType::String => match &v.kind {
            ValueKind::String(s) => Ok(Value::String(s.clone())),
            _ => wrong("a string"),
        },
        FieldType::AssetPath => match &v.kind {
            ValueKind::String(s) => Ok(Value::AssetPath(AssetPath(s.clone()))),
            _ => wrong("an asset path"),
        },
        FieldType::PersistentId | FieldType::EntryRef => Err((
            at,
            format!(
                "`{path}` refers to an entity or an entry, which a `components` table can't set"
            ),
        )),
        FieldType::Vec2 => numbers::<2>(v, path).map(|[x, y]| Value::Vec2(Vec2::new(x, y))),
        FieldType::Vec3 => numbers::<3>(v, path).map(|[x, y, z]| Value::Vec3(Vec3::new(x, y, z))),
        FieldType::Vec4 => {
            numbers::<4>(v, path).map(|[x, y, z, w]| Value::Vec4(Vec4::new(x, y, z, w)))
        }
        FieldType::Quat => {
            numbers::<4>(v, path).map(|[x, y, z, w]| Value::Quat(Quat::from_xyzw(x, y, z, w)))
        }
        FieldType::List(inner) => match &v.kind {
            ValueKind::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, item)| convert(item, inner, &zero(inner), &format!("{path}[{i}]")))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::List),
            _ => wrong("a list"),
        },
        FieldType::Struct(fields) => {
            let ValueKind::Table(items) = &v.kind else {
                return wrong("a table");
            };
            if let Some((key, span, _)) = items
                .iter()
                .find(|(k, _, _)| !fields.iter().any(|(n, _)| n == k))
            {
                return Err((span.start, format!("`{path}` has no field `{key}`")));
            }
            let mut out = Vec::with_capacity(fields.len());
            for (name, fty) in fields {
                let fdefault = default.field(name).cloned().unwrap_or_else(|| zero(fty));
                let value = match items.iter().find(|(k, _, _)| k == name) {
                    Some((_, _, fv)) => convert(fv, fty, &fdefault, &format!("{path}.{name}"))?,
                    None => fdefault,
                };
                out.push((name.clone(), value));
            }
            Ok(Value::Struct(out))
        }
    }
}

fn row_schema() -> Schema {
    Schema::new(vec![
        Field::required("item", ContentType::EntryRef(ITEM_KIND.to_owned())),
        Field::optional("count", ContentType::Int),
        Field::optional("equipped", ContentType::EntryRef(SLOT_KIND.to_owned())),
    ])
}

/// The type of an `items` list.
pub(crate) fn rows() -> ContentType {
    ContentType::List(Box::new(ContentType::Table(row_schema())))
}

/// The `character` kind's own fields (ENG-ENT, Entity definitions).
pub fn character_kind() -> ContentKind {
    ContentKind {
        name: CHARACTER_KIND.to_owned(),
        schema: Schema::new(
            vec![
                Field::required("name", ContentType::PlayerText),
                Field::required("body", ContentType::AssetPath),
                Field::optional("items", rows()),
                Field::optional("notes", ContentType::Text),
                crate::physics::movement_field(),
            ]
            .into_iter()
            .chain(crate::routine::routine_fields())
            .chain(crate::combat::character_fields())
            .collect(),
        ),
        cook_version: 1,
        check: None,
    }
}

/// The `item` kind's own fields (ENG-ENT, Items and stacks).
pub fn item_kind() -> ContentKind {
    let text_list = || ContentType::List(Box::new(ContentType::Text));
    ContentKind {
        name: ITEM_KIND.to_owned(),
        schema: Schema::new(
            vec![
                Field::required("name", ContentType::PlayerText),
                Field::optional("description", ContentType::PlayerText),
                Field::optional("icon", ContentType::AssetPath),
                Field::required("mesh", ContentType::AssetPath),
                Field::optional("worn_mesh", ContentType::AssetPath),
                Field::optional("stack_limit", ContentType::Int),
                Field::optional("tags", text_list()),
                Field::optional("accepts", text_list()),
                Field::optional("hides", text_list()),
                Field::optional("items", rows()),
                Field::optional(
                    "slots",
                    ContentType::List(Box::new(ContentType::EntryRef(SLOT_KIND.to_owned()))),
                ),
                Field::optional(
                    "use",
                    ContentType::Table(Schema::new(vec![
                        Field::optional("when", ContentType::Condition),
                        Field::optional("effects", ContentType::Effects),
                        Field::optional("consume", ContentType::Int),
                    ])),
                ),
            ]
            .into_iter()
            .chain(crate::combat::item_fields())
            .collect(),
        ),
        cook_version: 1,
        check: Some(Arc::new(check_item)),
    }
}

/// An item's own rules: a stack limit of at least 1, and a `consume` from 0 to it.
fn check_item(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let limit = crate::items::stack_limit(&entry.fields);
    if limit < 1 {
        let at = entry.fields.get("stack_limit").map_or(0, |v| v.span.start);
        out.push((
            at,
            format!("the stack limit is {limit}; it must be at least 1"),
        ));
    }
    if let Some(c) = entry.fields.get("use").and_then(|u| u.get("consume"))
        && let ValueKind::Int(n) = c.kind
        && !(0..=limit.max(1)).contains(&n)
    {
        out.push((
            c.span.start,
            format!("`consume` is {n}; it must be from 0 to the stack limit"),
        ));
    }
    out
}

/// The `slot` kind (ENG-ENT, Equipment).
pub fn slot_kind() -> ContentKind {
    ContentKind {
        name: SLOT_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required("name", ContentType::PlayerText),
            Field::optional("stowed_socket", ContentType::Text),
            Field::optional("wielded_socket", ContentType::Text),
        ]),
        cook_version: 1,
        check: None,
    }
}

/// The defining kinds and what their checks need: the component types, and the game's
/// player entry.
#[derive(Clone)]
pub struct EntityKinds {
    types: Arc<ComponentTypes>,
    defining: Vec<ContentKind>,
    player: Option<String>,
    /// The clock hours of the game's day, which bound a period's start time.
    day_hours: u32,
}

impl EntityKinds {
    /// The engine's defining kinds, `character` and `item`, over these component types.
    pub fn new(types: ComponentTypes) -> Self {
        Self {
            types: Arc::new(types),
            defining: vec![character_kind(), item_kind()],
            player: None,
            day_hours: 24,
        }
    }

    /// Adds a game's defining kind; it gets `unique` and `components` like the engine's.
    pub fn add_defining(&mut self, kind: ContentKind) {
        self.defining.push(kind);
    }

    /// Sets the game's player entry, a unique character entry that isn't placed.
    pub fn set_player(&mut self, id: &str) {
        self.player = Some(id.to_owned());
    }

    /// Sets the clock hours of the game's day, as the clock's settings have them.
    pub fn set_day_hours(&mut self, hours: u32) {
        self.day_hours = hours;
    }

    /// The player entry, if the game set one.
    pub fn player(&self) -> Option<&str> {
        self.player.as_deref()
    }

    /// The names of the defining kinds.
    pub fn defining(&self) -> Vec<String> {
        self.defining.iter().map(|k| k.name.clone()).collect()
    }

    /// The component types.
    pub fn types(&self) -> &ComponentTypes {
        &self.types
    }

    /// Registers the `slot` kind, the defining kinds with `unique` and `components` and
    /// the check of their components, and the checks across kinds.
    pub fn register(&self, kinds: &mut KindRegistry) {
        kinds.register(slot_kind());
        kinds.register(crate::routine::activity_kind());
        kinds.register(crate::animation::visual_effect_kind());
        kinds.register(crate::animation::clip_set_kind());
        kinds.register(crate::combat::projectile_kind());
        kinds.register(crate::combat::attack_kind(self.types.clone()));
        kinds.register(crate::combat::combat_style_kind());
        kinds.register_check_kinds(Arc::new(crate::combat::check_combat));
        kinds.register_check_kinds(Arc::new(crate::routine::check_roles));
        kinds.register_check_kinds(Arc::new(crate::animation::check_clip_sets));
        kinds.leave_uncooked(CHARACTER_KIND, "notes");
        // A use block names its user and its item (ENG-ENT, Item use).
        let entity = || mudwright_content::Type::Entity;
        let bound = vec![("user".to_owned(), entity()), ("item".to_owned(), entity())];
        for kind in &self.defining {
            let mut kind = kind.clone();
            kind.schema
                .fields
                .push(Field::optional("unique", ContentType::Bool));
            kind.schema
                .fields
                .push(Field::optional("components", ContentType::Components));
            kind.schema.fields.push(Field::optional(
                crate::animation::CLIP_SET_FIELD,
                ContentType::EntryRef(crate::animation::CLIP_SET_KIND.to_owned()),
            ));
            kind.schema.fields.push(crate::animation::effects_field());
            let own = kind.check.take();
            let types = self.types.clone();
            let day_hours = self.day_hours;
            kind.check = Some(Arc::new(move |entry: &Entry| {
                let mut out = own.as_ref().map(|c| c(entry)).unwrap_or_default();
                if entry.kind == CHARACTER_KIND {
                    out.extend(crate::routine::check_routine(entry, day_hours));
                    out.extend(crate::physics::check_movement(entry));
                    out.extend(crate::combat::check_fighter(entry));
                }
                if entry.kind == ITEM_KIND {
                    out.extend(crate::combat::check_weapon(entry));
                }
                if let Some(table) = entry.fields.get("components")
                    && let Err(e) = types.values(table)
                {
                    out.push(e);
                }
                out
            }));
            let name = kind.name.clone();
            kinds.register(kind);
            if name == ITEM_KIND {
                kinds.bind_names(ITEM_KIND, bound.clone());
            }
        }
        let defining: BTreeSet<String> = self.defining().into_iter().collect();
        let player = self.player.clone();
        let d = defining.clone();
        kinds.register_check_kinds(Arc::new(move |entries| {
            check_kinds(entries, &d, player.as_deref())
        }));
        let d = defining.clone();
        kinds.register_check_kinds(Arc::new(move |entries| {
            crate::items::check_items(entries, &d)
        }));
        // A placed entity's inline components.
        let types = self.types.clone();
        kinds.register_check_kinds(Arc::new(move |entries| {
            let mut out = Vec::new();
            for place in entries.iter().filter(|e| e.kind == PLACE_KIND) {
                for item in entities(place) {
                    if let Some(table) = item.get("components")
                        && let Err((at, message)) = types.values(table)
                    {
                        out.push((
                            PLACE_KIND.to_owned(),
                            KindError {
                                id: place.id.clone(),
                                at: Some(at),
                                message,
                                also: Vec::new(),
                                file: None,
                            },
                        ));
                    }
                }
            }
            out
        }));
    }

    /// The definitions of the defining entries that passed validation.
    pub fn definitions<'a>(&self, entries: impl IntoIterator<Item = &'a Checked>) -> Definitions {
        let defining = self.defining();
        let entries: Vec<&Checked> = entries.into_iter().collect();
        let mut out = Definitions {
            player: self.player.clone(),
            items: crate::items::ItemIndex::of(entries.iter().copied()),
            types: self.types.clone(),
            ..Definitions::default()
        };
        out.clip_sets = crate::animation::ClipSetDef::of_entries(entries.iter().map(|c| &c.entry));
        out.combat = Arc::new(crate::combat::CombatDefs::of(
            entries.iter().map(|c| &c.entry),
            &self.types,
        ));
        let mut places = Vec::new();
        for c in entries {
            let e = &c.entry;
            if e.kind == PLACE_KIND {
                places.push(e);
            }
            if e.kind == SLOT_KIND {
                let socket = |f: &str| e.fields.get(f).and_then(Content::as_str).map(str::to_owned);
                out.slots.insert(
                    e.id.clone(),
                    SlotSockets {
                        stowed: socket("stowed_socket"),
                        wielded: socket("wielded_socket"),
                    },
                );
            }
            if e.kind == crate::routine::ACTIVITY_KIND
                && let Some(activity) = crate::animation::Activity::of(e)
            {
                out.activities.insert(e.id.clone(), Arc::new(activity));
            }
            if e.kind == crate::animation::VISUAL_EFFECT_KIND {
                let effect = crate::animation::VisualEffect::of(e);
                out.visual_effects.insert(e.id.clone(), Arc::new(effect));
            }
            if e.kind == CHARACTER_KIND
                && let Some(routine) = crate::routine::Routine::of(c, self.day_hours)
            {
                out.routines.insert(e.id.clone(), Arc::new(routine));
            }
            if e.kind == CHARACTER_KIND {
                let movement = crate::physics::Movement::of(e);
                if !movement.is_empty() {
                    out.movements.insert(e.id.clone(), movement);
                }
            }
            if e.kind == ITEM_KIND
                && let Some(block) = e.fields.get("use")
            {
                let consume = match block.get("consume").map(|c| &c.kind) {
                    Some(ValueKind::Int(n)) => u32::try_from(*n).unwrap_or(0),
                    _ => 0,
                };
                out.uses.insert(
                    e.id.clone(),
                    Arc::new(ItemUse {
                        when: c
                            .conditions
                            .iter()
                            .find(|(p, _)| p == "use.when")
                            .map(|(_, c)| c.tree.clone()),
                        effects: c
                            .effects
                            .iter()
                            .find(|(p, _)| p == "use.effects")
                            .map(|(_, l)| l.clone())
                            .unwrap_or_default(),
                        consume,
                    }),
                );
            }
            if !defining.contains(&e.kind) {
                continue;
            }
            let components = e
                .fields
                .get("components")
                .map(|t| self.types.values(t).unwrap_or_default())
                .unwrap_or_default();
            let def = Definition {
                entry: EntryRef {
                    kind: e.kind.clone(),
                    id: e.id.clone(),
                },
                unique: e.fields.get("unique").and_then(Content::as_bool) == Some(true),
                components,
            };
            // Its own asset paths, such as an item's mesh or a character's body.
            let paths: Vec<String> = self
                .defining
                .iter()
                .find(|k| k.name == e.kind)
                .map(|k| {
                    k.schema
                        .fields
                        .iter()
                        .filter(|f| f.ty == ContentType::AssetPath)
                        .filter_map(|f| e.fields.get(&f.name).and_then(Content::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            out.assets.insert((e.kind.clone(), e.id.clone()), paths);
            if let Some(set) = e
                .fields
                .get(crate::animation::CLIP_SET_FIELD)
                .and_then(Content::as_str)
            {
                out.clip_set_of
                    .insert((e.kind.clone(), e.id.clone()), set.to_owned());
            }
            let effects = crate::animation::entity_effects(e);
            if !effects.is_empty() {
                out.entity_effects
                    .insert((e.kind.clone(), e.id.clone()), effects.into());
            }
            if e.kind == ITEM_KIND
                && let Some(worn) = e.fields.get("worn_mesh").and_then(Content::as_str)
            {
                out.worn_meshes.insert(e.id.clone(), worn.to_owned());
            }
            // The mesh its entities draw (ENG-WORLD, Run-time spawns).
            if let Some(mesh) = MESH_FIELDS
                .iter()
                .find(|(k, _)| *k == e.kind)
                .and_then(|(_, f)| e.fields.get(f))
                .and_then(Content::as_str)
            {
                out.meshes
                    .insert((e.kind.clone(), e.id.clone()), mesh.to_owned());
            }
            out.by_id
                .entry(e.id.clone())
                .or_default()
                .push(e.kind.clone());
            out.defs
                .insert((e.kind.clone(), e.id.clone()), Arc::new(def));
        }
        // Each unique entry's entity is its one placement.
        for place in places {
            for item in entities(place) {
                let (Some(name), Some(d)) = (
                    item.get("id").and_then(Content::as_str),
                    item.get("defines").and_then(Content::as_str),
                ) else {
                    continue;
                };
                if out.named(d).is_some_and(|def| def.unique) {
                    out.unique
                        .insert(d.to_owned(), crate::ids::placed_id(&place.id, name));
                }
            }
        }
        out
    }
}

/// What a defining entry gives each entity spawned from it.
#[derive(Debug, Clone, PartialEq)]
pub struct Definition {
    /// The entry.
    pub entry: EntryRef,
    /// Whether its entity exists once.
    pub unique: bool,
    /// Its components, sorted by registered name.
    pub components: Vec<(String, Value)>,
}

/// The definitions of every defining entry, which load at Boot (ENG-ENT, Entity
/// definitions).
#[derive(Debug, Clone, Default)]
pub struct Definitions {
    defs: BTreeMap<(String, String), Arc<Definition>>,
    by_id: BTreeMap<String, Vec<String>>,
    /// Each placed unique entry's entity, by entry ID.
    unique: BTreeMap<String, u64>,
    /// The game's player entry.
    player: Option<String>,
    /// What starting items need of each entry.
    items: crate::items::ItemIndex,
    /// The component types, for a placed entity's inline components.
    types: Arc<ComponentTypes>,
    /// The slot entries, with their sockets.
    slots: BTreeMap<String, SlotSockets>,
    /// Each item entry's use block.
    uses: BTreeMap<String, Arc<ItemUse>>,
    /// Each defining entry's own asset paths.
    assets: BTreeMap<(String, String), Vec<String>>,
    /// Each defining entry's mesh, by kind and ID.
    meshes: BTreeMap<(String, String), String>,
    /// Each item entry's worn mesh, for those that have one.
    worn_meshes: BTreeMap<String, String>,
    /// Each character entry's routine.
    routines: BTreeMap<String, Arc<crate::routine::Routine>>,
    /// The activity entries.
    activities: BTreeMap<String, Arc<crate::animation::Activity>>,
    /// What each character entry's `movement` table sets, for those that have one.
    movements: BTreeMap<String, crate::physics::Movement>,
    /// The visual effect entries.
    visual_effects: BTreeMap<String, Arc<crate::animation::VisualEffect>>,
    /// The clip set entries, each with the sets it extends filled in.
    clip_sets: BTreeMap<String, Arc<crate::animation::ClipSetDef>>,
    /// Each defining entry's clip set, by kind and ID, for those that name one.
    clip_set_of: BTreeMap<(String, String), String>,
    /// Each defining entry's looping visual effects, by kind and ID, for those that list some.
    entity_effects: BTreeMap<(String, String), Arc<[crate::animation::EntityEffect]>>,
    /// The combat definitions: attacks, weapons, and fighters.
    combat: Arc<crate::combat::CombatDefs>,
}

/// An item's use block, compiled (ENG-ENT, Item use).
#[derive(Debug, Clone, PartialEq)]
pub struct ItemUse {
    /// When it is available, with `user` and `item` bound.
    pub when: Option<mudwright_content::Compiled>,
    /// Its effects, in order.
    pub effects: Vec<mudwright_content::CompiledEffect>,
    /// How many of the stack it removes once its effects have run.
    pub consume: u32,
}

impl Definitions {
    /// A definition by kind and entry ID.
    pub fn get(&self, entry: &EntryRef) -> Option<&Arc<Definition>> {
        self.defs.get(&(entry.kind.clone(), entry.id.clone()))
    }

    /// The definition an entry ID names on its own, as a placed entity's `defines` does;
    /// `None` if no defining kind, or several, have it.
    pub fn named(&self, id: &str) -> Option<&Arc<Definition>> {
        match self.by_id.get(id).map(Vec::as_slice) {
            Some([kind]) => self.defs.get(&(kind.clone(), id.to_owned())),
            _ => None,
        }
    }

    /// Every definition.
    pub fn iter(&self) -> impl Iterator<Item = &Arc<Definition>> {
        self.defs.values()
    }

    /// What starting items need of each entry.
    pub fn items(&self) -> &crate::items::ItemIndex {
        &self.items
    }

    /// The component types.
    pub fn types(&self) -> &ComponentTypes {
        &self.types
    }

    /// Whether an item entry lists a slot that exists: an equipped mark there is valid
    /// (ENG-ENT-057).
    pub fn fits(&self, item: &str, slot: &str) -> bool {
        self.slots.contains_key(slot)
            && self
                .items
                .item(item)
                .is_some_and(|i| i.slots.iter().any(|s| s == slot))
    }

    /// A slot entry's sockets (ENG-ANIM, Worn items).
    pub fn slot_sockets(&self, slot: &str) -> Option<&SlotSockets> {
        self.slots.get(slot)
    }

    /// A defining entry's own asset paths, such as a mesh or a body.
    pub fn assets_of(&self, entry: &EntryRef) -> &[String] {
        self.assets
            .get(&(entry.kind.clone(), entry.id.clone()))
            .map_or(&[], Vec::as_slice)
    }

    /// The mesh a defining entry's entities draw: an item's `mesh`, a character's `body`.
    pub fn mesh_of(&self, entry: &EntryRef) -> Option<&str> {
        self.meshes
            .get(&(entry.kind.clone(), entry.id.clone()))
            .map(String::as_str)
    }

    /// The mesh an item entry shows while equipped, if it has its own (ENG-ANIM, Worn items).
    pub fn worn_mesh_of(&self, item: &str) -> Option<&str> {
        self.worn_meshes.get(item).map(String::as_str)
    }

    /// What a character entry's `movement` table sets, if it has one.
    pub fn movement(&self, character: &str) -> Option<&crate::physics::Movement> {
        self.movements.get(character)
    }

    /// An activity entry.
    pub fn activity(&self, id: &str) -> Option<&Arc<crate::animation::Activity>> {
        self.activities.get(id)
    }

    /// A visual effect entry.
    pub fn visual_effect(&self, id: &str) -> Option<&Arc<crate::animation::VisualEffect>> {
        self.visual_effects.get(id)
    }

    /// The visual effect entries, by ID.
    pub fn visual_effects(
        &self,
    ) -> impl Iterator<Item = (&str, &Arc<crate::animation::VisualEffect>)> {
        self.visual_effects.iter().map(|(id, e)| (id.as_str(), e))
    }

    /// The looping visual effects a defining entry lists (ENG-ANIM, Worn items).
    pub fn effects_of(&self, entry: &EntryRef) -> &[crate::animation::EntityEffect] {
        self.entity_effects
            .get(&(entry.kind.clone(), entry.id.clone()))
            .map_or(&[], |e| e)
    }

    /// A clip set entry, with the sets it extends filled in.
    pub fn clip_set(&self, id: &str) -> Option<&Arc<crate::animation::ClipSetDef>> {
        self.clip_sets.get(id)
    }

    /// The clip set a defining entry names.
    pub fn clip_set_of(&self, entry: &EntryRef) -> Option<&str> {
        self.clip_set_of
            .get(&(entry.kind.clone(), entry.id.clone()))
            .map(String::as_str)
    }

    /// A character entry's routine.
    pub fn routine(&self, character: &str) -> Option<&Arc<crate::routine::Routine>> {
        self.routines.get(character)
    }

    /// An item entry's use block.
    pub fn use_of(&self, item: &str) -> Option<&Arc<ItemUse>> {
        self.uses.get(item)
    }

    /// The persistent ID of a placed unique entry's entity.
    pub fn unique_entity(&self, id: &str) -> Option<u64> {
        self.unique.get(id).copied()
    }

    /// The combat definitions (ENG-CMB, Content interface).
    pub fn combat(&self) -> &crate::combat::CombatDefs {
        &self.combat
    }

    /// The game's player entry.
    pub fn player(&self) -> Option<&str> {
        self.player.as_deref()
    }

    /// These definitions with `id` as the game's player entry.
    #[cfg(test)]
    pub(crate) fn with_player(&self, id: &str) -> Self {
        Self {
            player: Some(id.to_owned()),
            ..self.clone()
        }
    }
}

fn entities(entry: &Entry) -> &[Content] {
    match entry.fields.get("entities").map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

fn id_at(entry: &Entry) -> Option<usize> {
    entry.fields.get("id").map(|v| v.span.start)
}

/// The rules that relate place entries and defining entries: what `defines` names, where
/// unique entries are placed, and which IDs unique entries may take.
fn check_kinds(
    entries: &[&Entry],
    defining: &BTreeSet<String>,
    player: Option<&str>,
) -> Vec<(String, KindError)> {
    let mut out = Vec::new();
    let mut by_id: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for e in entries.iter().filter(|e| defining.contains(&e.kind)) {
        by_id.entry(e.id.as_str()).or_default().push(e);
    }
    let unique = |e: &Entry| e.fields.get("unique").and_then(Content::as_bool) == Some(true);
    // Where each defining entry is placed.
    let mut placements: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for place in entries.iter().filter(|e| e.kind == PLACE_KIND) {
        for item in entities(place) {
            let Some(d) = item.get("defines") else {
                continue;
            };
            let Some(id) = d.as_str() else { continue };
            let name = item.get("id").and_then(Content::as_str).unwrap_or("");
            let fail = |message: String| {
                (
                    PLACE_KIND.to_owned(),
                    KindError {
                        id: place.id.clone(),
                        at: Some(d.span.start),
                        message,
                        also: Vec::new(),
                        file: None,
                    },
                )
            };
            match by_id.get(id).map(Vec::as_slice) {
                None | Some([]) => out.push(fail(format!(
                    "the entity `{name}` defines itself by `{id}`, which is no defining entry"
                ))),
                Some([def]) => placements
                    .entry((def.kind.clone(), def.id.clone()))
                    .or_default()
                    .push(format!("{}#{name}", place.id)),
                Some(several) => {
                    let kinds: Vec<&str> = several.iter().map(|e| e.kind.as_str()).collect();
                    out.push(fail(format!(
                        "the entity `{name}` defines itself by `{id}`, which names entries of several kinds: {}",
                        kinds.join(", ")
                    )));
                }
            }
        }
    }
    let fail = |e: &Entry, message: String| {
        (
            e.kind.clone(),
            KindError {
                id: e.id.clone(),
                at: id_at(e),
                message,
                also: Vec::new(),
                file: None,
            },
        )
    };
    for (id, defs) in &by_id {
        for e in defs.iter().filter(|e| unique(e)) {
            let placed = placements
                .get(&(e.kind.clone(), e.id.clone()))
                .cloned()
                .unwrap_or_default();
            let is_player = player == Some(*id) && e.kind == CHARACTER_KIND;
            if is_player && !placed.is_empty() {
                out.push(fail(
                    e,
                    format!(
                        "`{id}` is the player's entry, which the engine spawns; it is placed at {}",
                        placed.join(", ")
                    ),
                ));
            } else if placed.len() > 1 {
                out.push(fail(
                    e,
                    format!(
                        "the unique entry `{id}` is placed {} times: {}",
                        placed.len(),
                        placed.join(", ")
                    ),
                ));
            } else if placed.is_empty() && !is_player {
                out.push(fail(
                    e,
                    format!("the unique entry `{id}` is placed nowhere; place it exactly once"),
                ));
            }
            if BOUND_NAMES.contains(id) || *id == PLAYER_NAME && !is_player {
                out.push(fail(
                    e,
                    format!("the unique entry `{id}` takes a name that logic binds; rename it"),
                ));
            }
            for other in defs.iter().filter(|o| unique(o) && o.kind != e.kind) {
                out.push(fail(
                    e,
                    format!(
                        "the unique entries `{}:{id}` and `{}:{id}` share an ID; rename one",
                        e.kind, other.kind
                    ),
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests;
