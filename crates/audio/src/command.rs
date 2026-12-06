//! What the main thread and the audio thread send each other (ENG-AUD, Output and mixer).

use std::sync::Arc;

use mudwright_core::Handle;
use mudwright_core::math::Vec3;

use crate::bus::Bus;
use crate::reverb::ReverbPreset;
use crate::sound::SoundSource;
use crate::spatial::{Distances, Listener};
use crate::stream::Block;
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
    /// A conversation line's voice clip: never occluded, no reverb send, and half the
    /// normal panning (ENG-AUD, Voice-over). It always gets a voice-over voice.
    Line,
    /// A bark's voice clip: positional like any world sound. Beyond the four voice-over
    /// voices, it replaces the farthest bark if that one is farther, or is dropped.
    Bark,
}

/// The real voices reserved for voice-over, lines and barks together.
pub(crate) const VOICE_OVER_VOICES: usize = 4;

impl VoiceClass {
    /// The real voices of this class, as a range of mixer slots.
    pub(crate) const fn slots(self) -> std::ops::Range<usize> {
        match self {
            Self::Event => 0..EVENT_VOICES,
            Self::Music => EVENT_VOICES..EVENT_VOICES + 2,
            Self::Bed => EVENT_VOICES + 2..EVENT_VOICES + 4,
            Self::Line | Self::Bark => EVENT_VOICES + 4..EVENT_VOICES + 4 + VOICE_OVER_VOICES,
        }
    }

    /// Whether it is voice-over, which ducks music and ambience while audible.
    pub(crate) const fn is_voice_over(self) -> bool {
        matches!(self, Self::Line | Self::Bark)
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

impl Play {
    /// Whether occlusion applies and it sends to the reverb: a positional voice that isn't a
    /// conversation line (ENG-AUD, Spatial sound; Voice-over).
    pub(crate) fn is_world_sound(&self) -> bool {
        matches!(self.placement, Placement::At(..)) && self.class != VoiceClass::Line
    }

    /// Whether Paused and Hold pause it: a sound event off the UI bus, or a bark. Music,
    /// ambience beds, and UI sounds play on, and a conversation line follows its line, which
    /// the dialogue runtime pauses and resumes (ENG-AUD, Application states).
    pub(crate) fn held_by_state(&self) -> bool {
        match self.class {
            VoiceClass::Event => self.bus != Bus::Ui,
            VoiceClass::Bark => true,
            VoiceClass::Music | VoiceClass::Bed | VoiceClass::Line => false,
        }
    }
}

/// What the application state and window focus let play (ENG-AUD, Application states). The
/// facade sets it each frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioMode {
    /// Whether world sounds and voice-over are paused, as in Paused and Hold: they resume
    /// where they stopped. Which voices that is: sound events off the UI bus, and barks.
    pub hold_world: bool,
    /// A linear gain on the music bus, under the player's volume: lowered in Paused by a game
    /// setting, and 0 in Edit while the editor's music toggle is off.
    pub music: f32,
    /// Whether all output is silent, as while the window has no focus.
    pub muted: bool,
}

impl Default for AudioMode {
    /// Everything plays, as in Play.
    fn default() -> Self {
        Self {
            hold_world: false,
            music: 1.0,
            muted: false,
        }
    }
}

/// How [`crate::Audio::play_event_with`] plays a sound event, beyond the event's own fields.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EventPlay {
    /// Where it plays, if the event is positional; without it, it plays without a position.
    pub at: Option<Vec3>,
    /// Overrides the event's `loop` field, as a sound emitter's mode does.
    pub looping: Option<bool>,
    /// Starts at a random point of the picked sound instead of its beginning, as a looping
    /// sound emitter does (ENG-AUD, Ambience).
    pub random_start: bool,
    /// The entity it plays from, by the bits of its handle: the world layer leaves its
    /// colliders out of the voice's occlusion ray (ENG-AUD, Spatial sound).
    pub owner: Option<u64>,
}

/// A world sound as the world layer's occlusion rays see it ([`crate::Audio::world_sounds`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldSound {
    /// The voice.
    pub voice: VoiceHandle,
    /// Where it plays.
    pub at: Vec3,
    /// The entity it plays from, by the bits of its handle.
    pub owner: Option<u64>,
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
    /// Starts a voice `start` seconds into its sound, paused or not, at an occlusion value
    /// that moves toward 1 if `occluded`, else toward 0.
    Play {
        voice: VoiceHandle,
        sound: SoundSource,
        play: Play,
        start: f64,
        paused: bool,
        occlusion: f32,
        occluded: bool,
    },
    Stop(VoiceHandle),
    Pause(VoiceHandle, bool),
    Volume(VoiceHandle, f32),
    Move(VoiceHandle, Vec3),
    /// Whether geometry lies between the voice and the listener.
    Occlude(VoiceHandle, bool),
    Listener(Listener),
    /// The listener's reverb preset, and a linear scale of its wet level.
    Reverb(ReverbPreset, f32),
    /// `None` is the master bus.
    BusVolume(Option<Bus>, f32),
    /// What the application state and window focus let play.
    Mode(AudioMode),
    /// A decoded block of a streamed voice's sound, for it to hold until told to let go.
    Block(VoiceHandle, Arc<Block>),
    /// Hands back the streamed voice's block that starts at this frame.
    Unblock(VoiceHandle, u64),
    /// The streamed voice ends at this frame, which a failed detail part makes the end of
    /// its last good block, even if it loops.
    End(VoiceHandle, u64),
}

impl Command {
    /// The voice the command is about, if any.
    pub(crate) fn voice(&self) -> Option<VoiceHandle> {
        match self {
            Self::Play { voice, .. }
            | Self::Stop(voice)
            | Self::Pause(voice, _)
            | Self::Volume(voice, _)
            | Self::Move(voice, _)
            | Self::Occlude(voice, _)
            | Self::Block(voice, _)
            | Self::Unblock(voice, _)
            | Self::End(voice, _) => Some(*voice),
            Self::Listener(_) | Self::Reverb(..) | Self::BusVolume(..) | Self::Mode(_) => None,
        }
    }
}

/// A report from the audio thread.
#[derive(Debug)]
pub(crate) enum Status {
    /// Where a voice is in its sound, in seconds.
    Position { voice: VoiceHandle, seconds: f64 },
    /// The voice ended, was stopped, or never got a real voice, and the audio thread released
    /// its sound, which this report carries back after the blocks it held.
    Ended {
        voice: VoiceHandle,
        sound: SoundSource,
    },
    /// A block of a streamed voice that the audio thread let go of.
    Released(Arc<Block>),
}
