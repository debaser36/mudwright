---
id: ENG-CORE
title: Core and ECS
status: review
summary: The core crate's services (math, handles, errors, logging, timers, worker pool, transition requests) and the ECS in implementable detail, refining the contract in ENG-ARCH.
depends: [ENG-ARCH, ADR-0001, ADR-0002, ADR-0004, ADR-0033, ADR-0034, ADR-0035]
---

# Core and ECS

## Purpose

Specifies the two lowest engine crates: core (layer 0), which every other crate depends on, and the ECS (layer 1), which holds the world. It refines the ECS contract in ENG-ARCH (Data model) to the level of detail needed to implement it, and fixes the core services that later specs build on, so they don't each invent their own.

## Scope

- In: core crate services (math, handles, errors, logging, per-phase timers, profiling span macros, worker pool, transition request queue) and the ECS: entities, components and the component registry, storage, queries, global state, systems and phases, command buffer, hierarchy, change and removal detection, events.
- Out: save format and serialization of world state (world state and saves spec); derivation of persistent IDs (world and areas spec); main loop and application states (main loop spec); the timing overlay, full profiler, crash reports beyond ENG-ARCH, and crashes that are not panics (diagnostics spec).

## Design

### Core crate

The core crate is layer 0 (ENG-ARCH, Crate layering). It holds the services every other crate needs, so that later specs use one shared version instead of each defining their own. The diagnostics spec later refines logging and crash reports; it extends the APIs defined here rather than replacing them.

#### Math

World positions follow ADR-0004: a root entity's `Transform` is relative to its region's origin. The core crate re-exports glam's f32 vector, quaternion, matrix, and affine types, which all engine and game crates use, so no subsystem defines its own. Only core depends on glam, at a pinned version (ADR-0034).

#### Handles

Long-lived references between engine objects are handles, not Rust references (ADR-0001). The core crate provides one generic generational handle, an index plus a generation, with the stale-handle detection that ENG-ARCH requires of entity IDs. Entity IDs, and later asset handles and other pooled objects, are built on it.

A handle is 64-bit, a 32-bit index plus the 32-bit generation from ENG-ARCH, and handles of different kinds are distinct types, so an asset handle can't be passed where an entity ID is expected. Handles compare, order, and hash by index, then generation, and there is no null handle; absence is an `Option`.

#### Errors

Errors and fatal environment errors are `Result` values (ENG-ARCH, Error handling and panics). The core crate defines what they share:

- A content location type (see glossary): the file, the position within it, the entry, and the mod for mod content. Every content and asset error carries one, so the reporting rules of ENG-GOAL-010 and ENG-GOAL-031 are met in one place.
- A marker that distinguishes a fatal environment error from a recoverable one, which the facade uses to decide between reporting and a clean exit.

Each crate defines its own error enum for its API, and the core crate provides only the shared location type and the fatal marker; no catch-all dynamic error type crosses crate boundaries.

#### Logging

Engine and game code log through the macros of the `log` crate. Third-party libraries that use `log`, such as graphics and windowing crates, end up in the same log. The core crate owns the sink:

- A log file in the user data directory, replaced on each game start, with the previous run's file kept as one backup. Cook mode doesn't touch it and logs to standard error and to its own `cook.log` next to it, replaced on each cook; the crash helper's log belongs to ENG-DIAG. The log file is `log.txt` and its backup `log.previous.txt`.
- Standard error, where one is attached.
- A ring buffer holding the log lines the crash report contains, as many as ENG-ARCH's crash report assumes (ENG-ARCH, Error handling and panics).

Any thread may log, except the audio callback, which must never wait: it sends its messages to the main thread through a queue of at most 1,024 messages, which the main thread logs in step 1. A message sent while the queue is full is dropped and counted like a line beyond the buffer's limit (see below). If the log file can't be opened or written, for example in a read-only user data directory, logging continues to standard error and the ring buffer, and one warning says so; the game keeps running.

The core crate installs the panic hook and writes the crash report that ENG-ARCH defines (Error handling and panics), with its fallback order and its rule for a second panicking thread. The hook flushes the log file before it writes the report, so the lines logged before a panic are on disk even though the process aborts, unless another thread holds the buffer (see below).

Crates above core register report sections at startup and update their text when it changes, such as the build version from the facade and the active mods with their load order from the content crate; the hook writes each section's latest text in registration order. The ring buffer is read from a lock-free snapshot, so the report always contains its lines.

Profiling spans are not part of logging. The core crate holds the span macros and the profiler backend, and offers an intake through which render passes its GPU timestamps to the profiler (ADR-0033); ENG-DIAG specifies the full profiler and its requirements.

There are five levels (error, warn, info, debug, trace), with info as the default in release builds and debug in development builds; no level is compiled out of any build. The platform spec defines the user data directory.

A per-crate override of the level is set by the `MUDWRIGHT_LOG` environment variable, in the form `info,render=trace`. The filter applies to every sink. The value is a comma-separated list of items, each a level or `name=level`, with spaces around an item ignored and levels matched without regard to case; a bare level sets the default, and a name is an engine crate's name without its `mudwright_` prefix, or another crate's name. A name covers every log target that starts with it as the first path segment, so `render` covers `render::passes`. Targets are matched with the `mudwright_` prefix removed and with `-` and `_` treated alike, so `render` covers the engine's `mudwright_render::passes`. A name given twice takes its last level. An empty or unset variable means the defaults, without a warning. A value with an unknown level or an empty item is malformed: it is ignored with one warning, and the defaults apply.

A name that is both an engine crate's short name and another crate's name, such as `ui`, refers to the engine crate; the other crate is then reached only through the bare default level.

A log call formats its line on the calling thread and appends it to an in-memory buffer; a worker job writes the buffer to the file, so the main thread never waits for file I/O. The time a log call takes counts toward the step that makes it.

The job that writes the buffer is urgent, so it neither waits behind background work nor is dropped at Exit. The main thread submits it at the end of step 7 of every frame in which the buffer isn't empty and no log-writer job is queued or running, so at most one is queued or running at a time and lines reach the file in logging order. The job takes a batch of lines out of the buffer under the buffer's lock, appends it to the file, which is opened for appending, and repeats until the buffer is empty, so lines logged while it runs are written by it too. Before the worker pool starts and after it stops, lines stay in the buffer. A clean exit and an exit on a fatal environment error write the buffer to the file on the main thread after the pool stops. A close request that ends the process during Exit (ENG-LOOP, Exit) waits up to 100 ms for a running log-writer job to finish, then writes what is left in the buffer on the main thread. Only if the job is still running after 100 ms, for example on a stalled disk, can the one batch it holds be lost. The buffer holds at most 4 MiB; lines beyond that are dropped and counted, and the count is logged once there is room again. The panic hook never waits for the buffer: if another thread holds it, the hook writes the crash report from the ring buffer and skips flushing the file.

#### Per-phase timers

The core crate times each step of the frame sequence and each simulation subsystem in ENG-ARCH's frame budget tables. Timers are compiled into every build, release included, so the benchmark runs on the build that ships and players can capture timings for a bug report.

- Step timers don't overlap. Subsystem timers nest inside the step that runs them: the simulation subsystems inside step 3, and visual effects simulation inside step 5.
- Every system in the pre-tick, tick, and post-tick phases is registered with the simulation subsystem it counts toward, one row of ENG-ARCH's per-tick budget table. Engine systems name theirs; a game system that names none counts as other gameplay. A subsystem's time is the sum of its systems' times and of the engine work the table below assigns to it.
- Every render-extract system is registered with one of two rows of the per-frame table: visual effects simulation, or render extraction and submission. A system that names none counts as render extraction and submission. A system registered with a row its phase doesn't allow is a bug and panics at startup, naming the system and the row.

Every step and every piece of engine work that isn't a system counts toward one row of ENG-ARCH's frame budget tables:

