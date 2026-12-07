//! Sound emitters (ENG-AUD, Ambience; ADR-0027): scenery items that play a sound event
//! without an entity while their area is loaded and the listener is in range, and the
//! emitter component, which does the same for an entity that must change at run time. The
//! [`Emitters`] system plays both in step 6 of the frame sequence.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use mudwright_audio::{Audio, EventPlay, VoiceHandle};
use mudwright_content::{ComponentLogic, Field, FieldType as T, Schema, Value, ValueKind};
use mudwright_core::math::{Vec2, Vec3};
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, World};

use crate::sound_event::{SOUND_EVENT_KIND, number};
use crate::stream::Streaming;

/// The emitter component's registered name.
pub const SOUND_EMITTER_COMPONENT: &str = "sound_emitter";

serial_struct! {
    /// An emitter component (ENG-AUD, Ambience): the sound event it plays, its mode, `loop`
    /// or `interval` (empty is `loop`), and for `interval` the least and most seconds
    /// between one-shots. Changing a field restarts it with the new fields.
    #[derive(Debug, Clone, PartialEq, Default)]
    pub struct SoundEmitter {
        pub event: String,
        pub mode: String,
        pub interval: Vec2,
    }
}

/// How an emitter plays its sound event.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum EmitterMode {
    /// Looped, from a random point, while in range.
    Loop,
    /// As one-shots, each after a random wait of `min` to `max` seconds from the end of the
    /// one before, or from coming into range.
    Interval {
        /// The shortest wait, in seconds.
        min: f32,
        /// The longest wait, in seconds.
        max: f32,
    },
}

/// A sound emitter's fields, from a scenery item or an emitter component.
#[derive(Clone, Debug, PartialEq)]
pub struct Emitter {
    /// The sound event's entry ID.
    pub event: Arc<str>,
    /// How it plays.
    pub mode: EmitterMode,
}

fn mode(name: Option<&str>, interval: Option<[f32; 2]>) -> Option<EmitterMode> {
    match name {
        None | Some("" | "loop") => Some(EmitterMode::Loop),
        Some("interval") => {
            let [min, max] = interval?;
            (min >= 0.0 && max >= min && max.is_finite())
                .then_some(EmitterMode::Interval { min, max })
        }
        Some(_) => None,
    }
}

fn pair(v: &Value) -> Option<[f32; 2]> {
    match &v.kind {
        ValueKind::Array(items) => match items.as_slice() {
            [a, b] => Some([number(a)?, number(b)?]),
            _ => None,
        },
        _ => None,
    }
}

impl Emitter {
    /// The emitter of a scenery item's `sound` table; `None` if it is invalid, which the
    /// place check reports.
    pub(crate) fn of_content(table: &Value) -> Option<Self> {
        let event = table.get("event")?.as_str()?;
        let mode = mode(
            table.get("mode").and_then(Value::as_str),
            table.get("interval").and_then(pair),
        )?;
        Some(Self {
            event: Arc::from(event),
            mode,
        })
    }

    /// The emitter of a component; `None` if it names no sound event or has an invalid mode.
    pub fn of_component(c: &SoundEmitter) -> Option<Self> {
        if c.event.is_empty() {
            return None;
        }
        let mode = mode(Some(c.mode.as_str()), Some([c.interval.x, c.interval.y]))?;
        Some(Self {
            event: Arc::from(c.event.as_str()),
            mode,
        })
    }
}

/// The schema of a scenery item's `sound` table: a sound emitter.
pub(crate) fn emitter_schema() -> Schema {
    Schema::new(vec![
        Field::required("event", T::EntryRef(SOUND_EVENT_KIND.to_owned())),
        Field::optional("mode", T::Text),
        Field::optional("interval", T::List(Box::new(T::Float))),
    ])
}

/// The emitter component's content form for
/// [`mudwright_content::KindRegistry::register_component_logic`]: its `event`, an entry
/// reference the cooker checks like a field of the entry's own.
pub fn emitter_logic() -> ComponentLogic {
    ComponentLogic {
        fields: Schema::new(vec![Field::optional(
            "event",
            T::EntryRef(SOUND_EVENT_KIND.to_owned()),
        )]),
        names: Vec::new(),
    }
}

/// Registers the emitter component.
pub(crate) fn register_emitter_components(world: &mut World) {
    world.register_serial::<SoundEmitter>(SOUND_EMITTER_COMPONENT);
}

