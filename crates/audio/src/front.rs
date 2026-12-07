//! The main thread's half of the audio crate: voice handles, sound events, real and virtual
//! voices, and the command queue's overflow rule (ENG-AUD, Output and mixer; Playback and
//! voices; Sound asset kind).

use mudwright_assets::{AssetId, Assets, KindId};
use mudwright_core::math::Vec3;
use rtrb::{Consumer, Producer, PushError, RingBuffer};

use crate::asset::SOUND_KIND;
use crate::bus::Bus;
use crate::command::{
    AudioMode, Command, EventPlay, Placement, Play, Status, VoiceClass, VoiceHandle, WorldSound,
};
use crate::event::{Events, LimitMode, SoundEvent};
use crate::mixer::{MixConfig, MixTime, Mixer};
use crate::reverb::ReverbPreset;
use crate::sound::SoundSource;
use crate::spatial::Listener;
use crate::stream::Streams;
use crate::voices::{Hearing, State, Voices};

/// Commands the command queue holds.
pub const COMMAND_CAPACITY: usize = 1024;

/// Reports the status queue holds.
pub const STATUS_CAPACITY: usize = 4096;

/// The main thread's half: plays sounds and sound events, controls voices through the
/// command queue, and reads the audio thread's reports.
///
/// Commands wait until [`Audio::flush`], in step 6 of the frame sequence, which decides the
/// frame's real and virtual voices and sends what fits. Streamed sounds play only while
/// [`Audio::stream`] runs before each flush.
pub struct Audio {
    commands: Producer<Command>,
    status: Consumer<Status>,
    voices: Voices,
    events: Events,
    streams: Streams,
    hearing: Hearing,
    mode: AudioMode,
    /// Whether the mode sent at the last flush held world sounds: it applied to the time
    /// since.
    held: bool,
    /// Commands about real voices, the listener, and buses, in the order they were made.
    pending: Vec<Command>,
    /// The flush's plays and stops, kept to reuse its memory.
    outgoing: Vec<Command>,
    /// The mixer's busy time.
    mix_time: MixTime,
}

impl Audio {
    /// Makes the two halves: this one for the main thread, the mixer for the audio thread.
    pub fn open(config: MixConfig) -> (Self, Mixer) {
        let (commands, from_main) = RingBuffer::new(COMMAND_CAPACITY);
        let (to_main, status) = RingBuffer::new(STATUS_CAPACITY);
        let mix_time = MixTime::default();
        let audio = Self {
            commands,
            status,
            voices: Voices::new(),
            events: Events::new(),
            streams: Streams::default(),
            hearing: Hearing::new(config.occlusion),
            mode: AudioMode::default(),
            held: false,
            pending: Vec::new(),
            outgoing: Vec::new(),
            mix_time: mix_time.clone(),
        };
        (audio, Mixer::new(from_main, to_main, mix_time, config))
    }

    /// Plays `sound`. The handle turns invalid if the play is dropped at the flush, or when
    /// the voice ends. A streamed sound starts once the detail part it starts in has loaded.
    pub fn play(&mut self, sound: impl Into<SoundSource>, play: Play) -> VoiceHandle {
        self.add(sound.into(), play, None)
    }

    fn add(&mut self, sound: SoundSource, play: Play, event: Option<usize>) -> VoiceHandle {
        let streamed = match &sound {
            SoundSource::Streamed(id, asset) => Some((*id, asset.clone())),
            SoundSource::Resident(..) => None,
        };
        let voice = self.voices.add(sound, play, event);
        if let Some((id, asset)) = streamed {
            self.streams.add(voice, id, asset);
        }
        voice
    }

    /// Adds a sound event under its entry ID, or replaces the one of that ID.
    pub fn define_event(&mut self, id: impl Into<String>, event: SoundEvent) {
        self.events.define(id.into(), event);
    }

    /// Plays a sound event: at `at` if it is positional and `at` is given, else without a
    /// position. An unknown ID plays nothing and logs one error per ID; a play beyond the
    /// event's instance limit replaces its oldest instance or plays nothing, as the event
    /// says. A handle of a play that plays nothing is invalid.
    pub fn play_event(&mut self, id: &str, at: Option<Vec3>) -> VoiceHandle {
        self.play_event_with(
            id,
            EventPlay {
                at,
                ..EventPlay::default()
            },
        )
    }