| Work | Row |
| --- | --- |
| Step 0: applying a transition and its hooks | None: outside the per-frame budget (ENG-ARCH, Frame budget) |
| Step 1: OS events, input, and the UI's edge events | Platform: input and OS events |
| Step 2: applying worker results, and their flushes | Applying worker results |
| Previous-transform copy, command buffer flushes, transform propagation in post-tick, event queue upkeep | Engine upkeep |
| Applying queued and deferred effects at phase ends and in pre-tick | Content logic |
| Applying UI commands in pre-tick | Other gameplay |
| Any other main-thread work in step 3, such as the tick loop and timer bookkeeping | Engine upkeep |
| Save point | None: bounded by the capture budget (ENG-SAVE) |
| Step 4: UI update, and UI commands applied in states that run no ticks, with the effects they queue | UI update |
| Step 5: render-extract systems registered with visual effects simulation | Visual effects simulation |
| Step 5: the rest, transform propagation's second pass included, and step 7 | Render extraction and submission |
| Step 6 | Audio commands |

- Time spent waiting for the GPU or for presentation is timed separately and excluded from the step it occurs in, matching ENG-ARCH's definition of main-thread time.
- The main-thread time is measured on its own: two clock reads, at the start of step 0 and at the end of step 7, minus the waits, not the sum of the step timers. Step 3's time and each per-tick subsystem's time are summed over the frame's ticks.
- A **timing capture** writes the times of a chosen number of frames to a file. Core provides the call that starts one and a test hook that triggers it; how a player starts one, for a bug report, belongs to the diagnostics spec. Each row is one frame: the frame index, the number of ticks the frame ran, the dropped-tick count (ENG-ARCH, Main loop and timing), the time of each step, the time of the save point, the frame's main-thread time, and the time of each subsystem row, the simulation subsystems summed over the frame's ticks. A subsystem's mean per tick is the sum of its times divided by the sum of the tick counts. Statistics such as the mean and the 99th percentile are computed from timing captures, which is how ENG-ARCH-008 and ENG-ARCH-014 are checked.
- The core crate also keeps the rows of the last 300 frames, in the capture's row format, in a fixed-size ring in every build, for ENG-DIAG's bug report bundles; filling a row is part of the timers' cost that ENG-CORE-013 bounds.
- Other crates can register **detail timers** at startup: named times that break a row down or time work off the main thread, such as render's per-pass GPU times (ENG-REN, GPU budget). They count toward no row and not toward the main-thread time. At most 32 exist; registering one while a capture runs, or past the limit, is refused with a warning.
- The core crate exposes the current times to other crates. Displaying them, for example in an overlay, belongs to the diagnostics spec.

Timing captures are CSV files, written to the `captures` folder of the user data directory, which is created if it is missing, named `timing-YYYYMMDD-HHMMSS.csv` from the capture's start in local time, with `-2`, `-3`, and so on appended before the extension when that name exists. The frame index counts from 0 at the capture's first frame. The first line is a header; the columns are `frame`, `ticks`, `dropped_ticks`, `step_0` to `step_7`, `save_point`, `main_thread`, and one column per row of ENG-ARCH's frame budget tables: `physics`, `ai`, `animation`, `content_logic`, `other_gameplay`, `engine_upkeep`, `platform`, `worker_results`, `ui_update`, `audio`, `vfx`, and `render`, then one column per detail timer, named by it, in the order registered. Times are in milliseconds with three decimals. A capture covers 1 to 100,000 frames, and a request outside that range is rejected with a warning. Rows are kept in memory and written when the capture ends; a clean exit writes the rows captured so far, a panic loses them, a capture whose file or folder can't be written then is dropped with a warning, and starting a capture while one runs is ignored with a warning.

#### Worker pool

The worker pool runs jobs on a fixed set of threads, sized as ENG-ARCH (Threading) sets. Jobs are submitted and cancelled on the main thread only, and a job can't submit another, so a long task is split into jobs by its submitter. It has three priority levels:

- **Urgent**: work without which play can't go on or a save isn't safe, such as a save write, or an area or asset needed now (in Loading or Hold, for example), and the log writer, which must never starve (see Logging).
- **Background**: everything else, such as streaming prefetch and cooking mods during Boot. The player waits for a mod cook too, but can skip it (ENG-MOD, Cooking mods), and Exit doesn't wait for it.
- **Lowest**: work below every load priority, which no load waits for: navmesh tile builds (ENG-PHYS, Navigation).

Workers always take the oldest urgent job before any background job, and the oldest background job before any lowest job; within a level, jobs run in submission order. Background jobs therefore wait as long as urgent jobs are queued; this is intended, because urgent work is what the player is waiting for. The submitter chooses the level. A running job is never interrupted, so submitters keep individual jobs short, and a long task, such as cooking a mod, is split into many jobs. Short jobs are also what bounds how long a new urgent job waits for a free worker.

A few jobs can't be split: cook jobs, navmesh tile jobs, terrain height field jobs (ENG-ASSET, Background loading), and the job that frees what a terrain hot reload replaced (ENG-TER, Hot reload). Their submitter marks them as **long jobs**, at any level. The pool runs at most one fewer long job at once than it has workers, so one worker always takes only short jobs (ENG-PHYS-060). A long job that this limit holds back stays queued, and the jobs after it may start first.

A job is submitted with two functions: the work, which runs on a worker with owned input and returns an output, and an apply function, which receives that output on the main thread in step 2 of the frame sequence (ENG-ARCH, Frame sequence), never earlier or on another thread. The pool is generic over the context the apply function receives, which the facade supplies with the world, so core never names the world type. Submitting a job returns a handle, through which a job that is queued but not yet started can be cancelled; it then never runs and delivers no result. Cancelling a job that has finished but whose output isn't applied yet drops the output. Jobs can't be cancelled while running; a result that is no longer needed, such as an area the player has already left, is discarded when it is applied.

At Exit, running jobs, queued save writes, and the queued log writer finish, and every other queued job is dropped without running, so quitting never waits for a load. Save writes and the log writer are marked as such when submitted. The facade starts this through the pool's shutdown call when Exit is entered; afterward, only save writes and the log writer can still be submitted, and any other job submitted is dropped at once. Results of jobs that finish during Exit are still applied in step 2, so Exit sees a save write finish. A save being written therefore finishes first (ENG-ARCH, Application states), and quitting during a mod cook doesn't wait for the whole cook.

The assets and streaming spec decides how short a job must be.

Step 2 applies results in the order the jobs finished, and results that the step's time slice leaves for the next frame keep that order. Streaming and hot reload are outside reproducibility (ENG-ARCH, Reproducibility), so completion order is enough; a submitter whose results must apply in a fixed order orders them itself.

#### Transition requests

The core crate holds the request queue through which engine code, game code, effects, screens, and the editor request application-state transitions (ENG-ARCH, Application states). The queue only collects requests and hands them to the facade in request order; the facade owns the state machine and applies them. It lives in core so that crates below the facade can request transitions without depending on it. Requests are made on the main thread only. What a request contains, and what happens when one request invalidates a later one, belong to the main loop and application states spec.

The queue has no fixed capacity and doesn't merge duplicate requests.

### ECS

This section refines the ECS contract in ENG-ARCH (Data model). Where ENG-ARCH already fixes a point, such as sparse-set storage or generational entity IDs, this spec builds on it without restating it.

#### Entities

An entity ID is a core handle (see Handles). Spawning returns a fresh ID; despawning removes all of the entity's components and, through the hierarchy, its descendants (see Hierarchy).

Structural changes (spawn, despawn, component insert and removal, attaching, re-parenting, detaching, teleporting, and resource insert, replacement, and removal) take exclusive access to the world, `&mut World`. Queries and resource access take shared access, `&World`, and check their borrows at run time (see Queries and borrowing). The compiler therefore rejects a structural change while any query or resource borrow is live; code that iterates records structural changes in a command buffer instead.

