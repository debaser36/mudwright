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
| Start of the frame | The frame's start time is read from the monotonic clock (ENG-PLAT, Timing). The frame time is the difference from the previous frame's start. |
| Step 0 | The batch of requests made outside a tick is resolved (see Transitions). |
| Before step 3 | The frame time is added to the accumulator, and the number of ticks to run is computed (see Accumulator). |
| After each tick | The batch of requests made during the tick is resolved. |
| Save point | A pending save or snapshot is serialized (see Save point). |
| After step 4 | In Loading, the ready gates are polled (see Loading). |
| Step 5 | Render-extract interpolates by the frame's interpolation factor (see Accumulator). |
| After step 7 | The frame cap wait (ENG-PLAT, Timing). |

### Tick timing

The game sets the tick rate when it registers with the engine; the default is 60 ticks per second. The rate is constant for the whole run, and every tick has the same length (ENG-ARCH, Main loop and timing). Systems read the tick length from their context, never from a clock. ENG-ARCH's per-tick budgets assume 60 ticks per second, so a game with another rate re-checks them against its own tick length.

Assumption: the maximum ticks per frame (default 4) and the snapping tolerance (default 0.2 ms) are game settings too, set at registration. A game with a high tick rate raises the maximum so that ENG-PLAT's hidden frame cap of 20 frames per second still keeps game time at real time: 20 frames per second times the maximum must exceed the tick rate.

#### Accumulator

In states that run ticks, each frame turns its frame time into ticks:

1. **Snapping**: the frame time plus the carry from the previous frame is compared with each whole number of ticks from one to the maximum. If it lies within the snapping tolerance of one of them, it counts as exactly that many ticks, and the difference becomes the new carry. Otherwise the carry becomes zero. The carry keeps game time from drifting from real time (ENG-ARCH-026).
2. **Ticks**: the snapped time is added to the accumulator. The frame runs as many whole ticks as the accumulator holds, at most the maximum, and subtracts them. If more were due, the accumulator keeps only the fraction of a tick, and the rest is dropped (ENG-ARCH-003).
3. **Interpolation factor**: the remaining fraction of a tick, from 0 to 1, by which render-extract interpolates between the previous and the current transforms (ENG-ARCH-021).

Entering a state that runs ticks, and ending a freeze, clear the accumulator and the carry (ENG-ARCH-033).

Assumption: in states that run no ticks, the interpolation factor keeps the value of the last frame that ran ticks, so pausing doesn't make moving objects jump to their current tick's position.

#### Tick debugging

Development builds let a developer freeze and step the simulation, for debugging physics, AI, and content logic. Release builds don't have it.

- **Freeze** stops ticks in any state that runs them, without a transition: no hooks run and no screen opens. Rendering and UI continue. While frozen, the loop treats the current state as one that runs no ticks: edge events for the simulation are discarded, UI commands are applied at the end of the UI update, and the accumulator is cleared when the freeze ends (ENG-ARCH, Input routing and Main loop and timing).
- **Step** runs exactly one tick in the next frame while frozen, whatever the accumulator holds. The tick receives an input snapshot like any other, so a stepped run is as reproducible as a normal one (ENG-ARCH-002).

There is no speed control: the simulation runs at real time or not at all.

Assumption: freeze and step are engine actions in a debug action set, bound by default bindings (ENG-PLAT, Bindings), and also exposed to the test hook.

### State model

The engine is always in exactly one application state (ENG-ARCH, Application states). There is no stack of states: nested menus are screens, not states.

Each state, built-in or registered by the game, is registered under a unique name and declares:

| Declaration | Meaning |
| --- | --- |
| Ticks run | Whether step 3 of the frame sequence runs. |
| World required | Whether the state may be entered only with a world loaded. |
| Screens | The screens active in the state. |
| Action sets | The action sets the state enables (ENG-PLAT, Action sets). |
| On enter | Optional. A function with access to the world, run when the state is entered. |
| On exit | Optional. A function with access to the world, run when the state is left. |

Systems don't know about states. A system runs whenever its phase runs, and its phase runs whenever the current state runs ticks (for the three tick phases) or in every frame (render-extract). The system lists stay fixed after startup (ENG-CORE, Systems and phases). Code that must react to a state change does so in the hooks.

A duplicate state name is a bug and panics at startup, naming both registrations, as for systems.

#### Resume

A transition either names its target state or is a **resume**. Each state records a **resume target**: the state it was entered from, set whenever it is entered by a transition that is not a resume. A resume returns to the current state's resume target. Entering a state by a resume keeps that state's own resume target, so chains unwind correctly: Play → a game's cutscene → Paused, then resume twice, returns to the cutscene and then to Play.

