---
id: ENG-CORE
title: Core and ECS
status: review
summary: The core crate's services (math, handles, errors, logging, timers, worker pool, transition requests) and the ECS in implementable detail, refining the contract in ENG-ARCH.
depends: [ENG-ARCH, ADR-0001, ADR-0002, ADR-0004]
---

# Core and ECS

## Purpose

Specifies the two lowest engine crates: core (layer 0), which every other crate depends on, and the ECS (layer 1), which holds the world. It refines the ECS contract in ENG-ARCH (Data model) to the level of detail needed to implement it, and fixes the core services that later specs build on, so they don't each invent their own.

## Scope

- In: core crate services (math, handles, errors, logging, per-phase timers, worker pool, transition request queue) and the ECS: entities, components and the component registry, storage, queries, global state, systems and phases, command buffer, hierarchy, change detection, events.
- Out: save format and serialization of world state (world state and saves spec); derivation of persistent IDs (world and areas spec); main loop and application states (main loop spec); full profiler, crash reports beyond ENG-ARCH, and crashes that are not panics (diagnostics spec).

## Design

### Core crate

The core crate is layer 0 (ENG-ARCH, Crate layering). It holds the services every other crate needs, so that later specs use one shared version instead of each defining their own. The diagnostics spec later refines logging and crash reports; it extends the APIs defined here rather than replacing them.

#### Math

World positions are f32, relative to their region's origin, and bounded to ±4 km on every axis (ADR-0004). The core crate re-exports one set of f32 vector, quaternion, and matrix types that all engine and game crates use, so no subsystem defines its own.

Assumption: the types come from glam, which the research for ADR-0004 found to be the common choice of bevy_math, the wgpu examples, and rapier since 2026. The core crate re-exports them rather than wrapping them.

#### Handles

Long-lived references between engine objects are handles, not Rust references (ADR-0001). The core crate provides one generic generational handle, an index plus a generation, with the stale-handle detection that ENG-ARCH requires of entity IDs. Entity IDs, and later asset handles and other pooled objects, are built on it.

Assumption: a handle is 64-bit, a 32-bit index plus the 32-bit generation from ENG-ARCH, and handles of different kinds are distinct types, so an asset handle can't be passed where an entity ID is expected.

#### Errors

Errors and fatal environment errors are `Result` values (ENG-ARCH, Error handling and panics). The core crate defines what they share:

- A **content location**: the file, the location within it (line and column, or key path), the entry, and the mod, if any. Every content and asset error carries one, so the reporting rules of ENG-GOAL-010 and ENG-GOAL-031 are met in one place.
- A marker that distinguishes a fatal environment error from a recoverable one, which the facade uses to decide between reporting and a clean exit.

Assumption: each crate defines its own error enum for its API, and the core crate provides only the shared location type and the fatal marker; no catch-all dynamic error type crosses crate boundaries.

#### Logging

Engine and game code log through the macros of the `log` crate. Third-party libraries that use `log`, such as graphics and windowing crates, end up in the same log. The core crate owns the sink:

- A log file in the user data directory, replaced on each start, with the previous run's file kept.
- Standard error, where one is attached.
- A ring buffer of the most recent lines, which the crash report reads (ENG-ARCH, Error handling and panics).

Profiling spans are not part of logging; the diagnostics spec chooses the full profiler.

Assumption: five levels (error, warn, info, debug, trace), with info as the default in release builds and debug in development builds, and a per-crate override set by an environment variable. The previous run's log is kept as one backup file. The platform spec defines the user data directory.

#### Per-phase timers

The core crate times each step of the frame sequence and each simulation subsystem in ENG-ARCH's frame budget tables. Timers are compiled into every build, release included, so the benchmark runs on the build that ships and players can capture timings for a bug report.

- Each timer records its time per frame, or per tick for simulation subsystems.
- A capture writes these per-frame times to a file for a chosen number of frames. Statistics such as the mean and the 99th percentile are computed from captures, which is how ENG-ARCH-008 and ENG-ARCH-014 are checked.
- An overlay shows the current times. Showing it in release builds is up to each game.

Assumption: captures are CSV files with one row per frame, written to the user data directory.

#### Worker pool

The worker pool runs jobs on a fixed set of threads (ENG-ARCH, Threading). It has two priority levels:

- **Urgent**: work the player is waiting for, such as a save write, or an area or asset needed now (in Loading or Hold, for example).
- **Background**: everything else, such as streaming prefetch and mod cooking.

Workers always take the oldest urgent job before any background job; within a level, jobs run in submission order. The submitter chooses the level. A running job is never interrupted, so submitters keep individual jobs short, and a long task, such as cooking a mod, is split into many jobs.

