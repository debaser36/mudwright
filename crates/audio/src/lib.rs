//! The audio crate (ENG-AUD): voices and their handles, spatial sound, the fixed buses with
//! player volumes and ducking, and the mixer that the audio thread runs. It is a layer 2
//! subsystem: it knows sounds, voices, buses, and a listener, but not entities, and doesn't
//! depend on the ECS (ENG-ARCH, Crate layering). The main thread's [`Audio`] and the audio
//! thread's [`Mixer`] talk only through lock-free queues (ENG-ARCH, Threading). It mixes in
//! its own code (ADR-0028).

mod bus;
mod command;
mod front;
mod layout;
mod mixer;
mod sound;
mod spatial;

#[cfg(test)]
mod testing;

pub use bus::{Bus, Ducking};
pub use command::{Placement, Play, VoiceClass, VoiceHandle, VoiceTag};
pub use front::{Audio, COMMAND_CAPACITY, STATUS_CAPACITY};
pub use layout::{CENTER, ChannelLayout, FRONT_LEFT, FRONT_RIGHT, LFE, MAX_CHANNELS};
pub use mixer::{MixConfig, Mixer, REAL_VOICES};
pub use sound::{Sound, SoundData};
pub use spatial::{Distances, Listener};