A direct structural change on a despawned or stale entity ID (insert, removal, despawn, attach, re-parent, detach, teleport), or that names a despawned or stale parent, follows the command buffer's rule: it is skipped and logged at debug level (see Command buffer). Two systems that kill the same NPC in one tick, one directly and one through a buffer, then behave the same. A direct change sees the world as it is at that moment and isn't ordered against commands still waiting in a buffer: a direct insert on an entity whose despawn is recorded but not yet flushed succeeds, and the flush then despawns it.

The world has room for 2³² entity slots; a spawn when every slot is in use or retired is a bug and panics. The loaded world holds a few thousand entities (ADR-0002), so slot retirement on generation exhaustion never limits a game in practice.

#### Component registry

Every component type is registered at startup, by the engine or by the game, under a stable name. This goes beyond ENG-ARCH, which requires registration only for components that are saved or set by content.

- Registration states whether a component is serializable, with its serialization functions, or transient; there is no default, so a component can't become transient by an omission. Serialization output follows ENG-SAVE's schema rules (ADR-0011). A transient component is one that is registered as such: saves and edit-mode snapshots skip it, and content can't set it. Saves and snapshots serialize components only through the registry, by registered name.
- Registration creates the component's storage, so all storages exist when startup ends. The registry never changes afterward (ENG-ARCH, Threading): registering a type after startup has ended is a bug and panics, naming the type. The same holds for event types and resource types registered as world state, and registering one Rust type under two names panics at startup, naming both.
- Inserting a component of an unregistered type is a bug and panics, naming the type.
- Edit mode lists and names every component of an entity, and panic and error messages name components by their registered name.

Components whose references to other entities must survive saves store persistent IDs (ENG-ARCH, Data model), so serialization functions need no special handling of entity references. Components that hold runtime entity IDs, such as `Parent`, are transient.

Serialization functions are generated from a component's field types, and the runtime entity ID type has none, so a serializable component that holds a runtime entity ID doesn't compile.

The engine registers these components of its own:

| Component | Serializable | Notes |
|---|---|---|
| `Transform` | Yes | Local transform relative to the parent. |
| `WorldTransform` | No | Computed by propagation. |
| `PreviousTransform` | No | Copied before each tick for interpolation (ENG-ARCH, Frame sequence). |
| `Teleported` | No | The teleported mark. Set as Hierarchy says, on the entity and all its descendants; cleared by the next previous-transform copy (ENG-ARCH, Main loop and timing). |
| `Parent` | No | Runtime ID of the parent. How the hierarchy of persistent entities is saved belongs to the world state and saves spec. |
| `Children` | No | Derived from `Parent`; loading rebuilds it in the order the save holds the children (ENG-SAVE). |

The registered name is a string chosen by the registering code, unique across engine and game. A duplicate name at startup is a bug and panics, naming both registrations. The game prefixes its names, for example with the game's name, so they can't collide with engine names.

#### Global state: resources

State that belongs to the world as a whole rather than to one entity lives in resources (see glossary), stored in the world next to the component storages. Examples are the in-game clock, the simulation's random number generator, world-state variables, and the current tick's input snapshot.

- Engine and game both define resources. Like components, they are inserted at startup or during play and accessed only on the main thread (ENG-ARCH, Threading). Inserting a resource of a type the world already holds replaces the old value. A resource can be removed. Insertion and removal are structural changes, so they can't happen while the resource is borrowed (see Entities).
- Accessing a resource the world doesn't hold is a bug and panics, naming the type. Code for which the resource may legitimately be absent uses the checked access, which returns nothing instead.
- A resource that belongs to world state is registered under a stable name with its serialization functions, in the same registry as components (ENG-ARCH, Data model). Saves refer to it by that name.
- Resources follow the same borrow rules as component storages (see Queries and borrowing).

#### Queries and borrowing

A system reads and writes components through queries, for example `world.query::<(&mut Position, &Velocity)>()`, which visits every entity that has all the named components.

Each component storage and each resource carries a borrow state that is checked at run time: any number of shared borrows, or one exclusive borrow. A query or resource access that conflicts with a live borrow, such as `&mut Position` while another query holds `&Position`, or the same type twice with `&mut` in one query, is a bug and panics at once. The panic message names both conflicting types.

- Why run-time checks: ADR-0035. A conflict panics every time its code path runs with the same data, so a test that reaches the path catches it.
- Panics abort the process and write a crash report (ENG-ARCH, Error handling and panics).

A query visits entities in the dense order of the storage of its first required component term, the first term that is neither a filter nor an `Option`, and skips entities that fail its other terms. Removal from a storage moves its last element into the gap. The order is therefore a deterministic function of the operations on that one component type since the world was created or loaded, and inserting or removing a component of another type, such as a transient one in render-extract, never changes it; no hash with a random seed or memory address decides it. A query without a required component term is a bug and panics, naming its terms. Systems that consume random numbers or act on entities one by one, such as AI, therefore behave the same on every run, as ENG-ARCH-002 requires. Continuing a game after a load may visit entities in a different order than the original run would have; the world state and saves spec may tighten this.

The query surface:

| Operation | Result |
| --- | --- |
| `query::<(&mut A, &B)>()` | Every entity that has all the named components. |
| `With<C>` and `Without<C>` filters | Limits the query to entities that have, or lack, `C`, without borrowing it. |
| `Option<&C>` | Visits entities with or without `C`, giving the component where it exists. |
| `Changed<A>` filter | Limits the query to components changed since the consumer last ran (see Change detection). |
| `get::<A>(entity)` | The entity's component, or nothing if the entity is missing, stale, or lacks it. |
| `removed::<A>()` | The entities whose `A` was removed since the system last ran, or an overflow (see Removal detection). |

A query borrows its storages for its own lifetime only, and borrows end when the query or its iterator is dropped.

A query can name `Entity` among its terms to receive each entity's ID with its components, and `get_mut::<A>(entity)` gives mutable access to one entity's component. Both `get` and `get_mut` borrow `A`'s storage like a query until their result is dropped.

#### Systems and phases

Systems are plain functions, `fn(&mut World, &mut Context)`, that run in a fixed list per phase (ENG-ARCH, Data model). A system can make structural changes directly between its queries, and records them in the command buffer while a query is live. This spec adds the naming that ordering needs:

- Every system is registered under a unique name. A duplicate system name is a bug and panics at startup, naming both registrations. The engine's systems use documented names, which form part of the engine's interface to games.
- A game inserts each of its systems before or after a named system, engine or game, or at the end of a phase. A reference to a name that doesn't exist in that phase is a bug and panics at startup, naming both systems.
- A game can remove a registered system by name during startup, to replace an engine system with its own. Removing a name that isn't registered is a bug and panics, naming it.
- The resulting list is fixed when startup ends and logged at debug level, with each system's subsystem (see Per-phase timers), so the actual order can always be checked.

The context gives a system its command buffer, its event readers, and the epoch of its last run (see Change detection).

When several systems are inserted at the same position, such as after the same named system, they run in registration order at that position, each with the groups anchored to it (see below).

Positions are resolved when startup ends, in registration order, so a game system can name a game system registered after it. Insertions that can't all be satisfied, such as A before B and B before A, are a bug and panic at startup, naming the systems.

Resolution works on groups. Each inserted system is anchored to one named system or to the end of a phase, and a system's group is the system itself with every group anchored to it. Around each system, the groups anchored before it come first, in registration order, then the system, then the groups anchored after it, in registration order. With X and Y inserted after E and Z after X, the order is therefore E, X, Z, Y. Anchors that form a cycle are the insertions that can't be satisfied.

