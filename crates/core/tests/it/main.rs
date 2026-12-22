//! The integration tests of the core crate, in one binary: each binary links the whole engine below
//! it, and nextest runs every test in a process of its own anyway.

mod crash;
mod crash_helper;
mod jobs;
mod logging;
mod profiler;
mod timers;
