//! The integration tests of the audio crate, in one binary: each binary links the whole engine below
//! it, and nextest runs every test in a process of its own anyway. `audio_thread` stays a binary of its own, for its counting
//! allocator.

mod mix_load;
mod output;
