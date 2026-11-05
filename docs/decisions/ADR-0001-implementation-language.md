---
id: ADR-0001
title: Use Rust as the engine implementation language
status: accepted
summary: Mudwright, and the game code built on it, are written in Rust on the stable toolchain.
depends: [ENG-GOAL]
---

# ADR-0001: Use Rust as the engine implementation language

## Context

ENG-GOAL leaves the implementation language to this ADR. The forces it sets:

- Ranked quality attributes: simplicity first (one part-time developer understands, changes, and debugs any part after weeks away), then authoring productivity, robustness (bad content or mods never crash the engine), and performance only up to the budgets.
- Linux and Windows on 64-bit x86, with a GTX 1650-class GPU.
- World streaming with background loading, so the engine is multithreaded from the start.
- Data content as text with hot reload, versioned saves with migration, an edit mode that can be excluded at compile time, glTF import, physics for character movement, audio, and text shaping for Latin, Cyrillic, and Greek.
- Hot reloading engine or game code is a non-goal, so language support for it does not count.

The engine author has written substantial code in C++, Rust, and C-family languages (C, Zig, or Odin), and is open to learning a language if it pays off. Game code is written in the engine's language. Whether logic inside content gets an embedded scripting language is decided with the architecture, not here.

Facts below are as of 2026-10-30. Sources:

- Rust: [releases](https://blog.rust-lang.org/releases/), [2026 build-time goals](https://goals.rust-lang.org/2026/roadmap-fast-builds.html), [crates.io](https://crates.io/) versions of wgpu, ash, gltf, sdl3, cosmic-text, and rapier3d, [rolt](https://docs.rs/rolt), [cargo-xwin](https://github.com/rust-cross/cargo-xwin), [Leaving Rust gamedev](https://loglog.games/blog/leaving-rust-gamedev/) (2024).
- C++: [C++26 trip report](https://herbsutter.com/2026/03/29/c26-is-done-trip-report-march-2026-iso-c-standards-meeting-london-croydon-uk/), [GCC 16 changes](https://gcc.gnu.org/gcc-16/changes.html), [Jolt releases](https://github.com/jrouwe/JoltPhysics/releases), [SDL releases](https://github.com/libsdl-org/SDL/releases), [RAD Debugger](https://github.com/EpicGamesExt/raddebugger).
- Odin: [releases](https://github.com/odin-lang/Odin/releases), [FAQ](https://odin-lang.org/docs/faq/), [overview](https://odin-lang.org/docs/overview/), [vendor packages](https://pkg.odin-lang.org/vendor/), [showcase](https://odin-lang.org/showcase/).
- Zig: [downloads](https://ziglang.org/download/), [0.16.0 release notes](https://ziglang.org/download/0.16.0/release-notes.html), [0.17.0 release notes](https://ziglang.org/download/0.17.0/release-notes.html), [zig-gamedev](https://github.com/zig-gamedev).
- All: [Dear ImGui bindings](https://github.com/ocornut/imgui/wiki/Bindings).

## Options

### Rust

- Pros: The language has been stable since 1.0 (2015), and crate versions change only when the project upgrades them. Safe Rust is memory-safe: a bug ends in a panic instead of corrupted memory, which serves robustness. The compiler enforces ownership and exhaustive matching, so a change made after weeks away that breaks an invariant fails to compile instead of failing at run time. serde fits data content as text and versioned saves. Cargo features can exclude the editor at compile time. Native libraries exist for most needs: wgpu or ash for graphics, a glTF crate, egui, rapier3d for physics, cosmic-text for shaping. The author already knows it.
- Cons: Slowest builds of the four. Incremental builds take seconds on a small project, and Windows runs 3–5× slower than Linux. Graph-shaped code (scene graphs, back-references) fights the borrow checker, and working around it with `RefCell` turns compile errors into run-time panics. Jolt is reachable only through an immature wrapper. Some crates break often across major versions (wgpu is at 30). Calls into C libraries are `unsafe`, and a panic must not unwind across that boundary.

### C++20, restricted subset

- Pros: Stable ISO standard. Every needed library is native, with no binding layer: Jolt, Dear ImGui, SDL3, FreeType, HarfBuzz, miniaudio. The best debugger support on both platforms. The author already knows it.
- Cons: No memory safety by default. Hardened standard libraries and sanitizers reduce the risk but don't remove it. Staying simple depends on keeping to a subset by discipline, which the compiler doesn't enforce. CMake and dependency management are ongoing overhead for one person.

### Odin

- Pros: The smallest, most explicit language of the four, which suits simplicity. Compilation speed is a design goal. Bounds checks are on by default. Bundled vendor packages cover Vulkan, D3D12, SDL3, miniaudio, cgltf, stb, and OpenType shaping. Shipped commercial software exists (JangaFX tools).
- Cons: Pre-1.0, with no roadmap. The language is called done, but the core library still breaks: `core:os` was rewritten in 2026. Few maintainers and a small community. Dear ImGui and Jolt come through community bindings, and the Jolt binding lists Windows as a TODO. No TOML parser in the core library.

### Zig

- Pros: Fast compilation, first-class C interop, and built-in cross-compilation to Windows. zig-gamedev wraps Jolt, Dear ImGui, miniaudio, and SDL.
- Cons: Pre-1.0, and both 0.16 and 0.17 made large breaking changes, some of which change behavior without a compile error. Incremental compilation is off by default and has known miscompilations. Windows is a Tier 2 target. Libraries pin specific Zig versions. This churn conflicts directly with resuming work after weeks away.

## Decision

Mudwright uses Rust on the stable toolchain. Game code built on the engine is written in Rust too.

The deciding reason: Rust is the only candidate that is both stable and memory-safe. The checks that come with memory safety mean the compiler holds the engine's invariants across long breaks, which serves simplicity (rank 1) and robustness (rank 3) at once. C++ is a close second for its native library access, but its safety and its subset both depend on discipline. Odin and Zig lose on pre-1.0 churn.

## Consequences

- Easier: memory-safe code by default, refactoring after a break, serializing content and saves with serde, and excluding the editor through cargo features (ENG-GOAL-017). Cargo replaces a hand-maintained build system.
- Harder: build times, especially on Windows. The architecture doc has to keep incremental builds fast, for example by splitting the engine into crates.
- Harder: graph-shaped data. ENG-ARCH therefore prefers handles and indices over long-lived references (Data model), and avoids async (Threading).
- Required: calls into C and C++ libraries stay behind small safe wrappers, and the architecture doc chooses a panic strategy (unwind or abort) that never unwinds across a foreign-function boundary.
- Required: crate versions are pinned in `Cargo.lock` and upgraded deliberately, one major version at a time.
- Required: the Rust toolchain is added to `flake.nix`, pinned to a specific stable version. How Windows builds are produced (native or cross-compiled) is decided in the platform spec.
- Follow-up ADRs, with the architecture doc or the subsystem specs: graphics API (wgpu, or Vulkan through ash), physics library (rapier3d, or Jolt through a wrapper), tools UI (egui, or Dear ImGui through bindings), the text format for data content, whether logic inside content uses an embedded scripting language, and whether to use an existing ECS library or write one.
