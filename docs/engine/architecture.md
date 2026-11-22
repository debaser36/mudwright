---
id: ENG-ARCH
title: Engine architecture
status: review
summary: How Mudwright is structured: engine/game boundary, crate layering, ECS data model, fixed-tick main loop, application states, threading, content logic, error handling, frame budget split, edit/play modes, and the order of subsystem specs.
depends: [ENG-GOAL, ADR-0001, ADR-0002, ADR-0003]
---

# Engine architecture

## Purpose

Defines the structure every subsystem spec builds on, so those specs can be written independently without contradicting each other. It turns the goals and budgets in ENG-GOAL into structural rules, and settles the architecture-level choices that ADR-0001 leaves open.

## Scope

- In: engine/game boundary in code, crate layering and dependency rules, the contract of the data model and entity identity, main loop, frame sequence and timing, application states, input routing, threading model, logic in content, error handling and panic strategy, frame budget split, edit and play modes, the "kept possible" checklist, and the order of subsystem specs.
- Out: subsystem internals and the library choices that belong to them (graphics API, physics library, tools UI, data content text format); these go to subsystem specs and their ADRs. Where this doc states a contract, the named subsystem spec refines it and may not contradict it.

## Design

### Engine/game boundary

Each game is a Rust binary crate that depends on the engine's library crates. The game's `main` builds an engine instance, registers the game's components, systems, query functions, effect types, content kinds, and application states, and hands control to the engine's main loop. The engine never calls game code except through what the game registered.

- Static linking only. Loading game code from a dynamic library is not supported; code hot reload is a non-goal (ENG-GOAL), so a dynamic boundary would buy nothing.
- The test game (ENG-GOAL-001) is a game binary like any other.
- Registration is additive: a game registers individual pieces rather than implementing one fixed `Game` trait, so a new engine hook does not change every game.
- **The cooker runs inside the game binary.** Checking content needs the game's registered component names, query functions, and effect types, which exist only in game code. The cooker is a library that the game binary calls in one of two ways. Started in cook mode, the binary cooks content for the development pipeline and then exits. A release build whose mod list has changed calls it during Boot, on worker threads, to cook the mods (ENG-GOAL-033).

### Crate layering

The engine is a Cargo workspace of library crates, about one per subsystem, arranged in layers. Splitting keeps incremental builds fast (ADR-0001, ENG-ARCH-045). Cargo itself only rules out dependency cycles; a CI check enforces the layer rules (ENG-ARCH-001).

Dependency rules:

- An engine crate depends only on engine crates in lower layers. Same-layer dependencies are not allowed. The rules cover every dependency kind, including dev- and build-dependencies.
- No engine crate depends on a game crate.
- The facade crate is alone in the top layer. It owns the main loop and depends on the editor crate only behind a cargo feature, so release builds can leave the editor out (ENG-GOAL-017). A game enables the editor only through an `editor` feature of its own that forwards to the facade's, off by default, and release builds build each game on its own (`-p <game>`), so feature unification across the workspace can't link the editor into a release binary (ENG-ARCH-046).
- Native code is wrapped once. A crate builds native code if it has a `links` key or a build-dependency on a native build tool: `cc`, `cmake`, `cxx-build`, `nasm-rs`, or `autotools`. The allowlist file, `tools/archcheck/native-allowlist.toml`, holds that tool list, so a new build tool is one added line. Each such crate is used by exactly one workspace crate, the wrapper, which exposes a safe API (ADR-0001); a workspace crate that builds native code itself is its own wrapper. A third-party safe binding may sit between them. Pure Rust bindings to OS APIs, such as `windows-sys`, build no native code and are exempt.
- Render, audio, physics, and the UI toolkit do not depend on the ECS. The world layer extracts what they need, for example what to draw, and passes it through their APIs, so they can be built and tested without a world.
- Games depend on the facade crate, plus any lower crates they need directly.

Every crate in the workspace declares itself in its `Cargo.toml` under `[package.metadata.mudwright]`: an engine crate with its layer, a game crate (such as the test game) with `kind = "game"`, and a workspace tool in `tools/`, such as the crate holding these CI checks, with `kind = "tool"`. No engine or game crate depends on a tool. The CI check reads these declarations, and a crate without one fails the check. Native-code crates that more than one third-party crate legitimately share, such as a compression library, are listed in an allowlist file that the check reads.

The crates and layers below follow from the subsystem specs. Splitting a crate later may add layers.

```mermaid
flowchart TB
    subgraph L5[Layer 5: application]
        facade[mudwright: facade, main loop, application states]
    end
    subgraph L4[Layer 4: front ends]
        editor[editor]
        devtools[devtools: diagnostics view, debug console]
        screens[screens: menus, settings, dialogue, inventory]
    end
    subgraph L3[Layer 3: world]
        world[world: areas, world state, simulation, saves, entities and inventories, dialogue and quests, animation, combat, condition evaluation, effects]
    end
    subgraph L2[Layer 2: subsystems]
        render[render]
        audio[audio]
        physics[physics]
        ui[ui: toolkit]
        content[content: formats, validation, condition language, localization]
    end
    subgraph L1[Layer 1: services]
        platform[platform: window, input, timing]
        assets[assets: file system, packages, streaming I/O]
        ecs[ecs]
        terrain[terrain: source format, cooked layout]
        gltf[gltf: glTF reading for the importers]
        navigation[navigation: Recast and Detour wrapper]
    end
    subgraph L0[Layer 0]
        core[core: math, handles, logging, errors, timers, worker pool]
    end
    L5 --> L4 --> L3 --> L2 --> L1 --> L0
```

The content crate depends on the ECS only for the component registry. It parses and checks content, including conditions and effects, against registered signatures. Evaluating conditions and applying effects happens in the world layer, which can see the world. Game-specific screens, such as a HUD, live in game crates.

Entities and inventories, dialogue and quests, animation, and combat are modules of the world crate, not crates of their own, because they read one another and crates in one layer can't depend on each other.

Localization (ENG-LOC) is part of the content crate. The cooker framework is part of the assets crate (ENG-ASSET) and reaches each subsystem's importers only through functions that subsystem registers, so it needs no dependency on higher crates. The crash helper is a mode of the game binary (ADR-0032), so neither is a crate of its own.

### Data model

The world is an ECS (entity–component–system):

- **Entities** are IDs with no data or behavior of their own.
- **Components** are plain data, attached to entities.
- **Systems** are functions that run over every entity that has a given set of components.

Engine and game both define components and systems; the game registers its own at startup. References between entities are entity IDs, never Rust references, which follows the handle rule in ADR-0001.

