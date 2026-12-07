//! Sound events: what code, clip events, and effects play, and the rules for playing it
//! (ENG-AUD, Naming sounds; ADR-0026).

use std::collections::{HashMap, HashSet};

use crate::bus::Bus;
use crate::sound::SoundSource;
use crate::spatial::Distances;

/// One sound of a sound event.
#[derive(Clone, Debug)]
pub struct EventSound {
    /// The sound; a failed one is the placeholder, silence of zero length.
    pub sound: SoundSource,
    /// Its chance against the event's other sounds.
    pub weight: f32,
}

impl EventSound {
    /// A sound of weight 1.
    pub fn new(sound: impl Into<SoundSource>) -> Self {
        Self {
            sound: sound.into(),
            weight: 1.0,
        }
    }
}

/// A base value with a random spread: each play draws evenly from `base - spread` to
/// `base + spread`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vary {
    /// The middle of the range.
    pub base: f32,
    /// How far a play may stray from it either way.
    pub spread: f32,
}

impl Vary {
    /// Always `base`.
    pub const fn fixed(base: f32) -> Self {
        Self { base, spread: 0.0 }
    }

    fn draw(self, random: &mut Random) -> f32 {
        if self.spread == 0.0 {
            return self.base;
        }
        self.base + self.spread * (2.0 * random.unit() as f32 - 1.0)
    }
}

/// What a play beyond a sound event's instance limit does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitMode {
    /// It stops the event's oldest instance and plays.
    ReplaceOldest,
    /// It plays nothing.
    Drop,
}

/// At most `count` instances of a sound event at once, real and virtual together.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// The most instances; 0 counts as 1.
    pub count: u32,
    /// What a play beyond it does.
    pub mode: LimitMode,
}

/// A sound event's playing rules: the fields of a `sound_event` content entry, with its
/// sounds loaded.
#[derive(Clone, Debug)]
pub struct SoundEvent {
    /// One or more sounds, one picked per play.
    pub sounds: Vec<EventSound>,
    /// Linear gain.
    pub volume: Vary,
    /// Playback speed: 2 is an octave up.
    pub pitch: Vary,
    /// The bus it plays on.
    pub bus: Bus,
    /// Its distances if it is positional; `None` plays it without a position.
    pub spatial: Option<Distances>,
    /// Rank against the voice limit, higher wins.
    pub priority: u8,
    /// Its instance limit, if any.
    pub limit: Option<Limit>,
    /// Whether it loops until stopped.
    pub looping: bool,
}

impl Default for SoundEvent {
    fn default() -> Self {
        Self {
            sounds: Vec::new(),
            volume: Vary::fixed(1.0),
            pitch: Vary::fixed(1.0),
            bus: Bus::Effects,
            spatial: None,
            priority: 128,
            limit: None,
            looping: false,
        }
    }
}

/// The audio crate's random source, SplitMix64. It is separate from the simulation's, since
/// audio never changes world state.
#[derive(Clone, Debug)]
pub(crate) struct Random(u64);