**Startup ends** when the game's `main` hands control to the main loop, before Boot is entered (ENG-LOOP, Boot).

#### Command buffer

A command buffer records spawns, despawns, component inserts and removals, and hierarchy operations while queries iterate (ENG-ARCH, Data model). The engine flushes it at the end of each phase, after queued effects are applied, and after every other main-thread step that writes the world outside a system: each result applied in step 2 of the frame sequence (ENG-ARCH, Frame sequence), UI commands applied in states that run no ticks, state hooks (ENG-LOOP, Transitions), and edit-mode changes. None of these steps returns with commands left in the buffer.

- Commands are applied in the order they were recorded.
- A spawn recorded in a buffer reserves its entity ID at once, so later commands in the same buffer, and the recording system itself, can refer to the new entity. Until the flush, the reserved ID refers to no entity: looking it up in the world reports it as missing.
- A command that targets a despawned entity is skipped and logged at debug level. Despawning the same entity twice is therefore harmless, for example when two systems kill the same NPC in one tick. A re-parent to a despawned parent is skipped the same way, and the child keeps its old parent.
- The insert and removal rules are the same as for direct changes: inserting a component the entity already has replaces it and stamps it, and removing a component the entity doesn't have does nothing and is logged at debug level.
- Recording an insert of an unregistered component type panics at once, naming the type, so the panic points at the recording system rather than at the flush.
- Command buffers belong to the engine and are always flushed; code can't create or drop one. Tests reach one through a test system's context, like any system.

Inserting or removing `Parent` or `Children` directly, through the world or a command buffer, is a bug and panics, naming the component, at the call or at recording; only the re-parenting operations change them. A buffered teleport is checked at the flush, after the buffer's earlier commands, so a `Transform` inserted earlier in the same buffer counts.

One command buffer is shared by all systems of a phase, which keeps the recording order across systems equal to the system order.

Effects applied at the end of a phase record their structural changes in that phase's buffer, after the commands of its systems, and write component values directly. An effect's change to an entity that a system's recorded despawn removes is therefore skipped at the flush, like any command on a despawned entity.

#### Hierarchy

The hierarchy, the engine's transform components, and propagation live in the ECS crate.

An entity can have one parent (ENG-ARCH, Data model). The engine keeps both directions: a `Parent` component on the child and a `Children` list on the parent, ordered by when each child was attached. Both change only through the world's or the command buffer's hierarchy operations, never by writing the components directly, so they can't disagree. The saved status of both is in the engine component table (see Component registry).

| Operation | Effect | Transform kept |
| --- | --- | --- |
| Attach | Gives an entity without a parent a parent. The child goes to the end of the parent's `Children`. Attaching an entity that has a parent re-parents it. | Local: the child's `Transform` is now relative to the parent, so it jumps, and it is marked as teleported. |
| Re-parent | Moves a child to another parent, at the end of that parent's `Children`. Re-parenting to the current parent does nothing. | Local, as for attach. |
| Detach | Removes the parent. The child leaves its parent's `Children`. Detaching an entity without a parent does nothing and is logged at debug level. | World: its `Transform` is set to its world transform, computed when the detach is applied, at the flush for a buffered one, from its ancestors' `Transform`s, so it stays where it is even if they changed earlier in the tick, and it isn't marked. An entity without a `Transform` gets none; its descendants lose the removed ancestors' contribution, so they move, and every one of them with a `Transform` is marked as teleported. |
| Teleport | Sets the entity's `Transform` and marks it as teleported. Systems that move an entity discontinuously, such as a teleport or a respawn, use it instead of writing `Transform`; writing `Transform` directly doesn't mark the entity. Teleporting an entity without a `Transform` is a bug and panics, naming it. | Neither: the new `Transform` is given. |

Despawning a child removes it from its parent's `Children` too.

**Teleported mark**: it is set by the first insert of an entity's `Transform`, by attaching or re-parenting the entity to a different parent, by teleporting it, and by detaching it when it has no `Transform`. It goes on the entity, if it has a `Transform`, and on every descendant that has one; an entity without a `Transform` is never marked, but passes the mark on to its descendants. A spawn sets it only through its `Transform` insert.

- Attaching or re-parenting that would make an entity its own ancestor, including its own parent, is a bug and panics, naming both entities. A cyclic re-parent recorded in a command buffer is skipped at the flush and logged as a warning naming both entities, because two systems can each record a valid re-parent that only together form a cycle.
- Despawning an entity despawns all of its descendants. Despawn, propagation, and marking walk the hierarchy without recursion, so its depth is limited only by memory. To keep a child, such as a sword dropped by a dying NPC, it is detached first.
- An entity that is placed in space has a `Transform`, its local transform relative to its parent, and a `WorldTransform`. Inserting `Transform` inserts `WorldTransform` and `PreviousTransform` with it, both set to the transform composed from its ancestors at that moment, and marks the entity as teleported; removing it removes them. Transform propagation computes world transforms from parents to children: an entity's world transform is its parent's world transform composed with its own `Transform`, and an ancestor without a `Transform` contributes the identity and passes its own parent's world transform through. Inserts, detaches, and propagation all compose from the ancestors' current `Transform`s. Inserting `Transform` on an entity that already has one replaces the value like any insert and marks nothing; only a first insert creates `WorldTransform` and `PreviousTransform` and marks the entity. A `WorldTransform` is current only after propagation: between a change and the next pass it holds the value from the last pass.

Propagation is incremental. It recomputes the world transforms of entities whose `Transform` or `Parent` changed, was inserted, or was removed since propagation last ran, together with all their descendants, and no others. A detach changes the `Transform`, so a detached entity is recomputed too. Propagation runs as two engine systems: `transform_propagation`, the last engine system of the post-tick phase (ENG-ARCH, Frame sequence), and `transform_propagation_late`, the first system of the render-extract phase. Games can insert systems after either, not before them: inserting a system before either is a bug and panics at startup, naming both systems. A change that a system after `transform_propagation` makes reaches world transforms only at the next pass, which in a frame with more ticks is the next tick's, after its previous-transform copy, so systems that move entities run before `transform_propagation`. The two are one consumer of change detection and share one last-run epoch, the one exception to every system keeping its own, so the second pass sees only changes made after the last post-tick `transform_propagation` pass: changes by systems after it in the post-tick phase, and changes outside ticks, such as an item equipped in a paused inventory or an area spawned in step 2 of a frame without ticks. Render-extract therefore never reads a stale world transform, and in a frame whose last tick was followed by no changes, the second pass recomputes nothing.

A transform is a translation, a rotation, and a uniform scale. Non-uniform scale is baked into meshes when assets are imported (ENG-ASSET-056), which avoids the shear that non-uniform scale causes under rotated children.

#### Change detection

Every component instance carries the change epoch at which it was last changed. The world's current epoch is a 64-bit counter. It advances before every system run, before every command buffer flush, and before every other main-thread step that writes the world outside a system, such as applying worker results in step 2, applying effects, or applying UI commands. At 18,000 epochs per second (the default 60 ticks per second and a few hundred systems), a 64-bit counter never wraps, so the ECS has no wraparound handling.

Stamping is automatic: mutable access through a query yields a wrapper instead of a plain `&mut T`, and the wrapper stamps the component with the current epoch when its `DerefMut` is invoked. A component that is borrowed mutably but never dereferenced mutably is therefore not stamped. Inserting a component stamps it too.

A query can be limited to components changed since the running system last ran: those whose stamp is greater than the epoch of the system's previous run. A run's epoch is the world's epoch during that run, set by the advance just before it; the system's own writes in the current run carry that epoch, which is greater than its previous run's, so its changed-queries in the current run see them. A system therefore doesn't see its own direct writes from its previous run, but sees all writes made after it, including those of flushes and other steps. Changes it recorded in a command buffer are stamped at the flush, after its run, so it sees them on its next run. Each system records the epoch of its last run, so this works the same for systems that run per tick and for render-extract systems that run per frame. Code that isn't a system, such as an edit-mode view, keeps its own last-seen epoch and passes it to the query.