The ECS is written for Mudwright (ADR-0002) and lives in its own crate. This section is the ECS's cross-subsystem contract, the part of its design that ADR-0002 places here. The core and ECS spec refines it.

- **Entity IDs** are generational: an index plus a 32-bit generation counter. A stale ID, one whose entity has been despawned, is detected rather than reaching whatever entity reuses the slot. A slot whose generation is exhausted is retired, never reused.
- **Storage** is one sparse set per component type: a dense array of components, plus a map from entity to position in that array. Adding or removing a component touches only that component's storage. Multi-component queries are slower than with archetype tables, which doesn't matter at this scale.
- **Systems** are plain functions that receive the world and a context. There is no automatic ordering, no dependency injection, and no parallel scheduler.
- **Phases**: systems belong to one of four phases: pre-tick, tick, and post-tick run once per simulation tick; render-extract runs once per frame (see Frame sequence). Within a phase, systems run in a fixed list. The engine registers its systems first, in a documented order. A game inserts each of its systems before or after a named engine system, or at the end of the phase. The main thread runs the list in order.
- **Command buffer**: spawns, despawns, and component changes can be queued during iteration and applied afterward.
- **Hierarchy**: an entity can have a parent. Transforms propagate from parent to child, so a sword in a hand or a torch on a wall moves with what holds it.
- **Change detection**: a query can be limited to components changed since a given change epoch. Change epochs are counted separately from simulation ticks, because render-extract runs per frame; the core and ECS spec defines when they advance.
- **Events**: typed event queues let systems send messages, such as "damage dealt" or "door opened", to systems that run later.
- **Component registry**: every component type that can be saved or set by content is registered under a stable name, with its serialization functions. Saves and content refer to components by that name, never by Rust type ID.

#### Entity identity

Runtime entity IDs are reused after a despawn, and world streaming despawns whole areas. So some entities are **persistent entities**: besides its runtime ID, each has a **persistent ID**, and only persistent entities can be saved as entities or referenced across areas. A starting item of a placed carrier has a placed ID derived from its carrier's from the start, but while it hasn't changed it has no runtime entity of its own or area-record entry, and is saved as part of its carrier's definition (ENG-ENT, ADR-0012); a starting item of a carrier spawned during play has a spawned ID (ENG-ENT, Starting items). The spec that spawns an entity decides whether it is persistent, and makes persistent every entity it allows to be saved or referenced across areas: ENG-WORLD for placed entities, ENG-ENT for entities spawned from defining entries. An entity spawned without a persistent ID, such as a projectile, is transient: it isn't saved as an entity and can't be referenced across areas.

- Entities placed by content get a persistent ID derived from their place entry and their name within it, and the starting items of placed carriers one derived from the carrier's (ENG-ENT, Starting items), so content and mods can name them. Both are placed IDs. Names are unique within a place entry. The ID stays the same across loads and builds as long as the place entry and the name do.
- Persistent entities spawned during play, including repeated spawns from one content definition, get a fresh persistent ID from a counter kept in world state.
- The two kinds never collide: persistent IDs are 64-bit, and one bit marks which kind an ID is; ENG-WORLD derives the other 63 bits of placed IDs. Placed IDs are checked for collisions at cook and load time; a collision is reported as invalid content naming both entities.

Saves, and references that may point into another area, store persistent IDs; a reference component stores the persistent ID and caches the runtime ID. Loading a save or an area maps persistent IDs to runtime IDs. Resolving a persistent ID has exactly four outcomes:

| Outcome | Meaning |
| --- | --- |
| Loaded | The entity is in a loaded area; the runtime ID is returned. |
| Not loaded | The entity exists in an area that is not loaded. |
| Gone | The entity was destroyed. |
| Unknown | No entity has this ID: a placed ID missing from the placed-ID index, for example because a content update or a disabled mod removed the entity, or a spawned ID that the counter has never issued, which only a damaged save holds. Reported as a content error naming the reference, or for a spawned ID as a save error; otherwise handled like Gone. |

None of them ever yields another entity. To tell "not loaded" from "gone", world state records the area that holds each persistent entity it has changed, and the persistent IDs of destroyed placed entities; a spawned entity that is in no area record is gone (ENG-SAVE). A placed entity in neither record is in the area the placed-ID index gives for it (ENG-SAVE).

Handed to later specs: the world and areas spec defines how placed IDs are derived, that loading an area skips placed entities in the destroyed record, which surroundings the player needs (the trigger for Hold), and when the area record is updated (an NPC crossing an area boundary, an NPC moving in an unloaded area under plausible simulation, an item carried by the player). The world state and saves spec defines how both records and other state of unloaded areas are stored, and bounds the growth of the destroyed-ID record.

### Main loop and timing

Simulation runs on a fixed timestep, and rendering interpolates between the last two simulation states. This section, with Application states, is the main loop's contract; the main loop and application states spec refines it.

- Gameplay, physics, AI, animation, and daily routines advance only in simulation ticks, each of the same fixed length.
- Each frame adds the real elapsed time to an accumulator and runs as many ticks as fit. Rendering then draws the state interpolated by the remaining fraction of a tick.
- To avoid a spiral of death (ticks taking longer than real time, so more and more ticks pile up), a frame runs at most a maximum number of ticks, a setting the game chooses at registration (ENG-LOOP, Tick timing), drops the whole ticks beyond the maximum, and keeps the fraction of a tick. The game then runs slower than real time instead of freezing. The **dropped-tick count** is the number of whole ticks dropped this way; the timing capture records it per frame (ENG-CORE, Per-phase timers).
- The accumulator only fills in states that run ticks. On entering one, including from another state that runs ticks, it restarts at the fraction of a tick last drawn, so drawn positions don't jump back. The frame that enters one is an entry frame: it discards its frame time and runs no further tick (ENG-LOOP, Accumulator), so the first frame after a pause, a load, or a hold never fast-forwards.
- At a tick rate equal to the display's refresh rate, timing jitter would alternate frames between zero and two ticks. Frame-time snapping prevents most of this: a measured frame time within a small tolerance of a whole number of ticks counts as exactly that many ticks. The differences add up in a carry, which moves into the accumulator once it reaches half a tick, so game time doesn't drift from real time (ENG-LOOP, Accumulator).
- **Interpolation** works on world transforms, after propagation through the hierarchy. An entity that moved discontinuously is drawn at its current transform, not interpolated. A system that teleports an entity, or re-parents it, marks it as teleported, and the mark covers all of its descendants. A newly spawned entity with a transform is marked the same way (ENG-CORE, Hierarchy). The mark is cleared by the next previous-transform copy, right after it copies the entity, so every frame until the next tick draws the entity at its current transform, and the tick after interpolates from there.

