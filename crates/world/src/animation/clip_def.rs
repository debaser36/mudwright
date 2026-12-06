//! The `clip_set` kind (ENG-ANIM, Animation logic): its fields and their check, the compiled
//! [`ClipSetDef`] with what the set it extends gives, and the cooker's checks of the cues that
//! characters' routines and locomotion need of their clip sets.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_content::{
    Checked, ContentKind, Entry, Field, FieldType as T, KindError, Schema, Value as Content,
    ValueKind,
};
use mudwright_core::math::{Quat, Vec3};
use mudwright_render::Socket;

use super::{
    Activity, Clip, ClipEvent, ClipSet, CueClip, DEFAULT_CROSSFADE, EffectBinding, FootBones,
    Layer, LookAtBones, SoundBinding, VISUAL_EFFECT_KIND,
};
use crate::define::CHARACTER_KIND;
use crate::routine::ACTIVITY_KIND;
use crate::sound_event::SOUND_EVENT_KIND;

/// The kind's name.
pub const CLIP_SET_KIND: &str = "clip_set";
/// The field of any entity entry that names its clip set (ENG-ANIM, Worn items).
pub const CLIP_SET_FIELD: &str = "clip_set";
/// The cues of the engine's locomotion, which every character's clip set should have
/// (ENG-ANIM, Engine cues).
pub const LOCOMOTION_CUES: [&str; 8] = [
    "idle",
    "walk",
    "run",
    "crouch_idle",
    "crouch_walk",
    "swim_idle",
    "swim",
    "fall",
];

/// The `clip_set` kind.
pub fn clip_set_kind() -> ContentKind {
    let text_list = || T::List(Box::new(T::Text));
    let event = Schema::new(vec![
        Field::required("name", T::Text),
        Field::required("time", T::Float),
    ]);
    let cue = Schema::new(vec![
        Field::required("clip", T::AssetPath),
        Field::optional("loop", T::Bool),
        Field::optional("root_motion", T::Bool),
        Field::optional("speed", T::Float),
        Field::optional("steer_rate", T::Float),
        Field::optional("crossfade", T::Float),
        Field::optional("events", T::List(Box::new(T::Table(event)))),
    ]);
    let masks = Schema::new(vec![
        Field::optional("upper_body", text_list()),
        Field::optional("additive", text_list()),
    ]);
    let socket = Schema::new(vec![
        Field::required("name", T::Text),
        Field::required("bone", T::Text),
        Field::optional("offset", T::List(Box::new(T::Float))),
    ]);
    let look = Schema::new(vec![
        Field::required("bone", T::Text),
        Field::optional("share", T::Float),
    ]);
    let feet = Schema::new(vec![
        Field::required("pelvis", T::Text),
        Field::required("feet", text_list()),
    ]);
    let binding = Schema::new(vec![
        Field::required("event", T::Text),
        Field::required("effect", T::EntryRef(VISUAL_EFFECT_KIND.to_owned())),
        Field::optional("socket", T::Text),
    ]);
    let sound = Schema::new(vec![
        Field::required("event", T::Text),
        Field::required("sound", T::EntryRef(SOUND_EVENT_KIND.to_owned())),
        Field::optional("socket", T::Text),
    ]);
    ContentKind {
        name: CLIP_SET_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::optional("mesh", T::AssetPath),
            Field::optional("extends", T::EntryRef(CLIP_SET_KIND.to_owned())),
            Field::optional("cues", T::Map(Box::new(T::Table(cue)))),
            Field::optional("masks", T::Table(masks)),
            Field::optional("sockets", T::List(Box::new(T::Table(socket)))),
            Field::optional("look_at", T::List(Box::new(T::Table(look)))),
            Field::optional("feet", T::Table(feet)),
            Field::optional("effects", T::List(Box::new(T::Table(binding)))),
            Field::optional("sounds", T::List(Box::new(T::Table(sound)))),
        ]),
        cook_version: 1,
        check: Some(Arc::new(check_clip_set)),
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