The world's epoch starts at 1, and every system's last-run epoch, like any other consumer's, starts at 0. A consumer's first changed-query therefore returns every component that exists, so render-extract and edit-mode views start from the complete world.

**World replacement**: unloading the world, loading a save, and restoring an edit-mode snapshot replace the world's contents, all through one ECS operation that despawns every entity and replaces the world-state resources with the given ones, or removes them when the world is unloaded. The epoch never decreases, so no stamp ever looks older than a consumer's last run. On replacement, every system's last-run epoch is reset to 0, every removal log reports an overflow to its next query, and every event queue is emptied. Each consumer then sees the new world as on its first run, and rebuilds its own state, such as render objects, from it.

Consumers that aren't systems are reached through a replacement count that the world keeps. Such a consumer passes the count it last saw with its epoch, and a changed-query with an older count treats the epoch as 0. Replacement also resets the entity allocator's free list to ascending slot order, keeping every slot's generation, so loading one save gives the same iteration order whatever the world held before.

Resources that aren't world state, such as the input snapshot, survive the replacement; code that owns one and needs it reset does so in a state hook (ENG-LOOP, Transitions).

- False positives remain possible: a write of an unchanged value still stamps. Consumers of change detection, such as render-extract and edit mode, must tolerate them.
- Per-instance stamps cost 8 bytes per component instance, for example 0.8 MB for 5,000 entities with 20 components each (ADR-0002).

#### Removal detection

Removed components can't be queried as changed, because they no longer exist. Storages keep a log of removals instead: the entity of each removal. Despawning an entity counts as removing each of its components. A system can query the entities whose component of a given type was removed since it last ran, which works for per-tick and per-frame systems alike. Render-extract uses it to drop the render objects of despawned entities; physics uses it to drop the bodies of removed colliders.

- A system declares, when it is registered, the component types whose removals it reads. Querying removals of an undeclared type is a bug and panics, naming the system and the type. A type that no system declares keeps no log.
- Each declaring system reads the shared log through its own cursor. The cursor advances to the end of the log when the system queries it, so a second query in the same run returns only removals made since the first. A log entry is kept until every declaring system's cursor has passed it, then dropped.
- A system that doesn't run, for example a tick system in Hold, holds the log until it runs again. The log then grows by the removals made in the meantime, such as an area unloaded while the player waits in Hold, and drains on the consumer's next run. This is accepted: at 16 bytes per entry, removing a loaded world of 5,000 entities takes 80 KB per declared component type (ADR-0002).
- States that run no ticks for long, such as Edit with areas streaming as the camera moves, could grow a tick system's log without bound. The check runs per consumer each time an entry is appended. Once the entries a consumer hasn't yet read in one component type's log reach 65,536, that number included, whether it skipped runs or one tick removed that many, its cursor skips to the end of the log, and its next removal query reports an overflow instead of entities; the consumer then rebuilds its own state from the world, as on its first run.

Removal queries are available to systems only.

An entity whose component was removed and inserted again before a consumer runs is reported as removed and also matches the consumer's changed-queries, so a consumer handles removals before changes.

#### Events

Events are typed messages from one system to others, such as "damage dealt" or "door opened" (ENG-ARCH, Data model). Each event type has one queue.

- Each reader keeps its own cursor and sees each event exactly once, in the order sent. Readers don't affect one another. A new reader's cursor starts at the oldest event still in the queue, so a reader created on its system's first run sees the events of the current and the previous tick. World replacement empties every queue and moves every cursor to its end.
- An event lives for two ticks: it is dropped in the event queue upkeep of the tick after the one in which it was sent. The upkeep runs after the last post-tick system and the phase's flush, so every system of a tick runs before it. An event sent in tick N is readable in ticks N and N+1. A reader that runs before the sender in the system list therefore sees the event on the next tick. The order of systems doesn't decide whether an event arrives, only when.
- A reader that doesn't run in tick N or N+1 misses the events of tick N. This is accepted; a system that must never miss an event runs every tick.
- Only per-tick systems read events. A frame can run several ticks, so a per-frame reader would miss events. A system in a per-frame phase, such as render-extract, that creates an event reader panics on its first run, naming the system and the event type. Per-frame systems learn about the simulation through components, change detection, and removal detection.
- Event types are registered at startup like components, and a queue holds at most 65,536 events of one type, inside ticks or outside them. Events are transient: saves and snapshots don't contain them (ENG-ARCH, Edit mode).

An event sent outside a tick, for example in step 2 of the frame sequence or in a state that runs no ticks, counts as sent in the next tick, so its lifetime starts when ticks resume. Events sent while no ticks run accumulate until then; this is accepted, because outside ticks only UI commands, worker results, state hooks, edit-mode changes, and render-extract systems send events, and they send few. Beyond the queue's 65,536, the oldest are dropped, with one warning per type.

Events are sent with `send_event(e)`, from a system or from code outside one. Sending an event of an unregistered type is a bug and panics, naming the type, as inserting an unregistered component does.

## Requirements

Accepts that check debug-level log lines run with `MUDWRIGHT_LOG=debug` and read the lines from the ring buffer.

- **ENG-CORE-001** (MUST): The world holds at most one resource per Rust type, and both engine and game code can insert their own.
  - Accept: The test game inserts a game-defined resource and reads it back from a system. Inserting a second value of the same type replaces the first, and exactly one value is readable.
- **ENG-CORE-002** (MUST): The registry serializes and deserializes resources registered as part of world state under their registered name.
  - Accept: A registered test resource serialized through the registry in one build deserializes to an equal value in a second build in which its Rust type has moved to another module.
- **ENG-CORE-003** (MUST): A query or resource access that conflicts with a live borrow panics, and the panic message names both conflicting types.
  - Accept: In unwinding tests, `&mut A` while a query holds `&A`, `&mut A` twice in one query, and `&mut R` on a resource while `&R` is held each panic with a message naming the conflicting types. Any number of simultaneous shared borrows of `A` succeed.
- **ENG-CORE-004** (MUST): Inserting a component of an unregistered type panics, and the panic message names the type.
  - Accept: In unwinding tests, inserting a component of an unregistered test type, directly and by recording the insert in a command buffer, panics with a message naming the type.
- **ENG-CORE-005** (MUST): The registry's serialization of an entity contains its components with serialization functions and leaves out its transient components.
  - Accept: An entity with one serializable and one transient test component is serialized through the registry. The output contains the serializable component under its registered name and nothing of the transient one, and deserializing it gives the serializable component with an equal value.
- **ENG-CORE-006** (MUST): A change-filtered query returns exactly the components written or inserted after the querying system's previous run.
  - Accept: Of 1,000 entities with component `A`, after a third system has run once, a system writes 10, another system takes mutable access to 10 others without dereferencing them mutably, and a command buffer flush inserts `A` on 5 more entities. A third system's changed-`A` query then returns exactly the 15 written or inserted components. Run again with no writes in between, it returns none. If the third system itself writes 3 components, a changed-`A` query later in the same run returns them and its next run doesn't; if it records an insert of `A` on 2 entities in a command buffer, its next run returns those 2.
- **ENG-CORE-007** (MUST): Change-filtered queries work the same for systems that run per frame as for systems that run per tick.
  - Accept: With a frame that runs 2 ticks, a render-extract system's changed-`A` query returns components written in either tick. In a following frame that runs no tick, it returns none.
- **ENG-CORE-008** (MUST): Each event reader sees every event exactly once, in send order, provided it runs in the tick in which the event was sent or the tick after.
  - Accept: A sender emits 3 events per tick in ticks 1–600, and the test runs 601 ticks. Two readers, one ordered before the sender and one after, each receive all 1,800 events once, in order. A third reader, ordered after the sender and skipped in ticks 100–102, receives in tick 103 the events of ticks 102 and 103, never those of ticks 100 and 101, and no event twice.