ENG-LOOP (Tick timing) sets the defaults for the tick rate, the maximum ticks per frame, and the snapping tolerance, and a game can change all three at registration. The frame budget assumes 60 ticks per second.

#### Reproducibility

Without worker results whose arrival depends on worker timing, the simulation is reproducible across frame rates, given the same starting state and the same input per tick (ENG-ARCH-002):

- The simulation owns its random number generator. Its state is part of world state. Visual-only randomness, such as particle jitter, uses a separate generator outside world state.
- Input reaches ticks as a snapshot per tick (see Input routing). A test hook replaces the platform input and the UI commands with input and UI commands scripted by tick number. Test hooks follow three rules:
  - Hooks that tests of release behavior need, such as scripted input, failure injection, timing captures, and the debug commands that panic on purpose, are in every build, since the budgets are measured on release builds (ENG-GOAL). So the crash path that ships is the one ENG-ARCH-004 tests.
  - In every build, hooks are inactive unless a command-line option turns them on (ENG-ARCH-040). Their inputs, such as a script of input per tick, come through further command-line options, which do nothing without the activating one.
  - Calls that stop or alter the simulation outside normal play, such as freezing it, exist only in development builds.
- In states that run ticks, steps that run once per frame change simulation state only through queues that the next tick drains. Render-extract systems queue no effects and write only transient components; transform propagation's second pass writes only world transforms, which are transient (ENG-ARCH-044). Applying worker results (step 2) is the one exception, which is why results that depend on worker timing are excluded: streamed areas, loaded assets, navmesh tiles, and hot-reloaded content. A reproducibility test pins them through a test hook: every such result the test scene needs is applied before the first tick, and none arrives during the run.

#### Frame sequence

Each frame runs these steps in order on the main thread. Step 3 runs once per simulation tick, from zero up to the maximum ticks per frame, and only in application states that run ticks.

```mermaid
flowchart TB
    T[0. Apply a requested state transition] --> A[1. Poll input; UI handles events]
    A --> B[2. Apply finished worker results]
    B --> C{Tick due, and state runs ticks?}
    C -- yes --> D[3. Pre-tick, tick, post-tick phases]
    D --> C
    C -- no --> S[Serialize a pending save]
    S --> E[4. UI update]
    E --> F[5. Render-extract phase]
    F --> G[6. Send audio commands]
    G --> H[7. Submit rendering]
```

0. **State transition**: a transition requested outside a tick during the previous frame takes effect (see Application states).
1. **Poll**: OS events and input are read. The UI handles edge events first and consumes the ones meant for it; the rest are routed to the simulation (see Input routing).
2. **Apply worker results**: streamed areas, loaded assets, and, in development builds, hot-reloaded content. Spawns and despawns go through a command buffer, flushed after each result. This step is time-sliced: once its slice is spent, the remaining results wait for the next frame. The slice counts each result together with its flush. A single result is never split, so a slice can overrun by one result and its flush; workers prepare results so that applying one is cheap (ENG-ASSET, Apply cost). Hot-reload results share the slice; the frames they wait count toward the hot-reload budget (ENG-GOAL).

   | State | Slice |
   | --- | --- |
   | Boot, Loading, Hold, Edit while it loads the world to edit, and any other state while the surroundings reading (ENG-LOOP, Hold) finds the surroundings the player needs missing, such as Paused entered from Hold | 33 ms, so loading runs at nearly full speed while the window still responds and loading screens animate |
   | Every other state and frame | 1.0 ms, the per-frame budget row |

3. **Simulation**, per tick:
   - Before each tick, every entity's world transform is copied as its previous transform, for interpolation.
   - **Pre-tick**: the tick receives its input snapshot. UI commands and effects deferred from the previous tick are applied here.
   - **Tick**: gameplay, AI, physics, animation, and content logic.
   - **Post-tick**: transform propagation and event queue upkeep.
   - At the end of each phase, queued effects are applied, then command buffers are flushed (see Logic in content).
   - A state transition requested during a tick takes effect right after that tick, and the frame's remaining ticks are skipped. The facade requests Hold after a tick whose post-tick Hold check finds the surroundings the player needs missing (ENG-LOOP, Hold). If the new state runs ticks, the frame is its entry frame (ENG-LOOP, Accumulator). So a teleport into unloaded surroundings enters Hold before anything else runs, and the same frame draws the fade, not the world.
4. **UI update**: screens lay out and draw, reading the world. Player actions become UI commands. In states that run ticks, they are queued for the next tick. In states that don't, such as Paused, they are applied at the end of this step, so equipping an item in a paused inventory shows at once. Screens never change the world except through UI commands.
5. **Render-extract**: transform propagation runs again for changes made since the post-tick pass (ENG-CORE, Hierarchy), visual effects advance by the frame's time step, and systems extract what render needs, interpolating world transforms between the previous and current tick, except for entities marked as teleported. In Hold, the world is not drawn. Nor is it in a frame that finds the surroundings the player needs missing at render-extract, such as after a teleport applied while paused: the Hold state's fade or indicator is drawn instead, beneath the active screens (ENG-LOOP, Hold).
6. **Audio**: playback commands go to the audio thread.
7. **Submit rendering**.

**Saves**: a requested save is serialized on the main thread between step 3 and step 4, at a tick boundary, so it captures a consistent state. The one exception is a transition that unloads the world, which serializes a pending save first, also at a tick boundary (ENG-LOOP, Save point). The edit-mode snapshot is serialized when the transition into Play is applied, also outside any tick (ENG-LOOP, Save point). A worker job then writes the bytes to disk with an atomic replace (ENG-GOAL-013). A save requested while a write is in progress waits for that write to finish. The world state and saves spec sets how long serializing and writing may take.

#### Input routing

Input is either **held state** (keys down, buttons down, stick positions) or **edge events** (a key press or release). Mouse motion and scroll wheel movement are accumulated as deltas and handled like edge events.

- Each edge event goes to at most one consumer, the UI or the simulation, never both; the rules below say when one is discarded instead. The UI handles events first, in step 1; if an active screen consumes one (for example Esc closing the inventory), the simulation doesn't see it. The current application state decides which screens are active.
- Held state is read once per frame, in step 1. Every tick in the frame sees that snapshot. Held state reaches the simulation only through the actions of enabled action sets (ENG-PLAT, Action sets), so a state or screen that doesn't enable a set masks its held inputs as well as its edges.
- Edge events for the simulation are queued and go to the next tick as part of its input snapshot. If a frame runs several ticks, the first tick takes them. If a frame runs no tick in a state that runs ticks, they wait.
- An action that became down without a press edge, because its set was enabled or focus returned while its input was held, gets no release edge either (ENG-PLAT, Action sets), so a press consumed by a screen never sends its release to the simulation.
- When a state that runs ticks is left, edge events still queued for the simulation are discarded. In states that don't run ticks, edge events for the simulation are discarded, not queued. When ticks resume, the first tick reads held state fresh, so a key pressed during a pause doesn't fire on resume, and a key still held is seen as held.

