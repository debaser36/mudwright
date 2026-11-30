//! The `visual_effect` kind (ENG-ANIM, Visual effects): its fields, their check, and the
//! compiled [`VisualEffect`] that instances play.

use std::sync::Arc;

use mudwright_content::{
    ContentKind, Entry, Field, FieldType as T, Schema, Value as Content, ValueKind,
};
use mudwright_core::math::{Vec3, Vec4};

/// The kind's name.
pub const VISUAL_EFFECT_KIND: &str = "visual_effect";
/// An effect's draw distance if its entry sets none, in meters.
pub const DEFAULT_DRAW_DISTANCE: f32 = 60.0;
/// The field of every entity entry that lists its looping visual effects (ENG-ANIM, Worn
/// items).
pub const EFFECTS_FIELD: &str = "visual_effects";

/// The `visual_effects` field that every defining kind gets: a list of tables, each with
/// `effect`, a visual effect entry, and an optional `socket`.
pub fn effects_field() -> Field {
    let effect = Schema::new(vec![
        Field::required("effect", T::EntryRef(VISUAL_EFFECT_KIND.to_owned())),
        Field::optional("socket", T::Text),
    ]);
    Field::optional(EFFECTS_FIELD, T::List(Box::new(T::Table(effect))))
}

/// A looping visual effect an entity's entry lists, at one of its sockets or at its origin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EntityEffect {
    /// The visual effect entry.
    pub effect: Arc<str>,
    /// The socket it plays at; without one, at the entity.
    pub socket: Option<Arc<str>>,
}

/// The looping visual effects a validated entity entry lists in its `visual_effects` field.
pub fn entity_effects(entry: &Entry) -> Vec<EntityEffect> {
    list(entry.fields.get(EFFECTS_FIELD))
        .iter()
        .filter_map(|v| {
            Some(EntityEffect {
                effect: Arc::from(v.get("effect")?.as_str()?),
                socket: v.get("socket").and_then(Content::as_str).map(Arc::from),
            })
        })
        .collect()
}

/// The `visual_effect` kind.
pub fn visual_effect_kind() -> ContentKind {
    let floats = || T::List(Box::new(T::Float));
    let colors = || T::List(Box::new(floats()));
    let emitter = Schema::new(vec![
        Field::optional("burst", T::Int),
        Field::optional("rate", T::Float),
        Field::required("lifetime", T::Float),
        Field::optional("speed", T::Float),
        Field::optional("direction", floats()),
        Field::optional("spread", T::Float),
        Field::optional("gravity", T::Float),
        Field::optional("drag", T::Float),
        Field::optional("size", floats()),
        Field::optional("color", colors()),
        Field::optional("material", T::AssetPath),
        Field::optional("world_space", T::Bool),
        Field::optional("box", floats()),
    ]);
    let trail = Schema::new(vec![
        Field::required("length", T::Float),
        Field::optional("width", T::Float),
        Field::optional("color", colors()),
        Field::optional("material", T::AssetPath),
    ]);
    ContentKind {
        name: VISUAL_EFFECT_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::optional("looping", T::Bool),
            Field::optional("duration", T::Float),
            Field::optional("draw_distance", T::Float),
            Field::optional("emitters", T::List(Box::new(T::Table(emitter)))),
            Field::optional("trail", T::Table(trail)),
        ]),
        cook_version: 1,
        check: Some(Arc::new(check_visual_effect)),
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

fn vec3(v: &Content) -> Option<Vec3> {
    match numbers(v)[..] {
        [x, y, z] => Some(Vec3::new(x, y, z)),
        _ => None,
    }
}

fn colors(v: &Content) -> Option<Vec<Vec4>> {
    list(Some(v))
        .iter()
        .map(|c| match numbers(c)[..] {
            [r, g, b, a] => Some(Vec4::new(r, g, b, a)),
            _ => None,
        })
        .collect()
}

/// The check of a visual effect entry: times, sizes, and rates in range, and vectors and
/// colors of the right length.
pub fn check_visual_effect(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut at_least = |table: &Content, field: &str, min: f32, above: bool| {
        if let Some(v) = table.get(field)
            && number(v).is_none_or(|n| if above { n <= min } else { n < min })
        {
            let bound = if above { "above" } else { "at least" };
            out.push((v.span.start, format!("`{field}` must be {bound} {min}")));
        }
    };
    at_least(&entry.fields, "duration", 0.0, false);
    at_least(&entry.fields, "draw_distance", 0.0, true);
    for e in list(entry.fields.get("emitters")) {
        at_least(e, "lifetime", 0.0, true);
        for f in ["burst", "rate", "speed", "gravity", "drag", "spread"] {
            at_least(e, f, 0.0, false);
        }
    }
    if let Some(t) = entry.fields.get("trail") {
        at_least(t, "length", 0.0, true);
        at_least(t, "width", 0.0, true);
    }
    for e in list(entry.fields.get("emitters")) {
        for f in ["direction", "box"] {
            if let Some(v) = e.get(f)
                && vec3(v).is_none()
            {
                out.push((
                    v.span.start,
                    format!("`{f}` must be three numbers, `[x, y, z]`"),
                ));
            }
        }
        if let Some(v) = e.get("spread")
            && number(v).is_some_and(|s| s > 180.0)
        {
            out.push((v.span.start, "`spread` must be at most 180".to_owned()));
        }
        if let Some(v) = e.get("size")
            && (numbers(v).is_empty() || numbers(v).iter().any(|s| *s < 0.0))
        {
            out.push((
                v.span.start,
                "`size` must be one or more sizes, none below 0".to_owned(),
            ));
        }
    }
    let tables = list(entry.fields.get("emitters"))
        .iter()
        .chain(entry.fields.get("trail"));
    for t in tables {
        if let Some(v) = t.get("color")
            && colors(v).is_none_or(|c| c.is_empty())
        {
            out.push((
                v.span.start,
                "`color` must be one or more colors, each `[r, g, b, a]`".to_owned(),
            ));
        }
    }
    out
}

