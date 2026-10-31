---
id: ENG-LOOP
title: Main loop and application states
status: review
summary: Refines the main loop and application-state contract in ENG-ARCH: tick timing, the state model and its registration, transition requests and conflicts, the lifecycles of the built-in states, the pre-tick queue, and the save point.
depends: [ENG-ARCH, ENG-CORE, ENG-PLAT]
---

# Main loop and application states

## Purpose

The facade crate owns the main loop and the application-state machine (ENG-ARCH, Crate layering). ENG-ARCH fixes their contract: the frame sequence, fixed-tick timing, the built-in states, and their transitions. This spec refines that contract to the level of detail needed to implement it, and settles what ENG-ARCH and ENG-CORE hand to it: what a transition request contains, how conflicting requests resolve, and what happens when a state's work fails.

## Scope

- In: the frame sequence in detail, tick timing (tick rate, accumulator, frame-time snapping, the frame cap wait), the application-state model and how games register states, transition requests and conflicts, the lifecycles of Boot, Loading, Hold, and Exit including their failure paths, the pre-tick queue, and the save point.
- Out: save format and how long saving may take (world state and saves spec, Q-010); which surroundings the player needs, the trigger for Hold (world and areas spec); focus among screens (UI spec); vsync and presentation (rendering spec); input devices and bindings (ENG-PLAT).

## Design

### Frame sequence

The frame sequence is ENG-ARCH's steps 0 to 7, with the save point between steps 3 and 4. This spec adds what happens at the edges of a frame and between the steps:

| When | What |
| --- | --- |
| Start of the frame | The frame's start time is read from the monotonic clock (ENG-PLAT, Timing). The frame time is the difference from the previous frame's start; for the first frame it is 0. |
| Step 0 | The batch of requests made outside a tick is resolved (see Transitions). |
| After step 2 | The facade reads the loading status reported by the world layer (see Hold and Loading). |
| Before step 3 | The frame time becomes ticks, unless this is an entry frame (see Accumulator). |
| After each tick | The batch of requests made during the tick is resolved. |
| Save point | A pending save or snapshot is serialized (see Save point). |
| After step 4 | In Loading, the ready gates are polled (see Loading). |
| Step 5 | Render-extract interpolates by the frame's interpolation factor (see Accumulator). |
| After step 7 | The frame cap wait (ENG-PLAT, Timing). |

### Tick timing

The game sets the tick rate when it registers with the engine; the default is 60 ticks per second. The rate is constant for the whole run, and every tick has the same length (ENG-ARCH, Main loop and timing). Systems read the tick length from their context, never from a clock. ENG-ARCH's per-tick budgets assume 60 ticks per second, so a game with another rate re-checks them against its own tick length.

Assumption: the maximum ticks per frame (default 4) and the snapping tolerance (default 0.2 ms) are game settings too, set at registration.

Invalid timing settings are a bug and panic at registration, naming the values:

- The tick rate must be above zero, and the maximum at least 1.
- The tolerance must be under half a tick, so a time lies within the tolerance of at most one whole number of ticks.
- 20 times the maximum must exceed the tick rate, so ENG-PLAT's hidden frame cap of 20 frames per second still keeps game time at real time.

#### Accumulator

In states that run ticks, each frame turns its frame time into ticks. With `t` as the frame time plus the carry from the previous frame, and `n` as the whole number of ticks nearest to `t`, limited to the range from 1 to the maximum:

1. **Snapping**: if `t` lies within the snapping tolerance of `n` ticks, the snapped time is exactly `n` ticks, and the carry becomes the difference. Otherwise the snapped time is `t`, and the carry becomes zero. The carry keeps game time from drifting from real time (ENG-ARCH-026).
2. **Ticks**: the snapped time is added to the accumulator. The frame runs as many whole ticks as the accumulator holds, at most the maximum, and subtracts them. If more were due, the accumulator keeps only the fraction of a tick, and the rest is dropped (ENG-ARCH-003).
3. **Interpolation factor**: the remaining fraction of a tick, from 0 to 1, by which render-extract interpolates between the previous and the current transforms (ENG-ARCH-021).