The platform spec defines input devices and bindings; the UI spec defines focus among screens.

### Application states

The engine is always in exactly one application state. The state decides whether step 3 runs, which screens are active, and so where input goes. Every other step runs in every state, so the window stays responsive and loading screens animate.

Built-in states:

| State | World | Ticks run | Notes |
| --- | --- | --- | --- |
| Boot | None | No | Engine and content start up, and changed mods are cooked, until the main menu (ENG-GOAL start budget). |
| Main menu | None | No | |
| Loading | Being loaded | No | Starting a game or loading a save; shows a loading screen. |
| Play | Loaded | Yes | |
| Paused | Loaded | No | Rendering and UI keep running. Each game decides which screens pause, for example the inventory but not dialogue. |
| Hold | Partly loaded | No | Entered from a state that runs ticks whenever the surroundings the player needs are not loaded, for example after a teleport or above the streaming traversal speed (ENG-GOAL-030), and in place of a ticking state requested while they are missing (ENG-LOOP, Transitions). In other states, a frame that finds them missing draws the fade without a transition (see Frame sequence, step 5). Shows a fade or indicator instead of the world. Game time does not pass. |
| Edit | Loaded, after Edit loads it | No | Development builds only (see Edit mode). Entering it from Boot or Main menu loads the world to edit. |
| Exit | Unchanged until shutdown | No | Waits for a save being written, with frames still running, then shuts down. |

Games register more states, such as a cutscene or character creation. Each registered state declares whether ticks run, whether a world is required, and which screens are active.

Engine code, game code, effects, screens, and the editor request transitions through a request queue in the core crate; the facade owns the state machine and applies them. A transition requested during a tick takes effect right after that tick (see Frame sequence, step 3); any other request takes effect at the start of the next frame. Built-in transitions:

| From | To | Trigger |
| --- | --- | --- |
| Boot | Main menu | Startup complete. |
| Boot, Main menu | Edit | A development build starts in edit mode, or the editor is opened from the main menu. |
| Main menu, Play, Paused | Loading | New game, or loading a save. A save is checked (format version, integrity) before the current world is unloaded; if the check fails, the state does not change and an error is shown. |
| Loading | Play | The surroundings of the player are loaded. |
| Play | Paused, and back | A pausing screen opens or closes. |
| Play, or a registered state that runs ticks | Hold, then back or into the converted request's target | The surroundings the player needs are missing, then loaded (ENG-LOOP, Transitions). |
| Hold | Paused, and back | The player pauses during a hold. |
| Paused, Hold | Main menu | Quit to the main menu; the world is unloaded. |
| Any state except Exit | Main menu | A load failure (ENG-LOOP, Loading), such as Loading or Edit failing to load the world. An error is shown. |
| Edit | Play | Starting a play test (see Edit mode). |
| Edit | Main menu | Closing the editor; the world is unloaded. |
| Any state during a play test, except Exit | Edit | Stopping a play test (see Edit mode). During a play test, a request for Main menu becomes one for Edit (ENG-LOOP, Edit). |
| Any | Exit | Quit. A save that is being written finishes first, unless a close request ends the process during Exit (ENG-LOOP, Exit). |

Transitions to and from game-registered states are defined by the game; the engine enforces only that a state requiring a world is entered with one present, and that a request for a state that runs ticks becomes a hold while the surroundings the player needs are missing (ENG-LOOP, Transitions).

### Threading

The engine owns three thread roles: the main thread, the worker pool, and render's present thread. There is no separate render thread.

- **Main thread**: runs the frame sequence.
- **Present thread**: acquires surface images, copies each finished frame into one, and presents it, so a compositor that withholds images never blocks the main thread (ENG-REN, Presentation). It touches only render's output textures and the surface, and holds no world type.
- **Worker pool**: a fixed set of threads that runs jobs from a queue. Jobs include file I/O, decompression, and decoding for world streaming and asset loading; writing serialized saves; and, in release builds, cooking changed mods during Boot (ENG-GOAL-033). Parallel jobs during a frame are added only where profiling shows a budget is missed.
- Only the main thread reads or changes the world. A job receives owned input and returns its result as a message, which the main thread applies in step 2 of the frame sequence. World state never needs locks.
- Registries (components, query functions, effect types, content kinds, states) are complete after startup and never change afterward, so jobs, such as the cooker, may read them from any thread.
- Libraries create their own threads too: the audio output callback, graphics drivers, and the windowing layer. The audio thread exchanges data with the main thread only through message queues, and never reads the world.

Worker count is the number of logical cores minus one, at least two (ENG-ARCH-042). No async runtime; jobs are plain closures.

### Logic in content

Logic inside data content is declarative data: conditions written in the engine's condition language, and effects drawn from a closed set of types (ADR-0003). There is no embedded scripting language. ADR-0003 fixes the language's limits.

How it fits the rest of the architecture:

- **Registries**: the engine and the game register query functions (for conditions) and effect types at startup, in the same way they register components and systems. The content crate holds their signatures, so the cooker (a mode of the game binary) and the loader can check content. Their implementations live in the world layer and in game crates.
- **Evaluation**: conditions are evaluated on the main thread, by systems in the tick phase or by screens during the UI update. They only read the world.
- **Effects**: effects are queued and applied in first-in, first-out order at the end of the phase that queued them. Effects chosen in the UI, such as a dialogue choice, arrive as UI commands: in states that run ticks they are applied in the pre-tick phase of the next tick, otherwise at the end of the UI update. In states that run no ticks, effects deferred from such an application wait for the next tick (ENG-LOOP, Pre-tick queue), so a chain started in Paused applies its first step at once and continues when ticks resume.
- **No cascades within a tick**: effects queued while effects are being applied are deferred to the pre-tick phase of the next tick. A loop between effects therefore advances one step per tick and can't recurse within a tick: each tick applies a finite queue, so one evaluation always terminates, as ADR-0003 requires. A chain that grows from tick to tick, such as an effect that queues two copies of itself, is a content bug the engine can't rule out. It warns once a tick applies more than 1,000 deferred effects (ENG-ARCH-035). The deferred-effect queue holds at most 100,000 effects: an effect deferred while it is full is dropped, with an error naming the entry that queued the most of the dropped ones (ENG-ARCH-038), so a runaway chain stops instead of exhausting memory (ENG-GOAL-032), whatever its fan-out. Only deferred effects count toward these limits, not effects queued by systems or UI commands. When entries tie for the most, the warning and the error name the first in entry ID order. The dropped ones are the newest, and they are gone: a later save doesn't contain them. A tick near the limit takes far longer than its budget; the limit bounds memory, not time, because the chain is already a bug.
- **State**: content logic keeps all persistent state in world-state variables and the deferred-effect queue, which saves capture with the rest of the world.
- **Hot reload**: a reloaded entry replaces its compiled conditions and effects. Running state that refers to the entry follows ENG-DATA (Hot reload).