- **ENG-CORE-009** (MUST): An event is dropped in the post-tick upkeep of the tick after the one in which it was sent.
  - Accept: An event sent in tick 10 is readable in ticks 10 and 11 and no longer present in the queue after tick 11's post-tick phase.
- **ENG-CORE-010** (MUST): Workers start every queued urgent job before any queued background job, every queued background job before any queued lowest job, and jobs of the same level in submission order, except for a long job that the long-job limit holds back.
  - Accept: With all workers blocked, 5 lowest jobs, 100 background jobs, and then 5 urgent jobs are submitted. After the workers are released, the start log shows the 5 urgent jobs started first and the 5 lowest jobs last, and each level started in submission order.
- **ENG-CORE-011** (MUST): Log lines from engine, game, and third-party code that uses the `log` crate reach the log file and the crash report's ring buffer.
  - Accept: A test logs one line each from an engine crate, the test game, a third-party `log` call, and the audio callback, then, one frame later, panics through a test hook. All four lines appear in the log file and in the crash report.
- **ENG-CORE-012** (MUST): Release builds contain the per-phase timers and can write a capture.
  - Accept: A release build of the test game writes a timing capture of 600 frames of the benchmark scene. Each row has the frame index, the frame's tick count, its dropped-tick count, a time for every step and for the save point, the main-thread time, and a time for every row of ENG-ARCH's frame budget tables; ENG-CORE-056 checks that the rows add up.
- **ENG-CORE-013** (SHOULD): Per-phase timers add at most 0.05 ms to the mean main-thread time.
  - Accept: A microbenchmark measures the median cost of one timer start and stop over 1,000,000 pairs on the reference machine. That cost, times the number of timer pairs per frame in a capture of the benchmark scene, is at most 0.05 ms.
  - Why: The timers ship in release builds and run in every budget measurement, and they can't measure their own cost. 0.05 ms is small against the 4.0 ms headroom of a one-tick frame.
- **ENG-CORE-014** (MUST): A game system can be inserted before or after a named system.
  - Accept: A test engine crate registers a named tick-phase system. The test game inserts one system before it and two after it; the logged order of the tick phase shows them in those positions, the two after it in registration order and directly after it. A game system inserted after a game system registered later in startup runs directly after that system. With X and Y inserted after an engine system E and Z after X, the logged order is E, X, Z, Y.
- **ENG-CORE-015** (MUST): Command buffer commands are applied in recording order.
  - Accept: A buffer records an insert of `A` on an existing entity, a removal of `A`, and an insert of `B`. After the flush, the entity has `B` and doesn't have `A`.
- **ENG-CORE-016** (MUST): A structural change that targets a despawned entity, directly or through a command buffer, is skipped without error.
  - Accept: Two systems in one phase each record a despawn of the same entity and an insert on it. After the flush, the entity is gone, no other entity has changed, and the process keeps running. A direct insert through the stale ID afterward is skipped and logged at debug level.
- **ENG-CORE-017** (MUST): Despawning an entity despawns all of its descendants.
  - Accept: Despawning the root of a three-level hierarchy of 10 entities leaves none of them alive. A child detached before the despawn survives with no parent. A chain of 100,000 entities, each the parent of the next, built top-down in one command buffer with each entity's `Transform` inserted before it is attached, propagates, teleports, and despawns without a crash, within 10 s on the reference machine.
- **ENG-CORE-018** (MUST): A direct re-parent that would create a cycle panics and names both entities; a buffered one is skipped with a warning.
  - Accept: In an unwinding test, making an entity the parent of its own grandparent directly panics with a message naming both entities. Recorded in a command buffer, the flush skips it and logs one warning naming both. Making it the parent of an unrelated entity succeeds.
- **ENG-CORE-019** (MUST): After transform propagation, every entity's world transform is the composition of its ancestors' local transforms and its own.
  - Accept: In a randomized hierarchy of 1,000 entities, 5 levels deep, with local translations within 10 m and uniform scales between 0.8 and 1.25, and every local transform changed in one tick, each world transform after post-tick matches the composition computed independently with hand-written f64 math, within 1e-4 m, 1e-4 rad, and a relative scale error of 1e-5. The tolerances allow for f32 rounding over 5 levels.
- **ENG-CORE-020** (MUST): Handles of different kinds can't be used in place of each other.
  - Accept: A compile-fail test that passes a handle of a second test kind where an entity ID is expected doesn't compile.
- **ENG-CORE-021** (MUST): Registering two component types under the same name panics, and the panic message names both.
  - Accept: In an unwinding test, registering two test types under one name panics with a message naming both registrations.
- **ENG-CORE-022** (MUST): Registering a component type after startup has ended panics, and the panic message names the type.
  - Accept: In an unwinding test, registering a test type after startup has ended panics with a message naming the type.
- **ENG-CORE-023** (MUST): A system inserted relative to a name that doesn't exist in its phase panics at startup, naming both systems.
  - Accept: In an unwinding test, inserting a system after a nonexistent name panics at startup with a message naming the inserted system and the missing name.
- **ENG-CORE-024** (MUST): Registering two systems under the same name panics at startup, naming both.
  - Accept: In an unwinding test, registering two test systems under one name panics at startup with a message naming both registrations.
- **ENG-CORE-025** (MUST): An entity spawned in a command buffer can be targeted by later commands in that buffer, and is missing from the world until the flush.
  - Accept: A buffer records a spawn and an insert of `A` on the new entity. Before the flush, looking up the new ID reports it as missing; after the flush, the entity exists with `A`.
- **ENG-CORE-026** (MUST): Query iteration order is the same on every run of the same sequence of ECS operations.
  - Accept: A scripted sequence of 10,000 random spawns, despawns, inserts, and removals over 5 component types, from a fixed seed, is run twice in separate processes. A query over each component type, and over two pairs of types, visits the same entities in the same order in both runs. A third run that also inserts and removes a transient test component on random entities between the scripted operations gives the same order for every query that doesn't name that component.
- **ENG-CORE-027** (MUST): A removal query returns exactly the entities whose component of the queried type was removed, directly or by despawning, since the querying system last ran.
  - Accept: Of 100 entities with `A`, `A` is removed from 5 and 3 others are despawned. A per-tick system's removal query for `A` returns those 8 entities, and a render-extract system's query in a frame after two ticks, with the removals spread over both ticks, returns the same 8. Run again with no removals in between, each returns none. A system that queries removals, removes `A` from 2 more entities, and queries again in the same run gets the 2 from its second query.
- **ENG-CORE-028** (MUST): A system in a per-frame phase that creates an event reader panics, naming the system and the event type.
  - Accept: In an unwinding test, a render-extract system that creates a reader for a test event type panics on its first run with a message naming the system and the event type.
- **ENG-CORE-029** (MUST): Render-extract reads world transforms that reflect every change made before it, including changes made in frames without ticks.
  - Accept: In Paused, a UI command re-parents an entity to a parent 10 m away. In the same frame, render-extract reads its world transform as the composition with the new parent's, within 1e-4 m.
- **ENG-CORE-030** (SHOULD): On start, the previous run's log file is kept as one backup.
  - Accept: After three starts of the test game, each logging a distinct line, the log file holds the third run's line and the backup holds the second run's, and no third log file exists.
- **ENG-CORE-031** (MUST): The transition request queue hands pending requests to the facade in request order.
  - Accept: A unit test submits three distinct requests to the queue and drains it; the drained requests are the three, in submission order.
