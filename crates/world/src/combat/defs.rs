//! Combat's content (ENG-CMB, Content interface): the `attack`, `projectile`, and
//! `combat_style` kinds, the fields combat adds to characters and items, their checks, and the
//! compiled definitions.

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_content::{
    ContentKind, Entry, Field, FieldType as T, KindError, Schema, Value as Content, ValueKind,
};
use mudwright_core::math::Vec3;
use mudwright_core::serial::Value;
use mudwright_physics::QueryShape;

use crate::animation::Layer;
use crate::define::{CHARACTER_KIND, ComponentTypes, ITEM_KIND};

/// The attack kind's name.
pub const ATTACK_KIND: &str = "attack";
/// The projectile kind's name.
pub const PROJECTILE_KIND: &str = "projectile";
/// The combat style kind's name.
pub const COMBAT_STYLE_KIND: &str = "combat_style";

/// A combat style's fields, in the order of [`CombatStyle`]'s.
const STYLE_FIELDS: [&str; 6] = [
    "preferred_distance",
    "aggression",
    "reaction_time",
    "memory_time",
    "search_time",
    "weapon_switch_time",
];

/// A combat style (ENG-CMB, Combat AI): distances in meters, times in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CombatStyle {
    /// Where it waits and circles while it has no attack slot.
    pub preferred_distance: f32,
    /// The chance per second of starting an attack while one fits.
    pub aggression: f32,
    /// How long after gaining a known opponent it starts Fighting.
    pub reaction_time: f32,
    /// How long it keeps an opponent it no longer perceives.
    pub memory_time: f32,
    /// How long it searches or stays Alerted before returning to Calm.
    pub search_time: f32,
    /// How long no attack of the wielded weapon must fit before it switches.
    pub weapon_switch_time: f32,
}

impl Default for CombatStyle {
    /// The engine's default style.
    fn default() -> Self {
        Self {
            preferred_distance: 3.0,
            aggression: 0.5,
            reaction_time: 0.5,
            memory_time: 10.0,
            search_time: 20.0,
            weapon_switch_time: 2.0,
        }
    }
}

impl CombatStyle {
    /// `self` with the fields a style entry sets, in the order of [`STYLE_FIELDS`], in their
    /// place.
    fn over(mut self, set: &[Option<f32>; 6]) -> Self {
        let slots = [
            &mut self.preferred_distance,
            &mut self.aggression,
            &mut self.reaction_time,
            &mut self.memory_time,
            &mut self.search_time,
            &mut self.weapon_switch_time,
        ];
        for (slot, value) in slots.into_iter().zip(set) {
            if let Some(v) = value {
                *slot = *v;
            }
        }
        self
    }
}

/// What an attack tests (ADR-0023).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitMode {
    /// An overlap test of a volume placed relative to the attacker.
    Volume,
    /// A cast of the weapon's hit shape between the socket's poses in two ticks.
    Swept,
    /// A projectile released at the cue's `release` event.
    Projectile,
    /// Only an area hit.
    None,
}

impl HitMode {
    const NAMES: [(&'static str, Self); 4] = [
        ("volume", Self::Volume),
        ("swept", Self::Swept),
        ("projectile", Self::Projectile),
        ("none", Self::None),
    ];

    fn parse(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, m)| *m)
    }

    /// Whether it has a hit window.
    pub fn melee(self) -> bool {
        matches!(self, Self::Volume | Self::Swept)
    }
}

/// Which input starts an attack for the player (ENG-CMB, Player attacks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttackInput {
    /// `attack`.
    Primary,
    /// `attack_alt`.
    Alternate,
}

/// A box, capsule, or sphere at an offset: an attack volume in the attacker's space, or a
/// weapon's hit shape in its wielded socket's space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Volume {
    /// The shape.
    pub shape: QueryShape,
    /// Its center.
    pub offset: Vec3,
}