Conditions and effects are compiled to a small tree form when content is cooked or loaded, not interpreted from text on every evaluation.

### Error handling and panics

The engine tells three kinds of failure apart:

- **Errors** come from outside the code and can be recovered from: invalid content, corrupt assets, failed I/O, a missing translation. They are ordinary `Result` values and are reported as ENG-GOAL defines. Invalid content never ends the process (ENG-GOAL-032).
- **Fatal environment errors** come from outside the code and leave the engine unable to run: no suitable GPU, a window that can't be created, a missing file the engine itself needs, or, during play, a lost GPU device. They are `Result` values too. The engine shows a message naming the problem, in a native message box when no window exists (ENG-PLAT, File system paths), logs it, and exits cleanly with a non-zero exit code. They produce no crash report, because they are not bugs. Unlike after a panic, the world state is sound, so one that happens in Play, or in Paused entered from Play, first writes an autosave at a tick boundary (ENG-REN-034); in any other state none is written.
- **Panics** are bugs in engine or game code. The dev and release profiles, and any other profile that builds a runnable game, use `panic = "abort"`. A panic hook writes a crash report and then the process ends. A panic on any thread, including worker threads and the audio callback, ends the whole process the same way. Test profiles unwind, as Cargo requires; tests are not shipped.

Abort removes the risk of unwinding across a foreign-function boundary (ADR-0001), so FFI wrappers need no unwind guards. No emergency save is written on a panic: the state of a process that hit a bug can't be trusted, and saving it could damage the save chain. The previous save stays intact (ENG-GOAL-013).

Crashes that are not Rust panics, such as a fault inside a C library, a stack overflow, or running out of memory, are left to the diagnostics spec, which also refines the crash report.

The crash report contains the panic message, a backtrace, the last 200 log lines, the build version, and the active mods with their load order; before the mod list has been read, the report says so in place of the mods. It is written to the user data directory; if that fails, to the system's temporary directory, and to standard error where one is attached (Windows GUI builds have none). If a second thread panics while the hook runs, it waits for the first report. Code that parses untrusted input, such as mod content, assets, and save files, denies `unwrap` and `expect` through Clippy lints: the content, assets, and terrain crates, every crate that registers an importer, and the world crate's save-reading module. That removes the most common accidental panics (ENG-ARCH-043), but indexing and arithmetic can still panic, so the malformed-content tests of ENG-GOAL-032 remain the real check.

### Frame budget

The 16.6 ms frame budget from ENG-GOAL is split per subsystem, with headroom. CPU and GPU work in parallel, so each has its own budget. Each subsystem spec designs against its number.

Budgets are measured with per-phase timers that the core crate provides from the first spec onward; the diagnostics spec adds a full profiler later. A frame's **main-thread time** is the time from the start of step 0 to the end of step 7, excluding time spent waiting for the GPU or for presentation. CPU and GPU overlap because up to two frames are in flight: the CPU prepares one frame while the GPU renders the previous one.

The simulation budget is set so that a catch-up frame with two ticks still has headroom against 20 ms, the frame time that keeps the 1% low at or above 50 fps (ENG-GOAL-003). With 5.5 ms of simulation per tick and 7.1 ms of per-frame work:

| Frame | Budgeted main-thread time | Headroom |
| --- | --- | --- |
| One tick | 12.6 ms | 4.0 ms against 16.6 ms |
| Two ticks | 18.1 ms | 1.9 ms against 20 ms |

Frames with three or four ticks only follow a stall, and are not budgeted.

The numbers below assume two frames in flight. They are tuned once the benchmark scene runs, and changing them changes only these tables and the step-2 slice table; requirements refer to them instead of repeating them.

Main thread (CPU), per tick:

| Simulation subsystem | Budget per tick |
| --- | --- |
| Physics and movement | 1.5 ms |
| AI and NPCs | 1.5 ms |
| Animation | 1.3 ms |
| Content logic (conditions, effects, routines) | 0.4 ms |
| Other gameplay | 0.5 ms |
| Engine upkeep (previous-transform copy, flushes, transform propagation, event queue upkeep) | 0.3 ms |
| **Total per tick** | **5.5 ms** |

Main thread (CPU), per frame:

| Subsystem | Budget per frame |
| --- | --- |
| Platform: input and OS events | 0.3 ms |
| Applying worker results (the 1.0 ms slice, see Frame sequence) | 1.0 ms |
| UI update | 1.0 ms |
| Audio commands | 0.3 ms |
| Visual effects simulation (in render-extract) | 0.5 ms |
| Render extraction and submission | 4.0 ms |
| **Total per frame, excluding simulation** | **7.1 ms** |

- **GPU**: 13.5 ms per frame, plus 3.1 ms reserve. The rendering spec splits it across passes.
- **Worker pool**: no per-frame budget. Its throughput target is that streaming keeps up at the streaming traversal speed (ENG-GOAL-007), which the assets and streaming spec designs for.
- **Development only**: edit mode and hot reload are outside these budgets.
- **Not in the tables**: step 0 and the save point do work only in frames with a transition or a save; ENG-LOOP and ENG-SAVE bound that work. ENG-CORE maps every step and task to a row (ENG-CORE, Per-phase timers).

### Edit mode

Edit mode lives in the editor crate (layer 4, excluded from release builds; see Crate layering). It is the Edit application state; Play is entered from it and left back to it.

- Entering play takes an in-memory snapshot of the world through the save system's serialization. Leaving play restores that snapshot, so play never changes the world being edited.
- The snapshot holds what a save holds: world state (see the glossary). Transient state, such as event queues, physics caches, and audio playback, is cleared or rebuilt on restore, and change detection restarts as on a first run (ENG-CORE, World replacement).
- Content edits made during play are kept: they live in source files and reach the world through hot reload, not through world state. On restore, the snapshot is resolved against the current content. With unchanged content, the restored world equals the snapshot exactly. A snapshot that refers to an entry changed or removed during play follows ENG-DATA (Hot reload).
- Restoring the snapshot exercises the save path on every play test, which also serves robustness.

### Kept-possible checklist

