---
id: ADR-0034
title: Use glam's f32 types as the engine's math types, re-exported by the core crate
status: accepted
summary: The core crate re-exports glam's f32 vector, quaternion, and matrix types as the engine's public math types; only core depends on glam, at a pinned version upgraded only on purpose; no own wrapper types, nalgebra, or own math library.
depends: [ENG-ARCH, ENG-CORE, ADR-0001, ADR-0004, ADR-0019]
---

# ADR-0034: Use glam's f32 types as the engine's math types, re-exported by the core crate

## Context

The core crate provides one set of f32 vector, quaternion, and matrix types that every engine and game crate uses, so no subsystem defines its own (ENG-CORE, Math). World positions are f32 relative to their region (ADR-0004). These types appear in the public API of nearly every crate, so changing them later touches the whole engine and every game. ENG-CORE had recorded glam only as an assumption.

The forces:

- Simplicity ranks first (ENG-GOAL). Math is used everywhere, so its API should be small, familiar, and need no glue.
- Libraries hidden behind engine crates are pinned and upgraded only on purpose (ADR-0001, ADR-0019).
- The physics crate wraps rapier3d and hides its types (ADR-0019), so the math types cross that boundary on every call.

Facts, as of 2026-10-30, from the research for ADR-0004 and ADR-0019:

- glam 0.34.1 provides f32 and f64 vector, quaternion, matrix, and affine types, with SIMD on x86, and is used by bevy_math and the wgpu examples ([glam changelog](https://raw.githubusercontent.com/bitshifter/glam-rs/main/CHANGELOG.md)).
- Rapier and parry moved from nalgebra to glam in January 2026 ([rapier changelog](https://raw.githubusercontent.com/dimforge/rapier/master/CHANGELOG.md)).
- glam's version is below 1.0, so a minor-version upgrade may break its API.

## Options

### Re-export glam, pinned

- Pros: No wrapper code; the API is glam's, which Rust game developers know. SIMD-backed and fast. Rapier uses glam internally, so with matching versions the physics boundary passes values without conversion. Only one crate declares the dependency, so an upgrade is one version bump plus mechanical fixes.
- Cons: glam types are part of every crate's API, so a breaking glam upgrade can require changes across the engine and games. If rapier pins a different glam version, the physics crate converts at its boundary, which is cheap since the layouts match.

### Own newtypes over glam

- Pros: The engine owns its math API, so glam can be upgraded or replaced without touching other crates.
- Cons: Every operation needs a forwarding method, hundreds in total, written and kept in sync. Operator traits and conversions add more. A lot of code for a swap that may never happen, against simplicity (rank 1).

### nalgebra

- Pros: General, dimension-generic linear algebra, mature.
- Cons: Heavier generics and compile times than the engine needs. Rapier left it in 2026, so the physics boundary would convert on every call.

### Own math library

- Pros: Full control and no external dependency.
- Cons: Vectors, quaternions, matrices, and their SIMD paths are a large amount of code to write and test, for no gain over glam.

## Decision

The core crate re-exports glam's f32 vector, quaternion, and matrix types, and they are the engine's public math types. Only the core crate depends on glam, at a pinned version that is upgraded only on purpose; every other engine and game crate uses the types through core.

The deciding reason: re-exporting is the simplest option by far (rank 1), and it matches what rapier uses inside the physics crate. Wrapping would buy swappability the engine is unlikely to need, at the cost of hundreds of forwarding methods.

## Consequences

- Easier: no wrapper code; examples and knowledge from the glam and Bevy ecosystems apply directly.
- Required: a CI check finds glam declared as a dependency by no workspace crate other than core (ENG-CORE-047).
- Required: a glam upgrade is a deliberate change, done together with fixing every crate that breaks. The physics crate checks whether rapier's glam version matches and converts at its boundary if it doesn't.
- Harder: replacing glam later touches every crate and needs a new ADR that supersedes this one.
