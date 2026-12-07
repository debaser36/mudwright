//! Sounds the simulation asks for (ENG-AUD, Sounds from animation, surfaces, and effects):
//! clip events bound to sound events in a clip set, footsteps, and the `play_sound` and
//! `play_sound_at` effect types. What runs in a tick queues its plays in the [`SoundQueue`]
//! resource, which no world state reads (ENG-AUD-001), and [`Sounds`] plays them in step 6 of
//! the frame sequence, moving each voice it attached to an entity to where the entity is
//! drawn.

use std::collections::BTreeMap;
use std::sync::Arc;

use mudwright_audio::{Audio, EventPlay, VoiceHandle};
use mudwright_content::Checked;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};

use crate::animation::{Animation, socket_transform};
use crate::footsteps::{FOOTSTEP_ENTRY, Footstep, LANDING_ENTRY, has_socket, reach, step_on};
use crate::surface_sound::SurfaceSound;

/// The most plays, and the most footsteps, the queue holds between two step 6s; it drops
/// those beyond them, which the voice limit would leave silent anyway.
pub const QUEUED_PLAYS: usize = 512;

/// Where a queued sound plays.
#[derive(Clone, Debug, PartialEq)]
pub enum SoundPlace {
    /// Without a position.
    Flat,
    /// At a point in region space.
    At(Vec3),
    /// On an entity, at its origin or at one of its sockets, which its voice follows until it
    /// ends or the entity despawns.
    Entity {
        /// The entity.
        entity: Entity,
        /// The socket; without one, the entity's origin.
        socket: Option<Arc<str>>,
    },
}

/// A sound event to play, by entry ID, and where.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundPlay {
    /// The sound event's entry ID.
    pub event: Arc<str>,
    /// Where it plays.
    pub place: SoundPlace,
}

/// The world resource of the plays queued since step 6 last played them. A world without it,
/// such as one that runs without audio, queues none.
#[derive(Debug, Default)]
pub struct SoundQueue {
    plays: Vec<SoundPlay>,
    steps: Vec<Footstep>,
}

impl SoundQueue {
    /// Queues a play, unless [`QUEUED_PLAYS`] are queued.
    pub fn push(&mut self, play: SoundPlay) {
        if self.plays.len() < QUEUED_PLAYS {
            self.plays.push(play);
        }
    }

    /// Queues a footstep, unless [`QUEUED_PLAYS`] are queued.
    pub fn push_step(&mut self, step: Footstep) {
        if self.steps.len() < QUEUED_PLAYS {
            self.steps.push(step);
        }
    }

    /// The queued plays, oldest first, which leaves the queue without them.
    pub fn take(&mut self) -> Vec<SoundPlay> {
        std::mem::take(&mut self.plays)
    }

    /// The queued footsteps, oldest first, which leaves the queue without them.
    pub fn take_steps(&mut self) -> Vec<Footstep> {
        std::mem::take(&mut self.steps)
    }

    /// How many plays are queued.
    pub fn len(&self) -> usize {
        self.plays.len()
    }

    /// Whether no play is queued.
    pub fn is_empty(&self) -> bool {
        self.plays.is_empty()
    }
}

/// Queues a sound event in the world's [`SoundQueue`], if it has one.
pub fn queue_sound(world: &World, event: Arc<str>, place: SoundPlace) {
    if let Some(mut queue) = world.try_resource_mut::<SoundQueue>() {
        queue.push(SoundPlay { event, place });
    }
}

/// Where an entity, or its socket, is drawn this frame: its interpolated transform, or its
/// transform before it has a world transform; `None` once it is gone.
fn attach_point(world: &World, entity: Entity, socket: Option<&str>, factor: f32) -> Option<Vec3> {
    let t = crate::extract::drawn(world, entity, factor)
        .or_else(|| world.get::<Transform>(entity).map(|t| *t))?;
    let local = socket.and_then(|name| {
        let mut anim = world.try_resource_mut::<Animation>()?;
        socket_transform(world, &mut anim, entity, name)
    });
    Some(match local {
        Some(s) => t.translation + t.rotation * (s.translation * t.scale),
        None => t.translation,
    })
}

/// A voice attached to an entity, and where it last moved it.
#[derive(Debug)]
struct Attached {
    voice: VoiceHandle,
    entity: Entity,
    socket: Option<Arc<str>>,
    at: Vec3,
}

/// Plays the sounds the simulation queued, in step 6 before the audio flush, and keeps the
/// voices it attached to entities at their entities.
#[derive(Debug, Default)]
pub struct Sounds {
    attached: Vec<Attached>,
    /// The surface sound entries, by entry ID.
    surfaces: BTreeMap<String, SurfaceSound>,
    /// Whether surface sounds were defined before.
    defined: bool,
    /// What the last update played.
    played: Vec<SoundPlay>,
}