    /// Plays a sound event as [`Self::play_event`] does, with `how`'s loop override and
    /// start point.
    pub fn play_event_with(&mut self, id: &str, how: EventPlay) -> VoiceHandle {
        let at = how.at;
        let Some(index) = self.events.find(id) else {
            return self.voices.invalid();
        };
        if let Some(limit) = self.events.get(index).limit {
            while self.voices.instances(index) >= limit.count.max(1) as usize {
                match (limit.mode, self.voices.oldest(index)) {
                    (LimitMode::ReplaceOldest, Some(oldest)) => self.stop(oldest),
                    _ => return self.voices.invalid(),
                }
            }
        }
        let Some(draw) = self.events.draw(index) else {
            return self.voices.invalid();
        };
        let event = self.events.get(index);
        let placement = match (event.spatial, at) {
            (Some(distances), Some(at)) => Placement::At(at, distances),
            _ => Placement::Flat,
        };
        let play = Play {
            class: VoiceClass::Event,
            bus: event.bus,
            volume: draw.volume,
            pitch: draw.pitch,
            looping: how.looping.unwrap_or(event.looping),
            placement,
            priority: event.priority,
        };
        let seconds = draw.sound.seconds();
        let voice = self.add(draw.sound, play, Some(index));
        let start = how.random_start.then(|| self.events.unit() * seconds);
        if let Some(e) = self.voices.get_mut(voice) {
            e.owner = how.owner;
            if let Some(start) = start {
                e.time = start;
            }
        }
        voice
    }

    /// The sound event of this entry ID, if one is defined. Unlike a play, an unknown ID logs
    /// nothing.
    pub fn event(&self, id: &str) -> Option<&SoundEvent> {
        self.events.lookup(id)
    }

    /// A number in `[0, 1)` from the audio random source, which is separate from the
    /// simulation's, for what the world layer varies at random, such as a sound emitter's
    /// intervals (ENG-AUD, Naming sounds; Ambience).
    pub fn random(&mut self) -> f64 {
        self.events.unit()
    }

    /// Stops a voice, fading it out over the ramp time if it is real.
    pub fn stop(&mut self, voice: VoiceHandle) {
        let Some(e) = self.voices.get_mut(voice) else {
            return;
        };
        match e.state {
            State::Real => {
                if !e.stopping {
                    e.stopping = true;
                    self.pending.push(Command::Stop(voice));
                }
            }
            State::Leaving => e.stopping = true,
            State::Waiting | State::Virtual => self.voices.free(voice),
        }
    }

    /// Pauses or resumes a voice; it resumes where it stopped.
    pub fn set_paused(&mut self, voice: VoiceHandle, paused: bool) {
        if let Some(e) = self.voices.get_mut(voice) {
            e.paused = paused;
            self.control(Command::Pause(voice, paused));
        }
    }

    /// Sets a voice's linear gain.
    pub fn set_volume(&mut self, voice: VoiceHandle, volume: f32) {
        if let Some(e) = self.voices.get_mut(voice) {
            e.play.volume = volume;
            self.control(Command::Volume(voice, volume));
        }
    }

    /// Moves a positional voice.
    pub fn set_position(&mut self, voice: VoiceHandle, to: Vec3) {
        if let Some(e) = self.voices.get_mut(voice)
            && let Placement::At(at, _) = &mut e.play.placement
        {
            *at = to;
            self.control(Command::Move(voice, to));
        }
    }

    /// Says whether geometry lies between a voice and the listener, as a ray from the world
    /// layer found: its occlusion value moves toward 1 or 0 over 0.2 s, or, for a voice that
    /// hasn't started yet, starts there. Only world sounds are occluded: positional voices
    /// other than conversation lines (ENG-AUD, Spatial sound).
    pub fn set_occluded(&mut self, voice: VoiceHandle, occluded: bool) {
        let Some(e) = self.voices.get_mut(voice) else {
            return;
        };
        if e.state == State::Waiting {
            e.occlusion = if occluded { 1.0 } else { 0.0 };
        }
        if e.occluded != occluded {
            e.occluded = occluded;
            self.control(Command::Occlude(voice, occluded));
        }
    }

