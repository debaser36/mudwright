//! The integration tests of the editor crate, in one binary: each binary links the whole engine below
//! it, and nextest runs every test in a process of its own anyway.

mod commits;
mod inspector;
mod patches;
mod renames;
mod scatter;
mod views;
mod workspace;
