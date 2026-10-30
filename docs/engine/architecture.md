---
id: ENG-ARCH
title: Engine architecture
status: review
summary: How Mudwright is structured: engine/game boundary, crate layering, ECS data model, fixed-tick main loop, threading, content logic, error handling, frame budget split, edit/play modes, and the order of subsystem specs.
depends: [ENG-GOAL, ADR-0001, ADR-0002, ADR-0003]
---

# Engine architecture

## Purpose

Defines the structure every subsystem spec builds on, so those specs can be written independently without contradicting each other. It turns the goals and budgets in ENG-GOAL into structural rules, and settles the architecture-level choices that ADR-0001 leaves open.

## Scope

- In: engine/game boundary in code, crate layering and dependency rules, data model, main loop and timing, threading model, logic in content, error handling and panic strategy, frame budget split, edit and play modes, the "kept possible" checklist, and the order of subsystem specs.
- Out: subsystem internals and the library choices that belong to them (graphics API, physics library, tools UI, data content text format); these go to subsystem specs and their ADRs.

## Design

### Engine/game boundary

Each game is a Rust binary crate that depends on the engine's library crates. The game's `main` builds an engine instance, registers the game's components, systems, and content kinds, and hands control to the engine's main loop. The engine never calls game code except through what the game registered.

- Static linking only. Loading game code from a dynamic library is not supported; code hot reload is a non-goal (ENG-GOAL), so a dynamic boundary would buy nothing.
- The test game (ENG-GOAL-001) is a game binary like any other.
- Registration is additive: a game registers individual pieces rather than implementing one fixed `Game` trait, so a new engine hook does not change every game.

### Crate layering

The engine is a Cargo workspace of roughly 8–12 library crates, about one per subsystem, arranged in layers. Splitting keeps incremental builds fast (ADR-0001), and Cargo enforces the dependency rules.

Dependency rules:

- A crate depends only on crates in lower layers. Same-layer dependencies are not allowed.
- No engine crate depends on a game crate.
- The editor crate sits in the top layer. Only the facade depends on it, behind a cargo feature, so release builds can leave it out (ENG-GOAL-017).
- Each C or C++ library is wrapped in exactly one crate that exposes a safe API (ADR-0001). No other crate calls it directly.
- Games depend on the facade crate, plus any lower crates they need directly.

Assumption: the layers and crates below. The final list is fixed once the subsystem specs exist.

```mermaid
flowchart TB
    subgraph L4[Layer 4: application]
        facade[mudwright: facade, main loop]
        editor[editor]
    end
    subgraph L3[Layer 3: world]
        world[world: world state, simulation, saves]
        ui[ui]
    end
    subgraph L2[Layer 2: subsystems]
        render[render]
        audio[audio]
        physics[physics]
        content[content: data content, validation, localization]
    end
    subgraph L1[Layer 1: services]
        platform[platform: window, input, timing]
        assets[assets: file system, packages, streaming I/O]
        ecs[ecs]
    end
    subgraph L0[Layer 0]
        core[core: math, handles, logging, errors, worker pool]
    end
    L4 --> L3 --> L2 --> L1 --> L0
```

Subsystems in layer 2 do not know about the ECS. The world layer extracts what they need (for example, what to draw) and passes it through their APIs, so render, audio, and physics can be built and tested without a world.

### Data model

The world is an ECS (entity–component–system):

- **Entities** are IDs with no data or behavior of their own.
- **Components** are plain data, attached to entities.
- **Systems** are functions that run over every entity that has a given set of components.

Engine and game both define components and systems; the game registers its own at startup. References between entities are entity IDs, never Rust references, which follows the handle rule in ADR-0001.

The ECS is written for Mudwright (ADR-0002) and lives in its own crate. Its design:

- **Entity IDs** are generational: an index plus a generation counter. A stale ID, one whose entity has been despawned, is detected rather than reaching whatever entity reuses the slot.
- **Storage** is one sparse set per component type: a dense array of components, plus a map from entity to position in that array. Adding or removing a component touches only that component's storage. Multi-component queries are slower than with archetype tables, which doesn't matter at this scale.
- **Systems** are plain functions that receive the world and a context. Engine and game add them to named phases in an explicit order, and the main thread runs them in that order. There is no automatic ordering, no dependency injection, and no parallel scheduler.
- **Command buffer**: spawns, despawns, and component changes can be queued during iteration and applied afterward. Streaming loads and unloads areas this way.
- **Hierarchy**: an entity can have a parent. Transforms propagate from parent to child, so a sword in a hand or a torch on a wall moves with what holds it.
- **Change detection**: a query can be limited to components changed since a given tick.
- **Events**: typed event queues let systems send messages, such as "damage dealt" or "door opened", to systems that run later.
- **Component registry**: every component type that can be saved or set by content is registered under a stable name, with its serialization functions. Saves and content refer to components by that name, never by Rust type ID.

Assumption: the phases are pre-tick, tick, post-tick, and render-extract. The ECS is written in safe Rust: storages are type-erased as boxed trait objects, and mutable access to several storages at once uses disjoint borrows from the storage map, not `unsafe` or `RefCell`. Change detection stores the last-changed tick per component, and events last two ticks, so a system that runs before the sender in the next tick still sees them.

### Main loop and timing

Simulation runs on a fixed timestep, and rendering interpolates between the last two simulation states.

```mermaid
flowchart LR
    A[Poll input and OS events] --> B{Accumulated time >= tick?}
    B -- yes --> C[Run one simulation tick]
    C --> B
    B -- no --> D[Render, interpolating between the last two ticks]
    D --> A
```

- Gameplay, physics, AI, and daily routines advance only in simulation ticks, each of the same fixed length.
- Each frame adds the real elapsed time to an accumulator and runs as many ticks as fit. Rendering then draws the state interpolated by the remaining fraction of a tick.
- To avoid a spiral of death (ticks taking longer than real time, so more and more ticks pile up), a frame runs at most a fixed number of ticks and drops the rest of the accumulated time. The game then runs slower than real time instead of freezing.
- Fixed ticks make the scripted benchmark run (ENG-GOAL) reproducible across frame rates.

Assumption: 60 ticks per second, and at most 4 ticks per frame.

### Threading

There are two kinds of thread: the main thread and a worker pool. There is no separate render thread.

- **Main thread**: polls input and OS events, runs simulation ticks, and submits rendering, in that order each frame (see Main loop and timing).
- **Worker pool**: a fixed set of threads that runs jobs from a queue. Jobs include file I/O, decompression, and decoding for world streaming and asset loading, plus cooking mods in release builds (ENG-GOAL-033). Parallel jobs during a frame are added only where profiling shows a budget is missed.
- Only the main thread changes the world. A job receives owned input and returns its result as a message. The main thread applies results at a fixed point in the frame, so world state never needs locks.

Assumption: worker count is the number of logical cores minus one, at least two. No async runtime; jobs are plain closures.

### Logic in content

Logic inside data content is declarative data: conditions written in the engine's condition language, and effects drawn from a closed set of types (ADR-0003). There is no embedded scripting language. ADR-0003 fixes the language's limits.

How it fits the rest of the architecture:

- **Registries**: the engine and the game register query functions (for conditions) and effect types at startup, in the same way they register components and systems.
- **Evaluation**: conditions are evaluated by systems during simulation ticks. They only read the world, so they can run anywhere.
- **Effects**: effects are queued as commands and applied on the main thread at a fixed point in the tick, like ECS command buffers.
- **State**: content logic keeps all persistent state in world-state variables, which saves capture with the rest of the world.
- **Hot reload**: a reloaded entry replaces its compiled conditions and effects. Running state that refers to the entry follows Q-007.

Assumption: conditions and effects are compiled to a small tree form when content is cooked or loaded, not interpreted from text on every evaluation.

### Error handling and panics

The engine tells two kinds of failure apart:

- **Errors** come from outside the code: invalid content, corrupt assets, failed I/O, a missing translation. They are ordinary `Result` values, are reported as ENG-GOAL defines, and never end the process (ENG-GOAL-032).
- **Panics** are bugs in engine or game code. Every build profile uses `panic = "abort"`. A panic hook writes a crash report and then the process ends.