impl Volume {
    /// Scaled by a weapon reach: the offset's horizontal components and the shape's size,
    /// but for a box's or capsule's height (ENG-CMB, Content interface).
    pub fn reached(&self, reach: f32) -> Self {
        let shape = match self.shape {
            QueryShape::Box { half_extents: h } => QueryShape::Box {
                half_extents: Vec3::new(h.x * reach, h.y, h.z * reach),
            },
            QueryShape::Capsule {
                half_height,
                radius,
            } => QueryShape::Capsule {
                half_height,
                radius: radius * reach,
            },
            QueryShape::Sphere { radius } => QueryShape::Sphere {
                radius: radius * reach,
            },
        };
        Self {
            shape,
            offset: Vec3::new(self.offset.x * reach, self.offset.y, self.offset.z * reach),
        }
    }
}

/// An attack entry, compiled.
#[derive(Clone, Debug, PartialEq)]
pub struct AttackDef {
    /// The entry's ID.
    pub id: Arc<str>,
    /// The cue the attacker plays.
    pub cue: Arc<str>,
    /// The layer it plays on.
    pub layer: Layer,
    /// What it tests.
    pub hit_mode: HitMode,
    /// For `volume`: the volume.
    pub volume: Option<Volume>,
    /// For `projectile`: the projectile entry.
    pub projectile: Option<Arc<str>>,
    /// For `projectile`: the attacker's socket it is released from.
    pub socket: Option<Arc<str>>,
    /// Its area hit's radius and clip event.
    pub area: Option<(f32, Arc<str>)>,
    /// Whether its area hit can hit the attacker.
    pub hits_attacker: bool,
    /// The item it needs and uses up.
    pub ammo: Option<Arc<str>>,
    /// The player's input that starts it.
    pub input: Option<AttackInput>,
    /// Seconds after it starts before the same attacker can start it again.
    pub cooldown: f32,
    /// The AI's distance range, between capsule surfaces, in meters.
    pub range: (f32, f32),
    /// Its weight among the attacks that fit.
    pub weight: f32,
    /// The game's own fields, sorted by registered name.
    pub components: Vec<(String, Value)>,
}

/// A projectile entry, compiled.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectileDef {
    /// The entry's ID.
    pub id: Arc<str>,
    /// Its release speed, in m/s.
    pub speed: f32,
    /// The factor of gravity it falls by.
    pub gravity_scale: f32,
    /// Its linear drag: the fraction of its velocity it loses per second.
    pub drag: f32,
    /// Its radius, in meters; 0 for a ray.
    pub radius: f32,
    /// Its longest flight time, in seconds.
    pub flight_time: f32,
    /// The item entry it leaves on impact.
    pub leaves: Option<Arc<str>>,
    /// The radius of its area hit on impact.
    pub impact_area: Option<f32>,
    /// Whether its area hit can hit the attacker.
    pub hits_attacker: bool,
}

fn projectile_of(e: &Entry) -> Option<ProjectileDef> {
    let f = |k: &str| e.fields.get(k);
    Some(ProjectileDef {
        id: Arc::from(e.id.as_str()),
        speed: f("speed").and_then(number)?,
        gravity_scale: f("gravity_scale").and_then(number).unwrap_or(1.0),
        drag: f("drag").and_then(number).unwrap_or(0.0),
        radius: f("radius").and_then(number).unwrap_or(0.0),
        flight_time: f("flight_time").and_then(number).unwrap_or(10.0),
        leaves: f("leaves").and_then(Content::as_str).map(Arc::from),
        impact_area: f("impact_area").and_then(number),
        hits_attacker: f("hits_attacker").and_then(Content::as_bool) == Some(true),
    })
}

/// What an item entry gives combat: the attacks it allows, its reach, and its hit shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Weapon {
    /// The attacks it allows, in order.
    pub attacks: Vec<Arc<str>>,
    /// The weapon reach.
    pub reach: f32,
    /// The hit shape, in the wielded socket's space.
    pub hit_shape: Option<Volume>,
}

