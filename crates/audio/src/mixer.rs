//! The mixer the audio thread runs (ENG-AUD, Output and mixer).
//!
//! Each call of [`Mixer::mix`] takes the waiting commands, renders every real voice into its
//! bus, occluding and sending world sounds to the reverb, sums the buses with their volumes and
//! ducking into the output, adds the reverb, and posts positions and ended voices. It allocates nothing, takes no lock, and never waits: every buffer it needs
//! is made when it is created, and the queues are lock-free (ENG-AUD-003). It also counts the
//! time its calls take, which the main thread reads as the audio thread's load (ENG-AUD,
//! Budget).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use mudwright_platform::audio::{AudioSource, OutputFormat};
use rtrb::{Consumer, Producer, PushError};

use crate::bus::{Bus, Duck, Ducking};
use crate::command::{Command, Placement, Play, Status, VoiceClass, VoiceHandle};
use crate::front::{COMMAND_CAPACITY, STATUS_CAPACITY};
use crate::layout::{ChannelLayout, FRONT_LEFT, FRONT_RIGHT, Gains, MAX_CHANNELS};
use crate::reverb::Reverb;
use crate::sound::SoundSource;
use crate::spatial::{Listener, OCCLUSION_SECONDS, Occlusion, approach};
use crate::stream::{Block, RING};

/// The number of voices the mixer renders: 56 for sound events, and 8 reserved for music,
/// ambience beds, and voice-over (ENG-AUD, Playback and voices).
pub const REAL_VOICES: usize = 64;

/// Frames rendered at a time; a longer call renders several blocks.
const BLOCK: usize = 512;

/// The most reports that must not be lost one call's voices can make: each voice's end, and
/// each of its blocks handed back.
const ENDING: usize = REAL_VOICES * (RING + 1);

/// Starts, stops, and volume changes ramp over this long, so they never click.
const RAMP_SECONDS: f32 = 0.005;

/// Muting, and the music gain of the application state, ramp over this long: a mute reaches
/// silence well within 100 ms of its command (ENG-AUD-022).
const MODE_SECONDS: f32 = 0.05;

/// What the mixer outputs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixConfig {
    /// The device's sample rate in Hz.
    pub rate: u32,
    /// The channel layout to pan into.
    pub layout: ChannelLayout,
    /// How voice-over ducks music and ambience.
    pub ducking: Ducking,
    /// What full occlusion does to a world sound.
    pub occlusion: Occlusion,
}

impl Default for MixConfig {
    fn default() -> Self {
        Self {
            rate: 48_000,
            layout: ChannelLayout::Stereo,
            ducking: Ducking::default(),
            occlusion: Occlusion::default(),
        }
    }
}

/// Gains that move linearly to their target over the ramp time.
#[derive(Clone, Copy, Debug)]
struct Ramp<const N: usize> {
    current: [f32; N],
    target: [f32; N],
    step: [f32; N],
    left: u32,
}

impl<const N: usize> Ramp<N> {
    const fn at(value: [f32; N]) -> Self {
        Self {
            current: value,
            target: value,
            step: [0.0; N],
            left: 0,
        }
    }

    fn set(&mut self, target: [f32; N], frames: u32) {
        if target != self.target {
            self.target = target;
            self.left = frames;
            for ((step, target), current) in self.step.iter_mut().zip(target).zip(self.current) {
                *step = (target - current) / frames as f32;
            }
        }
    }

    fn advance(&mut self) {
        if self.left > 0 {
            self.left -= 1;
            if self.left == 0 {
                self.current = self.target;
            } else {
                for (current, step) in self.current.iter_mut().zip(self.step) {
                    *current += step;
                }
            }
        }
    }

    fn silent(&self) -> bool {
        self.left == 0 && self.current.iter().all(|&g| g == 0.0)
    }
}

