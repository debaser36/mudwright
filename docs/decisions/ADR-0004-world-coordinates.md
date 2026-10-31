---
id: ADR-0004
title: Use f32 world coordinates, bounded to ±4 km per region
status: accepted
summary: World positions are 32-bit floats relative to their region's origin, and every position in a region stays within ±4 km of that origin; no floating origin, cell coordinates, or f64 positions.
depends: [ENG-GOAL, ENG-ARCH, ADR-0001]
---

# ADR-0004: Use f32 world coordinates, bounded to ±4 km per region

## Context

The core crate defines the math and transform types that every subsystem uses (ENG-ARCH, Crate layering). A 32-bit float loses absolute precision with distance from the origin, so the choice of world coordinates decides how large a continuous play space can be before movement, animation, and physics degrade. The forces:

- Simplicity ranks first (ENG-GOAL). Position math appears in nearly every subsystem, so any scheme other than plain vectors spreads its cost everywhere.
- ENG-GOAL commits to world streaming, so worlds can be larger than memory. The size of the first game's full world is still open (Q-006).
- The physics library is not chosen yet (rapier3d or Jolt, ADR-0001), and neither is the graphics API. GPUs work in f32.
- The glossary already defines a region as one contiguous, continuous play space. A game world can consist of several regions.

Facts below are as of 2026-10-30.

- f32 spacing between representable values is 0.06 mm at 1 km, 0.24 mm at 4 km, 0.49 mm at 8 km, 0.98 mm at 16 km, and 1.95 mm at 32 km ([single-precision format](https://en.wikipedia.org/wiki/Single-precision_floating-point_format)).
- Godot's guidance for f32: third-person games up to about 4–8 km from the origin, any 3D game up to about 32–65 km. It notes most AAA open-world games stay in f32 and that origin shifting adds game-logic complexity. Its double-precision mode needs a custom engine build; shaders stay f32 ([Godot large world coordinates](https://docs.godotengine.org/en/stable/tutorials/physics/large_world_coordinates.html)).
- Physics is the tighter limit. Jolt documents float precision as sufficient within about 5 km. Its double-precision mode stores positions as doubles, keeps velocities, rotations, and the broadphase in float, and is about 5–10% slower ([Jolt architecture, Big Worlds](https://github.com/jrouwe/JoltPhysics/blob/master/Docs/Architecture.md)).
- rapier3d-f64 0.36.1 (2026-10-10) ships in lockstep with rapier3d. Rapier and parry moved from nalgebra to glam in January 2026 ([rapier changelog](https://raw.githubusercontent.com/dimforge/rapier/master/CHANGELOG.md), [crates.io](https://crates.io/api/v1/crates/rapier3d-f64/versions)).
- Unreal Engine 5 uses doubles on the CPU and camera-relative floats, or emulated float pairs, on the GPU ([Unreal Engine 5 large world coordinates rendering](https://dev.epicgames.com/documentation/en-us/unreal-engine/large-world-coordinates-rendering-in-unreal-engine-5)).
- Bevy's big_space uses an integer cell plus an f32 transform, in nestable grids ([big_space](https://raw.githubusercontent.com/aevyrie/big_space/main/README.md)).
- glam 0.34.1 provides f32 and f64 vector and affine types and is used by bevy_math and the wgpu examples ([glam changelog](https://raw.githubusercontent.com/bitshifter/glam-rs/main/CHANGELOG.md)).
- Approximate world sizes, from press figures of 2014–2018: Kingdom Come: Deliverance 16 km² ([Shacknews](https://www.shacknews.com/article/103324/how-big-is-kingdom-come-deliverances-map)), Skyrim 38 km², The Witcher 3's largest map 72 km² ([Gameranx](https://gameranx.com/updates/id/21196/article/the-witcher-3-s-map-is-3-5-times-larger-than-skyrim-report/)). No authoritative figure exists for Gothic 2; a Gothic 3 preview implies about 25 km² ([GameBanshee](https://www.gamebanshee.com/ar9a)).

## Options

### f32, bounded per region

- Pros: Plain f32 vectors everywhere, with no conversions between subsystems. Works with f32 physics in either library and with f32 GPU data directly. ±4 km holds every world size above except The Witcher 3's largest map, and stays inside Jolt's and Godot's documented f32 limits.
- Cons: One region can't grow past the bound; a larger world must be split into several regions. Moving to f64 later would touch math, physics, rendering, and saves.

### f64 positions, camera-relative f32 rendering

- Pros: Precise far beyond any RPG world. The approach Unreal Engine 5 takes. Both physics candidates have an f64 or double variant.
- Cons: Two vector types throughout the engine, and a conversion at every boundary to the GPU, audio, and UI. Doubled transform memory. Ties physics to its f64 variant: Jolt double costs 5–10%, and rapier's f64 cost is unmeasured.

### f32 with a floating origin

- Pros: Unbounded, while keeping f32 everywhere.
- Cons: Every rebase must shift all transforms, physics bodies, cached positions, and in-flight streaming results at once; saves still need absolute positions. A rich source of subtle bugs, against simplicity (rank 1).

### Integer cell plus f32 offset

- Pros: Unbounded and uniformly precise.
- Cons: Every distance and physics query across cells converts, and physics libraries know nothing of cells, so per-cell rebasing comes back anyway. The most code complexity of the four.

## Decision

World positions are f32, relative to the origin of the region they belong to. Every position in a region lies within ±4 km of that region's origin on every axis, so a region spans at most 8 × 8 km.

The deciding reason: plain f32 vectors are the simplest scheme by far (rank 1), and ±4 km covers RPG worlds of the size the engine targets, within the documented limits of both physics candidates. A world larger than one region is split into several regions, each with its own origin.

Assumption: the bound applies to the vertical axis too.

## Consequences

- Easier: one vector type for positions in every subsystem. Physics stays open between rapier3d and Jolt without their double-precision modes. GPU data needs no camera-relative conversion.
- Required: content validation rejects any placed position outside the bound, at cook and load time, as invalid content (ENG-GOAL-010, ENG-GOAL-031).
- Required: the world and areas spec defines what happens to an entity that leaves the bound at run time, for example by falling, and how the player moves between regions (ENG-WORLD, Regions and region travel).
- Required: the test game includes a region that reaches the bound, so movement, animation, and physics are tested at its edge.
- Harder: a single continuous play space larger than 8 × 8 km. Supporting one later needs a new ADR that supersedes this one.
- Q-006 keeps its game-side scope question, but a larger full game no longer changes the coordinate scheme; it changes the number of regions.