/// A body part: the band of a capsule from the fraction `from` of its height up to the next
/// band's.
#[derive(Clone, Debug, PartialEq)]
pub struct BodyPart {
    /// Its name, such as `head`.
    pub name: Arc<str>,
    /// Where it starts, as a fraction of the capsule's height.
    pub from: f32,
}

/// The band of `parts` that a point at `fraction` of the capsule's height falls in.
pub fn band_of(parts: &[BodyPart], fraction: f32) -> Option<&Arc<str>> {
    parts
        .iter()
        .rev()
        .find(|p| fraction >= p.from)
        .or_else(|| parts.first())
        .map(|p| &p.name)
}

/// What a character entry gives combat.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fighter {
    /// Its attacks without a weapon.
    pub attacks: Vec<Arc<str>>,
    /// Its body parts; `None` for the game's default.
    pub body_parts: Option<Vec<BodyPart>>,
    /// Its combat style entry; `None` for the game's default style.
    pub style: Option<Arc<str>>,
    /// Its sight distance, in meters; `None` for the game's default.
    pub sight_distance: Option<f32>,
    /// Its view cone, in degrees; `None` for the game's default.
    pub view_cone: Option<f32>,
}

/// The combat definitions of every valid entry.
#[derive(Clone, Debug, Default)]
pub struct CombatDefs {
    attacks: BTreeMap<String, Arc<AttackDef>>,
    projectiles: BTreeMap<String, Arc<ProjectileDef>>,
    weapons: BTreeMap<String, Arc<Weapon>>,
    fighters: BTreeMap<String, Arc<Fighter>>,
    styles: BTreeMap<String, [Option<f32>; 6]>,
}

impl CombatDefs {
    /// The definitions of `entries`, which passed validation.
    pub fn of<'a>(entries: impl IntoIterator<Item = &'a Entry>, types: &ComponentTypes) -> Self {
        let mut out = Self::default();
        for e in entries {
            match e.kind.as_str() {
                ATTACK_KIND => {
                    if let Some(a) = attack_of(e, types) {
                        out.attacks.insert(e.id.clone(), Arc::new(a));
                    }
                }
                PROJECTILE_KIND => {
                    if let Some(p) = projectile_of(e) {
                        out.projectiles.insert(e.id.clone(), Arc::new(p));
                    }
                }
                ITEM_KIND => {
                    let weapon = Weapon {
                        attacks: refs(e.fields.get("attacks")),
                        reach: e.fields.get("reach").and_then(number).unwrap_or(1.0),
                        hit_shape: e.fields.get("hit_shape").and_then(volume_of),
                    };
                    if !weapon.attacks.is_empty() || weapon.hit_shape.is_some() {
                        out.weapons.insert(e.id.clone(), Arc::new(weapon));
                    }
                }
                COMBAT_STYLE_KIND => {
                    let set = STYLE_FIELDS.map(|f| e.fields.get(f).and_then(number));
                    out.styles.insert(e.id.clone(), set);
                }
                CHARACTER_KIND => {
                    let f = |k: &str| e.fields.get(k);
                    let fighter = Fighter {
                        attacks: refs(f("attacks")),
                        body_parts: f("body_parts").map(body_parts),
                        style: f("combat_style").and_then(Content::as_str).map(Arc::from),
                        sight_distance: f("sight_distance").and_then(number),
                        view_cone: f("view_cone").and_then(number),
                    };
                    if fighter != Fighter::default() {
                        out.fighters.insert(e.id.clone(), Arc::new(fighter));
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// An attack entry.
    pub fn attack(&self, id: &str) -> Option<&Arc<AttackDef>> {
        self.attacks.get(id)
    }

    /// A projectile entry.
    pub fn projectile(&self, id: &str) -> Option<&Arc<ProjectileDef>> {
        self.projectiles.get(id)
    }

    /// What an item entry gives combat, if it allows attacks or has a hit shape.
    pub fn weapon(&self, item: &str) -> Option<&Arc<Weapon>> {
        self.weapons.get(item)
    }

    /// What a character entry gives combat, if it sets anything.
    pub fn fighter(&self, character: &str) -> Option<&Arc<Fighter>> {
        self.fighters.get(character)
    }

    /// The combat style of a character entry: its style entry's fields over `defaults`, the
    /// game's default style; `defaults` for a character without one or for no character.
    pub fn style(&self, character: Option<&str>, defaults: CombatStyle) -> CombatStyle {
        character
            .and_then(|c| self.fighters.get(c)?.style.as_ref())
            .and_then(|s| self.styles.get(&**s))
            .map_or(defaults, |set| defaults.over(set))
    }
}

fn number(v: &Content) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(i) => Some(i as f32),
        _ => None,
    }
}

fn list(v: Option<&Content>) -> &[Content] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

fn numbers(v: &Content) -> Vec<f32> {
    list(Some(v)).iter().filter_map(number).collect()
}

fn refs(v: Option<&Content>) -> Vec<Arc<str>> {
    list(v)
        .iter()
        .filter_map(Content::as_str)
        .map(Arc::from)
        .collect()
}

fn text<'a>(table: &'a Content, field: &str) -> Option<&'a str> {
    table.get(field).and_then(Content::as_str)
}