- **ENG-CORE-032** (MUST): At Exit, running jobs, queued save writes, and the queued log writer finish, and every other queued job is dropped without running.
  - Accept: With all workers blocked, 3 save writes, a log-writer job, 3 urgent asset loads, and 50 background jobs are queued, and Exit is requested before the workers are released. All 3 save writes and the log writer complete, the save results are applied, no other queued job starts, and the process exits. An asset load submitted after Exit is entered never starts; a log-writer job submitted then runs.
- **ENG-CORE-033** (MUST): A consumer's first change-filtered query returns every component of the queried type that exists.
  - Accept: A render-extract system registered for the test game runs for the first time after 500 entities with `A` were spawned during startup and step 2. Its changed-`A` query returns all 500.
- **ENG-CORE-034** (MUST): Transform propagation recomputes exactly the entities whose `Transform` or `Parent` was stamped, inserted, or removed since it last ran, and their descendants.
  - Accept: A test hook counts the entities each pass recomputes. In a hierarchy of 1,000 entities, a tick changes the `Transform` of 3 entities with 40 descendants between them. The post-tick pass recomputes those 43 entities, and the render-extract pass of the same frame recomputes none. A UI command in Paused that re-parents one leaf makes the next render-extract pass recompute exactly that entity. A post-tick test system after `transform_propagation` that moves one leaf makes the same frame's render-extract pass recompute exactly that leaf. Removing the `Transform` of a middle entity with 5 descendants makes the next pass recompute those 5, each composed with the middle entity's parent's world transform, as if the middle entity's local transform were the identity.
- **ENG-CORE-035** (MUST): An entity's `Parent` and its parent's `Children` always agree.
  - Accept: After 10,000 random spawns, despawns, re-parents, and detaches from a fixed seed, through both the world and command buffers, every `Parent` has its entity in the parent's `Children` and every `Children` entry has the matching `Parent`, with no entry for a despawned entity, and each `Children` list is in attach order.
- **ENG-CORE-036** (MUST): Inserting or removing `Parent` or `Children` directly panics, naming the component.
  - Accept: In unwinding tests, inserting `Parent` through the world panics at the call, and recording a removal of `Children` in a command buffer panics at the recording, before any flush, each with a message naming the component.
- **ENG-CORE-037** (MUST): Every system counts toward exactly one row of ENG-ARCH's frame budget tables: a pre-tick, tick, or post-tick system toward a per-tick row, a render-extract system toward visual effects simulation or render extraction and submission.
  - Accept: After startup of the test game, the logged system list maps each system to exactly one row of those allowed for its phase. A test game tick system registered without a row maps to other gameplay, and a render-extract system without one to render extraction and submission.
- **ENG-CORE-038** (MUST): Removals made while a declaring system doesn't run are all returned on its next run, and the log is then empty.
  - Accept: In Hold, an area of 2,000 entities with `A` is unloaded while a tick system that declares `A` removals doesn't run. When ticks resume, its first removal query returns all 2,000 entities, and the `A` removal log is empty after the tick.
- **ENG-CORE-039** (MUST): A removal query for a component type the system didn't declare panics, naming the system and the type.
  - Accept: In an unwinding test, a system that declared no removal types queries removals of `A` and panics with a message naming the system and `A`.
- **ENG-CORE-040** (MUST): A job cancelled through its handle before it starts never runs and delivers no result; cancelling a running job has no effect on it.
  - Accept: With all workers blocked, 10 jobs are queued and 5 of them cancelled; after release, only the other 5 run and deliver results. A job cancelled while running completes and delivers its result. A job cancelled after it finished, before step 2, has its output dropped, and its apply function never runs.
  - Why: ENG-LOOP's Exit and the world layer's loading rely on it.
- **ENG-CORE-041** (MUST): Job results reach the world only in step 2 of the frame sequence, on the main thread.
  - Accept: A test job that finishes during step 3 has its result applied in the next frame's step 2, as the per-step log shows, and the world is unchanged until then.
- **ENG-CORE-042** (MUST): A first insert of `Transform`, attaching, re-parenting to a different parent, and teleporting mark the entity and all its descendants as teleported, and the mark is cleared by the next previous-transform copy.
  - Accept: A spawned entity with a `Transform`, an existing entity given its first `Transform`, and, for each of attaching, re-parenting, and teleporting, the root of a three-level hierarchy, with every entity in it, carry the mark in every render-extract phase until the next tick's previous-transform copy and in none after it, including when the operation happens in a frame without ticks and two more frames without ticks follow. Writing `Transform` directly, and spawning an entity without one, mark nothing. Teleporting the root of a hierarchy whose middle entity has no `Transform` marks the root and the middle entity's descendants, and not the middle entity. Detaching that middle entity marks its descendants and not itself.
- **ENG-CORE-043** (MUST): A structural change can't be made while a query or resource borrow is live.
  - Accept: A compile-fail test that spawns an entity, and one that inserts a resource, while a query's iterator is in scope don't compile.
- **ENG-CORE-044** (MUST): Detaching an entity keeps its world transform; attaching and re-parenting keep its local transform.
  - Accept: A child 2 m from a parent that is 10 m from the origin, detached, has a world transform equal to its previous one within 1e-4 m after the next propagation, and its `Transform` equals that world transform. Attached to a parent 5 m away, its world transform is the composition with the new parent's. A child whose parent moves 3 m in a tick and that is detached later in the same tick, before propagation, keeps the world transform that includes the parent's move. Detaching a child that has no `Transform` from that parent moves its descendants by the parent's 10 m and marks each of them as teleported.
- **ENG-CORE-045** (MUST): Accessing a resource the world doesn't hold panics, naming the type; the checked access returns nothing.
  - Accept: In an unwinding test, reading a test resource that was never inserted panics with a message naming its type, and the checked access returns nothing without panicking.
- **ENG-CORE-046** (MUST): If the log file can't be opened or written, logging continues to standard error and the ring buffer, with one warning, and the game keeps running.
  - Accept: Starting the test game with the log file made unwritable by a test hook logs one warning, writes log lines to standard error, reaches the main menu, and a panic through a test hook still puts the lines in the crash report. Making the file unwritable after start behaves the same.
- **ENG-CORE-047** (MUST): No workspace crate other than core depends on glam.
  - Accept: A CI check over `cargo metadata` finds glam among the direct dependencies of the core crate only, of every dependency kind.
  - Refs: ADR-0034
- **ENG-CORE-048** (MUST): Inserting a system before `transform_propagation` or `transform_propagation_late` panics at startup, naming both systems.
  - Accept: In an unwinding test, a test game system inserted before each of the two panics at startup with a message naming both systems; one inserted after each runs after it.
- **ENG-CORE-049** (MUST): After the world is replaced, every consumer of change and removal detection sees the new world as on its first run.
  - Accept: In a core test, a world with 100 entities, after 50 of them were despawned and a test event sent, is replaced through the world replacement operation with a world of 30 entities. A render-extract test system's next changed-`A` query returns all 30 entities' components, its next removal query reports an overflow, and every event queue is empty. A test consumer that isn't a system gets all 30 from its next changed-`A` query with its saved epoch. In the test game, stopping a play test leaves render objects equal to those of the snapshot's world.
- **ENG-CORE-050** (MUST): Once a consumer's unread removal entries reach 65,536, its unread entries are skipped, and its next removal query reports an overflow.
  - Accept: With a tick system that declares `A` removals not running in Edit, removing `A` from 70,000 entities makes its next removal query report an overflow, not entities, and the log is empty after it. The same holds when one tick removes `A` from 70,000 entities while the system runs every tick, and a second declaring system that runs every tick then sees the overflow too. With a second declaring system in render-extract and the 70,000 removals made in Edit at 10,000 per frame, only the first sees the overflow, and the second receives every removal. With exactly 65,535 unread entries, the next query returns them all; with 65,536, it reports an overflow.