/// One real voice slot.
#[derive(Debug)]
struct Voice {
    id: Option<VoiceHandle>,
    sound: Option<SoundSource>,
    /// A streamed sound's decoded blocks, in no order.
    blocks: [Option<Arc<Block>>; RING],
    /// The block it last read from.
    at: usize,
    /// Its length in frames: its sound's, or less once a detail part failed.
    end: u64,
    play: Play,
    /// Where it is in its sound, in source frames.
    position: f64,
    paused: bool,
    stopping: bool,
    gains: Ramp<MAX_CHANNELS>,
    /// The gain of its reverb send.
    send: Ramp<1>,
    /// From 0, clear, to 1, fully occluded; it moves toward `occluded` over 0.2 s.
    occlusion: f32,
    occluded: bool,
    /// The occlusion low-pass filter's state.
    lowpass: f32,
}

impl Voice {
    const fn free() -> Self {
        Self {
            id: None,
            sound: None,
            blocks: [const { None }; RING],
            at: 0,
            end: 0,
            play: Play {
                class: VoiceClass::Event,
                bus: Bus::Effects,
                volume: 0.0,
                pitch: 1.0,
                looping: false,
                placement: Placement::Flat,
                priority: 0,
            },
            position: 0.0,
            paused: false,
            stopping: false,
            gains: Ramp::at([0.0; MAX_CHANNELS]),
            send: Ramp::at([0.0]),
            occlusion: 0.0,
            occluded: false,
            lowpass: 0.0,
        }
    }

    /// The frame at `index` as left and right. A streamed sound reads it from the block that
    /// holds it, and a frame whose block hasn't arrived is silence: playback keeps its time.
    fn frame(&mut self, index: u64) -> (f32, f32) {
        if let Some(SoundSource::Resident(sound, _)) = &self.sound {
            return sound.frame(index as usize);
        }
        let holds = |b: &Option<Arc<Block>>| b.as_ref().is_some_and(|b| b.contains(index));
        if !holds(&self.blocks[self.at]) {
            match self.blocks.iter().position(holds) {
                Some(at) => self.at = at,
                None => return (0.0, 0.0),
            }
        }
        self.blocks[self.at]
            .as_ref()
            .map_or((0.0, 0.0), |b| b.pcm.frame((index - b.first) as usize))
    }

    /// Takes its blocks out, to hand back.
    fn take_blocks(&mut self) -> [Option<Arc<Block>>; RING] {
        std::mem::replace(&mut self.blocks, [const { None }; RING])
    }
}

/// How world sounds are occluded at the output's rate.
#[derive(Clone, Copy, Debug)]
struct Filter {
    /// The one-pole low-pass coefficient.
    lowpass: f32,
    /// How far an occlusion value moves per frame.
    step: f32,
}

impl Filter {
    fn new(config: &MixConfig) -> Self {
        Self {
            lowpass: config.occlusion.lowpass(config.rate),
            step: 1.0 / (OCCLUSION_SECONDS * config.rate.max(1) as f32),
        }
    }
}

/// The time the mixer has spent in its calls, which the main thread takes: the audio
/// thread's busy time, an upper bound of the CPU time it spends mixing (ENG-AUD, Budget).
/// Shared through an atomic, so neither side waits.
#[derive(Debug, Clone, Default)]
pub(crate) struct MixTime(Arc<AtomicU64>);

impl MixTime {
    fn add(&self, time: Duration) {
        let nanos = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX);
        self.0.fetch_add(nanos, Ordering::Relaxed);
    }

    /// The time counted since the last take.
    pub(crate) fn take(&self) -> Duration {
        Duration::from_nanos(self.0.swap(0, Ordering::Relaxed))
    }
}

/// The audio thread's half: mixes voices into the output. Made by [`crate::Audio::open`].
pub struct Mixer {
    commands: Consumer<Command>,
    status: Producer<Status>,
    time: MixTime,
    config: MixConfig,
    ramp_frames: u32,
    listener: Listener,
    voices: Vec<Voice>,
    buses: [Ramp<1>; Bus::COUNT],
    master: Ramp<1>,
    /// Whether world sounds and voice-over are paused by the application state.
    held: bool,
    /// The focus mute's gain on the master bus.
    mute: Ramp<1>,
    /// The application state's gain on the music bus.
    music: Ramp<1>,
    mode_frames: u32,
    duck: Duck,
    filter: Filter,
    reverb: Reverb,
    /// One block per bus, interleaved like the output.
    scratch: Vec<f32>,
    /// One mono block per bus: what its world sounds send to the reverb.
    sends: Vec<f32>,
    /// Ended and released reports the status queue had no room for, posted again on the next
    /// call.
    backlog: Vec<Status>,
}