impl Random {
    pub(crate) const fn seeded(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number in `[0, 1)`.
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// A defined sound event and what its next play needs to know.
#[derive(Debug)]
pub(crate) struct Defined {
    pub(crate) event: SoundEvent,
    /// The sound the last play picked.
    last: Option<usize>,
}

/// One play's draw from a sound event.
pub(crate) struct Draw {
    pub(crate) sound: SoundSource,
    pub(crate) volume: f32,
    pub(crate) pitch: f32,
}

/// The sound events code can play, by entry ID.
#[derive(Debug)]
pub(crate) struct Events {
    ids: HashMap<String, usize>,
    defined: Vec<Defined>,
    /// IDs played but never defined, each logged once.
    unknown: HashSet<String>,
    random: Random,
}

impl Events {
    pub(crate) fn new() -> Self {
        Self {
            ids: HashMap::new(),
            defined: Vec::new(),
            unknown: HashSet::new(),
            random: Random::seeded(0x6175_6469_6f21),
        }
    }

    /// Adds an event, or replaces the one of that ID: the next play follows the new rules.
    pub(crate) fn define(&mut self, id: String, event: SoundEvent) {
        let defined = Defined { event, last: None };
        match self.ids.get(&id) {
            Some(&index) => self.defined[index] = defined,
            None => {
                self.ids.insert(id, self.defined.len());
                self.defined.push(defined);
            }
        }
    }

    /// Puts `source` in place of every sound loaded from its asset, so the next play of each
    /// event uses it; voices already playing keep what they play.
    pub(crate) fn swap(&mut self, source: &SoundSource) {
        let Some(id) = source.asset() else {
            return;
        };
        for sound in self
            .defined
            .iter_mut()
            .flat_map(|d| &mut d.event.sounds)
            .filter(|s| s.sound.asset() == Some(id))
        {
            sound.sound = source.clone();
        }
    }

    /// The event's index, logging one error per unknown ID.
    pub(crate) fn find(&mut self, id: &str) -> Option<usize> {
        let found = self.ids.get(id).copied();
        if found.is_none() && self.unknown.insert(id.to_owned()) {
            log::error!("unknown sound event `{id}`: it plays nothing");
        }
        found
    }

    pub(crate) fn get(&self, index: usize) -> &SoundEvent {
        &self.defined[index].event
    }

    /// The event of this ID, without logging an unknown one.
    pub(crate) fn lookup(&self, id: &str) -> Option<&SoundEvent> {
        self.ids.get(id).map(|&i| &self.defined[i].event)
    }

    /// A number in `[0, 1)` from the audio random source.
    pub(crate) fn unit(&mut self) -> f64 {
        self.random.unit()
    }

    /// Picks the sound, volume, and pitch of one play; `None` for an event without sounds.
    pub(crate) fn draw(&mut self, index: usize) -> Option<Draw> {
        let defined = &mut self.defined[index];
        let pick = pick(&defined.event.sounds, defined.last, &mut self.random)?;
        defined.last = Some(pick);
        let event = &defined.event;
        Some(Draw {
            sound: event.sounds[pick].sound.clone(),
            volume: event.volume.draw(&mut self.random).max(0.0),
            pitch: event.pitch.draw(&mut self.random).max(0.0),
        })
    }
}

/// The pick rule (ENG-AUD, Naming sounds): one sound at random, by the weights of the sounds
/// other than the last one played, from those that loaded while any did.
fn pick(sounds: &[EventSound], last: Option<usize>, random: &mut Random) -> Option<usize> {
    let any_loaded = sounds.iter().any(|s| s.sound.frames() > 0);
    let usable = |i: usize| !any_loaded || sounds[i].sound.frames() > 0;
    let count = (0..sounds.len()).filter(|&i| usable(i)).count();
    let skip = if count > 1 { last } else { None };
    let candidate = |i: usize| usable(i) && Some(i) != skip;
    let weighted: f64 = (0..sounds.len())
        .filter(|&i| candidate(i))
        .map(|i| f64::from(sounds[i].weight.max(0.0)))
        .sum();
    // With no weight above zero, the candidates are equally likely.
    let weight = |i: usize| match (candidate(i), weighted > 0.0) {
        (false, _) => 0.0,
        (true, true) => f64::from(sounds[i].weight.max(0.0)),
        (true, false) => 1.0,
    };
    let total = if weighted > 0.0 {
        weighted
    } else {
        (0..sounds.len()).filter(|&i| candidate(i)).count() as f64
    };
    if total <= 0.0 {
        return None;
    }
    let mut at = random.unit() * total;
    let mut chosen = None;
    for i in 0..sounds.len() {
        let w = weight(i);
        if w > 0.0 {
            chosen = Some(i);
            if at < w {
                break;
            }
            at -= w;
        }
    }
    chosen
}

#[cfg(test)]
mod tests;