- **ENG-CORE-051** (MUST): A timing capture's main-thread time equals the sum of the frame's step and save-point times.
  - Accept: In a 600-frame timing capture of the benchmark scene with one save, each row's main-thread time, measured as Per-phase timers defines, equals the sum of its step and save-point times within 1%, and the save frame's save-point time is above zero.
  - Why: ENG-ARCH-014 checks the 99th percentile of main-thread time, which only the full sum gives.
- **ENG-CORE-052** (MUST): An event sent outside a tick is readable in the next two ticks.
  - Accept: An event sent in step 2 of a frame in Paused is read by a tick system in the first and second ticks after resuming, and is gone after the second tick's post-tick phase.
- **ENG-CORE-053** (MUST): A clean exit, an exit on a fatal environment error, and a close request that ends Exit leave every line logged before the exit in the log file.
  - Accept: The test game logs a distinct line just before a clean quit, just before a fatal environment error forced by a test hook, and just before a close request 3 s into an Exit whose save write is stalled by a test hook. Each time, that line is in the log file, and no line logged before it is missing or written twice. With the log-writer job also stalled by a test hook past 100 ms, at most the lines of the one batch it holds are missing, and none is written twice.
- **ENG-CORE-054** (MUST): Loading a save gives the same query iteration order whatever the world held before.
  - Accept: A save is loaded in a fresh process, and in a second process after 10 minutes of the benchmark scene. A query over each of 5 component types visits the same persistent entities in the same order in both.
- **ENG-CORE-055** (MUST): A structural change that an effect makes to an entity despawned by a command recorded earlier in the same phase is skipped at the flush.
  - Accept: A tick system records a despawn of entity E, and an effect queued in the same phase inserts a component on E. After the phase's flush, E is gone, no other entity has changed, and the skipped insert is logged at debug level.
- **ENG-CORE-056** (MUST): The rows of a timing capture account for the whole main-thread time.
  - Accept: In a 600-frame timing capture of the benchmark scene with one save, each row's per-frame subsystem times, plus its per-tick subsystem times summed over its ticks, plus step 0 and the save point, equal its main-thread time within 1%. A test job result that takes 2 ms to apply raises only the applying worker results time, by 2 ms ± 0.1 ms.
- **ENG-CORE-057** (MUST): Inserting `Transform` inserts `WorldTransform` and `PreviousTransform`, both set to the transform composed from the entity's ancestors.
  - Accept: Inserting a `Transform` 1 m from a parent 10 m from the origin gives the entity a `WorldTransform` and a `PreviousTransform` 11 m from the origin within 1e-4 m, before any propagation; removing the `Transform` removes both. Inserting a second `Transform` on an entity replaces the value and leaves it unmarked.
- **ENG-CORE-058** (MUST): Sending an event of an unregistered type panics, naming the type.
  - Accept: In an unwinding test, sending an event of an unregistered test type panics with a message naming the type.
- **ENG-CORE-059** (MUST): The `MUDWRIGHT_LOG` environment variable overrides the log level per crate.
  - Accept: With `MUDWRIGHT_LOG=warn,render=trace`, a release build logs a trace line from render, one from a `render::passes` target, and no info line from any other crate. `MUDWRIGHT_LOG=warn,mudwright-render=trace` behaves like the first value, an empty `MUDWRIGHT_LOG` logs no warning and uses the defaults, `MUDWRIGHT_LOG=DEBUG` logs debug lines from every crate, and `MUDWRIGHT_LOG=warn , render=trace`, with spaces around its items, behaves like the first value. `MUDWRIGHT_LOG=warn,render=trace,render=error` logs no trace line from render, and `MUDWRIGHT_LOG=warn,ui=trace` logs trace lines from the engine's UI crate and none from a third-party crate named `ui`. With `MUDWRIGHT_LOG=loud`, and with `MUDWRIGHT_LOG=warn,,render=trace`, it logs one warning and uses the default levels.
- **ENG-CORE-060** (MUST): The crash report contains every section that crates above core register, with its latest text, and the ring buffer's lines.
  - Accept: A test crate registers a report section and updates its text once; a panic through a test hook writes a report with the updated text and the last log lines. A panic while another thread is held inside a log call by a test hook still writes a report with the ring buffer's lines.
  - Refs: ENG-ARCH-004
- **ENG-CORE-061** (MUST): A query returns exactly the entities its terms and filters select.
  - Accept: In a world of 100 entities that all have `A`, the even ones `B`, and every third one `C`, `(Entity, &A, With<B>, Without<C>)` returns exactly the even entities whose index isn't divisible by 3, with their IDs; `(&A, Option<&C>)` returns all 100, with `C` present on exactly every third. `get::<A>` through a stale ID returns nothing, and `get_mut::<A>` changes one entity's `A` and stamps only it.
- **ENG-CORE-062** (MUST): With the log writer stalled, the log buffer stays within 4 MiB, and the lines dropped are counted and reported once there is room again.
  - Accept: With the log-writer job blocked by a test hook, 1,000,000 log lines of 100 bytes leave the buffer at most 4 MiB and the game running; once the writer resumes, one line reports the number dropped, and the lines in the file are in logging order. With the writer not blocked, a line logged in frame N is in the file by the end of frame N + 2.
- **ENG-CORE-063** (MUST): A timing capture's header lists exactly the columns this spec names, in its order.
  - Accept: A 10-frame timing capture of the test game has a header line equal to the column list of Per-phase timers, and 10 rows with a value in every column.
- **ENG-CORE-064** (MUST): The content location type holds the file, the position within it, the entry, and an optional mod, and can't be built without the first three; its formatted message names every field it holds.
  - Accept: In unit tests, locations built with and without a mod each format to a message naming the file, position, and entry, and the mod where given. A compile-fail test that builds a location without an entry doesn't compile.
  - Refs: ENG-GOAL-010, ENG-GOAL-031
- **ENG-CORE-065** (MUST): A new event reader first sees the events still in the queue, oldest first.
  - Accept: A sender emits one event in each of ticks 1 and 2, and a reader system first runs in tick 2. It receives both events, in send order. After a world replacement, its next read returns no event sent before the replacement.
- **ENG-CORE-066** (MUST): An event queue holds at most 65,536 events of one type; beyond that the oldest are dropped, with one warning per type.
  - Accept: In Paused, 70,000 events of one test type sent in step 2 leave 65,536 in the queue, the newest, log one warning naming the type, and a second overflow of the same type logs no further warning. A tick system that sends 70,000 events of one type in one tick leaves 65,536 in the queue.
- **ENG-CORE-067** (MUST): Step 2 applies job results in the order the jobs finished, and results left for the next frame keep that order.
  - Accept: Ten test jobs that finish in a known order, with a step-2 slice that admits three results per frame through a test hook, are applied over four frames in their finishing order.
- **ENG-CORE-068** (MUST): A capture request outside 1 to 100,000 frames, a capture started while another runs, and a capture whose file can't be written are each dropped with a warning.
  - Accept: A capture of 0 frames and one of 100,001 frames are rejected with a warning. Starting a second capture during a 600-frame capture logs one warning and leaves the first capture's file complete. A capture whose file is made unwritable by a test hook logs one warning and writes no file, and the game keeps running.
- **ENG-CORE-069** (MUST): System insertions that can't all be satisfied panic at startup, naming the systems.
  - Accept: In unwinding tests, a system A inserted before B and B inserted before A, and a cycle of three systems each inserted after the next, each panic at startup with a message naming the systems in the cycle.
- **ENG-CORE-070** (MUST): Cook mode logs to standard error and to its own `cook.log`, and leaves the game's log file and its backup untouched.
  - Accept: Running the test game in cook mode writes its log lines to standard error and to `cook.log`, replacing the previous `cook.log`, and leaves `log.txt` and `log.previous.txt` byte-identical.

## Open questions

None.

## References

None.