Paused and Hold are both left by a resume. Paused therefore returns to Play or Hold, whichever it was entered from (ENG-ARCH's transition table), and Hold returns to whichever ticking state was interrupted, including a game-registered one such as a cutscene that teleports the player.

Assumption: a resume from a state without a resume target, such as Boot, is a rejected request (see Transitions).

### Transitions

A transition request names its target state, or is a resume (see Resume). Requests go through the core crate's queue (ENG-CORE, Transition requests) and are applied at two **application points**: at step 0 of each frame, for requests made outside a tick during the previous frame, and right after each tick, for requests made during that tick (ENG-ARCH, Frame sequence). The requests that reach one application point form a batch.

A request is valid if its target is registered, the transition from the current state to the target is allowed, and a target that requires a world is entered with one loaded. ENG-ARCH's transition table lists the allowed built-in transitions; a game adds allowed transitions to and from its own states when it registers them.

Resolving a batch:

1. If the batch contains an Exit request, Exit is applied and every other request is dropped.
2. Otherwise, requests are checked in request order against the current state. The first valid one is applied; the rest of the batch is dropped and logged at debug level.
3. An invalid request is dropped and logged as a warning, naming its target and the current state.

Applying a transition runs the current state's on-exit hook, records the resume target (unless the transition is a resume), makes the target current, clears the accumulator if the target runs ticks, and runs the target's on-enter hook. Requests made by the hooks form part of the next batch, so no state is entered and left within one application point, and every state that is entered stays current until at least the next application point.

Assumption: a request also carries an optional payload handed to the target's on-enter hook, such as which save Loading loads, and a source label for the log. Hooks run like any other main-thread step that writes the world: the change epoch advances before each hook, and a command buffer is flushed after it (ENG-CORE, Change detection).

### Built-in state lifecycles

#### Boot

The game's `main` registers its pieces and hands control to the engine (ENG-ARCH, Engine/game boundary). The engine then creates the window and the worker pool and enters Boot, which runs frames like every other state, so a boot screen can animate. Boot loads the base content and, in release builds whose mod list has changed, cooks the mods on worker threads (ENG-GOAL-033). When that is done, it requests Main menu, or Edit in a development build started in edit mode. A fatal environment error during Boot ends the process as ENG-ARCH-027 requires.

Assumption: the registries are complete before Boot is entered, so a registration bug, such as a duplicate name, panics before the window opens.

#### Loading

Loading is entered with a payload naming what to load: a new game or a save. A save is checked before Loading is requested (ENG-ARCH-034): the code that offers loading, such as the load screen, runs the check as a worker job and requests Loading only if it passes. On enter, Loading unloads the current world, if any, and submits the loading jobs as urgent (ENG-CORE, Worker pool).

Loading ends with a transition to Play when both hold:

- The surroundings the player needs are loaded.
- Every **ready gate** passes. A ready gate is a check the game registers, such as "shaders are warmed up" or "the player pressed a key on the loading screen". The facade polls the gates once per frame, after the UI update; each gate may read the world.

Without registered gates, Loading ends as soon as the surroundings are loaded. A loading failure shows the error and requests Main menu, as ENG-ARCH's transition table states.

#### Hold

Hold is entered when the surroundings the player needs are not loaded (ENG-ARCH, Application states; the world and areas spec defines the trigger), and left by a resume once they are. If loading fails during Hold, for example because an area package is corrupt or can't be read, the engine handles it as a failed Loading: the error is shown, the world is unloaded, and the state becomes Main menu. The player loses progress since their last save. Such failures indicate a damaged installation, so no retry path exists.

How the data content spec handles invalid content in an area is separate: content that it accepts, perhaps with errors reported, is not a loading failure.

#### Exit

Exit is a built-in state, entered from any state (ENG-ARCH's transition table). It runs no ticks, routes no input to the simulation, and keeps the world loaded until shutdown. Frames keep running while it waits, so the window stays responsive and the OS never reports the game as hung; a game screen can show that a save is being written.

- On enter, queued background jobs are dropped (ENG-CORE, Worker pool).
- A save requested before Exit was entered and not yet serialized is serialized at the next save point and written like any other. Save requests made after Exit is entered are rejected.
- Once no job is running and no urgent job is queued, the current state's on-exit hook runs, the engine shuts its subsystems down in the reverse order of their creation, and the process exits with code 0.
- Close requests in Exit are ignored, so a save write always finishes.

Assumption: there is no time limit on the wait. A write that never finishes keeps the process in Exit; the saves spec bounds write times (Q-010).

### Pre-tick queue

Two queues feed the pre-tick phase: effects deferred from the previous tick (ENG-ARCH-024) and UI commands queued in states that run ticks (ENG-ARCH, Frame sequence step 4). At the start of the pre-tick phase, before its first system runs, the tick receives its input snapshot, then the deferred effects are applied in first-in, first-out order, then the UI commands. Deferred effects go first because they were caused earlier: they were queued during the previous tick, before the UI update that produced the commands. Like edge events, all UI commands go to the first tick of a frame.

Deferred effects stay queued while no ticks run. In Paused, UI commands are therefore applied before older deferred effects, which wait until ticks resume. Unloading the world clears both queues.

### Save point

A save, or an edit-mode snapshot, is serialized at the save point, between step 3 and step 4 (ENG-ARCH, Frame sequence). This spec adds when a requested save may be serialized:

- Only while the surroundings the player needs are loaded. A save requested in Loading or Hold, or in Paused entered from Hold, waits and is serialized at the first save point after they are loaded. Saves therefore never see a partly spawned area, and an autosave that coincides with Hold lands a few frames late.
- A save requested in a paused state is applied as a UI command at the end of step 4 and serialized at the next frame's save point.

**Edit-mode snapshot**: the first frame of Play entered from Edit runs no tick, whatever the accumulator holds, and the snapshot is serialized at that frame's save point. The snapshot therefore holds the edited world before any tick changes it, including edits made in the UI update of the frame in which the play test was started (ENG-ARCH-007).

## Requirements

- **ENG-LOOP-001** (MUST): Every simulation tick of a run has the length set by the game's tick rate at registration, 60 ticks per second by default.
  - Accept: The test game registered at 30 and at 60 ticks per second runs 1,800 and 3,600 ticks in 60 s of Play, ± 1, at frame caps of 30, 60, and 144 frames per second.
- **ENG-LOOP-002** (MUST): A resume returns to the state from which the current state was last entered by a transition other than a resume.
  - Accept: In the test game, Play → a registered cutscene state → Paused, then two resumes, enter the cutscene state and then Play; Hold → Paused → resume enters Hold.
- **ENG-LOOP-003** (MUST): A batch of transition requests that contains an Exit request enters Exit.
  - Accept: A batch of a Paused request followed by an Exit request enters Exit, and Paused's on-enter hook does not run.
- **ENG-LOOP-004** (MUST): In a batch without an Exit request, only the first valid request is applied.
  - Accept: A tick that requests a registered cutscene state and then Paused enters the cutscene state; the Paused request appears in the debug log as dropped.
- **ENG-LOOP-005** (MUST): An invalid transition request leaves the application state unchanged and is logged as a warning naming the target and the current state.
  - Accept: A resume requested in Main menu, and a request for Play while no world is loaded, each leave the state unchanged and log one warning.
- **ENG-LOOP-006** (MUST): A transition requested by an on-enter or on-exit hook is not applied at the application point that ran the hook.
  - Accept: A state whose on-enter hook requests another state stays current for at least one frame, or one tick if entered after a tick, before the second transition applies.
- **ENG-LOOP-007** (MUST): In development builds, no tick runs while the simulation is frozen, and each step runs exactly one tick.
  - Accept: Freezing in Play for 5 s leaves the tick counter unchanged; 10 steps then advance it by exactly 10.
- **ENG-LOOP-008** (MUST): Release builds offer no way to freeze or step the simulation.
  - Accept: In a release build, the debug action set and the test hook's freeze and step calls are absent.
- **ENG-LOOP-009** (MUST): A loading failure during Hold shows an error, unloads the world, and enters Main menu.
  - Accept: With an area package corrupted on disk, teleporting the player into that area ends in Main menu with an error naming the package, and the process keeps running.
- **ENG-LOOP-010** (MUST): A save requested while the surroundings the player needs are not loaded is serialized at the first save point after they are loaded.
  - Accept: A save requested during Hold produces a save file whose world state matches the world in the first frame after Hold ends, and no save file is written during Hold.
- **ENG-LOOP-011** (MUST): In Exit, frames keep running until no job is running and no urgent job is queued; the process then exits with code 0.
  - Accept: With a save write slowed to 2 s by a test hook, quitting keeps the window responding to OS events throughout, the save file is complete, and the exit code is 0.
- **ENG-LOOP-012** (MUST): Loading enters Play only when the player's surroundings are loaded and every registered ready gate passes.
  - Accept: With a test gate that passes 3 s after the surroundings are loaded, Play is entered 3 s ± 1 frame after the surroundings are loaded.
- **ENG-LOOP-013** (MUST): At the start of the pre-tick phase, deferred effects are applied before UI commands, and both before the phase's first system runs.
  - Accept: A test with one deferred effect and one UI command that both append to a world-state list, and a pre-tick system that reads the list, finds the effect's entry first and both entries present.
- **ENG-LOOP-014** (MUST): The first frame of Play entered from Edit runs no tick, and the edit-mode snapshot is serialized in that frame.
  - Accept: An entity moved in the editor's UI update in the frame that starts a play test is at its moved position in the snapshot, and the tick counter in the snapshot equals its value in Edit.
- **ENG-LOOP-015** (MUST): Registering two application states with the same name panics at startup, naming both registrations.
  - Accept: A test game build that registers a duplicate state name panics before the window opens, and the panic message names both registration sites.
- **ENG-LOOP-016** (MUST): Every frame interpolates by the fraction of a tick left in the accumulator after its ticks ran.
  - Accept: At a tick rate of 60 and a frame cap of 144, an entity moving at a constant velocity is drawn at positions that increase by the same distance ± 1 % every frame over a 10 s capture.

## Open questions

None.

## References

None.
