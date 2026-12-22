---
paths:
  - "crates/**"
  - "games/**"
  - "Cargo.toml"
---

# Rust rules

Specs say what the engine does; these rules say how its code is written. Where a spec or ADR decides something, it wins.

## Structure

- One crate per subsystem in `crates/<name>`, package `mudwright-<name>`; the facade is `mudwright`. Every crate declares `[package.metadata.mudwright]`: `layer = N` for an engine crate (ENG-ARCH, Crate layering), `kind = "game"` for a crate in `games/`, `kind = "tool"` for a workspace tool in `tools/` (such as `tools/archcheck`). Engine crates depend only on lower layers.
- `lib.rs` starts with a crate doc comment naming the spec ID, and re-exports the public API, so `just api <crate>` shows it.
- Every crate has `[lints] workspace = true`. Crates that ENG-ARCH-043 names also put `#![forbid(clippy::unwrap_used, clippy::expect_used)]` in `lib.rs`: `forbid`, so no `allow` can undo it. Test code may unwrap (`clippy.toml`).

## Dependencies

- Declare every dependency once in the root `[workspace.dependencies]`, third-party ones with an exact version (`"=1.2.3"`), and use it as `name.workspace = true`.
- A pure-Rust crate under MIT, Apache-2.0, BSD, ISC, Zlib, a Unicode license, or MPL-2.0 (used unmodified, ADR-0037), with a release in the last two years, may be added without asking. Prefer the standard library or an existing dependency for small things. Each new third-party crate gets a `dep` line in `impl/veto.md`.
- After adding, updating, or removing a dependency, run `just notices`; the gate fails while THIRD-PARTY-NOTICES.txt is out of date, and `deny.toml` fails it for a license not on its list.
- Crates that build native code come only from ADRs and are wrapped once (ENG-ARCH-012).

## Code

- `unsafe` only in crates that wrap native code or OS APIs, and every `unsafe` block has a `// SAFETY:` comment.
- Errors and panics follow ENG-ARCH (Error handling and panics) and ENG-CORE (Errors). Never `unwrap` data from content, saves, or files.
- Entities refer to each other by entity ID or handle, never by Rust reference (ADR-0001).
- Engine crates hold nothing specific to one game: no game names, types, features, or `cfg` flags (ENG-GOAL-001).
- `pub` items get a one-line doc comment; write more only where the name and the spec don't make the behavior clear. Reference requirement IDs instead of restating them.
- No doctests: mark code blocks in doc comments as `text`. The gate doesn't run doctests.

## Tests

- Put a tag comment directly above every test that checks a requirement: `// req: ENG-CORE-003`, with several IDs comma-separated. `just trace` counts these tags; a requirement without a tagged test is not covered.
- A test checks what the requirement's Accept observes, with the Accept's numbers. Scale down only what the Accept leaves open. If part of an Accept can't run yet, test the rest and add an `impl/deferred.toml` entry that names the missing part.
- Unit tests live in the module (`#[cfg(test)] mod tests`); behavior across crates goes in a crate's `tests/it/`, a module of its one integration test binary (another binary only for a global allocator), compile-fail tests of every engine crate go in `tools/compile-fail`, and behavior the Accept places in the test game goes in `games/testgame`.
- Tests are deterministic: seeded randomness, no sleeps to wait for other threads, and wall-clock assertions only where the Accept measures time, then with its bound.
- Tests that need a display, a GPU, or an audio device are marked `#[ignore = "device: <what>"]`. `just test-devices` runs them on a simulated GPU and displays (`tools/devices.sh`: Mesa's lavapipe, Xvfb for X11, a headless Weston for Wayland); `/milestone-close` runs them for every milestone. Lavapipe is slow, so device tests check behavior, never timing.
- Code for one OS sits behind `#[cfg(windows)]` or `#[cfg(unix)]`, and so do its tests; they are tagged like any other and run in CI at milestone close. Development runs on aarch64, so never rely on x86-only behavior without a test that runs in CI.
- Behavior that needs real hardware (a GPU and its driver, a gamepad, an audio device, a monitor) gets a `hardware` deferral naming the check to run, after testing what the simulated devices allow.
- Render tests request the reference GPU's limits and features (ENG-GOAL, the GTX 1650), not the device's, so a test fails here wherever the reference card would. They run with the Vulkan validation layers on, and image comparisons allow a small per-pixel tolerance.

## Dev shell

New tools and native libraries go into `flake.nix`. A running session doesn't see them: run commands through `nix develop -c <command>` until the next session.
