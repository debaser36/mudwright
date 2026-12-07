//! The main thread's table of voices: which sound event voices are real and which virtual,
//! which voice-over voices get the four reserved real voices, and where each voice is in its
//! sound (ENG-AUD, Playback and voices; Voice-over).

use mudwright_core::HandleAllocator;

use crate::bus::Bus;
use crate::command::{
    Command, Placement, Play, VOICE_OVER_VOICES, VoiceClass, VoiceHandle, VoiceTag,
};
use crate::sound::SoundSource;
use crate::spatial::{Listener, OCCLUSION_SECONDS, Occlusion, approach};

/// The real voices sound events compete for.
pub const EVENT_VOICES: usize = 56;

/// The most virtual voices at once; beyond it, the lowest-ranked is dropped.
pub const VIRTUAL_VOICES: usize = 512;

/// Where a voice is between the main thread and the mixer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// Played since the last flush, or waiting for a real voice to come free.
    Waiting,
    /// Sent to the mixer.
    Real,
    /// Sent a stop to become virtual; it holds its real voice until the mixer reports it
    /// ended.
    Leaving,
    /// Not mixed; its time advances by real time.
    Virtual,
}

/// One voice as the main thread knows it.
#[derive(Debug)]
pub(crate) struct Entry {
    pub(crate) sound: SoundSource,
    pub(crate) play: Play,
    pub(crate) state: State,
    /// Whether it can start: a streamed voice once the detail part it starts in is held.
    pub(crate) ready: bool,
    /// Where it is in its sound, in seconds: as last reported while real, advanced by real
    /// time while virtual.
    pub(crate) time: f64,
    pub(crate) paused: bool,
    /// Stopped: it ends once the mixer reports it ended, and counts for no limit.
    pub(crate) stopping: bool,
    /// When it was played, for ranking ties and the oldest instance.
    order: u64,
    /// The sound event it is an instance of.
    pub(crate) event: Option<usize>,
    /// From 0, clear, to 1, fully occluded: as the mixer moves it while real; kept while
    /// virtual, since no ray is cast for a virtual voice.
    pub(crate) occlusion: f32,
    /// Whether geometry lies between it and the listener, as the world layer last said.
    pub(crate) occluded: bool,
    /// The entity it plays from, by the bits of its handle, which its occlusion ray leaves
    /// out.
    pub(crate) owner: Option<u64>,
    /// A waiting voice-over voice that a real voice-over voice is stopping for.
    claimed: bool,
}

impl Entry {
    /// Whether it plays a streamed sound, which is never made virtual: it holds no detail
    /// parts unless it plays (ENG-AUD, Playback and voices).
    pub(crate) fn is_streamed(&self) -> bool {
        matches!(self.sound, SoundSource::Streamed(..))
    }
}

/// The listener and bus volumes, which decide audible volume.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hearing {
    pub(crate) listener: Listener,
    pub(crate) buses: [f32; Bus::COUNT],
    pub(crate) master: f32,
    pub(crate) occlusion: Occlusion,
}

impl Hearing {
    pub(crate) fn new(occlusion: Occlusion) -> Self {
        Self {
            listener: Listener::default(),
            buses: [1.0; Bus::COUNT],
            master: 1.0,
            occlusion,
        }
    }

    /// A voice's audible volume: its gain after its volume, attenuation, occlusion, and bus
    /// volumes. A voice beyond its maximum distance has none.
    fn audible(&self, e: &Entry) -> f32 {
        let play = &e.play;
        let mut gain = play.volume * self.buses[play.bus.index()] * self.master;
        if play.is_world_sound() {
            gain *= self.occlusion.gain(e.occlusion);
        }
        match play.placement {
            Placement::Flat => gain,
            Placement::At(_, distances) => gain * distances.attenuation(self.distance(play)),
        }
    }

    /// How far a voice is from the listener; a voice without a position is at it.
    fn distance(&self, play: &Play) -> f32 {
        match play.placement {
            Placement::Flat => 0.0,
            Placement::At(at, _) => self.listener.position.distance(at),
        }
    }
}

