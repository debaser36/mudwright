//! The integration tests of the test game, in one binary: each binary links the whole engine below
//! it, and nextest runs every test in a process of its own anyway.

mod close;
mod content;
mod cook;
mod crash_notice;
mod cutscene;
mod devices;
mod dialogue;
mod folders;
mod graphics;
mod interact;
mod localization;
mod mods;
mod movement;
mod network;
mod overrides;
mod performance;
mod play_input;
mod process;
mod resources;
mod runs;
mod settings;
mod text_field;
mod window_mode;
