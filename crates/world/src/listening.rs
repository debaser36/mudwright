//! The listener's side of world sound (ENG-AUD, Spatial sound; Reverb): the reverb preset that
//! the interior volumes around the listener or the region's default choose, and the occlusion
//! rays cast for world sounds. The [`Listening`] system does both in step 6 of the frame
//! sequence, before the audio flush.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};

use mudwright_audio::{Audio, Listener, VoiceHandle};
use mudwright_core::math::Vec3;
use mudwright_ecs::World;
use mudwright_physics::{Layer, PhysicsWorld, QueryFilter};

use crate::physics::Physics;
use crate::stream::Streaming;
use crate::volume::Reverb;

/// How long a world sound's occlusion ray stands before it is cast again: 10 times a second.
pub const OCCLUSION_PERIOD: f64 = 0.1;

/// How far short of a voice its ray stops, so that a sound placed on a surface isn't
/// occluded by that surface.
const RAY_MARGIN: f32 = 0.05;

/// The reverb at `point`: the preset of the innermost interior volume of a loaded area that
/// contains it and names one, else the region's default (ENG-AUD, Reverb). The innermost is
/// the one with the smallest box, as for lighting; of equal boxes, the one whose place entry
/// ID sorts first, then the one listed first.
pub fn reverb_at(streaming: &Streaming, point: Vec3) -> Reverb {
    let mut best: Option<(f32, &str, usize, Reverb)> = None;
    for (entry, items) in streaming.present_scenery() {
        for (index, item) in items.iter().enumerate() {
            let Some(volume) = &item.volume else {
                continue;
            };
            let Some(reverb) = volume.reverb else {
                continue;
            };
            if !volume.contains(&item.transform, point) {
                continue;
            }
            let size = volume.box_volume(&item.transform);
            let wins = best.as_ref().is_none_or(|(s, e, i, _)| {
                size.total_cmp(s)
                    .then_with(|| entry.cmp(e))
                    .then_with(|| index.cmp(i))
                    == Ordering::Less
            });
            if wins {
                best = Some((size, entry, index, reverb));
            }
        }
    }
    best.map_or(Reverb::of(streaming.table().reverb), |(.., r)| r)
}

/// Whether geometry on the World layer lies between `from` and `to`: terrain, scenery, and
/// static and kinematic entities, other than `owner`'s colliders.
pub fn blocked(physics: &PhysicsWorld, from: Vec3, to: Vec3, owner: Option<u64>) -> bool {
    let offset = to - from;
    let distance = offset.length() - RAY_MARGIN;
    if distance <= 0.0 {
        return false;
    }
    let exclude: Vec<u64> = owner.into_iter().collect();
    let filter = QueryFilter {
        layers: Layer::WORLD.mask(),
        exclude: &exclude,
    };
    physics
        .cast_ray(from, offset.normalize(), distance, filter)
        .is_some()
}

/// Moves the listener, sets the reverb where it is, and casts the occlusion rays of world
/// sounds (ENG-AUD, Spatial sound; Reverb).
///
/// A world sound that is new to the rays, played this frame or real again after being
/// virtual, gets its ray at once, so a new voice starts at its ray's result. Every other one
/// is re-tested once per [`OCCLUSION_PERIOD`], in turn, spread across frames. A virtual
/// voice gets no ray and keeps its occlusion.
#[derive(Debug, Default)]
pub struct Listening {
    /// The world sounds the rays know, in the order they are re-tested.
    queue: VecDeque<VoiceHandle>,
    /// Rays owed to the queue and not yet cast, below one.
    owed: f64,
    /// The reverb last set.
    reverb: Option<Reverb>,
    /// Rays cast so far, for tests.
    rays: u64,
}

impl Listening {
    /// No listener yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The step-6 work, before the audio flush: `listener` is the active camera's position
    /// and orientation, and `elapsed` the frame's real time in seconds. Without a physics
    /// world, no rays are cast.
    pub fn update(
        &mut self,
        world: &World,
        streaming: &Streaming,
        listener: Listener,
        audio: &mut Audio,
        elapsed: f64,
    ) {
        audio.set_listener(listener);
        let reverb = reverb_at(streaming, listener.position);
        if self.reverb != Some(reverb) {
            audio.set_reverb(reverb.preset, reverb.wet_scale);
            self.reverb = Some(reverb);
        }
        if let Some(physics) = world.try_resource::<Physics>() {
            self.occlude(&physics.world, listener.position, audio, elapsed);
        }
    }

    fn occlude(&mut self, physics: &PhysicsWorld, from: Vec3, audio: &mut Audio, elapsed: f64) {
        let sounds: HashMap<VoiceHandle, (Vec3, Option<u64>)> = audio
            .world_sounds()
            .map(|s| (s.voice, (s.at, s.owner)))
            .collect();
        let cast = |voice: VoiceHandle, audio: &mut Audio, rays: &mut u64| {
            if let Some(&(at, owner)) = sounds.get(&voice) {
                *rays += 1;
                audio.set_occluded(voice, blocked(physics, from, at, owner));
            }
        };
        // Voices that ended, stop, or turned virtual leave the queue.
        self.queue.retain(|v| sounds.contains_key(v));
        let known = self.queue.len();
        let queued: HashSet<VoiceHandle> = self.queue.iter().copied().collect();
        let mut new: Vec<VoiceHandle> = sounds
            .keys()
            .copied()
            .filter(|v| !queued.contains(v))
            .collect();
        new.sort_unstable();
        for voice in new {
            cast(voice, audio, &mut self.rays);
            self.queue.push_back(voice);
        }
        // The known ones in turn: each once per period, spread across frames.
        self.owed =
            (self.owed + known as f64 * elapsed.max(0.0) / OCCLUSION_PERIOD).min(known as f64);
        // Within rounding of a whole ray, it is due now.
        let due = (self.owed + 1e-9).floor();
        self.owed = (self.owed - due).max(0.0);
        for _ in 0..due as usize {
            if let Some(voice) = self.queue.pop_front() {
                cast(voice, audio, &mut self.rays);
                self.queue.push_back(voice);
            }
        }
    }

    /// The occlusion rays cast so far.
    pub fn rays(&self) -> u64 {
        self.rays
    }
}

#[cfg(test)]
mod tests;