/// The problems of a sound emitter in content, a scenery item's `sound` table or an emitter
/// component, each with its byte offset: no sound event, a mode other than `loop` or
/// `interval`, or an interval emitter without `interval = [min, max]`, `0 <= min <= max`.
pub(crate) fn check_emitter(what: &str, table: &Value) -> Vec<(usize, String)> {
    let at = |field: &str| table.get(field).map_or(table.span.start, |v| v.span.start);
    let mut out = Vec::new();
    if table
        .get("event")
        .and_then(Value::as_str)
        .is_none_or(str::is_empty)
    {
        out.push((
            at("event"),
            format!("{what}'s sound emitter names no `event`"),
        ));
    }
    let name = table.get("mode").and_then(Value::as_str);
    if !matches!(name, None | Some("loop" | "interval")) {
        out.push((
            at("mode"),
            format!("{what}'s sound emitter `mode` is `loop` or `interval`"),
        ));
    } else if mode(name, table.get("interval").and_then(pair)).is_none() {
        out.push((
            at("interval"),
            format!(
                "{what}'s interval emitter needs `interval = [min, max]` in seconds, with 0 <= min <= max"
            ),
        ));
    }
    out
}

/// One emitter as the world layer plays it.
#[derive(Debug)]
struct Running {
    emitter: Emitter,
    at: Vec3,
    /// The entity it plays from, whose colliders its occlusion ray leaves out.
    owner: Option<Entity>,
    voice: Option<VoiceHandle>,
    /// For an interval emitter in range and silent: seconds left until its next one-shot.
    wait: Option<f64>,
    /// Whether its unknown sound event was logged.
    logged: bool,
}

impl Running {
    fn new(emitter: Emitter, at: Vec3, owner: Option<Entity>) -> Self {
        Self {
            emitter,
            at,
            owner,
            voice: None,
            wait: None,
            logged: false,
        }
    }

    fn stop(&mut self, audio: &mut Audio) {
        if let Some(v) = self.voice.take() {
            audio.stop(v);
        }
        self.wait = None;
    }

    /// Plays, stops, or waits, with `listener` where it is and `dt` seconds of world-sound
    /// time passed.
    fn update(&mut self, listener: Vec3, audio: &mut Audio, dt: f64) {
        let id = &*self.emitter.event;
        let Some(event) = audio.event(id) else {
            if !self.logged {
                // A play of an unknown ID logs it once (ENG-AUD, Naming sounds).
                audio.play_event(id, None);
                self.logged = true;
            }
            return;
        };
        // An event that isn't positional has no maximum distance, so it plays while loaded.
        let in_range = event
            .spatial
            .is_none_or(|d| listener.distance(self.at) < d.max);
        if self.voice.is_some_and(|v| !audio.is_live(v)) {
            self.voice = None;
        }
        let play = |audio: &mut Audio, looping: bool| {
            audio.play_event_with(
                id,
                EventPlay {
                    at: Some(self.at),
                    looping: Some(looping),
                    random_start: looping,
                    owner: self.owner.map(Entity::to_bits),
                },
            )
        };
        match self.emitter.mode {
            EmitterMode::Loop if in_range => {
                if self.voice.is_none() {
                    self.voice = Some(play(audio, true));
                }
            }
            EmitterMode::Loop => self.stop(audio),
            // Out of range, a playing one-shot plays out, and the next wait starts on return.
            EmitterMode::Interval { .. } if !in_range => self.wait = None,
            EmitterMode::Interval { min, max } => {
                if self.voice.is_some() {
                    return;
                }
                let span = f64::from(max - min);
                let wait = match self.wait {
                    Some(w) => w - dt,
                    None => f64::from(min) + audio.random() * span - dt,
                };
                if wait <= 0.0 {
                    self.voice = Some(play(audio, false));
                    self.wait = None;
                } else {
                    self.wait = Some(wait);
                }
            }
        }
    }

    /// Moves it and its voice to `at`.
    fn move_to(&mut self, at: Vec3, audio: &mut Audio) {
        if at != self.at {
            self.at = at;
            if let Some(v) = self.voice {
                audio.set_position(v, at);
            }
        }
    }
}

/// An area's scenery as its emitters were made from it, and the emitters.
#[derive(Debug)]
struct AreaEmitters {
    items: Arc<[crate::stream::SceneryItem]>,
    running: Vec<Running>,
}

/// An entity's emitter component as last seen, and its emitter.
#[derive(Debug)]
struct EntityEmitter {
    component: SoundEmitter,
    running: Option<Running>,
    seen: u64,
}

/// Plays the sound emitters of loaded areas and the emitter components of entities
/// (ENG-AUD, Ambience). Scenery emitters cost no entity: they come from each loaded area's
/// scenery, and stop when it unloads or its place entry is reloaded, after which the new
/// ones start. An emitter plays while the listener is within its sound event's maximum
/// distance. Waits and start points use the audio random source, and waits don't run while
/// the application state holds world sounds.
#[derive(Debug, Default)]
pub struct Emitters {
    areas: BTreeMap<String, AreaEmitters>,
    entities: HashMap<Entity, EntityEmitter>,
    frame: u64,
}