impl Mixer {
    pub(crate) fn new(
        commands: Consumer<Command>,
        status: Producer<Status>,
        time: MixTime,
        config: MixConfig,
    ) -> Self {
        Self {
            commands,
            status,
            time,
            config,
            ramp_frames: ramp_frames(config.rate),
            listener: Listener::default(),
            voices: (0..REAL_VOICES).map(|_| Voice::free()).collect(),
            buses: [Ramp::at([1.0]); Bus::COUNT],
            master: Ramp::at([1.0]),
            held: false,
            mute: Ramp::at([1.0]),
            music: Ramp::at([1.0]),
            mode_frames: mode_frames(config.rate),
            duck: Duck::new(),
            filter: Filter::new(&config),
            reverb: Reverb::new(config.rate),
            scratch: vec![0.0; Bus::COUNT * BLOCK * MAX_CHANNELS],
            sends: vec![0.0; Bus::COUNT * BLOCK],
            backlog: Vec::with_capacity(COMMAND_CAPACITY + ENDING),
        }
    }

    /// The output's configuration.
    pub fn config(&self) -> MixConfig {
        self.config
    }

    /// Fills `out`, interleaved in the layout's channel order, with the next frames of the mix.
    pub fn mix(&mut self, out: &mut [f32]) {
        let start = Instant::now();
        self.post_backlog();
        self.take_commands();
        let channels = self.config.layout.channels();
        for block in out.chunks_mut(BLOCK * channels) {
            let frames = block.len() / channels;
            let (whole, rest) = block.split_at_mut(frames * channels);
            self.render(whole, frames);
            rest.fill(0.0);
        }
        self.post_positions();
        self.time.add(start.elapsed());
    }

    /// Takes a new output format: the device's rate, and the layout for its channels. Each
    /// voice fades in again over the ramp time, panned for the new layout.
    fn reformat(&mut self, rate: u32, layout: ChannelLayout) {
        if layout != self.config.layout {
            for v in &mut self.voices {
                v.gains = Ramp::at([0.0; MAX_CHANNELS]);
            }
        }
        self.config.rate = rate.max(1);
        self.config.layout = layout;
        self.ramp_frames = ramp_frames(self.config.rate);
        self.mode_frames = mode_frames(self.config.rate);
        self.filter = Filter::new(&self.config);
        self.reverb.reformat(self.config.rate);
    }

    /// The number of voices playing, paused ones included.
    pub fn playing(&self) -> usize {
        self.voices.iter().filter(|v| v.id.is_some()).count()
    }