fn table(v: Option<&Content>) -> &[(String, std::ops::Range<usize>, Content)] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Table(items)) => items,
        _ => &[],
    }
}

fn text(v: &Content, key: &str) -> Option<Arc<str>> {
    v.get(key).and_then(Content::as_str).map(Arc::from)
}

pub(super) fn texts(v: Option<&Content>) -> Vec<String> {
    list(v)
        .iter()
        .filter_map(Content::as_str)
        .map(str::to_owned)
        .collect()
}

/// The check of one clip set entry: it names a mesh or a set to extend, its times, speeds,
/// and shares are in range, and each offset is three numbers.
pub fn check_clip_set(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let f = &entry.fields;
    if f.get("mesh").is_none() && f.get("extends").is_none() {
        out.push((
            f.span.start,
            "a clip set needs a `mesh`, or `extends` naming the set whose mesh it uses".to_owned(),
        ));
    }
    let mut at_least = |v: Option<&Content>, what: &str, least: f32, above: bool| {
        if let Some(v) = v
            && let Some(n) = number(v)
            && (n < least || (above && n <= least))
        {
            let rule = if above { "above" } else { "at least" };
            out.push((
                v.span.start,
                format!("{what} is {n}; it must be {rule} {least}"),
            ));
        }
    };
    for (cue, _, c) in table(f.get("cues")) {
        at_least(c.get("speed"), &format!("`{cue}`'s speed"), 0.0, true);
        at_least(
            c.get("steer_rate"),
            &format!("`{cue}`'s steer rate"),
            0.0,
            false,
        );
        at_least(
            c.get("crossfade"),
            &format!("`{cue}`'s crossfade"),
            0.0,
            false,
        );
        for e in list(c.get("events")) {
            at_least(
                e.get("time"),
                &format!("an event time of `{cue}`"),
                0.0,
                false,
            );
        }
    }
    for l in list(f.get("look_at")) {
        at_least(l.get("share"), "a look-at share", 0.0, true);
    }
    for s in list(f.get("sockets")) {
        if let Some(o) = s.get("offset")
            && list(Some(o)).iter().filter_map(number).count() != 3
        {
            out.push((o.span.start, "an offset is `[x, y, z]`".to_owned()));
        }
    }
    out
}

/// A cue of a clip set, as its entry gives it: the clip by asset path, and its settings.
#[derive(Clone, Debug, PartialEq)]
pub struct CueDef {
    /// The clip's asset path, with its sub-asset.
    pub clip: Arc<str>,
    /// Whether it loops.
    pub looping: bool,
    /// Whether it moves the character (ENG-ANIM, Root motion).
    pub root_motion: bool,
    /// The speed a locomotion clip was authored at, in m/s.
    pub speed: Option<f32>,
    /// How fast a root-motion clip may turn the character, in degrees per second.
    pub steer_rate: f32,
    /// The crossfade into it when a request gives none, in seconds.
    pub crossfade: f32,
    /// Its clip events, by time.
    pub events: Vec<ClipEvent>,
}

impl CueDef {
    fn of(v: &Content) -> Option<Self> {
        let flag = |k: &str, default: bool| v.get(k).and_then(Content::as_bool).unwrap_or(default);
        let mut events: Vec<ClipEvent> = list(v.get("events"))
            .iter()
            .filter_map(|e| {
                Some(ClipEvent {
                    name: text(e, "name")?,
                    time: number(e.get("time")?)?,
                })
            })
            .collect();
        events.sort_by(|a, b| a.time.total_cmp(&b.time));
        Some(Self {
            clip: text(v, "clip")?,
            looping: flag("loop", true),
            root_motion: flag("root_motion", false),
            speed: v.get("speed").and_then(number),
            steer_rate: v.get("steer_rate").and_then(number).unwrap_or(0.0),
            crossfade: v
                .get("crossfade")
                .and_then(number)
                .unwrap_or(DEFAULT_CROSSFADE),
            events,
        })
    }
}