/// The shape a volume table describes, or why it describes none.
fn shape_of(table: &Content) -> Result<QueryShape, (usize, String)> {
    let at = |f: &str| table.get(f).map_or(table.span.start, |v| v.span.start);
    let size = table.get("size").map(numbers).unwrap_or_default();
    let shape = text(table, "shape").unwrap_or_default();
    if size.iter().any(|s| *s <= 0.0) {
        return Err((at("size"), "every `size` must be above 0".to_owned()));
    }
    match (shape, &size[..]) {
        ("box", &[x, y, z]) => Ok(QueryShape::Box {
            half_extents: Vec3::new(x, y, z) * 0.5,
        }),
        ("capsule", &[radius, height]) if height >= 2.0 * radius => Ok(QueryShape::Capsule {
            half_height: height * 0.5 - radius,
            radius,
        }),
        ("capsule", &[_, _]) => Err((
            at("size"),
            "a capsule's height must be at least twice its radius".to_owned(),
        )),
        ("sphere", &[radius]) => Ok(QueryShape::Sphere { radius }),
        ("box" | "capsule" | "sphere", _) => Err((
            at("size"),
            format!(
                "a {shape}'s `size` is {}",
                match shape {
                    "box" => "`[x, y, z]`",
                    "capsule" => "`[radius, height]`",
                    _ => "`[radius]`",
                }
            ),
        )),
        _ => Err((
            at("shape"),
            format!("`shape` is `{shape}`; it must be `box`, `capsule`, or `sphere`"),
        )),
    }
}

fn volume_of(table: &Content) -> Option<Volume> {
    let offset = match table.get("offset").map(numbers).as_deref() {
        Some(&[x, y, z]) => Vec3::new(x, y, z),
        _ => Vec3::ZERO,
    };
    Some(Volume {
        shape: shape_of(table).ok()?,
        offset,
    })
}

/// The problems of a volume table.
fn check_volume(table: &Content, out: &mut Vec<(usize, String)>) {
    if let Err(e) = shape_of(table) {
        out.push(e);
    }
    if let Some(o) = table.get("offset")
        && numbers(o).len() != 3
    {
        out.push((o.span.start, "`offset` is `[x, y, z]`".to_owned()));
    }
}

fn body_parts(v: &Content) -> Vec<BodyPart> {
    list(Some(v))
        .iter()
        .filter_map(|p| {
            Some(BodyPart {
                name: Arc::from(text(p, "name")?),
                from: p.get("from").and_then(number).unwrap_or(0.0),
            })
        })
        .collect()
}

fn layer_of(name: &str) -> Option<Layer> {
    match name {
        "base" => Some(Layer::Base),
        "upper_body" => Some(Layer::UpperBody),
        _ => None,
    }
}