An **entry frame** is a frame in which a state that runs ticks is entered, or in which a freeze ends. Entering a state clears the accumulator and the carry. An entry frame discards its frame time and runs no further tick, so a long loading frame or a low frame cap can't produce a burst of ticks (ENG-ARCH-033). Ticking starts in the next frame. A transition right after a tick, into another state that runs ticks, makes that frame an entry frame too, and the frame's remaining ticks are skipped.

Assumption: in states that run no ticks, and in entry frames, the interpolation factor keeps the value of the last frame that ran ticks, so pausing doesn't make moving objects jump to their current tick's position.

#### Tick debugging

Development builds let a developer freeze and step the simulation, for debugging physics, AI, and content logic. Release builds don't have it.

- **Freeze** stops ticks without a transition: no hooks run and no screen opens. Rendering and UI continue, and UI commands are applied at the end of the UI update, as in a state that runs no ticks.
- A freeze lasts until it is ended, across transitions, and affects only states that run ticks. A play test started while frozen starts frozen; its snapshot is taken as usual.
- While frozen, edge events for the simulation are queued, and a step's tick takes them. Ending the freeze discards the queue, so a stale key press doesn't fire. This is a development-only exception to ENG-ARCH-018.
- **Step** runs exactly one tick in the next frame while frozen, whatever the accumulator holds. The tick receives an input snapshot like any other, so a stepped run is as reproducible as a normal one (ENG-ARCH-002). A step in a state that runs no ticks, or while not frozen, is ignored and logged at debug level.

There is no speed control: the simulation runs at real time or not at all.

Assumption: freeze and step are engine actions in a debug action set, bound by default bindings (ENG-PLAT, Bindings), and also exposed to the test hook.

### State model

The engine is always in exactly one application state (ENG-ARCH, Application states). There is no stack of states: nested menus are screens, not states.

Each state, built-in or registered by the game, is registered under a unique name and declares:

| Declaration | Meaning |
| --- | --- |
| Ticks run | Whether step 3 of the frame sequence runs. |
| World required | Whether the state may be entered only with a world present. |
| Screens | The screens active in the state. |
| Action sets | The action sets the state enables (ENG-PLAT, Action sets). |
| Payload type | Optional. The type of the payload a request for this state carries (see Transitions). |
| On enter | Optional. A function with access to the world, run when the state is entered. |
| On exit | Optional. A function with access to the world, run when the state is left. |

A **world is present** from the moment Loading starts loading one, or Edit loads one, until it is unloaded. It may be only partly loaded, as in Hold.

The engine fixes the first two declarations of the built-in states. The game supplies their screens and action sets:

| State | Ticks run | World required | The game supplies | Engine's on-enter work |
| --- | --- | --- | --- | --- |
| Boot | No | No | Boot screen | Boot's startup work (see Boot) |
| Main menu | No | No | Menu screens | Unloads a world, if present |
| Loading | No | No | Loading screen, ready gates | See Loading |
| Play | Yes | Yes | Gameplay screens and action sets | None |
| Paused | No | Yes | Which screens pause | None |
| Hold | No | Yes | Fade or indicator | None |
| Edit | No | No | Nothing; the editor supplies its own | Loads the world to edit |
| Exit | No | No | Screen shown while a save finishes | See Exit |

Assumption: a game can add its own on-enter and on-exit hooks to a built-in state. The engine's work runs first on enter and last on exit.

Systems don't know about states. A system runs whenever its phase runs, and its phase runs whenever the current state runs ticks (for the three tick phases) or in every frame (render-extract). The system lists stay fixed after startup (ENG-CORE, Systems and phases). Code that must react to a state change does so in the hooks.

A duplicate state name is a bug and panics at startup, naming both registrations, as for systems.

#### Resume

