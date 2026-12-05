//! The audio crate (ENG-AUD): sound events, voices and their handles, real and virtual
//! voices, the voice-over voices of lines and barks, spatial sound with occlusion and the
//! shared reverb, the fixed buses with player volumes and ducking, and the mixer that the
//! audio thread runs. It is a layer 2 subsystem: it knows sounds, voices, buses, and a
//! listener, but not entities, and doesn't depend on the ECS (ENG-ARCH, Crate layering). The
//! world layer casts the occlusion rays and picks the reverb preset. The main thread's
//! [`Audio`] and the audio thread's [`Mixer`] talk only through lock-free queues (ENG-ARCH,
//! Threading). It mixes in its own code (ADR-0028).

mod bus;
mod command;
mod event;
mod front;
mod layout;
mod mixer;
mod reverb;
mod sound;
mod spatial;
mod voices;

#[cfg(test)]
mod testing;

pub use bus::{Bus, Ducking};
pub use command::{Placement, Play, VoiceClass, VoiceHandle, VoiceTag};
pub use event::{EventSound, Limit, LimitMode, SoundEvent, Vary};
pub use front::{Audio, COMMAND_CAPACITY, STATUS_CAPACITY};
pub use layout::{CENTER, ChannelLayout, FRONT_LEFT, FRONT_RIGHT, LFE, MAX_CHANNELS};
pub use mixer::{MixConfig, Mixer, REAL_VOICES};
pub use reverb::ReverbPreset;
pub use sound::{Sound, SoundData};
pub use spatial::{Distances, Listener, Occlusion};
pub use voices::{EVENT_VOICES, VIRTUAL_VOICES};
