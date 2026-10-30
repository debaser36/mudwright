---
id: ADR-0002
title: Write Mudwright's own ECS instead of using a library
status: accepted
summary: The engine's ECS is written for Mudwright, scoped to what the engine needs, instead of using bevy_ecs, hecs, flecs, or another library.
depends: [ENG-GOAL, ADR-0001]
---

# ADR-0002: Write Mudwright's own ECS instead of using a library

## Context

The architecture doc (ENG-ARCH, draft) makes an ECS the world data model, and ADR-0001 leaves open whether it comes from a library or is written for Mudwright. The forces:

- Simplicity ranks first (ENG-GOAL): one part-time developer understands and debugs any part, including the most central data structure, after weeks away.
- Only the main thread changes the world, and simulation runs on fixed ticks (ENG-ARCH). A parallel system scheduler is not needed.
- Scale is modest: 50 fully simulated NPCs and a few thousand entities in the loaded world, spawned and despawned as world streaming loads and unloads areas.
- Saves serialize the full world state, mods change data content, and game crates register their own component types at startup. So components need serialization, keyed by a stable name.
- ADR-0001 requires crate versions to be pinned and upgraded deliberately, and incremental builds to stay fast.

Facts below are as of 2026-10-30. Sources:

- bevy_ecs: [crates.io](https://crates.io/crates/bevy_ecs), [0.20.1 features](https://docs.rs/crate/bevy_ecs/0.20.1/features), [0.18→0.19 migration guide](https://bevy.org/learn/migration-guides/0-18-to-0-19/), [0.19→0.20 migration guide](https://bevy.org/learn/migration-guides/0-19-to-0-20/), [bevy_world_serialization](https://docs.rs/crate/bevy_world_serialization/latest).
- hecs: [crates.io](https://crates.io/crates/hecs), [changelog](https://github.com/Ralith/hecs/blob/master/CHANGELOG.md), [serialize module](https://docs.rs/hecs/latest/hecs/serialize/index.html).
- flecs_ecs: [crates.io](https://crates.io/crates/flecs_ecs), [repository](https://github.com/Indra-db/Flecs-Rust).
- Others: [shipyard](https://github.com/leudz/shipyard), [legion](https://crates.io/crates/legion), [specs](https://crates.io/crates/specs), [evenio](https://crates.io/crates/evenio).
- Writing one: [Kyren, RustConf 2018](https://kyren.github.io/2018/09/14/rustconf-talk.html), [Leaving Rust gamedev](https://loglog.games/blog/leaving-rust-gamedev/) (2024), [So I wrote my own ECS](https://nertsal.com/blog/so-i-wrote-my-own-ecs) (2024).

## Options

### Write our own

- Pros: Contains only the concepts the engine uses. The save and mod registry, and spawning and despawning for streaming, are designed in from the start rather than fitted around a library. No upstream breaking releases or abandonment risk. The engine author knows the core of the engine from the inside.
- Cons: All of it has to be written and tested: storage, queries, a command buffer, hierarchy, change detection, events, and serialization. One source puts a minimal archetype ECS at about 1,500 lines. The known pitfalls are type-erased storage, despawning during iteration, borrowing several storages mutably at once, and stale handles.

### hecs

- Pros: A library, not a framework: a world, queries, and a command buffer, with no scheduler. Three dependencies. Breaking releases are rare (0.10 in 2023, 0.11 in January 2026), and the crate is actively maintained. Optional serde support keeps entity IDs on load, with a name-keyed context the user writes.
- Cons: No hierarchy, events, or real change detection; the engine would write those anyway. The save and mod registry would still be engine code. A dependency on the most central data structure, maintained by others.

### bevy_ecs, standalone

- Pros: The richest feature set: change detection, observers, relationships, schedules, and entity remapping on load.
- Cons: A breaking release every 4–5 months; the 0.18→0.19 migration guide lists 103 items. 19 mandatory dependencies. The supported way to save a world needs bevy_reflect, bevy_asset, and bevy_app. Most of its value is scheduler and system-parameter machinery that simplicity ranks against.

### flecs through flecs_ecs

- Pros: A mature C ECS with relations and a query language.
- Cons: The Rust bindings call themselves alpha, with open safety issues. Every release before 0.2.2 is yanked, and an unreleased soundness overhaul implies more breaking changes. Needs a C compiler. Serialization is flecs-specific JSON, not serde.

Shipyard (three breaking releases in four months, 2025–2026), legion, specs, and evenio (dormant) were dropped early.

## Decision

Mudwright writes its own ECS.

The deciding reasons, together:

- It contains exactly what the engine needs, with saves, mods, and streaming designed in from the start.
- The most central data structure has no external churn.
- The engine author understands it from the inside, which helps when debugging after weeks away (simplicity, rank 1).

hecs was the strongest library candidate. It was passed over because the engine would still write most of the features that matter here (hierarchy, events, change detection, serialization registry) on top of it.

## Consequences

- Required: the ECS is engine code with its own tests, including despawning during iteration, stale handles, and save round trips. Its design (storage, systems, feature scope) lives in ENG-ARCH.
- Easier: one API under engine control. No wrapper layer is needed to protect engine and game code from library changes.
- Easier: saves and mods use the same name-keyed component registry as the rest of the engine.
- Harder: up-front work before the world, saves, and streaming can be built, and any ECS bug is ours to find.
- If writing the ECS proves too costly, hecs is the closest fit to replace it. That would need a new ADR to supersede this one.
