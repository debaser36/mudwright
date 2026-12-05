//! The main thread's half of the audio crate: voice handles, and the command queue's
//! overflow rule (ENG-AUD, Output and mixer).

use std::cmp::Reverse;

use mudwright_core::HandleAllocator;
use mudwright_core::math::Vec3;
use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::bus::Bus;
use crate::command::{Command, Play, Status, VoiceClass, VoiceHandle, VoiceTag};
use crate::mixer::{MixConfig, Mixer};
use crate::sound::Sound;
use crate::spatial::Listener;

/// Commands the command queue holds.
pub const COMMAND_CAPACITY: usize = 1024;

/// Reports the status queue holds.
pub const STATUS_CAPACITY: usize = 4096;

/// A play waiting for [`Audio::flush`].
#[derive(Debug)]
struct Pending {
    voice: VoiceHandle,
    sound: Sound,
    play: Play,
}

/// The main thread's half: plays sounds and controls voices through the command queue, and
/// reads the audio thread's reports.
///
/// Commands wait until [`Audio::flush`], in step 6 of the frame sequence, which ranks the
/// frame's sound event plays and sends what fits.
pub struct Audio {
    commands: Producer<Command>,
    status: Consumer<Status>,
    voices: HandleAllocator<VoiceTag>,
    /// Each voice's last reported position in seconds, by handle index.
    positions: Vec<f64>,
    plays: Vec<Pending>,
    pending: Vec<Command>,
}

impl Audio {
    /// Makes the two halves: this one for the main thread, the mixer for the audio thread.
    pub fn open(config: MixConfig) -> (Self, Mixer) {
        let (commands, from_main) = RingBuffer::new(COMMAND_CAPACITY);
        let (to_main, status) = RingBuffer::new(STATUS_CAPACITY);
        let audio = Self {
            commands,
            status,
            voices: HandleAllocator::new(),
            positions: Vec::new(),
            plays: Vec::new(),
            pending: Vec::new(),
        };
        (audio, Mixer::new(from_main, to_main, config))
    }

    /// Plays `sound`. The handle turns invalid if the play is dropped at the flush, or when
    /// the voice ends.
    pub fn play(&mut self, sound: Sound, play: Play) -> VoiceHandle {
        let voice = self.voices.allocate();
        let index = voice.index() as usize;
        if self.positions.len() <= index {
            self.positions.resize(index + 1, 0.0);
        }
        self.positions[index] = 0.0;
        self.plays.push(Pending { voice, sound, play });
        voice
    }

    /// Stops a voice, fading it out over the ramp time.
    pub fn stop(&mut self, voice: VoiceHandle) {
        self.control(Command::Stop(voice));
    }

    /// Pauses or resumes a voice; it resumes where it stopped.
    pub fn set_paused(&mut self, voice: VoiceHandle, paused: bool) {
        self.control(Command::Pause(voice, paused));
    }

    /// Sets a voice's linear gain.
    pub fn set_volume(&mut self, voice: VoiceHandle, volume: f32) {
        self.control(Command::Volume(voice, volume));
    }

    /// Moves a positional voice.
    pub fn set_position(&mut self, voice: VoiceHandle, at: Vec3) {
        self.control(Command::Move(voice, at));
    }

    /// Moves the listener.
    pub fn set_listener(&mut self, listener: Listener) {
        self.pending.push(Command::Listener(listener));
    }

    /// Sets a bus's player volume, a linear gain.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.pending.push(Command::BusVolume(Some(bus), volume));
    }

    /// Sets the master bus's player volume, a linear gain.
    pub fn set_master_volume(&mut self, volume: f32) {
        self.pending.push(Command::BusVolume(None, volume));
    }

    /// Whether the voice is waiting to play or playing.
    pub fn is_live(&self, voice: VoiceHandle) -> bool {
        self.voices.is_live(voice)
    }

    /// The voice's last reported position in its sound, in seconds.
    pub fn position(&self, voice: VoiceHandle) -> Option<f64> {
        self.is_live(voice)
            .then(|| self.positions[voice.index() as usize])
    }

    /// The number of live voices.
    pub fn live_voices(&self) -> usize {
        self.voices.live_count()
    }

    /// Sends the frame's commands: plays of music, beds, and voice-over always, then sound
    /// event plays by priority while the queue is under three quarters full, dropping the rest
    /// with one warning, then the other commands in the order they were made, which the last
    /// quarter is kept for.
    pub fn flush(&mut self) {
        self.poll();
        let used = COMMAND_CAPACITY - self.commands.slots();
        let mut room = (COMMAND_CAPACITY * 3 / 4).saturating_sub(used);
        let mut plays = std::mem::take(&mut self.plays);
        plays.sort_by_key(|p| (p.play.class == VoiceClass::Event, Reverse(p.play.priority)));
        let mut dropped = 0;
        for Pending { voice, sound, play } in plays.drain(..) {
            if play.class == VoiceClass::Event && room == 0 {
                self.voices.free(voice);
                dropped += 1;
                continue;
            }
            room = room.saturating_sub(1);
            self.send(Command::Play { voice, sound, play });
        }
        self.plays = plays;
        if dropped > 0 {
            log::warn!(
                "{dropped} sound plays dropped: the audio command queue is three quarters full"
            );
        }
        let mut pending = std::mem::take(&mut self.pending);
        for command in pending.drain(..) {
            if command.voice().is_none_or(|v| self.voices.is_live(v)) {
                self.send(command);
            }
        }
        self.pending = pending;
    }

    /// Reads the audio thread's reports: positions, and ended voices, whose sound buffers are
    /// freed here.
    pub fn poll(&mut self) {
        while let Ok(status) = self.status.pop() {
            match status {
                Status::Position { voice, seconds } => {
                    if self.voices.is_live(voice) {
                        self.positions[voice.index() as usize] = seconds;
                    }
                }
                Status::Ended { voice, sound } => {
                    self.voices.free(voice);
                    drop(sound);
                }
            }
        }
    }

    /// Queues a command about a voice; one about an invalid handle does nothing.
    fn control(&mut self, command: Command) {
        if command.voice().is_some_and(|v| self.voices.is_live(v)) {
            self.pending.push(command);
        }
    }

    /// Filling the whole queue is a bug (ENG-AUD, Output and mixer).
    fn send(&mut self, command: Command) {
        if let Err(PushError::Full(command)) = self.commands.push(command) {
            if cfg!(debug_assertions) {
                panic!("the audio command queue is full");
            }
            log::error!("the audio command queue is full; a command was lost");
            if let Command::Play { voice, .. } = command {
                self.voices.free(voice);
            }
        }
    }
}

#[cfg(test)]
mod tests;
