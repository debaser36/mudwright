//! The main thread's table of voices: which sound event voices are real and which virtual,
//! and where each voice is in its sound (ENG-AUD, Playback and voices).

use std::sync::Arc;

use mudwright_core::HandleAllocator;

use crate::bus::Bus;
use crate::command::{Command, Placement, Play, VoiceClass, VoiceHandle, VoiceTag};
use crate::sound::Sound;
use crate::spatial::Listener;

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
    pub(crate) sound: Sound,
    pub(crate) play: Play,
    pub(crate) state: State,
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
}

/// The listener and bus volumes, which decide audible volume.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Hearing {
    pub(crate) listener: Listener,
    pub(crate) buses: [f32; Bus::COUNT],
    pub(crate) master: f32,
}

impl Hearing {
    pub(crate) fn new() -> Self {
        Self {
            listener: Listener::default(),
            buses: [1.0; Bus::COUNT],
            master: 1.0,
        }
    }

    /// A voice's gain after its volume, attenuation, and bus volumes; occlusion isn't in
    /// yet. A voice beyond its maximum distance has none.
    fn audible(&self, play: &Play) -> f32 {
        let gain = play.volume * self.buses[play.bus.index()] * self.master;
        match play.placement {
            Placement::Flat => gain,
            Placement::At(at, distances) => {
                gain * distances.attenuation(self.listener.position.distance(at))
            }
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
}

impl Voices {
    pub(crate) fn new() -> Self {
        Self {
            handles: HandleAllocator::new(),
            entries: Vec::new(),
            next_order: 0,
            ranked: Vec::new(),
        }
    }

    pub(crate) fn add(&mut self, sound: Sound, play: Play, event: Option<usize>) -> VoiceHandle {
        let voice = self.handles.allocate();
        let index = voice.index() as usize;
        if self.entries.len() <= index {
            self.entries.resize_with(index + 1, || None);
        }
        self.entries[index] = Some(Entry {
            sound,
            play,
            state: State::Waiting,
            time: 0.0,
            paused: false,
            stopping: false,
            order: self.next_order,
            event,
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

    /// Advances virtual voices by `elapsed` seconds of real time, times their pitch. A virtual
    /// one-shot that reaches its end is gone.
    pub(crate) fn advance(&mut self, elapsed: f64) {
        for index in 0..self.entries.len() {
            let Some(e) = self.entries[index].as_mut() else {
                continue;
            };
            if !matches!(e.state, State::Virtual | State::Leaving) {
                continue;
            }
            if !e.paused {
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
    /// plays of music, beds, and voice-over always; sound event voices ranked by priority,
    /// audible volume, and age, the best 56 audible ones real and the next 512 virtual, the
    /// rest dropped. A voice gets a real one only once the mixer has one free; a play that
    /// would take the queue past `room` is dropped if new, and stays virtual if not. Returns
    /// the number of new plays dropped for room.
    pub(crate) fn schedule(
        &mut self,
        hearing: &Hearing,
        room: &mut usize,
        out: &mut Vec<Command>,
    ) -> usize {
        let mut occupied = 0;
        self.ranked.clear();
        for index in 0..self.entries.len() {
            let Some(e) = self.entries[index].as_mut() else {
                continue;
            };
            if e.play.class != VoiceClass::Event {
                if e.state == State::Waiting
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
                    audible: hearing.audible(&e.play),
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
                if matches!(e.state, State::Waiting | State::Virtual) && free > 0 {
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
            } else if virtual_left > 0 {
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
}

/// The command that starts a voice in the mixer where its time is.
fn play_command(voice: VoiceHandle, e: &Entry) -> Command {
    Command::Play {
        voice,
        sound: Arc::clone(&e.sound),
        play: e.play,
        start: e.time,
        paused: e.paused,
    }
}

#[cfg(test)]
mod tests;
