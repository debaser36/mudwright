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

- In: the frame sequence in detail, tick timing (tick rate, accumulator, frame-time snapping, the frame cap wait, development-only freeze and step), the application-state model and how games register states, transition requests and conflicts, the lifecycles of Boot, Loading, Hold, Edit, and Exit including their failure paths, the pre-tick queue, and the save point.
- Out: save format and how long saving may take (world state and saves spec); which surroundings the player needs, the trigger for Hold (world and areas spec); focus among screens (UI spec); vsync and presentation (rendering spec); input devices and bindings (ENG-PLAT).

## Design

### Frame sequence

The frame sequence is ENG-ARCH's steps 0 to 7, with the save point between steps 3 and 4. This spec adds what happens at the edges of a frame and between the steps:

| When | What |
| --- | --- |
| Start of the frame | The frame's start time is read from the monotonic clock (ENG-PLAT, Timing). The frame time is the difference from the previous frame's start, or from the previous frame's end if that was an entry frame (see Accumulator); for the first frame it is 0. |
| Step 0 | The batch of requests made outside a tick is resolved (see Transitions). A transition that starts a play test serializes the edit-mode snapshot (see Save point). |
| After step 2 | The facade reads the loading status reported by the world layer (see Hold and Loading). |
| Before step 3 | The frame time becomes ticks, unless this is an entry frame or the simulation is frozen (see Accumulator and Tick debugging). |
| After each tick | The facade reads the result of the tick's Hold check from the world layer and, if the surroundings the player needs are missing, adds a hold request to the tick's batch (see Hold). Then the batch of requests made during the tick is resolved. |
| Save point | A pending save is serialized (see Save point). |
| After step 4 | In Loading, the ready gates are polled (see Loading). |
| Step 5 | Render-extract interpolates by the frame's interpolation factor (see Accumulator). The world layer's Hold check runs at its start (see Hold). |
| After step 7 | The frame cap wait (ENG-PLAT, Timing). An entry frame then reads the clock again, as the next frame's baseline. |

### Tick timing

The game sets the tick rate when it registers with the engine; the default is 60 ticks per second. The rate is constant for the whole run, and every tick has the same length (ENG-ARCH, Main loop and timing). Systems read the tick length from their context, never from a clock. Frame times, the tick length, the accumulator, and the carry are integer nanoseconds; the tick length is one second divided by the tick rate, rounded to the nearest nanosecond. ENG-ARCH's per-tick budgets assume 60 ticks per second, so a game with another rate re-checks them against its own tick length.

The maximum ticks per frame (default 4) and the snapping tolerance (default 0.2 ms) are game settings too, set at registration.

Invalid timing settings are a bug and panic at registration, naming the values:

- The tick rate, a whole number of ticks per second, must be above zero, and the maximum at least 1.
- The tolerance must be at least 0 and under half a tick, so a time lies within the tolerance of at most one whole number of ticks.
- The tick rate divided by ENG-PLAT's hidden frame cap, plus one tick of margin for jitter, must not exceed the maximum, so the hidden frame cap still keeps game time at real time.

#### Accumulator

In states that run ticks, each frame turns its frame time into ticks. With `t` as the frame time, and `n` as the whole number of ticks nearest to `t`, limited to the range from 1 to the maximum:

1. **Snapping**: a tie in choosing `n` can't matter, since the tolerance is under half a tick. If `t` lies within the snapping tolerance of `n` ticks, the snapped time is exactly `n` ticks, and the difference, `t` minus `n` ticks, is added to the carry. Otherwise the snapped time is `t`, and the carry is unchanged.
2. **Carry**: once the carry's magnitude reaches half a tick, at or above, it is added to the snapped time of the next frame that snaps, and reset to zero. That frame applies the carry first and then adds its own difference to the reset carry, so the frame that pushes the carry past half a tick never applies it itself. A frame that snaps has a snapped time of at least one tick, and the carry it applies is under half a tick plus the tolerance, so under one tick; the sum is therefore positive, and the accumulator is never negative. The applied carry goes into the accumulator like any other time: a positive correction of half a tick runs an extra tick only once a second one makes up a whole tick, and a negative one can leave a frame with no tick. Snapping differences therefore never accumulate in game time, and game time stays within two ticks of real time (ENG-ARCH-026). An applied carry changes one frame's tick count by at most one.
3. **Ticks**: the snapped time is added to the accumulator. The frame runs as many whole ticks as the accumulator holds, at most the maximum, and subtracts them. If more were due, the accumulator keeps only the fraction of a tick, and the rest is dropped (ENG-ARCH-003).
4. **Interpolation factor**: the remaining fraction of a tick, from 0 to 1, by which render-extract interpolates between the previous and the current transforms (ENG-ARCH-021).

An **entry frame** is a frame in which a state that runs ticks is entered, or in which a freeze ends. Entering a state that runs ticks, or ending a freeze, clears the carry and sets the accumulator to the interpolation factor times one tick, at most one tick minus 1 ns, so the factor of 1 after a step doesn't run a tick at once, so drawing continues from the fraction last drawn instead of jumping back to the previous transforms. An entry frame discards its frame time and runs no further tick, so a long loading frame or a low frame cap can't produce a burst of ticks (ENG-LOOP-018). Its own work, such as on-enter hooks or an edit-mode snapshot, can be long too, so it ends by reading the clock again, and the next frame's frame time starts there. The first frame after an entry frame therefore measures only the time since that read, which is short, and runs a tick only if that time fills the accumulator; ticks then resume as frame times fill it, at most one per frame at a steady frame rate at or above the tick rate. A transition right after a tick, into another state that runs ticks, makes that frame an entry frame too, and the frame's remaining ticks are skipped.

In states that run no ticks, and in entry frames, the interpolation factor keeps the value of the last frame that ran ticks, so pausing doesn't make moving objects jump to their current tick's position. It starts at 0 and resets to 0 when the world is unloaded.

#### Tick debugging

Development builds let a developer freeze and step the simulation, for debugging physics, AI, and content logic, which serves authoring productivity (ENG-GOAL, Quality attributes). Release builds don't have it.

