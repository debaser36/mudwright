//! The audio crate (ENG-AUD): sound events, voices and their handles, real and virtual
//! voices, the voice-over voices of lines and barks, spatial sound with occlusion and the
//! shared reverb, the fixed buses with player volumes and ducking, and the mixer that the
//! audio thread runs. It is a layer 2 subsystem: it knows sounds, voices, buses, and a
//! listener, but not entities, and doesn't depend on the ECS (ENG-ARCH, Crate layering). The
//! world layer casts the occlusion rays and picks the reverb preset. The main thread's
//! [`Audio`] and the audio thread's [`Mixer`] talk only through lock-free queues (ENG-ARCH,
//! Threading). It mixes in its own code (ADR-0028). The sound asset kind cooks WAV, FLAC, and
//! Ogg Vorbis sources to resident PCM or streamed Vorbis, and streamed voices load their detail
//! parts while they play. It registers an importer, so `unwrap` and `expect` are denied outside
//! tests (ENG-ARCH-043).

#![forbid(clippy::unwrap_used, clippy::expect_used)]

mod asset;
mod bus;
mod command;
mod event;
mod front;
mod layout;
mod mixer;
mod reverb;
mod sound;
mod spatial;
mod stream;
mod voices;

#[cfg(test)]
mod testing;

pub use asset::{
    FORM_SETTING, RESIDENT_THRESHOLD, SOUND_COOK_VERSION, SOUND_KIND, STREAM_PART_SECONDS,
    SoundAsset, SoundForm, StreamPart, sound_kind,
};
pub use bus::{Bus, Ducking};
pub use command::{
    AudioMode, EventPlay, Placement, Play, VoiceClass, VoiceHandle, VoiceTag, WorldSound,
};
pub use event::{EventSound, Limit, LimitMode, SoundEvent, Vary};
pub use front::{Audio, COMMAND_CAPACITY, STATUS_CAPACITY};
pub use layout::{CENTER, ChannelLayout, FRONT_LEFT, FRONT_RIGHT, LFE, MAX_CHANNELS};
pub use mixer::{MixConfig, Mixer, REAL_VOICES};
pub use reverb::ReverbPreset;
pub use sound::{Sound, SoundData, SoundSource};
pub use spatial::{Distances, Listener, Occlusion};
pub use voices::{EVENT_VOICES, VIRTUAL_VOICES};