ENG-GOAL lists capabilities that are not goals but must stay possible. Every subsystem spec review checks its design against this list, and so does every ADR that touches the named areas.

| Capability | The design keeps it possible if |
| --- | --- |
| Mod scripting | All content logic goes through the registered query functions and effect types (ADR-0003). No content behavior is reachable only through a Rust code path outside those registries. |
| Chinese, Japanese, Korean text | Text is laid out by a shaping library, never by one glyph per character. Line breaking doesn't assume spaces between words. The glyph cache can grow to thousands of glyphs. Fonts support fallback chains. Text input doesn't rule out an input method editor (IME). |
| Lip sync | Voice-over playback exposes the clip's current playback position to animation. The dialogue line format can carry extra data per language, such as a phoneme track. |
| First-person camera | The camera is an entity with components that the game controls. No system assumes the camera is behind the player. Rendering doesn't rule out a separate pass for first-person weapon models. |

### Subsystem spec order

Each spec depends only on specs before it. What each spec covers is in its summary in the [index](../README.md). Within that rule, the goals hardest to retrofit (streaming, content with hot reload, saves, and simulation) come first, ahead of subsystems that can be specified late without rework.

| Order | Spec | ID |
| --- | --- | --- |
| 1 | Core and ECS | ENG-CORE |
| 2 | Platform | ENG-PLAT |
| 3 | Main loop and application states | ENG-LOOP |
| 4 | Assets and streaming | ENG-ASSET |
| 5 | Data content | ENG-DATA |
| 6 | World and areas | ENG-WORLD |
| 7 | World state and saves | ENG-SAVE |
| 8 | Entities and inventories | ENG-ENT |
| 9 | Time and simulation | ENG-SIM |
| 10 | Dialogue and quests | ENG-DLG |
| 11 | Rendering | ENG-REN |
| 12 | Physics and movement | ENG-PHYS |
| 13 | Terrain | ENG-TER |
| 14 | Animation and effects | ENG-ANIM |
| 15 | Combat | ENG-CMB |
| 16 | Audio | ENG-AUD |
| 17 | UI | ENG-UI |
| 18 | Localization | ENG-LOC |
| 19 | Editor | ENG-EDIT |
| 20 | Mods | ENG-MOD |
| 21 | Diagnostics | ENG-DIAG |

Logging, crash reports, and per-phase timers exist from the first spec onward, as part of the core crate.

## Requirements

- **ENG-ARCH-001** (MUST): No engine crate depends on an engine crate in the same or a higher layer, or on a game crate.
  - Accept: A CI check reads each workspace crate's declaration and the dependencies from `cargo metadata`, of every kind, and finds no such dependency. A crate with neither a layer nor a kind (`game` or `tool`) fails the check, and so does an engine or game crate that depends on a tool.
- **ENG-ARCH-002** (MUST): With every timing-dependent worker result applied before the first tick and none arriving during the run, given the same starting state and the same scripted input per tick, the simulation produces the same world state at any frame rate at which no tick is dropped.
  - Accept: With the dropped-tick count 0 in every run, and a test hook that stops ticking after tick 3600, so the frame that runs it runs no further tick and the world state is serialized at that frame's save point, a test scene with the benchmark scene's NPCs and combat but no streaming, with the test hook that applies every worker result the scene needs before tick 1, and with input and UI commands scripted by tick number through the test hook, is run with frame caps of 30 fps, 45 fps, 60 fps, and none. The serialized world state, including the simulation's random state and the in-game clock, is byte-identical in all four runs, made with one build on one machine.
- **ENG-ARCH-003** (MUST): A frame runs at most the maximum number of ticks, and whole ticks beyond the maximum are dropped, while the fraction of a tick is kept.
  - Accept: With the maximum ticks per frame set to 4, the frame that measures an injected stall of 60.5 ticks runs exactly 4 ticks and leaves half a tick, ± 0.02 tick, in the accumulator. The next frame, at an injected 16.7 ms, runs exactly 1 tick and again leaves half a tick ± 0.02 tick.
- **ENG-ARCH-004** (MUST): A Rust panic on any thread writes a crash report before the process exits.
  - Accept: In a release build started with the test-hook option, debug commands that panic on the main thread, on a worker thread, on render's present thread, and in the audio callback each produce a crash report that contains the panic message, a backtrace, the last 200 log lines, the build version, and the active mods with their load order. With the user data directory read-only, the report appears in the temporary directory instead. Two threads panicking at once produce one complete report. After each panic, every save file is byte-identical to before.
- **ENG-ARCH-005** (MUST): A stale entity ID never resolves to another entity.
  - Accept: A test despawns an entity, spawns new entities until its slot is reused, and finds that every lookup through the old ID reports the entity as missing. A test that forces a slot's generation to its maximum finds the slot retired after the next despawn.
- **ENG-ARCH-006** (MUST): Saves store components under their registered name, not by Rust type identity.
  - Accept: A save written by one build loads in a second build in which the component types are declared in a different order and one component type has moved to another module, and the world state matches.
- **ENG-ARCH-007** (MUST): With content unchanged during play, leaving play mode restores the world exactly to its state when play mode began.
  - Accept: In a development build, entering play, moving the player, killing an NPC, and taking an item, then leaving play, yields a world whose serialized state equals the serialized state from before play began.
- **ENG-ARCH-008** (SHOULD): Each subsystem stays within its main-thread budget.
  - Accept: In a timing capture of the benchmark scene, each subsystem's mean time per tick or per frame is at or below its budget in the frame budget tables.
  - Why: The headroom absorbs spikes only if subsystems don't use it on average.
- **ENG-ARCH-009** (MUST): Every condition and effect in content resolves to a registered query function or effect type.
  - Accept: Every condition and effect in the test game's content resolves. A test entry that names an unregistered query function or effect type is reported as invalid content, by the test game's cook mode as ENG-GOAL-010 defines, and at load time as ENG-GOAL-031 defines.
  - Refs: ADR-0003
- **ENG-ARCH-010** (MUST): Only the main thread reads or changes the world.
  - Accept: The world type is neither `Send` nor `Sync`. A compile-fail test that moves the world, or a reference to it, into a worker job does not compile.
- **ENG-ARCH-011** (MUST): Every build profile that builds a runnable game aborts on panic.
  - Accept: A CI check finds `panic = "abort"` in the dev and release profiles and in every custom profile, and finds that every build command in the `justfile` and in CI that builds a runnable game uses one of those profiles.
- **ENG-ARCH-012** (MUST): Every crate that builds native code is used by exactly one workspace wrapper crate, unless it is on the allowlist.
  - Accept: A CI check over the resolved dependency graph of the release build, for the Linux and the Windows target each, finds that every crate with a `links` key or a build-dependency on a native build tool in the allowlist file's tool list is a direct dependency of exactly one workspace crate, or of a single third-party binding that is itself a direct dependency of exactly one workspace crate, unless it is listed in the allowlist file.
