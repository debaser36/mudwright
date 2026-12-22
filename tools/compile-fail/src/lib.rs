//! The engine crates' compile-fail tests: `tests/compile_fail.rs`, with their cases in
//! `tests/ui`. trybuild builds the dependencies of every crate that uses it once more, in a
//! directory of its own, so the tests share one crate.
