---
id: ADR-0019
title: Use rapier3d for physics, pinned and hidden behind the physics crate's API
status: accepted
summary: The physics crate builds on rapier3d at a pinned version, upgraded only on purpose, and no rapier or parry type appears in its public API; no Jolt, PhysX, Avian, or own solver.
depends: [ENG-GOAL, ENG-ARCH, ADR-0001, ADR-0004, ADR-0010]
---

# ADR-0019: Use rapier3d for physics, pinned and hidden behind the physics crate's API

## Context

ADR-0001 left the physics library open between rapier3d and Jolt. The physics and movement spec (ENG-PHYS) needs static, kinematic, and dynamic bodies, with dynamic bodies only for loose objects (ragdolls kept possible). It also needs a kinematic character controller with walking, running, jumping, falling, stairs, slopes, swimming, and crouching; a height field with per-cell holes (ADR-0010); triangle-mesh colliders; and ray casts, shape casts, and overlap queries with filtering. The forces:

- Simplicity ranks first (ENG-GOAL). Native code is wrapped once, by one workspace crate (ENG-ARCH, Crate layering).
- Physics doesn't depend on the ECS (ENG-ARCH, Crate layering), so a library built around an ECS doesn't fit.
- The simulation is reproducible across frame rates (ENG-ARCH-002). Within one build on one machine, that needs only same-binary determinism.
- f32 coordinates within ±4 km (ADR-0004).
- Physics and movement get 1.5 ms per tick (ENG-ARCH, Frame budget), with 50 fully simulated NPCs (ENG-GOAL).
- Areas stream in and out, adding and removing many static colliders at a time (ENG-WORLD).

Facts below are as of 2026-11-02.