/// A clip set entry, compiled, with what the set it extends gives where it gives nothing of
/// its own (ENG-ANIM, Animation logic).
#[derive(Clone, Debug, PartialEq)]
pub struct ClipSetDef {
    /// The entry's ID.
    pub name: Arc<str>,
    /// The mesh whose skeleton is its reference.
    pub mesh: Arc<str>,
    /// Its cues.
    pub cues: BTreeMap<Arc<str>, CueDef>,
    /// The bone masks of the layers above the base.
    pub masks: BTreeMap<Layer, Vec<String>>,
    /// Look-at's chain.
    pub look_at: Option<LookAtBones>,
    /// Foot placement's bones.
    pub feet: Option<FootBones>,
    /// The sockets it adds or overrides.
    pub sockets: Vec<Socket>,
    /// Its clip events bound to visual effects.
    pub effects: Vec<EffectBinding>,
    /// Its clip events bound to sound events.
    pub sounds: Vec<SoundBinding>,
}

/// A clip set entry's own parts, before the set it extends fills in the rest.
struct Own {
    mesh: Option<Arc<str>>,
    extends: Option<String>,
    def: ClipSetDef,
    look_at: bool,
    feet: bool,
}

impl Own {
    fn of(entry: &Entry) -> Self {
        let f = &entry.fields;
        let cues = table(f.get("cues"))
            .iter()
            .filter_map(|(cue, _, v)| Some((Arc::from(cue.as_str()), CueDef::of(v)?)))
            .collect();
        let mut masks = BTreeMap::new();
        for (key, layer) in [
            ("upper_body", Layer::UpperBody),
            ("additive", Layer::Additive),
        ] {
            if let Some(m) = f.get("masks").and_then(|m| m.get(key)) {
                masks.insert(layer, texts(Some(m)));
            }
        }
        let sockets = list(f.get("sockets"))
            .iter()
            .filter_map(|s| {
                let o: Vec<f32> = list(s.get("offset")).iter().filter_map(number).collect();
                Some(Socket {
                    name: s.get("name")?.as_str()?.to_owned(),
                    bone: s.get("bone")?.as_str()?.to_owned(),
                    translation: match o[..] {
                        [x, y, z] => Vec3::new(x, y, z),
                        _ => Vec3::ZERO,
                    },
                    rotation: Quat::IDENTITY,
                })
            })
            .collect();
        let chain: Vec<(String, f32)> = list(f.get("look_at"))
            .iter()
            .filter_map(|l| {
                let share = l.get("share").map_or(Some(1.0), number)?;
                Some((l.get("bone")?.as_str()?.to_owned(), share))
            })
            .collect();
        let feet = f.get("feet").and_then(|t| {
            Some(FootBones {
                pelvis: t.get("pelvis")?.as_str()?.to_owned(),
                feet: texts(t.get("feet")),
            })
        });
        let effects = list(f.get("effects"))
            .iter()
            .filter_map(|b| {
                Some(EffectBinding {
                    event: text(b, "event")?,
                    effect: text(b, "effect")?,
                    socket: text(b, "socket"),
                })
            })
            .collect();
        let sounds = list(f.get("sounds"))
            .iter()
            .filter_map(|b| {
                Some(SoundBinding {
                    event: text(b, "event")?,
                    sound: text(b, "sound")?,
                    socket: text(b, "socket"),
                })
            })
            .collect();
        let mesh = text(f, "mesh");
        Self {
            extends: f
                .get("extends")
                .and_then(Content::as_str)
                .map(str::to_owned),
            look_at: !chain.is_empty(),
            feet: feet.is_some(),
            def: ClipSetDef {
                name: Arc::from(entry.id.as_str()),
                mesh: mesh.clone().unwrap_or_else(|| Arc::from("")),
                cues,
                masks,
                look_at: (!chain.is_empty()).then_some(LookAtBones { chain }),
                feet,
                sockets,
                effects,
                sounds,
            },
            mesh,
        }
    }