/// Where an entity's emitter plays: its drawn transform, or its transform if it has no world
/// transform yet.
fn position(world: &World, e: Entity, factor: f32) -> Option<Vec3> {
    crate::extract::drawn(world, e, factor)
        .or_else(|| world.get::<Transform>(e).map(|t| *t))
        .map(|t| t.translation)
}

impl Emitters {
    /// No emitters.
    pub fn new() -> Self {
        Self::default()
    }

    /// Plays, stops, and moves the emitters' voices, in step 6 before the audio flush:
    /// `listener` is the listener's position, `factor` the frame's interpolation factor,
    /// and `elapsed` the frame's real time in seconds.
    pub fn update(
        &mut self,
        world: &World,
        streaming: &Streaming,
        listener: Vec3,
        factor: f32,
        audio: &mut Audio,
        elapsed: f64,
    ) {
        let dt = if audio.mode().hold_world {
            0.0
        } else {
            elapsed.max(0.0)
        };
        self.update_areas(streaming, listener, audio, dt);
        self.update_entities(world, listener, factor, audio, dt);
    }

    fn update_areas(&mut self, streaming: &Streaming, listener: Vec3, audio: &mut Audio, dt: f64) {
        // Areas gone, or whose scenery a reload replaced, stop their emitters.
        self.areas.retain(|id, area| {
            let keep = streaming
                .present_scenery()
                .any(|(p, items)| p == id && Arc::ptr_eq(items, &area.items));
            if !keep {
                area.running.iter_mut().for_each(|r| r.stop(audio));
            }
            keep
        });
        for (id, items) in streaming.present_scenery() {
            if !self.areas.contains_key(id) {
                let running = items
                    .iter()
                    .filter_map(|i| {
                        Some(Running::new(
                            i.sound.clone()?,
                            i.transform.translation,
                            None,
                        ))
                    })
                    .collect();
                let items = Arc::clone(items);
                self.areas
                    .insert(id.to_owned(), AreaEmitters { items, running });
            }
            if let Some(area) = self.areas.get_mut(id) {
                for r in &mut area.running {
                    r.update(listener, audio, dt);
                }
            }
        }
    }

    fn update_entities(
        &mut self,
        world: &World,
        listener: Vec3,
        factor: f32,
        audio: &mut Audio,
        dt: f64,
    ) {
        self.frame += 1;
        let frame = self.frame;
        for (e, component) in world.query::<(Entity, &SoundEmitter)>() {
            let Some(at) = position(world, e, factor) else {
                continue;
            };
            let entry = self.entities.entry(e).or_insert_with(|| EntityEmitter {
                component: component.clone(),
                running: Emitter::of_component(&component).map(|m| Running::new(m, at, Some(e))),
                seen: frame,
            });
            entry.seen = frame;
            if entry.component != *component {
                // A changed field restarts it with the new fields.
                if let Some(r) = entry.running.as_mut() {
                    r.stop(audio);
                }
                entry.component = component.clone();
                entry.running =
                    Emitter::of_component(&component).map(|m| Running::new(m, at, Some(e)));
            }
            if let Some(r) = entry.running.as_mut() {
                r.move_to(at, audio);
                r.update(listener, audio, dt);
            }
        }
        // Despawned entities and removed components stop their sound.
        self.entities.retain(|_, entry| {
            let keep = entry.seen == frame;
            if !keep && let Some(r) = entry.running.as_mut() {
                r.stop(audio);
            }
            keep
        });
    }

    /// Stops every emitter's voice and forgets the emitters, so each starts again from its
    /// beginning at the next update, as after a load or a restored snapshot (ENG-AUD, Saves
    /// and edit mode). The replaced world may reuse entity slots, so none is kept.
    pub fn restart(&mut self, audio: &mut Audio) {
        let areas = self.areas.values_mut().flat_map(|a| &mut a.running);
        let entities = self
            .entities
            .values_mut()
            .filter_map(|e| e.running.as_mut());
        for r in areas.chain(entities) {
            r.stop(audio);
        }
        self.areas.clear();
        self.entities.clear();
    }

    /// The voices playing for the emitters, scenery and components together.
    pub fn voices(&self) -> Vec<VoiceHandle> {
        let areas = self.areas.values().flat_map(|a| &a.running);
        let entities = self.entities.values().filter_map(|e| e.running.as_ref());
        areas.chain(entities).filter_map(|r| r.voice).collect()
    }
}

#[cfg(test)]
mod tests;