A job's result goes back to the main thread as a message, applied in step 2 of the frame sequence (ENG-ARCH, Frame sequence). Jobs can't be cancelled once running; a result that is no longer needed, such as an area the player has already left, is discarded when it is applied.

Assumption: jobs queued but not yet started can be cancelled through a handle returned on submission. The assets and streaming spec decides how short a job must be.

#### Transition requests

The core crate holds the request queue through which engine code, game code, effects, screens, and the editor request application-state transitions (ENG-ARCH, Application states). The queue only collects requests; the facade owns the state machine and applies them. It lives in core so that crates below the facade can request transitions without depending on it.

Assumption: if several transitions are requested before they take effect, they are applied in request order, and the main loop and application states spec defines what happens when one request invalidates a later one.

### ECS

This section refines the ECS contract in ENG-ARCH (Data model). Where ENG-ARCH already fixes a point, such as sparse-set storage or generational entity IDs, this spec builds on it without restating it.

#### Entities

An entity ID is a core handle (see Handles). Spawning returns a fresh ID; despawning removes all of the entity's components and, through the hierarchy, its descendants (see Hierarchy). While a query iterates, spawns and despawns go through a command buffer.

Assumption: the world has room for 2³² entity slots. The loaded world holds a few thousand entities (ADR-0002), so slot retirement on generation exhaustion never limits a game in practice.

#### Component registry

Every component type is registered at startup, by the engine or by the game, under a stable name. This goes beyond ENG-ARCH, which requires registration only for components that are saved or set by content.

- Serialization functions are optional. A component without them is transient: saves and edit-mode snapshots skip it, and content can't set it.
- Registration creates the component's storage, so all storages exist when startup ends, and the registry never changes afterward (ENG-ARCH, Threading).
- Inserting a component of an unregistered type is a bug and panics, naming the type.
- Edit mode lists and names every component of an entity, and panic and error messages name components by their registered name.

Assumption: the registered name is a string chosen by the registering code, unique across engine and game. A duplicate name at startup is a bug and panics, naming both registrations. The game prefixes its names, for example with the game's name, so they can't collide with engine names.

#### Global state: resources

State that belongs to the world as a whole rather than to one entity lives in **resources**: typed singletons stored in the world next to the component storages, at most one value per Rust type. Examples are the in-game clock, the simulation's random number generator, world-state variables, and the current tick's input snapshot.

- Engine and game both define resources. Like components, they are inserted at startup or during play and accessed only on the main thread (ENG-ARCH, Threading).
- A resource that belongs to world state is registered under a stable name with its serialization functions, in the same registry as components (ENG-ARCH, Data model). Saves refer to it by that name.
- Resources follow the same borrow rules as component storages (see Queries and borrowing).

#### Queries and borrowing

A system reads and writes components through queries, for example `world.query::<(&mut Position, &Velocity)>()`, which visits every entity that has all the named components.

Each component storage and each resource carries a borrow state that is checked at run time: any number of shared borrows, or one exclusive borrow. A query or resource access that conflicts with a live borrow, such as `&mut Position` while another query holds `&Position`, or the same type twice with `&mut` in one query, is a bug and panics at once. The panic message names both conflicting types.

- Why runtime checks: storages are type-erased, so the compiler can't prove two of them are distinct without the heavy trait machinery of declared system access, which would cost build time and readability (simplicity, rank 1). ADR-0001 notes that this turns some compile errors into run-time panics. Here they are deterministic: a conflicting system panics on its first run, so any test that runs it catches the conflict.
- Panics abort the process and write a crash report (ENG-ARCH, Error handling and panics).

Assumption: a query borrows its storages for its own lifetime only, and borrows end when the query or its iterator is dropped.

#### Systems and phases

Systems are plain functions that receive the world and a context, and run in a fixed list per phase (ENG-ARCH, Data model). This spec adds the naming that ordering needs:

- Every system is registered under a unique name. The engine's systems use documented names, which form part of the engine's interface to games.
- A game inserts each of its systems before or after a named system, engine or game, or at the end of a phase. A reference to a name that doesn't exist in that phase is a bug and panics at startup, naming both systems.
- The resulting list is fixed when startup ends and logged at debug level, so the actual order can always be checked.

The context gives a system its command buffer, its event readers, and the epoch of its last run (see Change detection).

Assumption: when several systems are inserted at the same position, they run in registration order.

#### Command buffer

A command buffer records spawns, despawns, component inserts and removals, and re-parenting while queries iterate (ENG-ARCH, Data model). The engine flushes it at the end of each phase, after queued effects are applied, and at the end of step 2 of the frame sequence.