    /// Sets the entity a voice plays from, by the bits of its handle, whose colliders the
    /// world layer leaves out of the voice's occlusion ray, as [`EventPlay::owner`] does for a
    /// sound event.
    pub fn set_owner(&mut self, voice: VoiceHandle, owner: Option<u64>) {
        if let Some(e) = self.voices.get_mut(voice) {
            e.owner = owner;
        }
    }

    /// The world sounds the world layer casts occlusion rays for: positional voices other
    /// than conversation lines that are real or about to start, and not stopping.
    pub fn world_sounds(&self) -> impl Iterator<Item = WorldSound> + '_ {
        self.voices.live().into_iter().filter_map(|voice| {
            let e = self.voices.get(voice)?;
            let Placement::At(at, _) = e.play.placement else {
                return None;
            };
            (e.play.is_world_sound()
                && matches!(e.state, State::Real | State::Waiting)
                && !e.stopping)
                .then_some(WorldSound {
                    voice,
                    at,
                    owner: e.owner,
                })
        })
    }

    /// A voice's occlusion value, from 0, clear, to 1, fully occluded, as the main thread
    /// last knew it.
    pub fn occlusion(&self, voice: VoiceHandle) -> Option<f32> {
        self.voices.get(voice).map(|e| e.occlusion)
    }

    /// Sets the listener's reverb preset, its wet level scaled by `wet_scale`; the old
    /// preset fades into the new one (ENG-AUD, Reverb).
    pub fn set_reverb(&mut self, preset: ReverbPreset, wet_scale: f32) {
        self.pending.push(Command::Reverb(preset, wet_scale));
    }

    /// Where the listener is, as last set.
    pub fn listener(&self) -> Listener {
        self.hearing.listener
    }

    /// Moves the listener.
    pub fn set_listener(&mut self, listener: Listener) {
        self.hearing.listener = listener;
        self.pending.push(Command::Listener(listener));
    }

    /// Sets a bus's player volume, a linear gain.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.hearing.buses[bus.index()] = volume;
        self.pending.push(Command::BusVolume(Some(bus), volume));
    }

    /// Sets the master bus's player volume, a linear gain.
    pub fn set_master_volume(&mut self, volume: f32) {
        self.hearing.master = volume;
        self.pending.push(Command::BusVolume(None, volume));
    }

    /// Sets what the application state and window focus let play (ENG-AUD, Application
    /// states). Muting and the music gain ramp over 50 ms; voices that the mode holds keep
    /// their place, virtual ones too, and resume there.
    pub fn set_mode(&mut self, mode: AudioMode) {
        if mode != self.mode {
            self.mode = mode;
            self.pending.push(Command::Mode(mode));
        }
    }

    /// What plays now, as last set.
    pub fn mode(&self) -> AudioMode {
        self.mode
    }

    /// Stops every voice, as loading a save or restoring a snapshot does (ENG-AUD, Saves and
    /// edit mode): real ones fade out over the ramp time, the others are gone at once.
    pub fn stop_all(&mut self) {
        for voice in self.voices.live() {
            self.stop(voice);
        }
    }

    /// Whether the voice is playing, real or virtual, or waiting to.
    pub fn is_live(&self, voice: VoiceHandle) -> bool {
        self.voices.is_live(voice)
    }

    /// Whether the voice is real: sent to the mixer, neither virtual nor waiting.
    pub fn is_real(&self, voice: VoiceHandle) -> bool {
        self.voices
            .get(voice)
            .is_some_and(|e| e.state == State::Real)
    }

    /// Where the voice is in its sound, in seconds: as last reported while real, advanced by
    /// real time while virtual.
    pub fn position(&self, voice: VoiceHandle) -> Option<f64> {
        self.voices.get(voice).map(|e| e.time)
    }

    /// The sound a voice plays.
    #[cfg(test)]
    pub(crate) fn sound_of(&self, voice: VoiceHandle) -> Option<&SoundSource> {
        self.voices.get(voice).map(|e| &e.sound)
    }

    /// The number of live voices, real and virtual.
    pub fn live_voices(&self) -> usize {
        self.voices.live_count()
    }

    /// The time the mixer has spent mixing since the last call: the audio thread's busy
    /// time, which bounds the CPU time it spends mixing (ENG-AUD-040). Divided by the real
    /// time between two calls, it is the audio thread's load.
    pub fn take_mix_time(&mut self) -> std::time::Duration {
        self.mix_time.take()
    }

    /// Takes the sound assets a hot reload swapped (ENG-ASSET, Asset hot reload) into the
    /// sound events that play them, in step 6 before [`Self::flush`]: the next play uses the
    /// new data, and voices already playing finish with the old (ENG-AUD, Hot reload and
    /// failures). Returns the swapped assets.
    pub fn reload(&mut self, assets: &mut Assets) -> Vec<AssetId> {
        let swapped = assets.take_reloaded(&[KindId::of(SOUND_KIND)]);
        for &id in &swapped {
            if let Some(source) = SoundSource::of_asset(assets, id) {
                self.events.swap(&source);
            }
        }
        swapped
    }

    /// Loads the detail parts streamed voices play, in step 6 before [`Self::flush`]: each
    /// holds its next 2.5 s, asked for on an urgent wish list, and a waiting one starts once
    /// the part it starts in is held (ENG-AUD, Sound asset kind).
    pub fn stream(&mut self, assets: &mut Assets) {
        self.poll();
        self.streams.update(&mut self.voices, assets);
    }

    /// Sends the frame's commands, `elapsed` seconds of real time after the last flush.
    ///
    /// It advances virtual voices by `elapsed`, then decides which sound event voices are
    /// real (ENG-AUD, Playback and voices). Plays of music, beds, and voice-over are always
    /// sent; sound event plays are sent by rank while the queue is under three quarters full,
    /// and new ones beyond that are dropped with one warning. Then come the other commands in
    /// the order they were made, and the blocks of streamed voices, which the last quarter is
    /// kept for.
    pub fn flush(&mut self, elapsed: f64) {
        self.poll();
        self.voices.advance(elapsed, self.held);
        self.held = self.mode.hold_world;
        let used = COMMAND_CAPACITY - self.commands.slots();
        let mut room = (COMMAND_CAPACITY * 3 / 4).saturating_sub(used);
        let mut outgoing = std::mem::take(&mut self.outgoing);
        let dropped = self
            .voices
            .schedule(&self.hearing, &mut room, &mut outgoing);
        for command in outgoing.drain(..) {
            self.send(command);
        }
        self.outgoing = outgoing;
        if dropped > 0 {
            log::warn!(
                "{dropped} sound plays dropped: the audio command queue is three quarters full"
            );
        }
        let mut pending = std::mem::take(&mut self.pending);
        for command in pending.drain(..) {
            let real = |v| self.voices.get(v).is_some_and(|e| e.state == State::Real);
            if command.voice().is_none_or(real) {
                self.send(command);
            }
        }
        self.pending = pending;
        let mut outgoing = std::mem::take(&mut self.outgoing);
        self.streams.sync(&self.voices, &mut outgoing);
        for command in outgoing.drain(..) {
            self.send(command);
        }
        self.outgoing = outgoing;
    }

    /// Reads the audio thread's reports: positions, and ended voices and blocks let go of,
    /// whose sound buffers are freed here. A voice that left the mixer to become virtual stays
    /// live.
    pub fn poll(&mut self) {
        while let Ok(status) = self.status.pop() {
            match status {
                Status::Position { voice, seconds } => {
                    if let Some(e) = self.voices.get_mut(voice)
                        && e.state == State::Real
                    {
                        e.time = seconds;
                    }
                }
                Status::Ended { voice, sound } => {
                    drop(sound);
                    match self.voices.get_mut(voice) {
                        Some(e) if e.state == State::Leaving && !e.stopping => {
                            e.state = State::Virtual;
                        }
                        _ => self.voices.free(voice),
                    }
                }
                Status::Released(block) => drop(block),
            }
        }
    }

    /// Queues a command about a real voice; the voice table already holds its effect for the
    /// others.
    fn control(&mut self, command: Command) {
        let real = command
            .voice()
            .and_then(|v| self.voices.get(v))
            .is_some_and(|e| e.state == State::Real);
        if real {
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
mod reload_tests;
#[cfg(test)]
mod tests;