    fn take_commands(&mut self) {
        // Keep room in the backlog for every voice ending in this call, and its blocks.
        while self.backlog.len() + ENDING < self.backlog.capacity() {
            let Ok(command) = self.commands.pop() else {
                break;
            };
            self.apply(command);
        }
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::Play {
                voice,
                sound,
                play,
                start,
                paused,
                occlusion,
                occluded,
            } => {
                if let Some(v) = self.start(voice, sound, play, start, paused) {
                    v.occlusion = occlusion.clamp(0.0, 1.0);
                    v.occluded = occluded;
                }
            }
            Command::Stop(voice) => {
                if let Some(v) = self.find(voice) {
                    v.stopping = true;
                }
            }
            Command::Pause(voice, paused) => {
                if let Some(v) = self.find(voice) {
                    v.paused = paused;
                }
            }
            Command::Volume(voice, volume) => {
                if let Some(v) = self.find(voice) {
                    v.play.volume = volume;
                }
            }
            Command::Move(voice, to) => {
                if let Some(v) = self.find(voice)
                    && let Placement::At(at, _) = &mut v.play.placement
                {
                    *at = to;
                }
            }
            Command::Occlude(voice, occluded) => {
                if let Some(v) = self.find(voice) {
                    v.occluded = occluded;
                }
            }
            Command::Block(voice, block) => {
                let slot = self
                    .find(voice)
                    .and_then(|v| v.blocks.iter_mut().find(|b| b.is_none()));
                match slot {
                    Some(slot) => *slot = Some(block),
                    None => self.release(Status::Released(block)),
                }
            }
            Command::Unblock(voice, first) => {
                let block = self.find(voice).and_then(|v| {
                    v.blocks
                        .iter_mut()
                        .find(|b| b.as_ref().is_some_and(|b| b.first == first))
                        .and_then(Option::take)
                });
                if let Some(block) = block {
                    self.release(Status::Released(block));
                }
            }
            Command::End(voice, end) => {
                if let Some(v) = self.find(voice) {
                    v.end = v.end.min(end);
                    v.play.looping = false;
                }
            }
            Command::Listener(listener) => self.listener = listener,
            Command::Reverb(preset, scale) => self.reverb.set(preset, scale),
            Command::BusVolume(bus, volume) => {
                let ramp = match bus {
                    Some(bus) => &mut self.buses[bus.index()],
                    None => &mut self.master,
                };
                ramp.set([volume], self.ramp_frames);
            }
            Command::Mode(mode) => {
                self.held = mode.hold_world;
                let mute = if mode.muted { 0.0 } else { 1.0 };
                self.mute.set([mute], self.mode_frames);
                self.music.set([mode.music.max(0.0)], self.mode_frames);
            }
        }
    }

    fn find(&mut self, voice: VoiceHandle) -> Option<&mut Voice> {
        self.voices.iter_mut().find(|v| v.id == Some(voice))
    }

    /// Starts a play `start` seconds into its sound, in a free slot of its class, and returns
    /// the slot; with none, with an empty sound, or with a one-shot started past its end, it
    /// ends at once.
    fn start(
        &mut self,
        voice: VoiceHandle,
        sound: SoundSource,
        play: Play,
        start: f64,
        paused: bool,
    ) -> Option<&mut Voice> {
        let end = sound.frames();
        let len = end as f64;
        let mut position = start.max(0.0) * f64::from(sound.rate());
        if play.looping && len > 0.0 {
            position %= len;
        }
        let free = play
            .class
            .slots()
            .find(|&slot| self.voices[slot].id.is_none());
        match free {
            Some(slot) if position < len => {
                let v = &mut self.voices[slot];
                *v = Voice {
                    id: Some(voice),
                    sound: Some(sound),
                    end,
                    play,
                    position,
                    paused,
                    ..Voice::free()
                };
                Some(v)
            }
            _ => {
                self.release(Status::Ended { voice, sound });
                None
            }
        }
    }

    /// Posts a report that must not be lost, keeping it for the next call if the queue is full.
    fn release(&mut self, status: Status) {
        if let Err(PushError::Full(status)) = self.status.push(status) {
            debug_assert!(self.backlog.len() < self.backlog.capacity());
            self.backlog.push(status);
        }
    }

    fn post_backlog(&mut self) {
        while let Some(status) = self.backlog.pop() {
            if let Err(PushError::Full(status)) = self.status.push(status) {
                self.backlog.push(status);
                break;
            }
        }
    }

    /// Posts each voice's position while the status queue is under three quarters full, so
    /// ended reports always have room.
    fn post_positions(&mut self) {
        for v in &self.voices {
            if self.status.slots() * 4 <= STATUS_CAPACITY {
                break;
            }
            if let (Some(voice), Some(sound)) = (v.id, &v.sound) {
                let seconds = v.position / f64::from(sound.rate());
                let _ = self.status.push(Status::Position { voice, seconds });
            }
        }
    }

    /// Whether a voice is paused: by its own command, or by the application state.
    fn paused(&self, v: &Voice) -> bool {
        v.paused || (self.held && v.play.held_by_state())
    }

    /// The gains a voice moves toward, its reverb send, and whether it is audible for ducking:
    /// playing, unpaused, and within its maximum distance (ENG-AUD, Mixer and buses). A world
    /// sound is quieter by its occlusion and sends its gain to the reverb; a conversation line
    /// is panned by half its angle (ENG-AUD, Voice-over).
    fn target(&self, v: &Voice, stereo: bool) -> (Gains, f32, bool) {
        if self.paused(v) || v.stopping {
            return ([0.0; MAX_CHANNELS], 0.0, false);
        }
        let volume = v.play.volume;
        let layout = self.config.layout;
        match v.play.placement {
            Placement::Flat if stereo => {
                let mut gains = [0.0; MAX_CHANNELS];
                gains[FRONT_LEFT] = volume;
                gains[FRONT_RIGHT] = volume;
                (gains, 0.0, true)
            }
            Placement::Flat => (layout.flat().map(|g| g * volume), 0.0, true),
            Placement::At(at, distances) => {
                let mut gain = volume * distances.attenuation(self.listener.position.distance(at));
                let mut azimuth = self.listener.azimuth(at);
                let send = if v.play.is_world_sound() {
                    gain *= self.config.occlusion.gain(v.occlusion);
                    gain
                } else {
                    azimuth *= 0.5;
                    0.0
                };
                let pan = layout.pan(azimuth);
                (pan.map(|g| g * gain), send, gain > 0.0)
            }
        }
    }

    fn render(&mut self, out: &mut [f32], frames: usize) {
        let channels = self.config.layout.channels();
        let size = frames * channels;
        let stride = BLOCK * MAX_CHANNELS;
        for bus in 0..Bus::COUNT {
            self.scratch[bus * stride..bus * stride + size].fill(0.0);
            self.sends[bus * BLOCK..bus * BLOCK + frames].fill(0.0);
        }
        self.reverb.prepare(frames);
        let mut ducking = false;
        let device_rate = f64::from(self.config.rate);
        for slot in 0..REAL_VOICES {
            let Some(sound) = self.voices[slot].sound.as_ref() else {
                continue;
            };
            let stereo =
                sound.channels() == 2 && self.voices[slot].play.placement == Placement::Flat;
            let step = f64::from(sound.rate()) / device_rate
                * f64::from(self.voices[slot].play.pitch.max(0.0));
            let (target, send, audible) = self.target(&self.voices[slot], stereo);
            let paused = self.paused(&self.voices[slot]);
            ducking |= audible && self.voices[slot].play.class.is_voice_over();
            let v = &mut self.voices[slot];
            v.gains.set(target, self.ramp_frames);
            v.send.set([send], self.ramp_frames);
            let bus = v.play.bus.index();
            let buf = &mut self.scratch[bus * stride..bus * stride + size];
            let sends = &mut self.sends[bus * BLOCK..bus * BLOCK + frames];
            let world = v.play.is_world_sound().then_some((sends, self.filter));
            if render_voice(v, buf, world, channels, step, stereo, paused) {
                let voice = v.id.take();
                let sound = v.sound.take();
                let blocks = v.take_blocks();
                *v = Voice::free();
                for block in blocks.into_iter().flatten() {
                    self.release(Status::Released(block));
                }
                if let (Some(voice), Some(sound)) = (voice, sound) {
                    self.release(Status::Ended { voice, sound });
                }
            }
        }
        let rate = self.config.rate as f32;
        let layout = self.config.layout;
        let (lefts, rights) = (layout.left_channels(), layout.right_channels());
        let spread = (lefts.len() as f32).sqrt().recip();
        for f in 0..frames {
            self.master.advance();
            self.mute.advance();
            self.music.advance();
            let master = self.master.current[0] * self.mute.current[0];
            let duck = self.duck.step(&self.config.ducking, ducking, rate);
            let frame = &mut out[f * channels..(f + 1) * channels];
            frame.fill(0.0);
            let mut wet = 0.0;
            for bus in Bus::ALL {
                let ramp = &mut self.buses[bus.index()];
                ramp.advance();
                let mut gain = ramp.current[0];
                if bus.ducked() {
                    gain *= duck;
                }
                if bus == Bus::Music {
                    gain *= self.music.current[0];
                }
                wet += self.sends[bus.index() * BLOCK + f] * gain;
                let gain = gain * master;
                let at = bus.index() * stride + f * channels;
                for (o, s) in frame.iter_mut().zip(&self.scratch[at..at + channels]) {
                    *o += s * gain;
                }
            }
            let (l, r) = self.reverb.process(wet);
            let (l, r) = (l * master * spread, r * master * spread);
            for (&left, &right) in lefts.iter().zip(rights) {
                frame[left] += l;
                frame[right] += r;
            }
        }
    }
}