- **rapier3d** 0.36.1 was published 2026-10-10. About ten minor releases since 0.27 (July 2025) were nearly all breaking: a new broad phase (0.27–0.28), a solver rework (0.29), nalgebra replaced by glam (0.32), and sleeping and CCD rewritten (0.35) ([changelog](https://github.com/dimforge/rapier/blob/master/CHANGELOG.md), [crates.io](https://crates.io/api/v1/crates/rapier3d)).
  - Its character controller has autostep, slope limits, and snap-to-ground, and pushes dynamic bodies through an impulse helper. It moves by translation only, applies no gravity of its own, and treats other characters as plain obstacles ([character controller guide](https://rapier.rs/docs/user_guides/rust/character_controller/)).
  - Open issues include falling through a moving vertical platform (#488), jitter on flat ground (#809), and a push that launches a light body far faster than the character.
  - It is deterministic on one machine and build. Cross-platform determinism needs the `enhanced-determinism` feature ([determinism guide](https://rapier.rs/docs/user_guides/rust/determinism/)).
  - parry3d's height field removes individual cells and has a flag that fixes internal-edge bumps ([HeightField](https://docs.rs/parry3d/latest/parry3d/shape/struct.HeightField.html)). 0.35 claims near-zero per-step broad-phase cost for many static colliders. No measurement of bulk insert and removal was found.
  - Fyrox 1.0 uses rapier ([Fyrox Cargo.toml](https://raw.githubusercontent.com/FyroxEngine/Fyrox/master/fyrox-impl/Cargo.toml)).
- **Jolt** 5.6.0 was released 2026-07-11. It is MIT-licensed and built with C++17 and CMake ([JoltPhysics](https://github.com/jrouwe/JoltPhysics)).
  - Its `CharacterVirtual` walks stairs, sticks to the floor, follows moving platforms, and collides characters with each other ([CharacterVirtual](https://jrouwe.github.io/JoltPhysics/class_character_virtual.html)).
  - It has a cross-platform determinism option, which costs about 8%, and batched body addition.
  - Users include Horizon Forbidden West and Death Stranding 2, and it is Godot's default 3D physics since 4.6 ([Godot 4.6](https://godotengine.org/releases/4.6/)).
  - Its Rust bindings are immature. `rolt` and `joltc-sys` were last published in May 2024. jolt-rust calls itself early work in progress ([jolt-rust](https://github.com/SecondHalfGames/jolt-rust)). `oxijolt`, first published in October 2026, has one author ([oxijolt](https://docs.rs/crate/oxijolt/latest)). No batch-add function was found in the C bindings.
- **Others**: Avian runs only inside Bevy ([Avian README](https://raw.githubusercontent.com/avianphysics/avian/main/README.md)). physx-rs is archived ([physx-rs](https://api.github.com/repos/EmbarkStudios/physx-rs)). Box3D is an alpha at v0.1.0 with no Rust binding ([Box3D](https://github.com/erincatto/box3d)).
- **Performance**: no independent benchmark compares rapier and Jolt at this scale. The one comparison found is a benchmark by the maintainer of rapier's Godot add-on, on unstated hardware ([benchmark](https://godot.rapier.rs/blog/v0-35-0)): rapier won its query stress test (5.9 ms against 26.4 ms), and Jolt its stacking test (12.1 ms against 19.1 ms).

## Options

### rapier3d, pinned

- Pros:
  - Pure Rust, built by Cargo alone, with no FFI and no second language to debug (ADR-0001).
  - No wrapper crate to maintain.
  - Same-binary determinism is all that ENG-ARCH-002 needs.
  - Per-cell height-field holes match ADR-0010 directly.
- Cons:
  - Frequent breaking releases.
  - The engine owns character-controller work that Jolt has built in: characters colliding with each other, moving platforms, and stair polish. It also works around open controller bugs.
  - Its performance at this scale is unmeasured.
- Implies: ENG-PHYS specifies the character-vs-character and platform behavior itself.

### Jolt through an own wrapper

- Pros:
  - The most complete character controller.
  - Documented determinism.
  - Batched body addition.
  - Proven with large static worlds in shipped games.
- Cons:
  - Adds a C++ and CMake build to the toolchain on both platforms.
  - We write and maintain a sys crate and a safe wrapper over a large API, and may need to extend the C binding.
  - Bugs cross a language boundary.
  - Jolt marks holes per sample, not per cell.
- Implies: ADR-0001's native-code rule applies, and `flake.nix` and the Windows build need a C++ toolchain.

### Benchmark both, then decide

- Pros: The choice would rest on measurements at this engine's scale.
- Cons: It needs code during a docs-only phase, and blocks accepting ENG-PHYS until then.

## Decision

The physics crate uses rapier3d. Nico chose it in the ENG-PHYS interview.

- **Deciding reason**: simplicity (rank 1). A pure-Rust library leaves the build, the debugger, and the code in one language, and there is no wrapper over a large C++ API to write and keep current. Jolt's better controller doesn't outweigh owning an immature binding layer.
- **Pinned**: the workspace pins an exact rapier3d and parry3d version. An upgrade is a deliberate change with its own commit, never a side effect of `cargo update`.
- **Hidden**: no rapier or parry type appears in the physics crate's public API. Collider shapes, bodies, queries, and results are the crate's own types, so an upgrade or a change of library touches only the physics crate.

## Consequences

- Easier: one language and one build system. No `links` crate for physics, so ENG-ARCH-012 has nothing to check here.
- Required: ENG-PHYS specifies character-vs-character collision, moving platforms, and stair handling as engine behavior, built on rapier's controller or on its shape casts. Its requirements test them.
- Required: early benchmarks once code exists. They cover 50 fully simulated characters plus dozens of loose objects within the 1.5 ms budget, adding and removing an area's static colliders without a hitch, and walking across height-field holes. A failed benchmark reopens this decision through a new ADR.
- Harder: each rapier upgrade can need porting work inside the physics crate.
- Possible: replacing the library later costs one crate's rewrite, not the engine's, because no library type leaks.
- Cross-platform determinism isn't required. If it ever is, rapier's `enhanced-determinism` feature is the path.