    /// This set over `base`: the base's parts where it gives none of its own.
    fn over(&self, base: &ClipSetDef) -> ClipSetDef {
        let own = &self.def;
        let mut def = base.clone();
        def.name = Arc::clone(&own.name);
        if let Some(m) = &self.mesh {
            def.mesh = Arc::clone(m);
        }
        def.cues.extend(own.cues.clone());
        def.masks.extend(own.masks.clone());
        for s in &own.sockets {
            def.sockets.retain(|b| b.name != s.name);
        }
        def.sockets.extend(own.sockets.iter().cloned());
        def.effects
            .retain(|b| !own.effects.iter().any(|o| o.event == b.event));
        def.effects.extend(own.effects.iter().cloned());
        def.sounds
            .retain(|b| !own.sounds.iter().any(|o| o.event == b.event));
        def.sounds.extend(own.sounds.iter().cloned());
        if self.look_at {
            def.look_at = own.look_at.clone();
        }
        if self.feet {
            def.feet = own.feet.clone();
        }
        def
    }
}

/// Each clip set with the sets it extends filled in, by entry ID; a set in a chain that
/// loops or ends at a missing set is left out.
fn resolve<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> BTreeMap<String, ClipSetDef> {
    let own: BTreeMap<&str, Own> = entries
        .into_iter()
        .filter(|e| e.kind == CLIP_SET_KIND)
        .map(|e| (e.id.as_str(), Own::of(e)))
        .collect();
    let mut out: BTreeMap<String, ClipSetDef> = BTreeMap::new();
    for &id in own.keys() {
        // The chain from this set to its root, which a valid set ends without a loop.
        let mut chain = vec![id];
        let complete = loop {
            let Some(at) = own.get(chain[chain.len() - 1]) else {
                break false;
            };
            match at.extends.as_deref() {
                None => break true,
                Some(next) if chain.contains(&next) => break false,
                Some(next) => chain.push(next),
            }
        };
        if !complete {
            continue;
        }
        let mut def: Option<ClipSetDef> = None;
        for link in chain.iter().rev() {
            let o = &own[link];
            def = Some(match def {
                None => o.def.clone(),
                Some(base) => o.over(&base),
            });
        }
        if let Some(def) = def {
            out.insert(id.to_owned(), def);
        }
    }
    out
}

impl ClipSetDef {
    /// The clip sets of validated entries, by entry ID.
    pub fn of_entries<'a>(
        entries: impl IntoIterator<Item = &'a Entry>,
    ) -> BTreeMap<String, Arc<Self>> {
        resolve(entries)
            .into_iter()
            .map(|(id, def)| (id, Arc::new(def)))
            .collect()
    }

    /// A cue by name.
    pub fn cue(&self, cue: &str) -> Option<&CueDef> {
        self.cues.get(cue)
    }

    /// The clip set that plays it, with each cue's clip from `clip`, which gives the loaded
    /// clip of an asset path, or the clip placeholder.
    pub fn clip_set(&self, clip: &mut dyn FnMut(&str) -> Arc<Clip>) -> ClipSet {
        ClipSet {
            name: Arc::clone(&self.name),
            mesh: Arc::clone(&self.mesh),
            cues: self
                .cues
                .iter()
                .map(|(name, c)| {
                    let cue = CueClip {
                        clip: clip(&c.clip),
                        looping: c.looping,
                        root_motion: c.root_motion,
                        speed: c.speed,
                        steer_rate: c.steer_rate,
                        crossfade: Some(c.crossfade),
                        events: c.events.clone(),
                    };
                    (Arc::clone(name), cue)
                })
                .collect(),
            masks: self.masks.clone(),
            look_at: self.look_at.clone(),
            feet: self.feet.clone(),
            sockets: self.sockets.clone(),
            effects: self.effects.clone(),
            sounds: self.sounds.clone(),
        }
    }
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

