//! The `sound_event` content kind (ENG-AUD, Naming sounds; ADR-0026): its schema and check,
//! and the audio crate's sound events made from its entries.

use std::sync::Arc;

use mudwright_audio::{
    Audio, Bus, Distances, EventSound, Limit, LimitMode, SoundEvent, SoundSource, Vary,
};
use mudwright_content::{
    Checked, ContentKind, Entry, Field, FieldType as T, Schema, Value, ValueKind,
};

/// The sound event kind's name.
pub const SOUND_EVENT_KIND: &str = "sound_event";

/// The buses by their names in content.
const BUSES: [(&str, Bus); 5] = [
    ("music", Bus::Music),
    ("ambience", Bus::Ambience),
    ("effects", Bus::Effects),
    ("voice", Bus::Voice),
    ("ui", Bus::Ui),
];

/// The `sound_event` kind.
pub fn sound_event_kind() -> ContentKind {
    let sound = Schema::new(vec![
        Field::required("sound", T::AssetPath),
        Field::optional("weight", T::Float),
    ]);
    ContentKind {
        name: SOUND_EVENT_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required("sounds", T::List(Box::new(T::Table(sound)))),
            Field::optional("volume", T::Float),
            Field::optional("volume_spread", T::Float),
            Field::optional("pitch", T::Float),
            Field::optional("pitch_spread", T::Float),
            Field::optional("bus", T::Text),
            Field::optional(
                "spatial",
                T::Table(Schema::new(vec![
                    Field::required("min", T::Float),
                    Field::required("max", T::Float),
                ])),
            ),
            Field::optional("priority", T::Int),
            Field::optional(
                "limit",
                T::Table(Schema::new(vec![
                    Field::required("count", T::Int),
                    Field::optional("mode", T::Text),
                ])),
            ),
            Field::optional("loop", T::Bool),
        ]),
        cook_version: 1,
        check: Some(Arc::new(check_sound_event)),
    }
}

pub(crate) fn number(v: &Value) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(i) => Some(i as f32),
        _ => None,
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

/// The check of a sound event: at least one sound, weights, volumes, and pitches not
/// negative, a known bus, distances with `0 <= min < max`, a priority from 0 to 255, and a
/// limit of at least 1 that replaces the oldest instance or drops the play.
fn check_sound_event(entry: &Entry) -> Vec<(usize, String)> {
    let fields = &entry.fields;
    let mut out = Vec::new();
    let sounds = fields.get("sounds");
    if items(sounds).is_empty() {
        let at = sounds.map_or(fields.span.start, |v| v.span.start);
        out.push((at, "`sounds` needs at least one sound".to_owned()));
    }
    for s in items(sounds) {
        if let Some(w) = s.get("weight")
            && !number(w).is_some_and(|w| w >= 0.0 && w.is_finite())
        {
            out.push((
                w.span.start,
                "a sound's `weight` must be at least 0".to_owned(),
            ));
        }
    }
    for field in ["volume", "volume_spread", "pitch", "pitch_spread"] {
        if let Some(v) = fields.get(field)
            && !number(v).is_some_and(|n| n >= 0.0 && n.is_finite())
        {
            out.push((v.span.start, format!("`{field}` must be at least 0")));
        }
    }
    if let Some(v) = fields.get("bus")
        && bus(v).is_none()
    {
        let names: Vec<&str> = BUSES.iter().map(|(n, _)| *n).collect();
        out.push((
            v.span.start,
            format!("`bus` is one of {}", names.join(", ")),
        ));
    }
    if let Some(v) = fields.get("spatial")
        && distances(v).is_none()
    {
        out.push((
            v.span.start,
            "`spatial` needs `min` at least 0 and `max` above it".to_owned(),
        ));
    }
    if let Some(v) = fields.get("priority")
        && !matches!(v.kind, ValueKind::Int(0..=255))
    {
        out.push((v.span.start, "`priority` is from 0 to 255".to_owned()));
    }
    if let Some(v) = fields.get("limit") {
        if !matches!(v.get("count").map(|c| &c.kind), Some(ValueKind::Int(1..))) {
            out.push((v.span.start, "a limit's `count` is at least 1".to_owned()));
        }
        if limit_mode(v).is_none() {
            out.push((
                v.span.start,
                "a limit's `mode` is `replace_oldest` or `drop`".to_owned(),
            ));
        }
    }
    out
}

fn bus(v: &Value) -> Option<Bus> {
    let name = v.as_str()?;
    BUSES.iter().find(|(n, _)| *n == name).map(|(_, b)| *b)
}

fn distances(v: &Value) -> Option<Distances> {
    let min = v.get("min").and_then(number)?;
    let max = v.get("max").and_then(number)?;
    (min >= 0.0 && max > min && max.is_finite()).then_some(Distances { min, max })
}

fn limit_mode(v: &Value) -> Option<LimitMode> {
    match v.get("mode").map(Value::as_str) {
        None | Some(Some("replace_oldest")) => Some(LimitMode::ReplaceOldest),
        Some(Some("drop")) => Some(LimitMode::Drop),
        _ => None,
    }
}

/// The sound event a validated entry gives. `sound` gives a sound asset by logical path; a
/// sound it doesn't give plays as silence, which the pick rule leaves out while another
/// sound is available.
pub fn sound_event(
    entry: &Entry,
    sound: &mut dyn FnMut(&str) -> Option<SoundSource>,
) -> SoundEvent {
    let fields = &entry.fields;
    let float = |field: &str, default: f32| fields.get(field).and_then(number).unwrap_or(default);
    let sounds = items(fields.get("sounds"))
        .iter()
        .filter_map(|s| {
            let path = s.get("sound")?.as_str()?;
            Some(EventSound {
                sound: sound(path).unwrap_or_else(SoundSource::silence),
                weight: s.get("weight").and_then(number).unwrap_or(1.0),
            })
        })
        .collect();
    SoundEvent {
        sounds,
        volume: Vary {
            base: float("volume", 1.0),
            spread: float("volume_spread", 0.0),
        },
        pitch: Vary {
            base: float("pitch", 1.0),
            spread: float("pitch_spread", 0.0),
        },
        bus: fields.get("bus").and_then(bus).unwrap_or(Bus::Effects),
        spatial: fields.get("spatial").and_then(distances),
        priority: match fields.get("priority").map(|v| &v.kind) {
            Some(ValueKind::Int(p)) => u8::try_from(*p).unwrap_or(128),
            _ => 128,
        },
        limit: fields.get("limit").and_then(|v| {
            let count = match v.get("count")?.kind {
                ValueKind::Int(c) => u32::try_from(c).ok()?,
                _ => return None,
            };
            Some(Limit {
                count,
                mode: limit_mode(v)?,
            })
        }),
        looping: fields.get("loop").and_then(Value::as_bool) == Some(true),
    }
}

/// Defines every sound event among validated entries in `audio`, replacing those of the
/// same IDs, as at Boot and after a hot reload: new plays follow the new entries, and
/// playing voices keep their settings (ENG-AUD, Hot reload and failures).
pub fn define_sound_events<'a>(
    audio: &mut Audio,
    entries: impl IntoIterator<Item = &'a Checked>,
    sound: &mut dyn FnMut(&str) -> Option<SoundSource>,
) {
    for c in entries {
        if c.entry.kind == SOUND_EVENT_KIND {
            audio.define_event(c.entry.id.clone(), sound_event(&c.entry, sound));
        }
    }
}

#[cfg(test)]
mod tests;