fn attack_of(e: &Entry, types: &ComponentTypes) -> Option<AttackDef> {
    let f = |k: &str| e.fields.get(k);
    let range = match f("range").map(numbers).as_deref() {
        Some(&[lo, hi]) => (lo, hi),
        _ => (0.0, f32::INFINITY),
    };
    Some(AttackDef {
        id: Arc::from(e.id.as_str()),
        cue: Arc::from(f("cue")?.as_str()?),
        layer: f("layer")
            .and_then(Content::as_str)
            .map_or(Some(Layer::Base), layer_of)?,
        hit_mode: HitMode::parse(f("hit_mode")?.as_str()?)?,
        volume: f("volume").and_then(volume_of),
        projectile: f("projectile").and_then(Content::as_str).map(Arc::from),
        socket: f("socket").and_then(Content::as_str).map(Arc::from),
        area: f("area")
            .and_then(number)
            .zip(f("area_event").and_then(Content::as_str).map(Arc::from)),
        hits_attacker: f("hits_attacker").and_then(Content::as_bool) == Some(true),
        ammo: f("ammo").and_then(Content::as_str).map(Arc::from),
        input: match f("input").and_then(Content::as_str) {
            Some("primary") => Some(AttackInput::Primary),
            Some("alternate") => Some(AttackInput::Alternate),
            _ => None,
        },
        cooldown: f("cooldown").and_then(number).unwrap_or(0.0),
        range,
        weight: f("weight").and_then(number).unwrap_or(1.0),
        components: f("components")
            .map(|t| types.values(t).unwrap_or_default())
            .unwrap_or_default(),
    })
}

/// The volume table's schema: an attack's `volume` and a weapon's `hit_shape`.
fn volume_schema() -> T {
    T::Table(Schema::new(vec![
        Field::required("shape", T::Text),
        Field::required("size", T::List(Box::new(T::Float))),
        Field::optional("offset", T::List(Box::new(T::Float))),
    ]))
}

/// The `attack` kind, whose `components` are checked against `types`.
pub fn attack_kind(types: Arc<ComponentTypes>) -> ContentKind {
    ContentKind {
        name: ATTACK_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required("cue", T::Text),
            Field::optional("layer", T::Text),
            Field::required("hit_mode", T::Text),
            Field::optional("volume", volume_schema()),
            Field::optional("projectile", T::EntryRef(PROJECTILE_KIND.to_owned())),
            Field::optional("socket", T::Text),
            Field::optional("area", T::Float),
            Field::optional("area_event", T::Text),
            Field::optional("hits_attacker", T::Bool),
            Field::optional("ammo", T::EntryRef(ITEM_KIND.to_owned())),
            Field::optional("input", T::Text),
            Field::optional("cooldown", T::Float),
            Field::optional("range", T::List(Box::new(T::Float))),
            Field::optional("weight", T::Float),
            Field::optional("components", T::Components),
        ]),
        cook_version: 1,
        check: Some(Arc::new(move |entry: &Entry| check_attack(entry, &types))),
    }
}