- **Freeze** stops ticks without a transition: no hooks run and no screen opens. While frozen, the accumulator step is skipped and the frame runs no tick, as if no tick were due. Everything else behaves as in a state that runs ticks, so ENG-ARCH's rules apply unchanged: edge events for the simulation and UI commands wait for the next tick, rendering and UI continue, and the interpolation factor keeps its value.
- Freeze, unfreeze, and step requests take effect at the next frame's step 0, after its transition, in request order, each checked against the state at that moment, so a freeze requested during frame N stops ticks from frame N+1. A stepped tick leaves the accumulator and the carry unchanged.
- A freeze can be requested in any state. It lasts until it is ended, across transitions, and affects only states that run ticks, so one requested in Paused stops ticks once Play resumes. A play test started while frozen starts frozen; its snapshot is taken as usual. The frame in which a freeze ends is an entry frame.
- **Step**: a step requested during frame N runs exactly one tick in frame N+1, whatever the accumulator holds, if frame N+1's step 0 finds the simulation frozen. Further steps requested during frame N are ignored and logged at debug level, so each step is one frame and one tick. The tick receives an input snapshot like any other, including the edge events waiting for it, so a stepped run is as reproducible as a normal one (ENG-ARCH-002). After a step, the interpolation factor is 1, so the frame draws that tick's result. A step in a state that runs no ticks, or while not frozen, is ignored and logged at debug level. So is a step requested in frame N if frame N+1's step 0 enters a state that runs no ticks, or if frame N+1 is an entry frame, such as one that ends the freeze or starts a play test.

There is no speed control: the simulation runs at real time or not at all.

Freeze and step are reached through the test hook and the debug console (ENG-DIAG, Console commands), nowhere else. The test hook scripts them by frame number, since no tick number advances while frozen.

### State model

The engine is always in exactly one application state (ENG-ARCH, Application states). There is no stack of states: nested menus are screens, not states.

Each state, built-in or registered by the game, is registered under a unique name and declares:

| Declaration | Meaning |
| --- | --- |
| Ticks run | Whether step 3 of the frame sequence runs. |
| World required | Whether the state may be entered only with a world present. |
| Screens | The screens active in the state. |
| Action sets | The action sets the state enables (ENG-PLAT, Action sets). |
| Resumable | Whether the state can be left by a resume (see Resume). |
| Payload | Optional. The type of the payload a request for this state carries, and whether that payload is required (see Transitions). |
| On enter | Optional. A function that receives the world if one is present, run when the state is entered. |
| On exit | Optional. A function that receives the world if one is present, run when the state is left. |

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
| Edit | No | No | Nothing; the editor supplies its own | See Edit |
| Exit | No | No | Screen shown while a save finishes | See Exit |

A game can add its own on-enter and on-exit hooks to a built-in state. The engine's work runs first on enter and last on exit.

Systems don't know about states. A system runs whenever its phase runs, and its phase runs whenever the current state runs ticks (for the three tick phases) or in every frame (render-extract). The system lists stay fixed after startup (ENG-CORE, Systems and phases). Code that must react to a state change does so in the hooks.

A duplicate state name is a bug and panics at startup, naming both registrations, as for systems. So does a transition that a game registers to or from a state that isn't registered, naming that state.

#### Resume

A transition either names its target state or is a **resume**. Each state records a **resume target**: the state it was entered from, set whenever it is entered by a transition that is not a resume. A resume returns to the current state's resume target. Entering a state by a resume keeps that state's own resume target, so chains unwind correctly: Play → a game's cutscene → Paused, then resume twice, returns to the cutscene and then to Play.