/// A sound event voice's place in the ranking.
#[derive(Clone, Copy, Debug)]
struct Ranked {
    index: u32,
    priority: u8,
    audible: f32,
    order: u64,
}

/// Every live voice, by handle index.
#[derive(Debug)]
pub(crate) struct Voices {
    handles: HandleAllocator<VoiceTag>,
    entries: Vec<Option<Entry>>,
    next_order: u64,
    ranked: Vec<Ranked>,
    /// Waiting voice-over voices as (play order, index), kept to reuse its memory.
    waiting: Vec<(u64, u32)>,
}

impl Voices {
    pub(crate) fn new() -> Self {
        Self {
            handles: HandleAllocator::new(),
            entries: Vec::new(),
            next_order: 0,
            ranked: Vec::new(),
            waiting: Vec::new(),
        }
    }

    pub(crate) fn add(
        &mut self,
        sound: SoundSource,
        play: Play,
        event: Option<usize>,
    ) -> VoiceHandle {
        let voice = self.handles.allocate();
        let index = voice.index() as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        self.entries[index] = Some(Entry {
            ready: matches!(sound, SoundSource::Resident(..)),
            sound,
            play,
            state: State::Waiting,
            time: 0.0,
            paused: false,
            stopping: false,
            order: self.next_order,
            event,
            occlusion: 0.0,
            occluded: false,
            owner: None,
            claimed: false,
        });
        self.next_order += 1;
        voice
    }

    /// A handle that was never a voice's, so every operation on it does nothing.
    pub(crate) fn invalid(&mut self) -> VoiceHandle {
        let voice = self.handles.allocate();
        self.handles.free(voice);
        voice
    }

    pub(crate) fn get(&self, voice: VoiceHandle) -> Option<&Entry> {
        if !self.handles.is_live(voice) {
            return None;
        }
        self.entries.get(voice.index() as usize)?.as_ref()
    }

    pub(crate) fn get_mut(&mut self, voice: VoiceHandle) -> Option<&mut Entry> {
        if !self.handles.is_live(voice) {
            return None;
        }
        self.entries.get_mut(voice.index() as usize)?.as_mut()
    }

    pub(crate) fn free(&mut self, voice: VoiceHandle) {
        if self.handles.free(voice) {
            self.entries[voice.index() as usize] = None;
        }
    }

    pub(crate) fn is_live(&self, voice: VoiceHandle) -> bool {
        self.handles.is_live(voice)
    }

    pub(crate) fn live_count(&self) -> usize {
        self.handles.live_count()
    }

    /// Every live voice.
    pub(crate) fn live(&self) -> Vec<VoiceHandle> {
        (0..self.entries.len() as u32)
            .filter_map(|i| self.handles.live_at(i))
            .collect()
    }

    /// The instances of a sound event that count for its limit.
    pub(crate) fn instances(&self, event: usize) -> usize {
        self.entries
            .iter()
            .flatten()
            .filter(|e| e.event == Some(event) && !e.stopping)
            .count()
    }