/// An attack entry's own rules: a known hit mode with the data it needs, and fields in range.
fn check_attack(entry: &Entry, types: &ComponentTypes) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let f = |k: &str| entry.fields.get(k);
    let mode = f("hit_mode").and_then(|v| Some((v, v.as_str()?)));
    match mode.map(|(v, m)| (v, HitMode::parse(m))) {
        Some((v, None)) => out.push((
            v.span.start,
            "`hit_mode` must be `volume`, `swept`, `projectile`, or `none`".to_owned(),
        )),
        Some((v, Some(HitMode::Volume))) if f("volume").is_none() => out.push((
            v.span.start,
            "a `volume` attack needs a `volume`".to_owned(),
        )),
        Some((v, Some(HitMode::Projectile))) if f("projectile").is_none() => out.push((
            v.span.start,
            "a `projectile` attack needs a `projectile` entry".to_owned(),
        )),
        _ => {}
    }
    if let Some(v) = f("volume") {
        check_volume(v, &mut out);
    }
    if let Some(v) = f("layer")
        && v.as_str().and_then(layer_of).is_none()
    {
        out.push((
            v.span.start,
            "`layer` must be `base` or `upper_body`".to_owned(),
        ));
    }
    if let Some(v) = f("input")
        && !matches!(v.as_str(), Some("primary" | "alternate"))
    {
        out.push((
            v.span.start,
            "`input` must be `primary` or `alternate`".to_owned(),
        ));
    }
    if f("area").is_some() != f("area_event").is_some() {
        let at = f("area").or(f("area_event")).map_or(0, |v| v.span.start);
        out.push((at, "`area` and `area_event` go together".to_owned()));
    }
    for (field, min, above) in [
        ("area", 0.0, true),
        ("cooldown", 0.0, false),
        ("weight", 0.0, false),
    ] {
        if let Some(v) = f(field)
            && number(v).is_none_or(|n| if above { n <= min } else { n < min })
        {
            let bound = if above { "above" } else { "at least" };
            out.push((v.span.start, format!("`{field}` must be {bound} {min}")));
        }
    }
    if let Some(v) = f("range")
        && !matches!(numbers(v)[..], [lo, hi] if 0.0 <= lo && lo <= hi)
    {
        out.push((
            v.span.start,
            "`range` is `[least, most]`, from 0 up, in meters".to_owned(),
        ));
    }
    if let Some(table) = f("components")
        && let Err(e) = types.values(table)
    {
        out.push(e);
    }
    out
}

/// The fields combat adds to the `character` kind.
pub fn character_fields() -> Vec<Field> {
    let part = Schema::new(vec![
        Field::required("name", T::Text),
        Field::required("from", T::Float),
    ]);
    vec![
        Field::optional(
            "attacks",
            T::List(Box::new(T::EntryRef(ATTACK_KIND.to_owned()))),
        ),
        Field::optional("body_parts", T::List(Box::new(T::Table(part)))),
        Field::optional("combat_style", T::EntryRef(COMBAT_STYLE_KIND.to_owned())),
        Field::optional("sight_distance", T::Float),
        Field::optional("view_cone", T::Float),
    ]
}

/// The fields combat adds to the `item` kind.
pub fn item_fields() -> Vec<Field> {
    vec![
        Field::optional(
            "attacks",
            T::List(Box::new(T::EntryRef(ATTACK_KIND.to_owned()))),
        ),
        Field::optional("reach", T::Float),
        Field::optional("hit_shape", volume_schema()),
    ]
}

/// A character entry's combat rules: a sight distance above 0, a view cone above 0 and at
/// most 360, and body parts that start at 0 and rise below 1.
pub fn check_fighter(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (field, most, rule) in [
        ("sight_distance", f32::INFINITY, "above 0"),
        ("view_cone", 360.0, "above 0 and at most 360"),
    ] {
        if let Some(v) = entry.fields.get(field)
            && number(v).is_none_or(|n| n <= 0.0 || n > most)
        {
            out.push((v.span.start, format!("`{field}` must be {rule}")));
        }
    }
    let Some(v) = entry.fields.get("body_parts") else {
        return out;
    };
    let starts: Vec<f32> = list(Some(v))
        .iter()
        .map(|p| p.get("from").and_then(number).unwrap_or(-1.0))
        .collect();
    let rising = starts.windows(2).all(|w| w[0] < w[1]);
    if starts.first() != Some(&0.0) || !rising || starts.iter().any(|f| *f >= 1.0) {
        out.push((
            v.span.start,
            "`body_parts` start at `from = 0` and rise, each `from` below 1".to_owned(),
        ));
    }
    out
}

/// An item entry's combat rules: a reach above 0 and a valid hit shape.
pub fn check_weapon(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    if let Some(v) = entry.fields.get("reach")
        && number(v).is_none_or(|n| n <= 0.0)
    {
        out.push((v.span.start, "`reach` must be above 0".to_owned()));
    }
    if let Some(v) = entry.fields.get("hit_shape") {
        check_volume(v, &mut out);
    }
    out
}

