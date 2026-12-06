//! Sounds the simulation asks for (ENG-AUD, Sounds from animation, surfaces, and effects):
//! clip events bound to sound events in a clip set, and the `play_sound` and `play_sound_at`
//! effect types. What runs in a tick queues its plays in the [`SoundQueue`] resource, which no
//! world state reads (ENG-AUD-001), and [`Sounds`] plays them in step 6 of the frame
//! sequence, moving each voice it attached to an entity to where the entity is drawn.

use std::sync::Arc;

use mudwright_audio::{Audio, EventPlay, VoiceHandle};
use mudwright_core::math::Vec3;
use mudwright_ecs::{Entity, Transform, World};

use crate::animation::{Animation, socket_transform};

/// The most plays the queue holds between two step 6s; it drops plays beyond them, which
/// the voice limit would leave silent anyway.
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
}

impl SoundQueue {
    /// Queues a play, unless [`QUEUED_PLAYS`] are queued.
    pub fn push(&mut self, play: SoundPlay) {
        if self.plays.len() < QUEUED_PLAYS {
            self.plays.push(play);
        }
    }

    /// The queued plays, oldest first, which leaves the queue empty.
    pub fn take(&mut self) -> Vec<SoundPlay> {
        std::mem::take(&mut self.plays)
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
}

impl Sounds {
    /// No voices.
    pub fn new() -> Self {
        Self::default()
    }

    /// Moves the attached voices to where their entities are drawn, stopping those whose
    /// entity is gone, then plays the queued sounds: `factor` is the frame's interpolation
    /// factor. An unknown sound event plays nothing and logs one error per ID (ENG-AUD,
    /// Naming sounds), and a play on an entity that is gone is dropped.
    pub fn update(&mut self, world: &World, factor: f32, audio: &mut Audio) {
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
        let plays = world
            .try_resource_mut::<SoundQueue>()
            .map(|mut q| q.take())
            .unwrap_or_default();
        for play in plays {
            let (at, follow) = match play.place {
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
    }

    /// The voices attached to entities that are still playing, as of the last update.
    pub fn attached(&self) -> Vec<VoiceHandle> {
        self.attached.iter().map(|a| a.voice).collect()
    }
}

#[cfg(test)]
mod tests;