/// The output's SDL wrapper calls the mixer on the audio thread: it mixes at the device's
/// rate into stereo, 5.1, or 7.1, and adapts when the device changes (ENG-AUD, Output
/// devices).
impl AudioSource for Mixer {
    fn format(&self, device: OutputFormat) -> OutputFormat {
        let layout = ChannelLayout::for_device(usize::from(device.channels));
        OutputFormat {
            rate: device.rate,
            channels: layout.channels() as u16,
        }
    }

    fn fill(&mut self, format: OutputFormat, out: &mut [f32]) {
        let layout = ChannelLayout::for_device(usize::from(format.channels));
        if format.rate != self.config.rate || layout != self.config.layout {
            self.reformat(format.rate, layout);
        }
        self.mix(out);
    }
}

fn ramp_frames(rate: u32) -> u32 {
    (rate as f32 * RAMP_SECONDS).round().max(1.0) as u32
}

fn mode_frames(rate: u32) -> u32 {
    (rate as f32 * MODE_SECONDS).round().max(1.0) as u32
}

/// Renders `frames` of one voice into `buf`, adding to it. A world sound also gets its
/// occlusion filter, and adds its reverb send to `world`'s sends. A paused voice keeps its
/// place once its ramp reaches silence. Returns whether the voice ended: a one-shot past its
/// end, or a stopped voice whose ramp reached silence.
fn render_voice(
    v: &mut Voice,
    buf: &mut [f32],
    mut world: Option<(&mut [f32], Filter)>,
    channels: usize,
    step: f64,
    stereo: bool,
    paused: bool,
) -> bool {
    let Some(sound) = v.sound.as_ref() else {
        return true;
    };
    let mono = sound.channels() == 1;
    let len = v.end;
    for (f, frame) in buf.chunks_exact_mut(channels).enumerate() {
        if v.gains.silent() && v.send.silent() && (v.stopping || paused) {
            return v.stopping;
        }
        let i = v.position as u64;
        let frac = (v.position - i as f64) as f32;
        let next = if i + 1 < len || !v.play.looping {
            i + 1
        } else {
            0
        };
        let (l0, r0) = v.frame(i);
        let (l1, r1) = v.frame(next);
        let l = l0 + (l1 - l0) * frac;
        let r = r0 + (r1 - r0) * frac;
        v.gains.advance();
        v.send.advance();
        let g = &v.gains.current;
        if stereo {
            frame[FRONT_LEFT] += l * g[FRONT_LEFT];
            frame[FRONT_RIGHT] += r * g[FRONT_RIGHT];
        } else {
            let mut m = if mono { l } else { 0.5 * (l + r) };
            if let Some((sends, filter)) = &mut world {
                // Occluded, it blends into the low-passed signal.
                v.lowpass += filter.lowpass * (m - v.lowpass);
                v.occlusion = approach(v.occlusion, v.occluded, filter.step);
                m += v.occlusion * (v.lowpass - m);
                sends[f] += m * v.send.current[0];
            }
            for (o, g) in frame.iter_mut().zip(g) {
                *o += m * g;
            }
        }
        v.position += step;
        if v.position >= len as f64 {
            if !v.play.looping {
                return true;
            }
            v.position %= len as f64;
        }
    }
    v.stopping && v.gains.silent()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod spatial_tests;

#[cfg(test)]
mod state_tests;
