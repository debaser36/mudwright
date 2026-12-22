//! The integration tests of the ECS crate, in one binary: each binary links the whole engine below
//! it, and nextest runs every test in a process of its own anyway.

mod detection;
mod events;
mod hierarchy;
mod order;