A transition either names its target state or is a **resume**. Each state records a **resume target**: the state it was entered from, set whenever it is entered by a transition that is not a resume. A resume returns to the current state's resume target. Entering a state by a resume keeps that state's own resume target, so chains unwind correctly: Play → a game's cutscene → Paused, then resume twice, returns to the cutscene and then to Play.

Paused and Hold are both left by a resume. Paused therefore returns to Play or Hold, whichever it was entered from (ENG-ARCH's transition table), and Hold returns to whichever ticking state was interrupted, including a game-registered one such as a cutscene that teleports the player.

Assumption: a resume from a state without a resume target, such as Boot, is an invalid request (see Transitions).

### Transitions

A transition request holds:

- Its target: a state's name, or resume (see Resume).
- A source label, used in the log.
- A payload, if the target declares a payload type. Saying which save Loading loads, or which error Main menu shows, is what payloads are for. The queue lives in the core crate, which can't name types of higher layers, so the payload is an opaque boxed value, downcast by the target's on-enter hook.

Requests go through the core crate's queue (ENG-CORE, Transition requests) and are applied at two **application points**: at step 0 of each frame, for requests made outside a tick during the previous frame, and right after each tick, for requests made during that tick (ENG-ARCH, Frame sequence). The requests that reach one application point form a batch.

A request is valid if all of these hold:

- Its target is registered.
- The transition from the current state to the target is allowed. ENG-ARCH's transition table lists the allowed built-in transitions; a game adds allowed transitions to and from its own states when it registers them.
- A target that requires a world is entered with one present.
- Its payload matches the target's declared payload type. A missing payload, or one of another type, makes the request invalid.

Resolving a batch:

1. If the batch contains an Exit request, Exit is applied, and every other request is dropped.
2. Otherwise, if the batch contains a load failure (see Loading and Hold), that transition is applied, and every other request is dropped.
3. Otherwise, requests are checked in request order against the current state. The first valid one is applied; the rest of the batch is dropped and logged at debug level.
4. An invalid request is dropped and logged as a warning, naming its target and the current state.

Applying a transition runs these steps in order:

1. If the transition unloads the world, a pending save is serialized or dropped (see Save point).
2. The current state's on-exit hook runs.
3. The resume target is recorded, unless the transition is a resume.
4. The target becomes current. If it runs ticks, the accumulator and the carry are cleared, and the frame becomes an entry frame.
5. The target's on-enter hook runs.

Requests made by the hooks form part of the next batch, so no state is entered and left within one application point, and every state that is entered stays current until at least the next application point.

Assumption: hooks run like any other main-thread step that writes the world: the change epoch advances before each hook, and a command buffer is flushed after it (ENG-CORE, Change detection).

### Built-in state lifecycles

#### Boot

The game's `main` registers its pieces and hands control to the engine (ENG-ARCH, Engine/game boundary). The engine then creates the window and the worker pool and enters Boot, which runs frames like every other state, so a boot screen can animate. Boot loads the base content and, in release builds whose mod list has changed, cooks the mods on worker threads (ENG-GOAL-033). When that is done, it requests Main menu, or Edit in a development build started in edit mode. A fatal environment error during Boot ends the process as ENG-ARCH-027 requires.

Assumption: the registries are complete before Boot is entered, so a registration bug, such as a duplicate name, panics before the window opens.

#### Loading

Loading's payload names what to load: a new game or a **checked save**. A checked save is a value that only the engine's save check can create, so the type system ensures that no game code can request Loading for an unchecked save (ENG-ARCH-034). The load screen asks the engine to check a save, which runs as a worker job. On success, the job's result carries the checked save, and the screen requests Loading with it. On failure, an error is shown, and neither the state nor the world changes.

On enter, Loading unloads the current world, if any, and submits the loading jobs as urgent (ENG-CORE, Worker pool).

Loading ends with a transition to Play when both hold:

- The surroundings the player needs are loaded.
- Every ready gate passes. The facade polls the gates once per frame, after the UI update, and each gate may read the world. A gate that has passed stays passed for the rest of that Loading, so a momentary condition counts. A key-press gate reads a flag that the loading screen sets when it handles the key.

Without registered gates, Loading ends as soon as the surroundings are loaded.

A loading failure after the check, for example a corrupt area package, is a **load failure**: the facade requests Main menu with the error as its payload. This request outranks all others except Exit (see Transitions).

Assumption: a gate that blocks Loading for more than 30 s after the surroundings are loaded logs a warning naming the gate, once. Loading has no time limit, because a gate may wait for the player.

#### Hold

Hold is entered when the surroundings the player needs are not loaded (ENG-ARCH, Application states; the world and areas spec defines the trigger). After step 2 of each frame, the facade reads the loading status from the world layer. Once the surroundings are loaded and the state is Hold, it requests a resume, which applies at the next frame's step 0. If the state is Paused, entered from Hold, nothing happens until the player resumes into Hold; the next status check then ends Hold.

If the loading that Hold waits for fails, for example because an area package is corrupt or can't be read, it is a load failure, whether the state is Hold or Paused entered from Hold. The world is unloaded, Main menu shows the error, and the player loses progress since their last save. Such failures indicate a damaged installation, so no retry path exists.

How the data content spec handles invalid content in an area is separate: content that it accepts, perhaps with errors reported, is not a loading failure.

#### Exit

Exit is a built-in state, entered from any state (ENG-ARCH's transition table). It keeps the world until shutdown. Frames keep running while it waits, so the window stays responsive and the OS never reports the game as hung; a game screen can show that a save is being written.

- On enter, queued background jobs are dropped (ENG-CORE, Worker pool). A save held back because the surroundings aren't loaded is dropped with a warning, because they won't be loaded before the process ends.
- A save that is pending when Exit is entered, and not held back, is serialized at the next save point and written like any other. Save requests made after Exit is entered are rejected.
- Once no save is pending, no job is running, and no urgent job is queued, the current state's on-exit hook runs, the engine shuts its subsystems down in the reverse order of their creation, and the process exits with code 0.
- A write that fails is logged, and the exit continues. The previous save stays intact (ENG-GOAL-013).
- A close request in Exit ends the process at once, abandoning any write in progress. The atomic replace keeps the previous save intact (ENG-GOAL-013), so only the new save is lost, and a hung write never traps the player (ENG-PLAT, OS events). Exit otherwise has no time limit.

### Pre-tick queue

Two queues feed the pre-tick phase: effects deferred from the previous tick (ENG-ARCH-024) and UI commands queued in states that run ticks (ENG-ARCH, Frame sequence step 4). At the start of the pre-tick phase, before its first system runs, the tick receives its input snapshot, then the deferred effects are applied in first-in, first-out order, then the UI commands. Deferred effects go first because they were caused earlier: they were queued during the previous tick, before the UI update that produced the commands. Like edge events, all UI commands go to the first tick of a frame.

Deferred effects stay queued while no ticks run. In Paused, UI commands are therefore applied before older deferred effects, which wait until ticks resume. Unloading the world clears both queues.

The deferred-effect queue is part of world state, so a save or snapshot taken between two ticks of an effect chain continues that chain after loading. The world state and saves spec defines its format, including what happens to a deferred effect whose type or entry no longer exists. UI commands stay transient: a save taken while one is queued holds the world as it was before that command.

### Save point

A save, or an edit-mode snapshot, is serialized at the save point, between step 3 and step 4 (ENG-ARCH, Frame sequence). A save is **pending** from its request until it is serialized or dropped. A request is rejected with an error, and never becomes pending, if no world is present, in Edit, or after Exit is entered.

- A pending save is serialized only while the surroundings the player needs are loaded. A save requested in Loading or Hold, or in Paused entered from Hold, is held back until the first save point after they are loaded. Saves therefore never see a partly spawned area, and an autosave that coincides with Hold lands a few frames late.
- A save requested in a state that runs no ticks is applied as a UI command at the end of step 4 and serialized at the next frame's save point.

**Before the world is unloaded**: a transition that unloads the world first serializes a pending save, outside the save point, if the surroundings are loaded. Application points lie at tick boundaries, so the state is as consistent as at the save point, and "save and quit" works without the game waiting a frame. If a write is in progress, the new write starts when it finishes. A held-back save is dropped with a warning instead.

**Edit-mode snapshot**: the first frame of Play entered from Edit is an entry frame, so it runs no tick, and the snapshot is serialized at that frame's save point. The snapshot therefore holds the edited world before any tick changes it, including edits made in the UI update of the frame in which the play test was started (ENG-ARCH-007).

Assumption: saves are rejected in Edit because the edited world lives in source files; the snapshot is not a save.

## Requirements

- **ENG-LOOP-001** (MUST): Every simulation tick of a run has the length set by the game's tick rate at registration, 60 ticks per second by default.
  - Accept: A test system in a test game registered at 30 and at 60 ticks per second reads a tick length of exactly 1/30 s and 1/60 s on every tick, at frame caps of 30, 60, and 144 frames per second.
- **ENG-LOOP-002** (MUST): A resume returns to the state from which the current state was last entered by a transition other than a resume.
  - Accept: In the test game, Play → a registered cutscene state → Paused, then two resumes, enter the cutscene state and then Play; Hold → Paused → resume enters Hold.
- **ENG-LOOP-003** (MUST): A batch of transition requests that contains an Exit request enters Exit.
  - Accept: A batch of a Paused request followed by an Exit request enters Exit, and Paused's on-enter hook does not run.
- **ENG-LOOP-004** (MUST): In a batch without an Exit request or a load failure, only the first valid request is applied.
  - Accept: A tick that requests a registered cutscene state and then Paused enters the cutscene state; the Paused request appears in the debug log as dropped.
- **ENG-LOOP-005** (MUST): An invalid transition request leaves the application state unchanged and is logged as a warning naming the target and the current state.
  - Accept: A resume requested in Main menu, a request for a registered state that requires a world with no world present, and a request with a payload of the wrong type each leave the state unchanged and log one warning.
- **ENG-LOOP-006** (MUST): A transition requested by an on-enter or on-exit hook is not applied at the application point that ran the hook.
  - Accept: A state whose on-enter hook requests another state stays current for at least one frame, or one tick if entered after a tick, before the second transition applies.
- **ENG-LOOP-007** (MUST): In development builds, no tick runs while the simulation is frozen, except a stepped tick.
  - Accept: Freezing in Play for 5 s leaves the tick counter unchanged.
- **ENG-LOOP-008** (MUST): Release builds offer no way to freeze or step the simulation.
  - Accept: In a release build, the test hook offers no freeze or step call, and no freeze or step action is registered.
- **ENG-LOOP-009** (MUST): A loading failure during Hold, or during Paused entered from Hold, shows an error, unloads the world, and enters Main menu, whatever other requests except Exit are in its batch.
  - Accept: With an area package corrupted on disk, teleporting the player into that area ends in Main menu with an error naming the package, and the process keeps running. The same holds when the player pauses during that Hold, and when a request for another state is in the same batch.
- **ENG-LOOP-010** (MUST): A save requested while the surroundings the player needs are not loaded is serialized at the first save point after they are loaded.
  - Accept: A save requested during Hold produces a save file whose world state matches the world in the first frame after Hold ends, and no save file is written during Hold.
- **ENG-LOOP-011** (MUST): In Exit, frames keep running until no save is pending, no job is running, and no urgent job is queued; the process then exits with code 0.
  - Accept: With a save write slowed to 2 s by a test hook, quitting keeps the window responding to OS events throughout, the save file is complete, and the exit code is 0. A quit requested in the frame after a save request also produces a complete save file.
- **ENG-LOOP-012** (MUST): Loading enters Play only when the player's surroundings are loaded and every registered ready gate passes.
  - Accept: With a test gate that passes 3 s after the surroundings are loaded, Play is entered 3 s ± 1 frame after the surroundings are loaded.
- **ENG-LOOP-013** (MUST): At the start of the pre-tick phase, deferred effects are applied before UI commands, and both before the phase's first system runs.
  - Accept: A test with one deferred effect and one UI command that both append to a world-state list, and a pre-tick system that reads the list, finds the effect's entry first and both entries present.
- **ENG-LOOP-014** (MUST): The edit-mode snapshot of a play test is serialized in the first frame of Play, before any tick.
  - Accept: An entity moved in the editor's UI update in the frame that starts a play test is at its moved position in the snapshot, and the tick counter in the snapshot equals its value in Edit.
- **ENG-LOOP-015** (MUST): Registering two application states with the same name panics at startup, naming both registrations.
  - Accept: A test game build that registers a duplicate state name panics before the window opens, and the panic message names both registration sites.
- **ENG-LOOP-016** (MUST): In states that run ticks, each frame that ran its accumulator step interpolates by the fraction of a tick left in the accumulator.
  - Accept: At a tick rate of 60, with frame times injected at 6.944 ms, an entity moving at a constant velocity is drawn at positions that increase by the same distance ± 1 % every frame over 1,000 frames.
- **ENG-LOOP-017** (MUST): In development builds, each step while frozen runs exactly one tick, which receives the edge events queued since the previous step.
  - Accept: While frozen in Play, 10 steps advance the tick counter by exactly 10; a key press made before a step reaches that step's tick, and a key press made before the freeze ends reaches no tick.
- **ENG-LOOP-018** (MUST): An entry frame adds no frame time to the accumulator and runs no tick after the transition.
  - Accept: With a frame time of 8 s injected into the frame that enters Play from Loading, that frame runs no tick, and the next frame, at an injected 16.7 ms, runs at most one.
- **ENG-LOOP-019** (MUST): A save held back when Exit is entered is dropped with a logged warning, and the process still exits.
  - Accept: Quitting during Hold, with a save held back, logs one warning, writes no save file, and exits with code 0.
- **ENG-LOOP-020** (MUST): A close request in Exit ends the process at once.
  - Accept: With a save write stalled by a test hook, a close request in Exit ends the process within 1 s, and the previous save file loads unchanged.
- **ENG-LOOP-021** (MUST): A transition that unloads the world first serializes a pending save whose surroundings are loaded, and otherwise drops it with a logged warning.
  - Accept: A save and a request for Main menu made in the same frame from Paused produce a complete save file that loads. The same pair during Paused entered from Hold logs one warning and writes no save file.
- **ENG-LOOP-022** (MUST): A save requested with no world present, in Edit, or after Exit is entered is rejected with an error.
  - Accept: A save requested in Main menu, in Edit, and in Exit each return an error and write no save file.
- **ENG-LOOP-023** (MUST): The deferred-effect queue survives a save and load.
  - Accept: Saving after a tick that queued a deferred effect, then loading, gives the same world state after the next tick as a run without the save and load.
- **ENG-LOOP-024** (MUST): A failed save check leaves the application state and the world unchanged, and shows an error.
  - Accept: Choosing a corrupt save from Paused shows an error, keeps Paused, and leaves the world unchanged; game code has no way to build a Loading request for an unchecked save.
  - Refs: ENG-ARCH-034
- **ENG-LOOP-025** (MUST): A loading failure in Loading shows an error and enters Main menu.
  - Accept: A save that passes its check but refers to a corrupted area package ends in Main menu with an error naming the package.
- **ENG-LOOP-026** (MUST): Invalid timing settings panic at registration, naming the values.
  - Accept: A snapping tolerance of half a tick, a maximum of 0, and a tick rate of 90 with a maximum of 4 each panic before the window opens.
- **ENG-LOOP-027** (MUST): A ready gate that has passed stays passed for the rest of that Loading.
  - Accept: A gate that passes for one frame only, before the surroundings are loaded, doesn't block the transition to Play.
- **ENG-LOOP-028** (SHOULD): A ready gate that blocks Loading long after the surroundings are loaded logs a warning naming it.
  - Accept: A gate that never passes logs one warning naming the gate 30 s ± 1 s after the surroundings are loaded.

## Open questions

None.

## References

None.