- Commands are applied in the order they were recorded.
- A spawn recorded in a buffer gets its entity ID at once, so later commands in the same buffer, and the recording system itself, can refer to the new entity.
- A command that targets a despawned entity is skipped and logged at debug level. Despawning the same entity twice is therefore harmless, for example when two systems kill the same NPC in one tick.

Assumption: one command buffer is shared by all systems of a phase, which keeps the recording order across systems equal to the system order.

#### Hierarchy

An entity can have one parent (ENG-ARCH, Data model). The engine keeps both directions: a parent component on the child and a children list on the parent. Both change only through the world's or the command buffer's re-parenting operations, never by writing the components directly, so they can't disagree.

- Re-parenting that would make an entity its own ancestor is a bug and panics, naming both entities.
- Despawning an entity despawns all of its descendants. To keep a child, such as a sword dropped by a dying NPC, it is detached first.
- Re-parenting marks the entity as teleported (ENG-ARCH, Main loop and timing).
- Each entity with a transform has a local transform, relative to its parent, and a world transform. Transform propagation in the post-tick phase computes world transforms from parents to children (ENG-ARCH, Frame sequence).

Assumption: a transform is a translation, a rotation, and a uniform scale. Non-uniform scale is baked into meshes when assets are imported, which avoids the shear that non-uniform scale causes under rotated children.

#### Change detection

Every component instance carries the change epoch at which it was last changed. Stamping is automatic: mutable access through a query yields a wrapper instead of a plain `&mut T`, and the wrapper stamps the component with the current epoch on its first write. A component that is only borrowed mutably but never written is therefore not stamped. Inserting a component stamps it too.

A query can be limited to components changed since the running system last ran. Each system records the epoch of its last run, so this works the same for systems that run per tick and for render-extract systems that run per frame.

- False positives remain possible: a write of an unchanged value still stamps. Consumers of change detection, such as render-extract and edit mode, must tolerate them.
- Removed components can't be queried as changed, because they no longer exist. Removals are reported as events (see Events) when a consumer needs them.

Assumption: the change epoch is a 32-bit counter that advances once per system run. A system that hasn't run for more than 2³¹ epochs treats every component as changed; at 60 ticks per second and a few hundred systems, that is weeks of continuous play, far beyond the soak test (ENG-GOAL-036). Per-instance stamps cost 4 bytes per component instance.

#### Events

Events are typed messages from one system to others, such as "damage dealt" or "door opened" (ENG-ARCH, Data model). Each event type has one queue.

- Each reader keeps its own cursor and sees each event exactly once, in the order sent. Readers don't affect one another.
- An event lives for two ticks: it is dropped in the post-tick upkeep of the tick after the one in which it was sent. A reader that runs before the sender in the system list therefore sees the event on the next tick. The order of systems doesn't decide whether an event arrives, only when.
- A reader that doesn't run for two ticks misses the events sent in between. This is accepted; a system that must never miss an event runs every tick.
- Event types are registered at startup like components. Events are transient: saves and snapshots don't contain them (ENG-ARCH, Edit mode).

Assumption: an event sent outside a tick, for example in step 2 of the frame sequence or in a state that runs no ticks, counts as sent in the next tick, so its lifetime starts when ticks resume.

## Requirements

- **ENG-CORE-001** (MUST): The world holds at most one resource per Rust type, and both engine and game code can insert their own.
  - Accept: The test game inserts a game-defined resource and reads it back from a system. Inserting a second value of the same type replaces the first, and exactly one value is readable.
- **ENG-CORE-002** (MUST): Resources registered as part of world state are saved and loaded under their registered name.
  - Accept: A registered test resource survives a save and load round trip with an equal value, in a build where its Rust type has moved to another module.
- **ENG-CORE-003** (MUST): A query or resource access that conflicts with a live borrow panics, and the panic message names both conflicting types.
  - Accept: In unwinding tests, `&mut A` while a query holds `&A`, `&mut A` twice in one query, and `&mut R` on a resource while `&R` is held each panic with a message naming the conflicting types. Any number of simultaneous shared borrows of `A` succeed.
- **ENG-CORE-004** (MUST): Every component type is registered under a unique stable name before startup ends, and the registry doesn't change afterward.
  - Accept: Inserting a component of an unregistered type in an unwinding test panics with a message naming the type. Registering two types under the same name panics, naming both. Registering a type after startup has ended panics.
- **ENG-CORE-005** (MUST): Components without serialization functions are left out of saves and edit-mode snapshots.
  - Accept: An entity with one serializable and one transient test component is saved and loaded. The loaded entity has the serializable component with an equal value and doesn't have the transient one.