Abort removes the risk of unwinding across a foreign-function boundary (ADR-0001), so FFI wrappers need no unwind guards. No emergency save is written on a panic: the state of a process that hit a bug can't be trusted, and saving it could damage the save chain. The previous save stays intact (ENG-GOAL-013).

Assumption: the crash report contains the panic message, a backtrace, the last 200 log lines, the build version, and the active mods with their load order. It is written to the user data directory. Content-handling crates deny `unwrap` and `expect` through Clippy lints, so content input can't panic by accident.

### Frame budget

The 16.6 ms frame budget from ENG-GOAL is split per subsystem, with a reserve. CPU and GPU work in parallel, so each has its own budget. Each subsystem spec designs against its number. The profiler reports time per subsystem, so overspending shows up in the benchmark scene.

Assumption: all numbers below. They are tuned once the benchmark scene runs, and changing them changes only this table.

Main thread (CPU), per frame, with one simulation tick:

| Subsystem | Budget |
| --- | --- |
| Platform: input and OS events | 0.3 ms |
| Simulation: physics and movement | 2.0 ms |
| Simulation: AI and NPCs | 2.0 ms |
| Simulation: animation | 1.5 ms |
| Simulation: content logic (conditions, effects, routines) | 0.5 ms |
| Simulation: other gameplay | 1.0 ms |
| Applying streamed data | 1.0 ms |
| UI | 1.0 ms |
| Audio (main-thread side) | 0.3 ms |
| Render extraction and submission | 4.0 ms |
| Reserve | 3.0 ms |
| **Total** | **16.6 ms** |

- **GPU**: 13.5 ms per frame, plus 3.1 ms reserve. The rendering spec splits it across passes.
- **Worker pool**: no per-frame budget. Its throughput target is that streaming keeps up at the streaming traversal speed (ENG-GOAL-007), which the assets and streaming spec designs for.
- **Catch-up frames**: a frame that runs two simulation ticks spends the reserve. A run of such frames can cause a hitch, which ENG-GOAL-007 forbids during streaming, so the simulation subsystems need headroom against their budgets.
- **Development only**: edit mode and hot reload are outside these budgets.

### Edit mode

Edit mode lives in the editor crate (top layer, excluded from release builds; see Crate layering). The engine is either in edit mode or in play mode.

- Entering play mode takes an in-memory snapshot of the world through the save system's serialization. Leaving play mode restores that snapshot, so play never changes the world being edited.
- Content edits made during play are kept: they live in source files and reach the world through hot reload, not through world state.
- Restoring the snapshot exercises the save path on every play test, which also serves robustness.

Assumption: in edit mode, simulation ticks are paused. Rendering, input, and hot reload keep running.

### Kept-possible checklist

ENG-GOAL lists capabilities that are not goals but must stay possible. Every subsystem spec review checks its design against this list, and so does every ADR that touches the named areas.

Assumption: all checks below, for confirmation in review.

| Capability | The design keeps it possible if |
| --- | --- |
| Mod scripting | All content logic goes through the registered query functions and effect types (ADR-0003). No content behavior is reachable only through a Rust code path outside those registries. |
| Chinese, Japanese, Korean text | Text is laid out by a shaping library, never by one glyph per character. Line breaking doesn't assume spaces between words. The glyph cache can grow to thousands of glyphs. Fonts support fallback chains. Text input doesn't rule out an input method editor (IME). |
| Lip sync | Voice-over playback exposes the clip's current playback position to animation. The dialogue line format can carry extra data per language, such as a phoneme track. |
| First-person camera | The camera is an entity with components that the game controls. No system assumes the camera is behind the player. Rendering doesn't rule out a separate pass for first-person weapon models. |

### Subsystem spec order

Specs follow the crate layers from the bottom up, so each one builds on accepted ones. The goals that are hardest to retrofit, streaming, content with hot reload, and saves, come as early as their layer allows.