Paused and Hold are both left by a resume. Paused therefore returns to Play or Hold, whichever it was entered from (ENG-ARCH's transition table), and Hold returns to whichever ticking state was interrupted, including a game-registered one such as a cutscene that teleports the player.

A resume is valid whenever the current state is resumable, has a resume target, that target is registered, and its world requirement holds; it needs no entry in the transition table. Of the built-in states, only Paused and Hold are resumable, so a stale resume target, such as Main menu's Boot or Play's Loading, is never used. Hold may be entered from every state that runs ticks, built-in or registered, so a game declares only the transitions between its states and the others it names, such as Play to a cutscene.

A resume from a state that isn't resumable or has no resume target, such as Boot, is an invalid request (see Transitions). Only Paused, Hold, and registered states that declare it are resumable. Boot, Loading, Edit, and Exit are never resume targets, because their on-enter work starts up, loads, or restores: a resume whose target is one of them is invalid, so a resumable game state entered from Loading can't resume into it.

### Transitions

A transition request holds:

- Its target: a state's name, or resume (see Resume).
- Its kind: normal, hold, or load failure. Only the facade makes hold requests (see Hold) and load-failure requests (see Loading).
- A source label, used in the log.
- A payload, if the target declares one. Loading requires one, naming what to load. Main menu and Edit take an optional one, an error to show. Exit takes an optional fatal error (see Exit). The queue lives in the core crate, which can't name types of higher layers, so the payload is an opaque boxed value, downcast by the target's on-enter hook. The engine checks its type when it resolves the request, so the downcast can't fail. A resume carries no payload, and it is exempt from the target's payload check, since the target was entered with its payload earlier, so a resume into a state that requires one is valid; the target's on-enter hook then receives no payload.

Requests go through the core crate's queue (ENG-CORE, Transition requests) and are applied at two **application points**: at step 0 of each frame, for requests made outside a tick during the previous frame, and right after each tick, for requests made during that tick (ENG-ARCH, Frame sequence). The requests that reach one application point form a batch.

A request is valid if all of these hold:

- Its target is registered.
- The transition from the current state to the target is allowed. ENG-ARCH's transition table lists the allowed built-in transitions; a game adds allowed transitions to and from its own states when it registers them. Exceptions extend the table: a load-failure request is allowed from every state except Exit; a hold request from every state that runs ticks, and a converted one (see Resolving a batch, step 3) from the state its original request was valid from; a resume as described under Resume; and during a play test, a request for Edit from every state except Exit (see Edit).
- A target that requires a world is entered with one present.
- Its payload matches the target's declaration: a required payload is present, and a payload that is present has the declared type.
- The current state isn't Exit; Exit's own rule follows this list.

No transition leaves Exit. An Exit request in Exit is neither valid nor invalid: it is ignored and logged at debug level, unless it carries a fatal error, which is added to the running Exit. Exit keeps every fatal error it receives, in request order, and shows each after any pending save, as if Exit had been entered with them. The facade makes no load-failure request in Exit, which stops loading anyway.

Resolving a batch:

1. During a play test, every request for Main menu becomes a request for Edit, keeping its kind and payload (see Edit).
2. Every request is checked for validity against the current state. An invalid request is dropped and logged as a warning, naming its target and the current state.
3. While a world is present and the most recent surroundings reading (see Hold) finds the surroundings the player needs missing, a valid request whose target runs ticks becomes a hold request that carries the original request: its target, payload, and whether it is a resume; a resume's target is its resume target. Hold requests, load failures, and requests that start a play test aren't converted, and nothing is converted in Hold or Loading, which already wait for the surroundings. The carried request stays with Hold while the player pauses during it and resumes into it again. It was valid when it was converted and the world stays present, so it isn't checked again. When the surroundings are loaded, Hold ends by applying the carried request instead of a resume, as the original transition: a fresh entry receives its payload, learns that it isn't a resume, and records as its resume target the state the request was made in, and a carried resume stays a resume. So no tick runs without the surroundings, even after a resume from Paused entered from Hold or a teleport applied while paused.
4. Of the valid requests, one is applied: an Exit request if there is one (of several, the first that carries a fatal error, otherwise the first; the fatal errors of the others are added to it), otherwise a load failure, otherwise a hold request, otherwise the first in request order. Among several load failures, the first in request order wins; among several hold requests, a converted one wins over the facade's own, since it carries the target that was asked for, and then the first in request order. A hold therefore can't be lost to a game request made in the same tick, such as a cutscene that teleports the player.
5. The other valid requests are dropped as superseded and logged at info level.

Making a request returns a ticket, through which the requester reads the request's status: pending until the application point that resolves it, then applied, invalid, or superseded, so a screen can tell the player when an action didn't happen (ENG-LOOP-057). A request converted to a hold request stays pending while Hold carries it, reads applied when Hold ends by applying it, and reads superseded if the world is unloaded or Exit is entered first. An Exit request ignored in Exit reads superseded, and one whose fatal error is added to the running Exit reads applied.

Applying a transition runs these steps in order:

1. If the transition unloads the world, a pending save is serialized or dropped (see Save point). A transition unloads the world if its target is Main menu, Loading, or Edit and a world is present. The rest of unloading runs as the target's engine on-enter work, before the game's own on-enter hook (see Unloading the world).
2. The current state's on-exit hook runs.
3. The resume target is recorded, unless the transition is a resume.
4. The target becomes current. If it runs ticks, the accumulator and the carry restart (see Accumulator), and the frame becomes an entry frame.
5. If the transition starts a play test, the edit-mode snapshot is serialized (see Save point).
6. The target's on-enter hook runs.

Both hooks run on a resume as on any transition, and each learns whether the transition is a resume, so a hook can skip work, such as restarting a cutscene, that only a fresh entry needs.

Hooks return nothing. A hook that meets an error it can't handle requests Exit with a fatal error; failed loads reach the facade through the loading status, not through hooks (see Loading). Anything else is a bug that panics.

Requests made by the hooks form part of the next batch, so no state is entered and left within one application point, and every state that is entered stays current until at least the next application point.

Hooks run like any other main-thread step that writes the world: the change epoch advances before each hook, and a command buffer is flushed after it (ENG-CORE, Change detection).

### Built-in state lifecycles

#### Boot

The game's `main` registers its pieces and hands control to the engine (ENG-ARCH, Engine/game boundary). The engine resolves the directories (ENG-PLAT, Startup order), then creates the window and the worker pool and enters Boot, which runs frames like every other state, so a boot screen can animate. Boot's on-enter work only submits jobs: loading the base content and, in release builds whose mod list has changed, cooking the mods on worker threads (ENG-GOAL-033), which the player can skip (ENG-MOD, Cooking mods). Boot is done when the content layer reports the base content loaded and every mod cook has finished or been skipped; it then requests Main menu, or Edit in a development build started in edit mode. A fatal environment error during startup, before Boot is entered, or during Boot ends the process as ENG-ARCH-027 requires.

Failures during Boot:

| Failure | Outcome |
| --- | --- |
| Invalid base content, such as a malformed entry | Reported and handled as ENG-DATA defines; Boot continues (ENG-GOAL-032). |
| A damaged asset in a base package | Replaced with a placeholder (ENG-ASSET); Boot continues. |
| A base package that is missing or can't be opened | A fatal environment error naming the package, since the installation is damaged (ENG-ARCH-027). |
| A mod that fails to cook | Handled as ENG-MOD defines; Boot continues without it. |

No load failure can happen in Boot, since no world is present.

The registries are complete before Boot is entered, so a registration bug, such as a duplicate name, panics before the window opens.

#### Loading

Loading's payload names what to load: a new game or a **checked save**. A checked save is a value of a type with no public constructor, created only by the engine's save check, so game code can't build a Loading request for an unchecked save (ENG-LOOP-024). The load screen asks the engine to check a save, which runs as a worker job. On success, the job's result carries the checked save, and the screen requests Loading with it. In Play, ticks keep running meanwhile. If Loading isn't valid by then, for example because the player entered Hold or a cutscene, its ticket reads invalid, and the screen shows that loading isn't possible now and discards the checked save. On failure, an error is shown, and neither the state nor the world changes.

On enter, Loading unloads the current world, if any (see Unloading the world), and submits the loading jobs as urgent (ENG-CORE, Worker pool).

Loading ends with a transition to Play when both hold:

- The surroundings the player needs are loaded.
- Every ready gate passes. The facade polls the gates in every frame of Loading, from the first, after the UI update, whether or not the surroundings are loaded yet, and each gate may read the world. A gate that has passed stays passed for the rest of that Loading, so a momentary condition counts. Gates start unpassed on each entry to Loading. A key-press gate reads a flag that the loading screen sets when it handles the key.

When both hold after the gates are polled, the facade requests Play, which applies at the next step 0. A gate is game code; a gate that panics is a bug like any other panic.

Without registered gates, Loading ends as soon as the surroundings are loaded.

A **load failure** is a failed load that the surroundings the player needs depend on, in any state, for example corrupt area data, or a failed load of the world Edit needs. The facade requests Main menu with the error as its payload, as a load-failure request, which is valid in every state except Exit and outranks all others except Exit (see Transitions). The error names the package that failed to load (ENG-ASSET).

The facade learns of a load failure from the **loading status** the world layer reports after step 2: for the surroundings the player needs, whether they are loading, loaded, or failed, and on failure the error.

A load that nothing depends on yet is not a load failure. If a prefetch of an area the player doesn't need yet fails, the failure is logged and play continues. If the player later needs that area, it is loaded again, and a failure then is a load failure.

A gate that blocks Loading for more than 30 s after the surroundings are loaded logs a warning naming the gate, once. Loading has no time limit, because a gate may wait for the player.

#### Hold

Hold is entered, through a hold request from the facade, when the surroundings the player needs are not loaded (ENG-ARCH, Application states; the world and areas spec defines the trigger). The world layer's Hold check runs in the post-tick phase (ENG-WORLD); the facade reads its result right after the tick and adds the hold request to that tick's batch, so Hold takes effect right after the tick (ENG-ARCH-030). After step 2 of each frame, the facade reads the loading status from the world layer, which evaluates it like the Hold check, from the streaming focus's current position and the area table and load set as they stand (ENG-WORLD), so a teleport applied in an earlier UI update counts even before the next load-set update. In Edit, the loading status covers the world Edit loads on entry, until it is loaded; areas streamed around the editor camera afterward are the editor's concern (ENG-EDIT). Once the surroundings are loaded and the state is Hold, it requests a resume, or applies the carried request if Hold was entered through a converted one (see Transitions), at the next frame's step 0. If the state is Paused, entered from Hold, nothing happens until the player resumes into Hold; the next status check then ends Hold.

The **surroundings reading** says whether the surroundings the player needs are loaded. Its most recent value comes from the latest of the loading status after step 2, the post-tick Hold check, and the render-extract Hold check; the hold conversion (see Transitions) and the save point (see Save point) both use it.

Frames without ticks get the same guarantee from render-extract instead of a transition. At the start of render-extract, in every state with a world present except Edit, where the editor shows whatever is loaded, the world layer runs the Hold check again (ENG-WORLD). If the surroundings the player needs are missing, render-extract extracts no world geometry, and the frame draws the Hold state's fade or indicator beneath the active screens. A teleport applied by a UI command while paused therefore never shows an unloaded area. The state doesn't change; resuming then enters Hold (see Transitions). Edit is left out because the editor's camera, not the player, decides what it shows. In Loading and Exit, their screens draw over the fade like any other.

If the loading that Hold waits for fails, it is a load failure, whether the state is Hold or Paused entered from Hold. The world is unloaded, Main menu shows the error, and the player loses progress since their last save.

Such failures indicate a damaged installation, so no retry path exists. A transient read error ends the same way.

How the data content spec handles invalid content in an area is separate: content that it accepts, perhaps with errors reported, is not a loading failure. The same holds for a failed asset, which the assets and streaming spec replaces with a placeholder.

#### Edit

A **play test** lasts from a transition from Edit to Play until Edit is entered again (ENG-ARCH, Edit mode).

- Entering Edit from Boot or Main menu loads the world to edit. If that fails, it is a load failure.
- A play test starts with a request for Play, which the editor makes only once the surroundings the player needs at the start position (ENG-WORLD) are loaded, placing the player after the snapshot (ENG-EDIT, Play tests). The request carries no position, and the facade checks none.
- A play test stops with a request for Edit, from every state the play test can be in except Exit: Play, Paused, Hold, Loading, and game-registered states. Entering Edit this way restores the snapshot (ENG-ARCH, Edit mode), not the world from content. Stopping from Loading discards the load in progress (see Unloading the world). The restored world's surroundings then load like the edited world's, so a failure there is a load failure of Edit, which ends in Main menu (ENG-LOOP-043). Serializing the snapshot can't fail on a valid world, so a failure is a bug and panics.
- During a play test, a request for Main menu, including a load failure, becomes a request for Edit, keeping its error payload (see Transitions).
- Starting a new game or loading a save during a play test is allowed. The snapshot stays in memory, so stopping still restores the edited world (ENG-ARCH-007).
- Saves made during a play test are written to the save slots like any other.

#### Exit

Exit is a built-in state, entered from any state (ENG-ARCH's transition table). It keeps the world until shutdown. Its optional payload is a fatal error found after Boot, such as a lost GPU device (ENG-REN, Failures): a message naming the problem. Frames keep running while it waits, so the window stays responsive and the OS never reports the game as hung; a game screen can show that a save is being written.

- On enter, every queued job except save writes and the log writer is dropped (ENG-CORE, Worker pool). Loading stops as when the world is unloaded (see Unloading the world), but the world is kept, so no new jobs start. Only save writes then remain, and quitting during Loading or Hold doesn't wait for the load.
- Boot's base-content jobs are urgent. Exit entered during Boot cancels the queued ones, as it does loading jobs, and drops the queued jobs of a mod cook as background jobs. The running mod cook job ends in whatever step it is, before the next file or mod, and records nothing; the cook cache keeps what finished, so the next start continues the cook (ENG-MOD, Cooking mods).
- A save held back because the surroundings aren't loaded is dropped on enter, because they won't be loaded before the process ends. It is reported as not written (see Save point).
- A save that is pending when Exit is entered, and not held back, is serialized at the next save point and written like any other. Save requests made after Exit is entered are rejected.
- Once no save is pending, if anything needs reporting, Exit's screen shows it, in this order: each save that failed or was dropped, then the fatal error. A native message box shows it instead when the game supplies no Exit screen or render can't draw, as after a device loss (ENG-REN, Failures). It waits until the player confirms; a close request ends it only after Exit's first 2 s (see below). With the test hook active, a frame number scripted through it confirms in the player's place, the native message box included, so automated runs of Exit end. A native message box blocks the main thread, so it is shown only once no save write is running; the hang watcher (ENG-DIAG, Hangs) doesn't count that wait, and dismissing the box counts as confirming. The previous save stays intact (ENG-GOAL-013), and the player never quits believing a save worked.
- Once no save is pending, no job other than the log writer is running or urgently queued, and the player has confirmed whatever was shown, Exit's on-exit hook runs, the one on-exit hook that runs at shutdown rather than on a transition, the engine shuts its subsystems down in the reverse order of their creation, and the process exits.
- A close request in the first 2 s of Exit is ignored and logged at debug level, so a double-click on the close button never abandons a save. A later close request in Exit ends the process at once, abandoning any write in progress: the log buffer is written (ENG-CORE, Logging), and no on-exit hook or subsystem shutdown runs. An OS quit request in Exit counts as a close request. The atomic replace keeps the previous save intact (ENG-GOAL-013), so only the new save is lost, and a hung write never traps the player. This is the same event as ENG-PLAT's close request received while the engine is already exiting (ENG-PLAT, OS events). Exit otherwise has no time limit.

The saves that Exit reports, and that decide the exit code, are those pending or being written when Exit is entered; a save that failed earlier was reported when it failed (ENG-SAVE-073).

The exit code is 0 unless such a save wasn't written, because its write failed, it was dropped, or a close request abandoned it, or Exit carries a fatal error. It holds for a process ended by a close request in Exit too. This rule is stated only here, and ENG-LOOP-059 tests it.

The native message box is SDL's, as during startup (ENG-PLAT, File system paths).

### Unloading the world

Unloading the world, on entering Main menu, Loading, or Edit with a world present, runs in this order: a pending save is handled (see Save point); the world layer cancels its queued loading jobs through their handles (ENG-CORE, Worker pool), and step 2 discards the results of loading jobs that were already running; the deferred-effect queue and the queued UI commands are cleared (see Pre-tick queue); the interpolation factor resets to 0; and the world is replaced (ENG-CORE, World replacement). Exit stops loading the same way but keeps the world.

### Pre-tick queue

Two queues feed the pre-tick phase: effects deferred from the previous tick (ENG-ARCH-024) and UI commands queued in states that run ticks (ENG-ARCH, Frame sequence step 4). At the start of the pre-tick phase, before its first system runs, the tick receives its input snapshot, then the deferred effects are applied in first-in, first-out order, then the UI commands. Deferred effects go first because they were caused earlier: they were queued during the previous tick, before the UI update that produced the commands. Like edge events, all UI commands go to the first tick of a frame.

Deferred effects stay queued while no ticks run. In Paused, UI commands are therefore applied before older deferred effects, which wait until ticks resume. Unloading the world clears both queues.

UI commands still queued when a state that runs ticks is left for one that doesn't, such as those from the UI update just before a pause, are applied at the end of the next UI update, before that update's own commands, so the player's actions keep their order.

The deferred-effect queue is part of world state, so a save or snapshot taken between two ticks of an effect chain continues that chain after loading. The world state and saves spec defines its format, including what happens to a deferred effect whose type or entry no longer exists. UI commands stay transient: a save taken while one is queued holds the world as it was before that command.

### Save point

A save is serialized at the save point, between step 3 and step 4 (ENG-ARCH, Frame sequence). A save request isn't a UI command: it goes straight to the facade, whatever the state. The facade rejects it with an error if no world is present, in Edit, or after Exit is entered; otherwise the save is **pending** from that moment until it is serialized or dropped. One save is pending per slot: a request for a slot that already has a pending save replaces it, and pending saves for different slots are serialized at the same save point, in request order.

- A pending save is serialized at the next save point: in the same frame for a request made in step 3 or earlier, and in the next frame for one made in the UI update. A save requested while UI commands are queued waits instead for the first save point after they are applied: after the next tick in a state that runs ticks, or after the next UI update in one that runs none, where commands still queued when ticks stopped are applied. While frozen, it doesn't wait. A save therefore includes every UI command queued before its request, at any frame rate, except while frozen.
- A pending save is serialized only while the most recent surroundings reading (see Hold) says the surroundings the player needs are loaded. A save requested in Loading or Hold, or in Paused entered from Hold, is held back until the first save point after they are loaded. Saves therefore never see a partly spawned area, and an autosave that coincides with Hold lands a few frames late.

**Before the world is unloaded**: a transition that unloads the world first applies the queued UI commands, as at the end of a UI update, and serializes a pending save, outside the save point, if the most recent surroundings reading says they are loaded. Application points lie at tick boundaries, so the state is as consistent as at the save point, and "save and quit" works without the game waiting a frame. If a write is in progress, the new write starts when it finishes. A held-back save is dropped with a warning instead.

**Dropped saves**: a save that is dropped, not written, is reported to the game as not written, naming the save, like a failed write (ENG-SAVE-073), so a game screen can tell the player.

**Edit-mode snapshot**: the snapshot is serialized when the transition that starts a play test is applied, after Edit's on-exit hook and before Play's on-enter hook (see Transitions). Edit runs no ticks, so this is outside any tick, and the surroundings at the start position are loaded, because the editor requests Play only then (see Edit). The snapshot therefore holds the edited world, including edits made in the UI update of the frame in which the play test was requested, and nothing that Play's on-enter hooks or that frame's step 2 change (ENG-ARCH-007).

Saves are rejected in Edit because the edited world lives in source files; the snapshot is not a save.

## Requirements

In the Accepts below, the tick count is a test resource, registered as world state, that a test system in the pre-tick phase increments every tick.

- **ENG-LOOP-001** (MUST): Every simulation tick of a run has the length set by the game's tick rate at registration, 60 ticks per second by default.
  - Accept: A test system in a test game registered at 30 and at 60 ticks per second reads a tick length of exactly 33,333,333 ns and 16,666,667 ns on every tick, at frame caps of 30, 60, and 144 frames per second.
- **ENG-LOOP-002** (MUST): A resume returns to the state from which the current state was last entered by a transition other than a resume.
  - Accept: In the test game, Play → a registered cutscene state that declares itself resumable → Paused, then two resumes, enter the cutscene state and then Play; Hold → Paused → resume enters Hold.
- **ENG-LOOP-003** (MUST): A batch of transition requests that contains an Exit request enters Exit.
  - Accept: A batch of a Paused request followed by an Exit request enters Exit, and Paused's on-enter hook does not run.
- **ENG-LOOP-004** (MUST): In a batch without an Exit request, a load failure, or a hold request, only the first valid request is applied.
  - Accept: A tick that requests a registered cutscene state and then Paused enters the cutscene state; the Paused request is logged at info level as superseded.
- **ENG-LOOP-005** (MUST): An invalid transition request leaves the application state unchanged and is logged as a warning naming the target and the current state, except an Exit request in Exit without a fatal error, which is logged at debug level.
  - Accept: A resume requested in Boot, a request for a registered state that requires a world with no world present, and a request with a payload of the wrong type each leave the state unchanged and log one warning.
- **ENG-LOOP-006** (MUST): A transition requested by an on-enter or on-exit hook is not applied at the application point that ran the hook.
  - Accept: A state whose on-enter hook requests another state stays current until at least the next frame's step 0.
- **ENG-LOOP-007** (MUST): In development builds, no tick runs while the simulation is frozen, except a stepped tick.
  - Accept: Freezing in Play for 5 s leaves the tick count unchanged, also across a pause and resume during the freeze. A play test started while frozen runs no tick until a step or the end of the freeze.
- **ENG-LOOP-008** (MUST): Release builds offer no way to freeze or step the simulation.
  - Accept: In a release build, the test hook rejects a script containing a freeze or step call with an error, and the logged lists of registered actions and console commands contain no freeze or step.
- **ENG-LOOP-009** (MUST): Outside a play test, a load failure during Hold, or during Paused entered from Hold, shows an error, unloads the world, and enters Main menu.
  - Accept: With an area's data corrupted on disk, teleporting the player into that area ends in Main menu with an error naming the package, and the process keeps running. The same holds when the player pauses during that Hold.
- **ENG-LOOP-010** (MUST): A save requested while the surroundings the player needs are not loaded is serialized at the first save point after they are loaded.
  - Accept: A save requested during Hold produces a save file whose world state matches the world at the save point of the frame whose step 2 finishes loading the surroundings, and no save is serialized in an earlier frame. A save requested in the same tick as a teleport into an unloaded area is held back and not serialized in that frame. In Paused, a UI command that teleports the player 2 km into an unloaded area and a save request made in the same UI update serialize no save before the area is loaded.
- **ENG-LOOP-011** (MUST): In Exit, frames keep running until no save is pending, no job other than the log writer is running or urgently queued, and the player has confirmed whatever Exit shows; the process then exits, with the exit code that Exit defines.
  - Accept: With a save write slowed to 2 s by a test hook, quitting keeps every frame at most 50 ms of main-thread time throughout, the save file is complete, and the exit code is 0. A save whose write failed before Exit was entered, followed by a quit, exits with code 0.
- **ENG-LOOP-012** (MUST): Loading enters Play only when the player's surroundings are loaded and every registered ready gate passes.
  - Accept: With a test gate that passes 3 s after the surroundings are loaded, at a 60 fps frame cap, Play is entered 3 s ± 2 frames after the surroundings are loaded.
- **ENG-LOOP-013** (MUST): At the start of the pre-tick phase, deferred effects are applied before UI commands, and both before the phase's first system runs.
  - Accept: A test with one deferred effect and one UI command that both append to a world-state list, and a pre-tick system that reads the list, finds the effect's entry first and both entries present.
- **ENG-LOOP-014** (MUST): The edit-mode snapshot of a play test is serialized in the first frame of Play, before any tick.
  - Accept: An entity moved in the editor's UI update in the frame that starts a play test is at its moved position in the snapshot, and the tick count in the snapshot equals its value in Edit. An entity spawned by a test on-enter hook of Play is not in the snapshot.
- **ENG-LOOP-015** (MUST): Registering two application states with the same name panics at startup, naming both registrations.
  - Accept: A test game build that registers a duplicate state name panics before the window opens, and the panic message names both registration sites. A build that registers a transition to an unregistered state panics before the window opens, naming that state.
- **ENG-LOOP-016** (RETIRED): Covered by ENG-ARCH-021.
- **ENG-LOOP-017** (MUST): In development builds, each step while frozen runs exactly one tick.
  - Accept: While frozen in Play, 10 steps advance the tick count by exactly 10. A freeze and a step requested in the same frame while not frozen give the next frame exactly one tick.
- **ENG-LOOP-018** (MUST): An entry frame adds no frame time to the accumulator and runs no tick after the transition.
  - Accept: With a frame time of 8 s injected into the frame that enters Play from Loading, that frame runs no tick, and the next frame, at an injected 16.7 ms, runs exactly one. The same holds for the frame that ends a 5 s freeze, also when a step ran just before the freeze ends. With no injected time, at a 60 fps frame cap, and Play's on-enter hook stalled for 8 s by a test hook, the entry frame runs no tick, each of the next 10 frames runs at most one, and a tick has run by the third frame after it.
- **ENG-LOOP-019** (MUST): A save held back when Exit is entered is dropped and reported as not written, and the process still exits.
  - Accept: Quitting during Hold, with a save held back, writes no save file, reports the save to the game as not written, shows that on Exit's screen, and exits with a non-zero code after confirmation.
- **ENG-LOOP-020** (MUST): A close request made 2 s or more after Exit is entered ends the process at once, with the exit code that Exit defines; an earlier one is ignored.
  - Accept: With a save write stalled by a test hook, a close request 0.5 s into Exit leaves the process running, and one 3 s into Exit ends it within 1 s with a non-zero exit code, without running Exit's on-exit hook; the previous save file loads unchanged.
- **ENG-LOOP-021** (MUST): A transition that unloads the world first serializes a pending save whose surroundings are loaded, and otherwise drops it with a logged warning.
  - Accept: A save and a request for Main menu made in the same frame from Paused produce a complete save file that loads. The same pair during Paused entered from Hold logs one warning and writes no save file.
- **ENG-LOOP-022** (MUST): A save requested with no world present, in Edit, or after Exit is entered is rejected with an error.
  - Accept: A save requested in Main menu, in Edit, and in Exit each return an error and write no save file.
- **ENG-LOOP-023** (MUST): The deferred-effect queue survives a save and load.
  - Accept: In a scene with no physics, since physics caches are rebuilt on load and may diverge (ENG-ARCH, Edit mode), saving after a tick that queued a deferred effect, then loading, gives the same world state after the next tick as a run without the save and load.
- **ENG-LOOP-024** (MUST): A failed save check leaves the application state and the world unchanged, and shows an error.
  - Accept: Choosing a corrupt save from Paused shows an error, keeps Paused, and leaves the world unchanged. A compile-fail test that constructs a checked save outside the engine doesn't compile.
- **ENG-LOOP-025** (MUST): A load failure in Loading shows an error and enters Main menu.
  - Accept: A save that passes its check but refers to an area whose data is corrupted ends in Main menu with an error naming the package.
- **ENG-LOOP-026** (MUST): Invalid timing settings panic at registration, naming the values.
  - Accept: A snapping tolerance of half a tick, a tick rate of 0, a maximum of 0, a tick rate of 90 with a maximum of 4, and a tick rate of 61 with a maximum of 4 each panic before the window opens; a tick rate of 60 with a maximum of 4 doesn't. These values are test sizes for ENG-PLAT's hidden frame cap of 20 fps.
- **ENG-LOOP-027** (MUST): A ready gate that has passed stays passed for the rest of that Loading.
  - Accept: A gate that passes for one frame only, before the surroundings are loaded, doesn't block the transition to Play.
- **ENG-LOOP-028** (SHOULD): A ready gate that blocks Loading long after the surroundings are loaded logs a warning naming it.
  - Accept: A gate that never passes logs one warning naming the gate 30 s ± 1 s after the surroundings are loaded.
- **ENG-LOOP-029** (MUST): A load failure outranks every other request in its batch except Exit.
  - Accept: A load failure and a request for a registered state in one batch enter Main menu; with an Exit request in the batch, they enter Exit.
- **ENG-LOOP-030** (MUST): A save pending when Exit is entered, and not held back, is written before the process exits.
  - Accept: A quit requested in the frame after a save request, and one requested in the same frame as a save request in Play, each produce a complete save file that loads.
- **ENG-LOOP-031** (MUST): Edge events made while frozen wait for the next tick.
  - Accept: A key press made while frozen reaches the next stepped tick exactly once; with no step, it reaches the first tick after the freeze ends exactly once.
- **ENG-LOOP-032** (MUST): Hold ends at the first step 0 after the surroundings the player needs are loaded, by a resume or by applying the request it carries.
  - Accept: A teleport from a registered state that runs ticks into an unloaded area whose loading finishes in step 2 of frame N returns to that state at step 0 of frame N + 1. If the player pauses during that Hold, Paused stays current after the area has loaded.
- **ENG-LOOP-033** (MUST): Boot requests Main menu only after the base content is loaded and each changed mod is cooked or skipped by the player (ENG-MOD, Cooking mods).
  - Accept: A release build of the test game with a changed mod list enters Main menu only after all cooking jobs have finished. When the player skips, it enters Main menu once the mods that weren't skipped have cooked.
- **ENG-LOOP-034** (RETIRED): Covered by ENG-ARCH-027, ENG-PLAT-046, and ENG-LOOP-048.
- **ENG-LOOP-035** (MUST): Applying a transition runs the current state's on-exit hook before the target's on-enter hook.
  - Accept: A test recording hook calls across Play → Paused → Play finds each state's on-exit call before the next state's on-enter call.
- **ENG-LOOP-036** (MUST): Unloading the world clears the deferred-effect queue and the queued UI commands.
  - Accept: With one deferred effect and one UI command queued in Play, loading a save from Play applies neither in the loaded world.
- **ENG-LOOP-037** (MUST): Entering Exit cancels queued loading jobs, and no loading job starts afterward.
  - Accept: Quitting during Loading with 100 area jobs queued, each taking under 100 ms, exits within 2 s, and no queued job starts after Exit is entered.
- **ENG-LOOP-038** (MUST): A failed load that nothing depends on yet is logged and leaves the state unchanged.
  - Accept: With the data of an area the player doesn't need corrupted, its failed prefetch logs one error and Play continues; walking into that area then ends in Main menu with an error.
- **ENG-LOOP-039** (MUST): A failed save write in Exit shows the failure and waits for the player before the process exits with a non-zero code.
  - Accept: With a write made to fail by a test hook, the failure stays on screen for 10 s without input, and confirming it ends the process with a non-zero code.
- **ENG-LOOP-040** (MUST): Stopping a play test from any state except Exit enters Edit and restores the snapshot.
  - Accept: A play test that moves an entity, stopped once each from Play, Paused, Hold, Loading after loading a save, and a registered cutscene state, ends in Edit with the world equal to the snapshot.
- **ENG-LOOP-041** (RETIRED): The editor, not the facade, waits for the surroundings at the start position (ENG-EDIT, Play tests).
- **ENG-LOOP-042** (MUST): During a play test, a request for Main menu enters Edit, keeping its error payload.
  - Accept: Quitting to the main menu from Paused during a play test enters Edit; a load failure in Hold during a play test enters Edit and shows the error.
- **ENG-LOOP-043** (MUST): A failed load of the world Edit needs shows an error and enters Main menu.
  - Accept: With the data of the edited world's area corrupted, opening the editor ends in Main menu with an error naming the package.
- **ENG-LOOP-044** (MUST): Exit with a fatal error shows its message after any pending save is written, and the process exits with a non-zero code.
  - Accept: A test hook that requests Exit with a fatal error in Play, one frame after a save request, writes a complete save file, shows the message, and exits with a non-zero code only after the message is confirmed. The same hook in Main menu shows the message and exits with a non-zero code. After the device-loss test hook, the message appears in a native message box.
  - Refs: ENG-REN-069
- **ENG-LOOP-045** (MUST): A save request that isn't rejected becomes pending at once, and with the surroundings the player needs loaded, is serialized at the first save point after every UI command queued before it has been applied.
  - Accept: A save requested in a tick is in a file written from that frame's save point; a save requested in the UI update in Play and in Paused is serialized at the next frame's save point: in each case, the tick count stored in the save file equals the tick count at that save point. At a 144 fps frame cap in Play, a UI command and a save request made in the same UI update give a save file that contains the command's change. The same pair followed by a quit to the main menu in the next frame gives a save file that contains the change.
- **ENG-LOOP-046** (MUST): A hold request outranks every other request in its batch except Exit and a load failure.
  - Accept: A tick in a registered cutscene state that requests another registered state and then teleports the player into an unloaded area enters Hold in the same frame as the teleport, and no frame draws geometry from the unloaded area. Once the area is loaded, the next state is the other registered state, not the cutscene.
- **ENG-LOOP-047** (MUST): The accumulator is never negative, and the interpolation factor stays within 0 to 1.
  - Accept: Over 10,000 frames with injected frame times alternating between 2 ms and one tick ±0.1 ms, from a fixed seed, the accumulator is never negative and the interpolation factor never leaves 0 to 1. Over 10,000 frames at one tick − 0.1 ms, the accumulator never goes below 0, frames with no tick occur only where the carry is applied, and game time stays within two ticks of real time.
- **ENG-LOOP-048** (MUST): A base package that is missing or can't be opened at Boot is a fatal environment error naming the package.
  - Accept: Starting the test game with one base package removed, and with another one's header corrupted, each shows a message naming the package, exits with a non-zero code, and writes no crash report.
- **ENG-LOOP-049** (MUST): A resume is invalid in a state that isn't resumable.
  - Accept: A resume requested in Main menu, and one in Play after a load, each leave the state unchanged and log one warning. A resume in a registered cutscene state that declares itself resumable returns to the state it was entered from, and its on-enter hook receives no payload. The same cutscene state entered from Loading rejects a resume with one warning.
- **ENG-LOOP-050** (MUST): A fatal error carried by an Exit request is never lost to another Exit request.
  - Accept: A batch with a plain quit followed by an Exit request with a fatal error, and a fatal-error Exit request made in Exit while a save write is slowed to 2 s by a test hook, each show the fatal error's message after the save completes and exit with a non-zero code. Two fatal-error Exit requests in one batch show both messages, in request order.
- **ENG-LOOP-051** (MUST): While the surroundings the player needs are not loaded, a request for a state that runs ticks enters Hold instead, and Hold then resumes into the requested state.
  - Accept: In Paused, a UI command teleports the player 2 km into an unloaded area, and the player resumes. The next state is Hold, no tick runs until the area is loaded, and the state after Hold is Play. A request from Play for a registered state that requires a payload, made in the tick of a teleport into an unloaded area, enters Hold and then that state, whose on-enter hook receives the payload as a fresh entry, and a resume from it returns to Play. The same holds when the player pauses during that Hold and resumes into it before the area is loaded.
- **ENG-LOOP-052** (MUST): Quitting during a mod cook in Boot exits without waiting for the cook to finish.
  - Accept: With a test mod whose cook takes 60 s in jobs of under 100 ms each, quitting 2 s into the cook exits within 1 s, and the next start cooks only the files not cooked before. The cook also ends at its next file or mod when the game quits while it compares the mods' files with the last cook or cooks their data content.
- **ENG-LOOP-053** (MUST): Outside Edit, a frame that finds the surroundings the player needs missing at render-extract draws no world geometry, in every state.
  - Accept: In Paused, a UI command teleports the player 2 km into an unloaded area. The unloaded-area check of ENG-GOAL-030 counts no frame, the pause screen stays drawn over the Hold fade, the state stays Paused, and resuming enters Hold.
  - Refs: ENG-GOAL-030
- **ENG-LOOP-054** (MUST): A step requested for a frame that is an entry frame runs no tick.
  - Accept: While frozen in Play, a step and the end of the freeze requested in the same frame give a next frame that runs no tick, and the step is logged at debug level as ignored. A step requested in Play while not frozen, and one requested in Paused while frozen, each run no tick and are logged at debug level as ignored.
- **ENG-LOOP-055** (MUST): In states that run no ticks and in entry frames, the interpolation factor keeps the value of the last frame that ran ticks, and unloading the world resets it to 0.
  - Accept: With an entity moving at 5 m/s in Play at an injected frame time of 1/144 s, pausing leaves its drawn position unchanged over 60 paused frames, and after resuming, no drawn position lies behind the one drawn before. After quitting to Main menu and starting a new game, the first frame in Play interpolates by 0.
- **ENG-LOOP-056** (MUST): UI commands still queued when a state that runs ticks is left for one that doesn't are applied at the end of the next UI update, before that update's own commands.
  - Accept: A UI command queued in the UI update just before a pause and one issued in the first paused frame each append to a world-state list; the list holds them in that order after the first paused frame.
- **ENG-LOOP-057** (MUST): The requester of a transition can read whether its request was applied, invalid, or superseded.
  - Accept: A test screen that requests Paused in the same tick as a teleport into an unloaded area reads "pending" right after the request and "superseded" at its next UI update, and an info line names the request; a request for an unregistered state reads "invalid". A request for Play from Paused while the surroundings the player needs are missing reads "pending" while Hold carries it and "applied" once Hold ends in Play. The same request reads "superseded" when a load failure ends that Hold in Main menu.
- **ENG-LOOP-058** (MUST): One save is pending per slot, and a later request for the same slot replaces the pending one.
  - Accept: Two save requests for one slot before a save point write one file, holding the second request's world; requests for two slots in one frame write both files.
- **ENG-LOOP-059** (MUST): The process's exit code follows Exit's exit-code rule.
  - Accept: A clean quit exits with 0. A quit with a failed save write, one with a dropped held-back save, one whose write a close request abandons, and one with a fatal error each exit with a non-zero code.
- **ENG-LOOP-060** (MUST): The engine's on-enter work for a built-in state runs before the game's on-enter hook for it, and its on-exit work after the game's on-exit hook.
  - Accept: The test game's on-enter hooks for Main menu, entered from Paused, and for Loading, entered from Play, each find no world entity present, since the engine's unloading ran first. The test game's on-exit hook for Exit logs a line that precedes the engine's subsystem shutdown lines.
- **ENG-LOOP-061** (MUST): A resume whose target is Boot, Loading, Edit, or Exit is invalid.
  - Accept: A test state that is resumable and entered from Loading, from Edit, and from Boot through test hooks, then asked to resume, reads "invalid" each time, logs a warning naming the target and the current state, and stays current.

## Open questions

None.

## References

None.