impl Sounds {
    /// No voices.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes the surface sound entries among validated entries, as at Boot and after a hot
    /// reload: new footsteps follow the new entries. At Boot, a game that defines neither
    /// `footstep` nor `landing` plays no footsteps, which is logged once.
    pub fn define_surface_sounds<'a>(&mut self, entries: impl IntoIterator<Item = &'a Checked>) {
        self.surfaces = SurfaceSound::of_entries(entries.into_iter().map(|c| &c.entry));
        let none = [FOOTSTEP_ENTRY, LANDING_ENTRY]
            .iter()
            .all(|id| !self.surfaces.contains_key(*id));
        if !std::mem::replace(&mut self.defined, true) && none {
            log::warn!(
                "no `{FOOTSTEP_ENTRY}` or `{LANDING_ENTRY}` surface sound is defined, so characters play no footsteps"
            );
        }
    }

    /// Moves the attached voices to where their entities are drawn, stopping those whose
    /// entity is gone, then plays the queued sounds and footsteps: `factor` is the frame's
    /// interpolation factor. An unknown sound event plays nothing and logs one error per ID
    /// (ENG-AUD, Naming sounds), and a play on an entity that is gone is dropped.
    pub fn update(&mut self, world: &World, factor: f32, audio: &mut Audio) {
        self.played.clear();
        self.attached.retain_mut(|a| {
            if !audio.is_live(a.voice) {
                return false;
            }
            match attach_point(world, a.entity, a.socket.as_deref(), factor) {
                Some(at) => {
                    if at != a.at {
                        a.at = at;
                        audio.set_position(a.voice, at);
                    }
                    true
                }
                None => {
                    audio.stop(a.voice);
                    false
                }
            }
        });
        let (plays, steps) = world
            .try_resource_mut::<SoundQueue>()
            .map(|mut q| (q.take(), q.take_steps()))
            .unwrap_or_default();
        for play in plays {
            let (at, follow) = match play.place.clone() {
                SoundPlace::Flat => (None, None),
                SoundPlace::At(at) => (Some(at), None),
                SoundPlace::Entity { entity, socket } => {
                    let Some(at) = attach_point(world, entity, socket.as_deref(), factor) else {
                        continue;
                    };
                    (Some(at), Some((entity, socket)))
                }
            };
            let how = EventPlay {
                at,
                owner: follow.as_ref().map(|(e, _)| e.to_bits()),
                ..EventPlay::default()
            };
            let voice = audio.play_event_with(&play.event, how);
            self.played.push(play);
            if let (Some((entity, socket)), Some(at)) = (follow, at)
                && audio.is_live(voice)
            {
                self.attached.push(Attached {
                    voice,
                    entity,
                    socket,
                    at,
                });
            }
        }
        for step in steps {
            self.step(world, factor, audio, step);
        }
    }

    /// Plays a footstep: within the reach of its entry from the listener, the entry's sound
    /// event for the surface under the foot, where the foot steps (ENG-AUD, Sounds from
    /// animation, surfaces, and effects). Without the entry or ground, nothing plays.
    fn step(&mut self, world: &World, factor: f32, audio: &mut Audio, step: Footstep) {
        let Some(entry) = self.surfaces.get(&*step.entry) else {
            return;
        };
        let Some(position) = attach_point(world, step.entity, None, factor) else {
            return;
        };
        if position.distance(audio.listener().position) > reach(entry, audio) {
            return;
        }
        let socket = step
            .socket
            .as_deref()
            .filter(|s| has_socket(world, step.entity, s));
        let foot = match socket {
            Some(socket) => attach_point(world, step.entity, Some(socket), factor),
            None => Some(position),
        };
        let Some((at, tag)) = foot.and_then(|foot| step_on(world, foot)) else {
            return;
        };
        let event = Arc::clone(entry.sound_for(tag.as_deref()));
        audio.play_event(&event, Some(at));
        self.played.push(SoundPlay {
            event,
            place: SoundPlace::At(at),
        });
    }

    /// Stops the attached voices and drops the queued plays, as after a load or a restored
    /// snapshot: nothing queued before it plays after it (ENG-AUD, Saves and edit mode).
    pub fn restart(&mut self, world: &World, audio: &mut Audio) {
        for a in self.attached.drain(..) {
            audio.stop(a.voice);
        }
        if let Some(mut queue) = world.try_resource_mut::<SoundQueue>() {
            queue.take();
            queue.take_steps();
        }
    }

    /// The sound events the last update played, in order, with where.
    pub fn played(&self) -> &[SoundPlay] {
        &self.played
    }

    /// The voices attached to entities that are still playing, as of the last update.
    pub fn attached(&self) -> Vec<VoiceHandle> {
        self.attached.iter().map(|a| a.voice).collect()
    }
}

#[cfg(test)]
mod tests;