| Order | Spec | Covers |
| --- | --- | --- |
| 1 | Core and ECS | Entity IDs, storage, systems and phases, command buffer, hierarchy, change detection, events, component registry. |
| 2 | Platform | Window, input, timing, file system paths, the Windows build (ADR-0001). |
| 3 | Assets and streaming | Packages, asset lifetime, background loading, cooking. |
| 4 | Data content | The text format, validation, hot reload, and the condition language (ADR-0003). |
| 5 | World state and saves | World-state variables, save format, versioning and migration, edit/play snapshots. |
| 6 | Time and simulation | In-game clock, daily routines, full and plausible simulation. |
| 7 | Rendering | 3D rendering, cameras, the GPU budget split. |
| 8 | Physics and movement | Collision and character movement. |
| 9 | Animation and combat | Character animation, hit detection, projectiles, visual effects, combat AI. |
| 10 | Audio | Sound effects, music, and voice-over. |
| 11 | UI | Menus, settings, dialogue and inventory screens. |
| 12 | Localization | Keys, fallback, text shaping, the translation exchange format. |
| 13 | Editor | Edit mode and its panels. |
| 14 | Mods | Load order, conflicts, cooking mods in release builds. |
| 15 | Diagnostics | Logging, profiling, crash reports. |

Assumption: placing time and simulation right after saves, which the interview did not cover explicitly. Each spec gets its ID when it is created. Logging and crash reports exist from the first spec onward, as part of the core crate; the diagnostics spec specifies them fully at the end.

## Requirements

- **ENG-ARCH-001** (MUST): No engine crate depends on a crate in the same or a higher layer, or on a game crate.
  - Accept: A CI check over `cargo metadata` finds no such dependency in the workspace.
- **ENG-ARCH-002** (MUST): Simulation advances in fixed-length ticks, independent of the frame rate.
  - Accept: The benchmark scene, run with frame caps of 30 fps, 60 fps, and none, leaves every fully simulated NPC at the same position after 3600 ticks, within 1 cm. Assumption: tick count and tolerance.
- **ENG-ARCH-003** (MUST): A frame runs at most the maximum number of ticks, and the rest of the accumulated time is dropped.
  - Accept: An injected 1 s stall is followed by one frame with exactly 4 ticks, and frames after it return to normal. Assumption: the maximum is 4.
- **ENG-ARCH-004** (MUST): A panic writes a crash report before the process exits.
  - Accept: A debug command that panics produces a crash report that contains the panic message, a backtrace, and the active mods.
- **ENG-ARCH-005** (MUST): A stale entity ID never resolves to another entity.
  - Accept: A test despawns an entity, spawns new entities until its slot is reused, and finds that every lookup through the old ID reports the entity as missing.
- **ENG-ARCH-007** (MUST): Leaving play mode restores the world to its state when play mode began.
  - Accept: In a development build, entering play, moving the player, killing an NPC, and taking an item, then leaving play, yields a world whose serialized state equals the serialized state from before play began.
- **ENG-ARCH-008** (SHOULD): Each subsystem stays within its main-thread budget.
  - Accept: In a profiler capture of the benchmark scene, each subsystem's mean time per frame is at or below its budget in the frame budget table.
  - Why: The reserve absorbs spikes only if subsystems don't use it on average.
- **ENG-ARCH-009** (MUST): Content logic never runs code outside the registered query functions and effect types.
  - Accept: Every condition and effect in the test game's content resolves at cook time to a registered query function or effect type, and the cook fails with a positioned error for a test entry that names an unregistered one.
  - Refs: ADR-0003
- **ENG-ARCH-006** (MUST): Components are saved and referenced by content under their registered name, not by Rust type identity.
  - Accept: A save written by one build loads in a second build in which the component types are declared in a different order and one component type has moved to another module, and the world state matches.

## Open questions

- Q-007: running state when hot-reloaded content changes its definition. Affects how a reloaded entry replaces its compiled conditions and effects (Logic in content).
- Q-010: how long saving may take, and whether it may hitch. Affects the frame budget and the snapshot taken when entering play mode.

## References

None.
