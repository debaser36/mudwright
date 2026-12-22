//! The integration tests of the engine facade, in one binary: each binary links the whole engine below
//! it, and nextest runs every test in a process of its own anyway. `fuzz` and `mod_texture_limit`
//! stay binaries of their own, for their counting allocators.

mod cook_limits;
mod corrupt_assets;
mod error_badge;
mod extract;
mod mod_assets;
mod profiler;
mod screens;
mod settings;