/// An emitter part.
#[derive(Clone, Debug, PartialEq)]
pub struct Emitter {
    /// The particles spawned when the instance starts.
    pub burst: u32,
    /// The particles spawned per second.
    pub rate: f32,
    /// A particle's lifetime in seconds.
    pub lifetime: f32,
    /// The initial speed in meters per second.
    pub speed: f32,
    /// The cone's axis in the effect's space.
    pub direction: Vec3,
    /// The cone's half-angle in degrees.
    pub spread: f32,
    /// The gravity, as a multiple of standard gravity.
    pub gravity: f32,
    /// The drag per second.
    pub drag: f32,
    /// The sizes in meters, spread evenly over a particle's life.
    pub size: Vec<f32>,
    /// The linear colors with alpha, spread evenly over a particle's life.
    pub color: Vec<Vec4>,
    /// The material's asset path.
    pub material: Option<String>,
    /// Whether particles are left behind in world space, rather than moving with the effect.
    pub world_space: bool,
    /// The full size of the box around the origin that particles spawn in.
    pub spawn_box: Vec3,
}

impl Default for Emitter {
    fn default() -> Self {
        Self {
            burst: 0,
            rate: 0.0,
            lifetime: 1.0,
            speed: 0.0,
            direction: Vec3::Y,
            spread: 0.0,
            gravity: 0.0,
            drag: 0.0,
            size: vec![0.1],
            color: vec![Vec4::ONE],
            material: None,
            world_space: true,
            spawn_box: Vec3::ZERO,
        }
    }
}

/// A trail part.
#[derive(Clone, Debug, PartialEq)]
pub struct Trail {
    /// Its length in seconds.
    pub length: f32,
    /// Its width in meters.
    pub width: f32,
    /// The linear colors with alpha, spread evenly from its head to its tail.
    pub color: Vec<Vec4>,
    /// The material's asset path.
    pub material: Option<String>,
}

/// A visual effect entry, compiled.
#[derive(Clone, Debug, PartialEq)]
pub struct VisualEffect {
    /// Whether it plays until it is stopped.
    pub looping: bool,
    /// How long a one-shot's emitters spawn at their rate and its trail records, in seconds.
    pub duration: f32,
    /// Its draw distance in meters.
    pub draw_distance: f32,
    /// Its emitters.
    pub emitters: Vec<Emitter>,
    /// Its trail.
    pub trail: Option<Trail>,
}

impl Default for VisualEffect {
    fn default() -> Self {
        Self {
            looping: false,
            duration: 0.0,
            draw_distance: DEFAULT_DRAW_DISTANCE,
            emitters: Vec::new(),
            trail: None,
        }
    }
}

impl VisualEffect {
    /// The effect of a validated entry.
    pub fn of(entry: &Entry) -> Self {
        let f = |t: &Content, k: &str, d: f32| t.get(k).and_then(number).unwrap_or(d);
        let path = |t: &Content| {
            t.get("material")
                .and_then(Content::as_str)
                .map(str::to_owned)
        };
        let color = |t: &Content| t.get("color").and_then(colors).filter(|c| !c.is_empty());
        let emitters = list(entry.fields.get("emitters"))
            .iter()
            .map(|e| {
                let d = Emitter::default();
                Emitter {
                    burst: e.get("burst").and_then(number).map_or(0, |n| n as u32),
                    rate: f(e, "rate", d.rate),
                    lifetime: f(e, "lifetime", d.lifetime),
                    speed: f(e, "speed", d.speed),
                    direction: e.get("direction").and_then(vec3).unwrap_or(d.direction),
                    spread: f(e, "spread", d.spread),
                    gravity: f(e, "gravity", d.gravity),
                    drag: f(e, "drag", d.drag),
                    size: e
                        .get("size")
                        .map(numbers)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(d.size),
                    color: color(e).unwrap_or(d.color),
                    material: path(e),
                    world_space: e
                        .get("world_space")
                        .and_then(Content::as_bool)
                        .unwrap_or(true),
                    spawn_box: e.get("box").and_then(vec3).unwrap_or(d.spawn_box),
                }
            })
            .collect();
        let trail = entry.fields.get("trail").map(|t| Trail {
            length: f(t, "length", 0.0),
            width: f(t, "width", 0.1),
            color: color(t).unwrap_or_else(|| vec![Vec4::ONE]),
            material: path(t),
        });
        let root = |k: &str| entry.fields.get(k);
        Self {
            looping: root("looping").and_then(Content::as_bool).unwrap_or(false),
            duration: root("duration").and_then(number).unwrap_or(0.0),
            draw_distance: root("draw_distance")
                .and_then(number)
                .unwrap_or(DEFAULT_DRAW_DISTANCE),
            emitters,
            trail,
        }
    }
}

/// The value at `t`, from 0 to 1, of keys spread evenly over that range.
pub(super) fn over<V: Copy>(keys: &[V], t: f32, lerp: impl Fn(V, V, f32) -> V) -> Option<V> {
    let last = keys.len().checked_sub(1)?;
    let x = t.clamp(0.0, 1.0) * last as f32;
    let i = (x as usize).min(last.saturating_sub(1));
    match (keys.get(i), keys.get(i + 1)) {
        (Some(&a), Some(&b)) => Some(lerp(a, b, x - i as f32)),
        (a, _) => a.copied(),
    }
}