- **ENG-CORE-006** (MUST): A change-filtered query returns exactly the components written or inserted since the querying system last ran.
  - Accept: Of 1,000 entities with component `A`, a system writes 10, another system takes mutable access to 10 others without writing, and 5 entities get `A` inserted. A third system's changed-`A` query then returns exactly the 15 written or inserted components. Run again with no writes in between, it returns none.
- **ENG-CORE-007** (MUST): Change-filtered queries work the same for systems that run per frame as for systems that run per tick.
  - Accept: With a frame that runs 2 ticks, a render-extract system's changed-`A` query returns components written in either tick. In a following frame that runs no tick, it returns none.
- **ENG-CORE-008** (MUST): Each event reader sees every event exactly once, in send order, provided it runs at least once in the two ticks after the event was sent.
  - Accept: A sender emits 3 events per tick for 600 ticks. Two readers, one ordered before the sender and one after, each receive all 1,800 events once, in order. A third reader, ordered after the sender and skipped in ticks 100–102, receives in tick 103 the events of ticks 102 and 103, never those of ticks 100 and 101, and no event twice.
- **ENG-CORE-009** (MUST): An event is dropped in the post-tick upkeep of the tick after the one in which it was sent.
  - Accept: An event sent in tick 10 is readable in ticks 10 and 11 and no longer present in the queue after tick 11's post-tick phase.
- **ENG-CORE-010** (MUST): Workers start every queued urgent job before any queued background job, and start jobs of the same level in submission order.
  - Accept: With all workers blocked, 100 background jobs and then 5 urgent jobs are submitted. After the workers are released, the start log shows the 5 urgent jobs started first, and both levels started in submission order.
- **ENG-CORE-011** (MUST): Log lines from engine, game, and third-party code that uses the `log` crate reach the log file and the crash report's ring buffer.
  - Accept: A test logs one line each from an engine crate, the test game, and a third-party `log` call, then panics through a debug command. All three lines appear in the log file and in the crash report.
- **ENG-CORE-012** (MUST): Release builds contain the per-phase timers and can write a capture.
  - Accept: A release build of the test game writes a capture of 600 frames of the benchmark scene, with a time per frame for every step and subsystem in ENG-ARCH's frame budget tables.
- **ENG-CORE-013** (SHOULD): Per-phase timing adds negligible overhead.
  - Accept: The benchmark scene's mean main-thread time with timers enabled exceeds that of a build with timers stubbed out by at most 0.05 ms.
  - Why: The timers ship in release builds and run in every budget measurement. Assumption: the 0.05 ms threshold.
- **ENG-CORE-014** (MUST): A game system can be inserted before or after a named system, and a reference to an unknown name fails at startup.
  - Accept: The test game inserts one system before and one after a named engine physics system; the logged order of the tick phase shows them in those positions. A reference to a nonexistent name panics at startup, naming both systems.
- **ENG-CORE-015** (MUST): Command buffer commands are applied in recording order, and an entity spawned in a buffer can be targeted by later commands in that buffer.
  - Accept: A buffer records a spawn, an insert of `A` on the new entity, a removal of `A`, and an insert of `B`. After the flush, the entity exists with `B` and without `A`.
- **ENG-CORE-016** (MUST): A command that targets a despawned entity is skipped without error.
  - Accept: Two systems in one phase each record a despawn of the same entity and an insert on it. After the flush, the entity is gone, no other entity has changed, and the process keeps running.
- **ENG-CORE-017** (MUST): Despawning an entity despawns all of its descendants.
  - Accept: Despawning the root of a three-level hierarchy of 10 entities leaves none of them alive. A child detached before the despawn survives with no parent.
- **ENG-CORE-018** (MUST): Re-parenting that would create a cycle panics and names both entities.
  - Accept: In an unwinding test, making an entity the parent of its own grandparent panics with a message naming both entities, and making it the parent of an unrelated entity succeeds.
- **ENG-CORE-019** (MUST): After transform propagation, every entity's world transform is the composition of its ancestors' local transforms and its own.
  - Accept: In a randomized hierarchy of 1,000 entities, 5 levels deep, all positions within 100 m of the origin, and every local transform changed in one tick, each world transform after post-tick matches the composition computed independently, within 1e-4 m and 1e-4 rad. Assumption: the tolerance.
- **ENG-CORE-020** (MUST): Handles of different kinds can't be used in place of each other.
  - Accept: A compile-fail test that passes a handle of a second test kind where an entity ID is expected doesn't compile.

## Open questions

None.

## References

None.
