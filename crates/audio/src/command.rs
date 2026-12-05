//! What the main thread and the audio thread send each other (ENG-AUD, Output and mixer).

use mudwright_core::Handle;
use mudwright_core::math::Vec3;

use crate::bus::Bus;
use crate::sound::Sound;
use crate::spatial::{Distances, Listener};
use crate::voices::EVENT_VOICES;

/// Tag type of voice handles.
#[derive(Debug)]
pub enum VoiceTag {}

/// A playing voice. A handle of a dropped or ended play is invalid, and every operation on
/// it does nothing.
pub type VoiceHandle = Handle<VoiceTag>;

/// Which real voices a play may use: sound events compete for most of them, and music,
/// ambience beds, and voice-over have reserved ones (ENG-AUD, Playback and voices).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VoiceClass {
    /// A sound event.
    Event,
    /// A music track.
    Music,
    /// An ambience bed.
    Bed,
    /// A voice-over clip: a conversation line or a bark. Ducks music and ambience while
    /// audible.
    VoiceOver,
}

impl VoiceClass {
    /// The real voices of this class, as a range of mixer slots.
    pub(crate) const fn slots(self) -> std::ops::Range<usize> {
        match self {
            Self::Event => 0..EVENT_VOICES,
            Self::Music => EVENT_VOICES..EVENT_VOICES + 2,
            Self::Bed => EVENT_VOICES + 2..EVENT_VOICES + 4,
            Self::VoiceOver => EVENT_VOICES + 4..EVENT_VOICES + 8,
        }
    }
}

/// Where a voice plays from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// No position: front left and right, for UI sounds, music, and the like.
    Flat,
    /// At a world position, with attenuation and panning.
    At(Vec3, Distances),
}

/// How to play a sound.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Play {
    /// Which real voices it may use.
    pub class: VoiceClass,
    /// The bus it plays on.
    pub bus: Bus,
    /// Linear gain.
    pub volume: f32,
    /// Playback speed: 2 is an octave up.
    pub pitch: f32,
    /// Whether it loops until stopped.
    pub looping: bool,
    /// Where it plays from.
    pub placement: Placement,
    /// Rank against other sound event plays, higher wins; 0 to 255.
    pub priority: u8,
}

impl Default for Play {
    fn default() -> Self {
        Self {
            class: VoiceClass::Event,
            bus: Bus::Effects,
            volume: 1.0,
            pitch: 1.0,
            looping: false,
            placement: Placement::Flat,
            priority: 128,
        }
    }
}

/// A command for the audio thread.
#[derive(Debug)]
pub(crate) enum Command {
    /// Starts a voice `start` seconds into its sound, paused or not.
    Play {
        voice: VoiceHandle,
        sound: Sound,
        play: Play,
        start: f64,
        paused: bool,
    },
    Stop(VoiceHandle),
    Pause(VoiceHandle, bool),
    Volume(VoiceHandle, f32),
    Move(VoiceHandle, Vec3),
    Listener(Listener),
    /// `None` is the master bus.
    BusVolume(Option<Bus>, f32),
}

impl Command {
    /// The voice the command is about, if any.
    pub(crate) fn voice(&self) -> Option<VoiceHandle> {
        match self {
            Self::Play { voice, .. }
            | Self::Stop(voice)
            | Self::Pause(voice, _)
            | Self::Volume(voice, _)
            | Self::Move(voice, _) => Some(*voice),
            Self::Listener(_) | Self::BusVolume(..) => None,
        }
    }
}

/// A report from the audio thread.
#[derive(Debug)]
pub(crate) enum Status {
    /// Where a voice is in its sound, in seconds.
    Position { voice: VoiceHandle, seconds: f64 },
    /// The voice ended, was stopped, or never got a real voice, and the audio thread released
    /// its sound buffer, which this report carries back.
    Ended { voice: VoiceHandle, sound: Sound },
}