    /// The oldest instance of a sound event that counts for its limit.
    pub(crate) fn oldest(&self, event: usize) -> Option<VoiceHandle> {
        let (index, _) = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| e.as_ref().map(|e| (i, e)))
            .filter(|(_, e)| e.event == Some(event) && !e.stopping)
            .min_by_key(|(_, e)| e.order)?;
        self.handles.live_at(index as u32)
    }

    /// Advances virtual voices by `elapsed` seconds of real time, times their pitch, unless
    /// paused or `held` by the application state, and the others' occlusion values as the
    /// mixer moves them. A virtual one-shot that reaches its end is gone.
    pub(crate) fn advance(&mut self, elapsed: f64, held: bool) {
        let step = (elapsed / f64::from(OCCLUSION_SECONDS)) as f32;
        for index in 0..self.entries.len() {
            let Some(e) = self.entries[index].as_mut() else {
                continue;
            };
            if matches!(e.state, State::Real | State::Waiting) && e.play.is_world_sound() {
                e.occlusion = approach(e.occlusion, e.occluded, step);
            }
            if !matches!(e.state, State::Virtual | State::Leaving) {
                continue;
            }
            if !e.paused && !(held && e.play.held_by_state()) {
                e.time += elapsed * f64::from(e.play.pitch.max(0.0));
            }
            let length = e.sound.seconds();
            if e.play.looping {
                if length > 0.0 {
                    e.time %= length;
                }
            } else if e.state == State::Virtual
                && e.time >= length
                && let Some(voice) = self.handles.live_at(index as u32)
            {
                self.free(voice);
            }
        }
    }

    /// Decides the frame's real and virtual voices, and writes the commands that make it so:
    /// plays of music and beds always; voice-over by the rule of [`Self::schedule_voice_over`];
    /// sound event voices ranked by priority, audible volume, and age, the best 56 audible
    /// ones real and the next 512 virtual, the rest dropped; a streamed one that isn't real is
    /// stopped or dropped instead of made virtual. A voice gets a real one only once the mixer
    /// has one free, and a streamed one only once it is ready; a play that would take the queue past `room` is dropped if new,
    /// and stays virtual if not. Returns the number of new plays dropped for room.
    pub(crate) fn schedule(
        &mut self,
        hearing: &Hearing,
        room: &mut usize,
        out: &mut Vec<Command>,
    ) -> usize {
        self.schedule_voice_over(hearing, room, out);
        let mut occupied = 0;
        self.ranked.clear();
        for index in 0..self.entries.len() {
            let Some(e) = self.entries[index].as_mut() else {
                continue;
            };
            if e.play.class.is_voice_over() {
                continue;
            }
            if e.play.class != VoiceClass::Event {
                if e.state == State::Waiting
                    && e.ready
                    && let Some(voice) = self.handles.live_at(index as u32)
                {
                    *room = room.saturating_sub(1);
                    out.push(play_command(voice, e));
                    e.state = State::Real;
                }
                continue;
            }
            if matches!(e.state, State::Real | State::Leaving) {
                occupied += 1;
            }
            if !e.stopping {
                self.ranked.push(Ranked {
                    index: index as u32,
                    priority: e.play.priority,
                    audible: hearing.audible(e),
                    order: e.order,
                });
            }
        }
        self.ranked.sort_unstable_by(|a, b| {
            b.priority
                .cmp(&a.priority)
                .then(b.audible.total_cmp(&a.audible))
                .then(a.order.cmp(&b.order))
        });

        let mut free = EVENT_VOICES.saturating_sub(occupied);
        let (mut real_left, mut virtual_left) = (EVENT_VOICES, VIRTUAL_VOICES);
        let mut dropped = 0;
        let ranked = std::mem::take(&mut self.ranked);
        for r in &ranked {
            let Some(voice) = self.handles.live_at(r.index) else {
                continue;
            };
            let Some(e) = self.entries[r.index as usize].as_mut() else {
                continue;
            };
            if r.audible > 0.0 && real_left > 0 {
                real_left -= 1;
                if matches!(e.state, State::Waiting | State::Virtual) && e.ready && free > 0 {
                    if *room > 0 {
                        *room -= 1;
                        free -= 1;
                        out.push(play_command(voice, e));
                        e.state = State::Real;
                    } else if e.state == State::Waiting {
                        dropped += 1;
                        self.free(voice);
                    }
                }
            } else if virtual_left > 0 && !e.is_streamed() {
                virtual_left -= 1;
                match e.state {
                    State::Real => {
                        out.push(Command::Stop(voice));
                        e.state = State::Leaving;
                    }
                    State::Waiting => e.state = State::Virtual,
                    State::Leaving | State::Virtual => {}
                }
            } else {
                match e.state {
                    State::Real => {
                        out.push(Command::Stop(voice));
                        e.stopping = true;
                    }
                    State::Leaving => e.stopping = true,
                    State::Waiting | State::Virtual => self.free(voice),
                }
            }
        }
        self.ranked = ranked;
        dropped
    }

    /// Gives voice-over plays the four reserved real voices, oldest play first. With all four
    /// in use, a conversation line stops the bark farthest from the listener, or the oldest
    /// line if there is no bark, and a bark stops the farthest bark if that one is farther
    /// than itself, or is dropped (ENG-AUD, Voice-over). A play waits for the voice it stopped
    /// to fade out, and starts in the frame after.
    fn schedule_voice_over(&mut self, hearing: &Hearing, room: &mut usize, out: &mut Vec<Command>) {
        let (mut occupied, mut freeing, mut claimed) = (0, 0, 0);
        self.waiting.clear();
        for (index, e) in self.entries.iter().enumerate() {
            let Some(e) = e.as_ref().filter(|e| e.play.class.is_voice_over()) else {
                continue;
            };
            match e.state {
                State::Waiting if !e.ready => {}
                State::Waiting => {
                    claimed += usize::from(e.claimed);
                    self.waiting.push((e.order, index as u32));
                }
                State::Real | State::Leaving => {
                    occupied += 1;
                    freeing += usize::from(e.stopping);
                }
                State::Virtual => {}
            }
        }
        self.waiting.sort_unstable();
        let mut free = VOICE_OVER_VOICES.saturating_sub(occupied);
        let mut unclaimed = freeing.saturating_sub(claimed);
        let waiting = std::mem::take(&mut self.waiting);
        for &(_, index) in &waiting {
            let Some(voice) = self.handles.live_at(index) else {
                continue;
            };
            let Some(e) = self.entries[index as usize].as_mut() else {
                continue;
            };
            if free > 0 {
                free -= 1;
                *room = room.saturating_sub(1);
                out.push(play_command(voice, e));
                e.state = State::Real;
                e.claimed = false;
                continue;
            }
            if e.claimed {
                continue;
            }
            if unclaimed > 0 {
                unclaimed -= 1;
                e.claimed = true;
                continue;
            }
            let (class, distance) = (e.play.class, hearing.distance(&e.play));
            match self.voice_over_to_stop(hearing, class, distance) {
                Some(victim) => {
                    out.push(Command::Stop(victim));
                    if let Some(v) = self.get_mut(victim) {
                        v.stopping = true;
                    }
                    if let Some(e) = self.entries[index as usize].as_mut() {
                        e.claimed = true;
                    }
                }
                None if class == VoiceClass::Bark => self.free(voice),
                None => {}
            }
        }
        self.waiting = waiting;
    }

    /// The real voice-over voice a new play of `class` at `distance` stops, if any.
    fn voice_over_to_stop(
        &self,
        hearing: &Hearing,
        class: VoiceClass,
        distance: f32,
    ) -> Option<VoiceHandle> {
        let playing = || {
            self.entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| e.as_ref().map(|e| (i, e)))
                .filter(|(_, e)| {
                    e.play.class.is_voice_over() && e.state == State::Real && !e.stopping
                })
        };
        let farthest_bark = playing()
            .filter(|(_, e)| e.play.class == VoiceClass::Bark)
            .map(|(i, e)| (i, hearing.distance(&e.play)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let index = match (class, farthest_bark) {
            (VoiceClass::Bark, Some((i, farthest))) if farthest > distance => i,
            (VoiceClass::Bark, _) => return None,
            (_, Some((i, _))) => i,
            (_, None) => playing().min_by_key(|(_, e)| e.order)?.0,
        };
        self.handles.live_at(index as u32)
    }
}

/// The command that starts a voice in the mixer where its time and occlusion are.
fn play_command(voice: VoiceHandle, e: &Entry) -> Command {
    Command::Play {
        voice,
        sound: e.sound.clone(),
        play: e.play,
        start: e.time,
        paused: e.paused,
        occlusion: e.occlusion,
        occluded: e.occluded,
    }
}

#[cfg(test)]
mod tests;