/// The cooker's checks across kinds: no clip set extends itself through a chain of sets, and
/// every activity a character's routine names has its cues in the character's clip set
/// (ENG-ANIM-010).
pub fn check_clip_sets(entries: &[&Entry]) -> Vec<(String, KindError)> {
    let mut out = Vec::new();
    let sets: BTreeMap<&str, &Entry> = entries
        .iter()
        .filter(|e| e.kind == CLIP_SET_KIND)
        .map(|e| (e.id.as_str(), *e))
        .collect();
    for (&id, set) in &sets {
        let mut chain = vec![id];
        while let Some(next) = sets
            .get(chain[chain.len() - 1])
            .and_then(|e| e.fields.get("extends"))
            .and_then(Content::as_str)
        {
            if next == id {
                let at = set.fields.get("extends").map_or(0, |v| v.span.start);
                chain.push(next);
                let shown: Vec<String> = chain.iter().map(|c| format!("`{c}`")).collect();
                out.push(error(
                    CLIP_SET_KIND,
                    id,
                    at,
                    format!("the clip set extends itself: {}", shown.join(" -> ")),
                ));
                break;
            }
            if chain.contains(&next) {
                break;
            }
            chain.push(next);
        }
    }
    let resolved = resolve(sets.values().copied());
    let activities: BTreeMap<&str, Activity> = entries
        .iter()
        .filter(|e| e.kind == ACTIVITY_KIND)
        .filter_map(|e| Some((e.id.as_str(), Activity::of(e)?)))
        .collect();
    for character in entries.iter().filter(|e| e.kind == CHARACTER_KIND) {
        let Some(set) = character
            .fields
            .get(CLIP_SET_FIELD)
            .and_then(Content::as_str)
            .and_then(|s| resolved.get(s))
        else {
            continue;
        };
        let mut seen = BTreeSet::new();
        let periods = list(character.fields.get("plans"))
            .iter()
            .flat_map(|plan| list(plan.get("periods")));
        for period in periods {
            let Some(named) = period.get("activity") else {
                continue;
            };
            let Some(activity) = named.as_str().and_then(|a| activities.get(a)) else {
                continue;
            };
            let id = named.as_str().unwrap_or_default();
            let cues = activity
                .enter
                .iter()
                .chain([&activity.cue])
                .chain(activity.variations.iter().map(|(c, _)| c))
                .chain(activity.exit.iter());
            for cue in cues {
                if !set.cues.contains_key(cue) && seen.insert((id, Arc::clone(cue))) {
                    out.push(error(
                        CHARACTER_KIND,
                        &character.id,
                        named.span.start,
                        format!(
                            "the routine names the activity `{id}`, whose cue `{cue}` the clip \
                             set `{}` lacks",
                            set.name
                        ),
                    ));
                }
            }
        }
    }
    out
}

/// The cooker's warnings about character entries whose clip sets lack locomotion cues
/// (ENG-ANIM-041), one per entry, naming the entry, its clip set, and the cues.
pub fn clip_set_warnings<'a>(entries: impl IntoIterator<Item = &'a Checked>) -> Vec<String> {
    let entries: Vec<&Entry> = entries.into_iter().map(|c| &c.entry).collect();
    let sets = resolve(entries.iter().copied());
    let mut out = Vec::new();
    for character in entries.iter().filter(|e| e.kind == CHARACTER_KIND) {
        let Some(set) = character
            .fields
            .get(CLIP_SET_FIELD)
            .and_then(Content::as_str)
            .and_then(|s| sets.get(s))
        else {
            continue;
        };
        let missing: Vec<String> = LOCOMOTION_CUES
            .iter()
            .filter(|c| !set.cues.contains_key(**c))
            .map(|c| format!("`{c}`"))
            .collect();
        if !missing.is_empty() {
            let (s, cues) = if missing.len() == 1 {
                ("", missing[0].clone())
            } else {
                ("s", missing.join(", "))
            };
            out.push(format!(
                "{}: the character `{}` has the clip set `{}`, which lacks the locomotion \
                 cue{s} {cues}",
                character.file, character.id, set.name
            ));
        }
    }
    out
}