- **ENG-ARCH-013** (SHOULD): Rendering stays within its GPU budget.
  - Accept: GPU timer queries over the benchmark scene show a mean GPU frame time of at most the GPU budget in Frame budget.
- **ENG-ARCH-014** (SHOULD): A frame that runs two simulation ticks takes at most 20 ms of main-thread time.
  - Accept: The benchmark scene runs with vsync off, a 60 fps frame cap, and an injected timing jitter of ±1 ms per frame, until at least 1,000 frames with two ticks have occurred; the test fails if they haven't within 200,000 frames. The 99th-percentile main-thread time of those frames is at most 20 ms.
  - Why: Keeps the 1% low at or above 50 fps (ENG-GOAL-003) when jitter causes catch-up frames. The cap makes one tick per frame the norm, and the jitter deliberately exceeds the snapping tolerance (0.2 ms by default, ENG-LOOP, Tick timing), so catch-up frames occur, in roughly 1% of frames, so about 100,000 frames give 1,000 of them. The jitter and the frame counts are test sizes.
- **ENG-ARCH-015** (MUST): Content refers to components by their registered name.
  - Accept: A test entry that sets a component by its registered name takes effect in game. Renaming the Rust type without changing the registered name leaves the entry valid. A test entry with an unknown component name is reported as invalid content as ENG-GOAL-010 and ENG-GOAL-031 define.
- **ENG-ARCH-016** (MUST): A save and load round trip preserves references between entities.
  - Accept: In a test scene, a sword parented to an NPC's hand and an NPC whose target is another NPC are saved and loaded. After loading, the sword's parent and the target reference point at the same entities as before.
- **ENG-ARCH-017** (MUST): A reference to an entity in an unloaded area resolves to "not loaded", and a reference to a destroyed entity resolves to "gone"; no outcome ever resolves to another entity.
  - Accept: An NPC references entities A and B in another area. A is destroyed, then the area is unloaded and new entities reuse its runtime slots. Resolving reports A as "gone" and B as "not loaded". After the area loads again, B resolves to the original entity and A is still "gone".
- **ENG-ARCH-018** (MUST): In states that run ticks, every input edge event goes to at most one consumer, the UI or one simulation tick, and is discarded only as Input routing says. In other states, edge events not consumed by the UI are discarded.
  - Accept: Scripted key presses during frames that run 0, 1, and 4 ticks are each seen by exactly one tick, with none dropped or duplicated. A key press consumed by an open screen reaches no tick. A key press queued in a frame that runs no tick, followed by a pause in the next frame, reaches no tick after resuming. A key pressed and released while paused reaches no tick after resuming; a key pressed while paused and still held is seen as held by the first tick after resuming.
- **ENG-ARCH-019** (MUST): Content edits made during play mode stay in effect after leaving play mode.
  - Accept: Editing a dialogue entry during play, then leaving play, shows the edited dialogue in edit mode and in the next play session.
  - Refs: ENG-DATA-016
- **ENG-ARCH-020** (MUST): Entity names are unique within a place entry.
  - Accept: A test place entry with two entities of the same name is reported as invalid content, naming both locations, at cook time and at load time.
- **ENG-ARCH-021** (MUST): Rendering interpolates world transforms between simulation ticks, except for entities marked as teleported and their descendants.
  - Accept: With an injected fixed frame time of 1/144 s, an entity moving at a constant 5 m/s moves the same distance every frame, within 1%. When its parent is teleported 50 m, neither the parent nor a child entity is ever drawn at an intermediate position, including when the teleport happens in a frame with a tick and the next two frames run none. The frame time, speed, and tolerance are test sizes.
- **ENG-ARCH-022** (MUST): In the Paused and Hold states, world state changes only through applied worker results and UI commands.
  - Accept: In the Paused state, with no streaming or hot reload in progress, 600 frames of menu navigation that issue no UI commands leave the serialized world state unchanged. Equipping one item in the paused inventory then changes only that item and the character's equipment. In Hold, 600 frames of the fade while an area streams in, with no UI commands, change the world state only by that area's spawned entities.
- **ENG-ARCH-023** (RETIRED): Replaced by ENG-ARCH-024; effects no longer cascade within a tick, so there is no depth limit.
- **ENG-ARCH-024** (MUST): Effects queued while effects are being applied are applied in the pre-tick phase of the next tick that runs, not the current one.
  - Accept: A test entry whose effect re-queues itself is applied exactly once per tick over 600 ticks. A chain of two such effects started by a UI command in Paused applies its first step at once and its second in the first tick after resuming.
- **ENG-ARCH-025** (MUST): A placed entity's persistent ID stays the same as long as its place entry and name do.
  - Accept: Cooking the test game twice, and with an unrelated entry added to the same place entry, gives every unchanged placed entity the same persistent ID. A save made with the first cook loads with the second, and references to placed entities still resolve.
- **ENG-ARCH-026** (MUST): A frame time within the snapping tolerance of a whole number of ticks runs exactly that many ticks, except in a frame that moves the carry into the accumulator, and game time never drifts from real time by two ticks or more.
  - Accept: With an injected frame time of one tick ±0.1 ms, uniformly random per frame from a fixed seed, over 10,000 frames, every frame that runs other than one tick is one that moves the carry into the accumulator, and game time differs from real time by less than two ticks throughout. With an injected frame time of one tick + 0.1 ms, 60 ± 1 of 10,000 frames run two ticks, none runs zero, and the difference stays under two ticks. The jitter and frame counts are test sizes.
- **ENG-ARCH-027** (MUST): A fatal environment error shows a message naming the problem and exits cleanly.
  - Accept: Starting the test game with GPU adapter selection forced to fail, with an engine file it requires removed, and with window creation forced to fail, each shows a message naming the problem, exits with a non-zero code, and writes no crash report. The same holds for the device-loss test hook in Play and in the main menu, whose autosave ENG-REN-034 tests.
- **ENG-ARCH-028** (MUST): Games can register application states, each declaring whether simulation ticks run.
  - Accept: The test game registers a cutscene state that runs ticks and routes input to a cutscene screen. While it is active, NPCs keep moving and no player input reaches a tick, including a movement key held from before the cutscene began.
- **ENG-ARCH-029** (MUST): Every simulation tick in a frame sees the held input state read at the start of that frame.
  - Accept: A key held through a frame with 4 ticks is seen as held by all 4. A key released during that frame is seen as held by all 4 and as released by the first tick of the next frame.