fn error(kind: &str, id: &str, at: usize, message: String) -> (String, KindError) {
    (
        kind.to_owned(),
        KindError {
            id: id.to_owned(),
            at: Some(at),
            message,
            also: Vec::new(),
            file: None,
        },
    )
}

/// The checks across kinds: a weapon that allows a `swept` attack has a hit shape, and no
/// character entry lists a `swept` attack, since it has no weapon to sweep.
pub fn check_combat(entries: &[&Entry]) -> Vec<(String, KindError)> {
    let swept: Vec<&str> = entries
        .iter()
        .filter(|e| e.kind == ATTACK_KIND)
        .filter(|e| e.fields.get("hit_mode").and_then(Content::as_str) == Some("swept"))
        .map(|e| e.id.as_str())
        .collect();
    let mut out = Vec::new();
    for e in entries
        .iter()
        .filter(|e| e.kind == ITEM_KIND || e.kind == CHARACTER_KIND)
    {
        let Some(named) = list(e.fields.get("attacks"))
            .iter()
            .find(|a| a.as_str().is_some_and(|a| swept.contains(&a)))
        else {
            continue;
        };
        let attack = named.as_str().unwrap_or_default();
        if e.kind == CHARACTER_KIND {
            out.push(error(
                CHARACTER_KIND,
                &e.id,
                named.span.start,
                format!(
                    "the character lists the `swept` attack `{attack}`, but has no weapon to sweep"
                ),
            ));
        } else if e.fields.get("hit_shape").is_none() {
            out.push(error(
                ITEM_KIND,
                &e.id,
                named.span.start,
                format!("the item allows the `swept` attack `{attack}`, but has no `hit_shape`"),
            ));
        }
    }
    out
}

/// The `projectile` kind.
pub fn projectile_kind() -> ContentKind {
    ContentKind {
        name: PROJECTILE_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required("speed", T::Float),
            Field::optional("gravity_scale", T::Float),
            Field::optional("drag", T::Float),
            Field::optional("radius", T::Float),
            Field::optional("mesh", T::AssetPath),
            crate::animation::effects_field(),
            Field::optional("flight_time", T::Float),
            Field::optional("leaves", T::EntryRef(ITEM_KIND.to_owned())),
            Field::optional("impact_area", T::Float),
            Field::optional("hits_attacker", T::Bool),
        ]),
        cook_version: 1,
        check: Some(Arc::new(check_projectile)),
    }
}

/// The `combat_style` kind.
pub fn combat_style_kind() -> ContentKind {
    ContentKind {
        name: COMBAT_STYLE_KIND.to_owned(),
        schema: Schema::new(
            STYLE_FIELDS
                .iter()
                .map(|f| Field::optional(f, T::Float))
                .collect(),
        ),
        cook_version: 1,
        check: Some(Arc::new(check_style)),
    }
}

/// A combat style entry's own rules: no field below 0, and an aggression of at most 1.
fn check_style(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for field in STYLE_FIELDS {
        if let Some(v) = entry.fields.get(field)
            && number(v).is_none_or(|n| n < 0.0 || (field == "aggression" && n > 1.0))
        {
            let rule = if field == "aggression" {
                "from 0 to 1"
            } else {
                "at least 0"
            };
            out.push((v.span.start, format!("`{field}` must be {rule}")));
        }
    }
    out
}

/// A projectile entry's own rules: its numbers in range.
fn check_projectile(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (field, above) in [
        ("speed", false),
        ("drag", false),
        ("radius", false),
        ("flight_time", true),
        ("impact_area", true),
    ] {
        if let Some(v) = entry.fields.get(field)
            && number(v).is_none_or(|n| if above { n <= 0.0 } else { n < 0.0 })
        {
            let bound = if above { "above" } else { "at least" };
            out.push((v.span.start, format!("`{field}` must be {bound} 0")));
        }
    }
    out
}

#[cfg(test)]
#[path = "defs_tests.rs"]
mod tests;
