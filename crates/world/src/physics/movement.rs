//! A character entry's movement settings (ENG-PHYS, Character movement): its `movement` table
//! sets its capsule size, speeds, and limits over the game's defaults, and the cooker warns
//! about one whose capsule doesn't fit the navigation agent (ENG-PHYS, Navmesh tiles).

use mudwright_content::{Entry, Field, FieldType as ContentType, Schema, ValueKind};
use mudwright_physics::{CharacterSettings, NavAgent};

/// The `movement` table's keys, one per setting of [`CharacterSettings`]; `max_slope` is in
/// degrees.
const KEYS: [&str; 10] = [
    "radius",
    "height",
    "crouched_height",
    "walking_speed",
    "running_speed",
    "crouched_speed",
    "swimming_speed",
    "jump_height",
    "step_height",
    "max_slope",
];

/// Settings that differ by less than this count as equal.
const EPSILON: f32 = 1.0e-4;

/// The `movement` field the character kind has.
pub(crate) fn movement_field() -> Field {
    let keys = KEYS
        .iter()
        .map(|k| Field::optional(k, ContentType::Float))
        .collect();
    Field::optional("movement", ContentType::Table(Schema::new(keys)))
}

/// The settings a character entry's `movement` table sets, in the order of [`KEYS`]; the
/// others come from the game's defaults.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Movement([Option<f32>; 10]);

impl Movement {
    /// What the entry's `movement` table sets.
    pub fn of(entry: &Entry) -> Movement {
        let mut out = Movement::default();
        if let Some(table) = entry.fields.get("movement") {
            for (slot, key) in out.0.iter_mut().zip(KEYS) {
                *slot = table.get(key).and_then(|v| number(&v.kind));
            }
        }
        out
    }

    /// Whether the table sets nothing.
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(Option::is_none)
    }

    fn get(&self, key: &str) -> Option<f32> {
        KEYS.iter().position(|k| *k == key).and_then(|i| self.0[i])
    }

    /// `defaults` with what the table sets in their place.
    pub fn apply(&self, defaults: CharacterSettings) -> CharacterSettings {
        let mut s = defaults;
        let slots = [
            &mut s.radius,
            &mut s.height,
            &mut s.crouched_height,
            &mut s.walking_speed,
            &mut s.running_speed,
            &mut s.crouched_speed,
            &mut s.swimming_speed,
            &mut s.jump_height,
            &mut s.step_height,
            &mut s.max_slope,
        ];
        for (slot, (key, value)) in slots.into_iter().zip(KEYS.iter().zip(self.0)) {
            if let Some(v) = value {
                *slot = if *key == "max_slope" {
                    v.to_radians()
                } else {
                    v
                };
            }
        }
        s
    }
}

fn number(v: &ValueKind) -> Option<f32> {
    match v {
        ValueKind::Float(f) => Some(*f as f32),
        ValueKind::Int(i) => Some(*i as f32),
        _ => None,
    }
}

/// A character entry's own movement rules: every setting is positive, and the slope limit is
/// below 90°.
pub(crate) fn check_movement(entry: &Entry) -> Vec<(usize, String)> {
    let Some(table) = entry.fields.get("movement") else {
        return Vec::new();
    };
    KEYS.iter()
        .filter_map(|&key| {
            let v = table.get(key)?;
            let n = number(&v.kind)?;
            let valid = n > 0.0 && (key != "max_slope" || n < 90.0);
            (!valid).then(|| {
                let rule = if key == "max_slope" {
                    "a slope between 0° and 90°"
                } else {
                    "above 0"
                };
                (v.span.start, format!("`movement.{key}` must be {rule}"))
            })
        })
        .collect()
}

/// The cooker's warning about a character entry whose capsule is wider or taller than the
/// navigation agent's, or whose step height or slope limit is lower: the navmesh may lead it
/// where it doesn't fit (ENG-PHYS-052).
pub(crate) fn fit_warning(entry: &Entry, agent: &NavAgent) -> Option<String> {
    let m = Movement::of(entry);
    // Each setting, the agent's, whether more is worse, and its unit.
    let limits = [
        ("radius", agent.radius, true, " m"),
        ("height", agent.height, true, " m"),
        ("step_height", agent.step_height, false, " m"),
        ("max_slope", agent.max_slope.to_degrees(), false, "°"),
    ];
    let misfits: Vec<String> = limits
        .into_iter()
        .filter_map(|(key, limit, more_is_worse, unit)| {
            let v = m.get(key)?;
            let misfit = if more_is_worse {
                v > limit + EPSILON
            } else {
                v < limit - EPSILON
            };
            let than = if more_is_worse { "above" } else { "below" };
            misfit.then(|| format!("`{key}` {v}{unit} is {than} the agent's {limit:.2}{unit}"))
        })
        .collect();
    (!misfits.is_empty()).then(|| {
        format!(
            "the character `{}` doesn't fit the navigation agent, so the navmesh may lead it where it doesn't fit: {}",
            entry.id,
            misfits.join(", ")
        )
    })
}