- **ENG-ARCH-030** (MUST): A state transition requested during a tick takes effect right after that tick, before any further tick and before render-extract.
  - Accept: A teleport into an unloaded area during the first tick of a frame that would run 4 ticks runs no further tick in that frame, and the frame draws the fade without any world geometry. Over 20 such teleports, no submitted frame contains geometry from an unloaded area. A transition from Play to a registered state that runs ticks, requested in the first of 4 due ticks, runs no further tick in that frame, and the registered state's first tick runs in a later frame.
  - Refs: ENG-GOAL-030
- **ENG-ARCH-031** (MUST): A placed persistent ID missing from the placed-ID index, or a spawned one the counter has never issued, resolves to "unknown" and is reported: a placed ID as a content error, a spawned ID as a damaged save.
  - Accept: A save references a placed entity; the entity is then removed from the test content and the content cooked again. Loading the save resolves the reference to "unknown", logs an error naming the reference, and the game keeps running. A save edited by a test hook to reference a spawned ID above the counter's value resolves it to "unknown" and logs a save error naming the reference.
- **ENG-ARCH-032** (MUST): A collision between placed persistent IDs is reported as invalid content.
  - Accept: Two placed entities whose IDs are forced to collide through a test hook on the derivation are reported as invalid content naming both, at cook time and at load time.
- **ENG-ARCH-033** (RETIRED): Duplicated ENG-LOOP-018, which owns the entry-frame rule.
- **ENG-ARCH-034** (RETIRED): Duplicated ENG-LOOP-024, which owns the failed save check.
- **ENG-ARCH-035** (SHOULD): When more than 1,000 deferred effects are applied in one tick, a warning names the entry that queued the most of them, once per entry per process run.
  - Accept: A test entry whose effect queues two copies of itself logs one warning naming the entry within 11 ticks of the chain's first effect, and no further warning for it during that process run.
  - Why: A growing chain is a content bug that would otherwise show only as a slow game.
- **ENG-ARCH-036** (SHOULD): In Boot, Loading, and Hold, frames stay short enough for the window to respond and loading screens to animate.
  - Accept: Loading a save made in the benchmark scene, a 2 km teleport into Hold, the same teleport with the player pausing during the hold, and a Boot with a changed mod list each have at least 95% of their frames in Loading, Hold, Boot, or Paused entered from Hold take at most 50 ms of main-thread time, and none take more than 1 s.
  - Why: The 1 s limit stays well below the time after which an OS reports a window as not responding.
- **ENG-ARCH-037** (MUST): The render, audio, physics, and UI toolkit crates don't depend on the ECS crate.
  - Accept: The ENG-ARCH-001 CI check finds the ECS crate among the dependencies of none of the four crates, directly or indirectly, of every dependency kind.
- **ENG-ARCH-038** (MUST): The deferred-effect queue holds at most 100,000 effects; effects deferred while it is full are dropped, and an error names the entry that queued the most of the dropped ones, once per entry per process run.
  - Accept: A test entry whose effect queues two copies of itself, and one whose effect queues 1,000 copies of itself, each run for 100 ticks; the queue never holds more than 100,000 effects, and each logs one error naming its entry.
- **ENG-ARCH-039** (MUST): Effects queued by systems are applied in the order they were queued, at the end of the phase that queued them.
  - Accept: Three tick-phase test systems each queue one effect that appends its system's name to a world-state list. After the tick phase, and before any post-tick system runs, the list holds the three names in system order.
  - Why: Determinism (ENG-ARCH-002). The other ordering contracts are covered elsewhere: system insertion by ENG-CORE-014, pre-tick order by ENG-LOOP-013, flushes by ENG-CORE-015, and fixed registries by ENG-CORE-022.
- **ENG-ARCH-040** (MUST): A build started without the test-hook command-line option ignores every test hook.
  - Accept: A release build of the test game started with the options for a scripted-input file and for a debug command that panics, but without the activating option, moves no character, writes no crash report, and logs once per hook per process run that it ignored the hook.
- **ENG-ARCH-041** (MUST): In the states and frames that the step-2 slice table gives the per-frame slice, step 2 spends at most that slice per frame, plus the time of the one result, with its flush, that overran it.
  - Accept: In a timing capture of the benchmark scene with a test hook that times each applied result with its flush, no frame's step-2 time, flushes included, exceeds the per-frame slice plus the longest single result with its flush applied in that frame.
- **ENG-ARCH-042** (MUST): The worker pool has one thread fewer than the machine's logical cores, and at least two.
  - Accept: With the logical core count reported as 12, 3, and 2 through a test hook, the pool starts 11, 2, and 2 workers.
- **ENG-ARCH-043** (MUST): Code that parses untrusted input denies `unwrap` and `expect` through Clippy lints.
  - Accept: CI runs Clippy with `clippy::unwrap_used` and `clippy::expect_used` denied in the content, assets, and terrain crates, in every crate that registers an importer, and in the world crate's save-reading module, and a test commit adding an `unwrap` call to any of them fails CI.
- **ENG-ARCH-044** (MUST): A render-extract system that queues an effect or writes a component that isn't transient panics, naming the system and the effect or component.
  - Accept: In unwinding tests, a test render-extract system that queues an effect, and one that writes a serializable test component, each panic with a message naming the system and the effect or component. One that writes a transient component doesn't.
  - Why: Reproducibility (ENG-ARCH-002): render-extract runs once per frame, so a change it made to simulation state would depend on the frame rate.
- **ENG-ARCH-045** (SHOULD): An incremental build of the test game after a one-line change in the world crate takes at most 10 s.
  - Accept: On the reference machine under Linux, in the dev shell with the `dev` profile, after a full build, changing one line inside a function body of the world crate and building the test game takes at most 10 s, median of 5 runs.
  - Why: The world crate holds most gameplay modules and changes most often; 10 s keeps the edit-and-run loop short for a part-time developer.
- **ENG-ARCH-046** (MUST): A release build of a game links no editor code, whatever else the workspace builds.
  - Accept: A CI check reads `cargo metadata` and finds the editor crate only as an optional dependency of the facade, enabled by the facade's `editor` feature, and finds that no game enables that feature by default. After `cargo build --workspace` with the test game's `editor` feature on, `cargo tree -p <game> -e normal` with default features shows no editor crate, for each shipped game.
  - Refs: ENG-GOAL-017

## Open questions

None.

## References

- [Fix Your Timestep!](https://gafferongames.com/post/fix_your_timestep/), Glenn Fiedler: fixed timestep with interpolation.
- [How to make your game run at 60 fps](https://medium.com/@tglaiel/how-to-make-your-game-run-at-60fps-24c61210fe75), Tyler Glaiel: frame-time snapping.
