---
id: ENG-DIAG
title: Diagnostics
status: review
summary: Logging beyond the core sink, the full profiler, the timing overlay and diagnostics view, debug views and the debug console, crash reports for panics and for crashes that are not panics, bug reports, failures, and the diagnostics budget.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ENG-LOOP, ENG-ASSET, ENG-SAVE, ENG-REN, ENG-UI, ENG-MOD, ADR-0029, ADR-0032, ADR-0033]
---

# Diagnostics

## Purpose

Diagnostics is how developers and players find out what the engine did and why: what it logged, where frame time went, what memory it holds, and what state it was in when it crashed. ENG-ARCH and ENG-CORE define the base: the log sink, per-phase timers, and the crash report written on a panic. This spec refines those and adds what they leave out.

## Scope

- In: logging beyond the core sink; the full profiler; the timing overlay and the diagnostics view; debug views and the debug console; crash reports, including crashes that are not Rust panics; bug reports from players; what development and release builds each contain; failures; the diagnostics budget.
- Out: the log sink, per-phase timers, and timing captures themselves (ENG-CORE); the panic hook and `panic = "abort"` (ENG-ARCH, Error handling and panics); each subsystem's own debug drawing (its spec); the editor's panels (ENG-EDIT).

## Design

### Builds

| Feature | Development build | Release build |
| --- | --- | --- |
| Log sink, per-phase timers, timing captures (ENG-CORE) | Yes | Yes |
| Crash helper and crash reports | Yes | Yes |
| Full profiler | Yes | Only in a profiling build, behind a cargo feature; never in builds shipped to players |
| Performance overlay | Yes | Yes |
| Diagnostics view | Yes | No |
| Debug console and debug views | Yes | No |
| Bug report bundles | Yes | Yes |

A **profiling build** is a release build with the profiler feature enabled. It runs the optimized code that players get, so its timelines show release performance.

Assumption: the parts live in these crates. Core (layer 0) holds the span macros and the profiler backend, the crash helper's client and its helper mode, and the log sink's additions, because every crate needs them and the panic hook is there. The screens crate (layer 4) draws the performance overlay and the crash notice. A new `devtools` crate in layer 4 holds the diagnostics view, the debug console, the debug view list, and the log panel; like the editor, the facade depends on it only behind a cargo feature that release builds leave out (ENG-ARCH, Crate layering).

### Logging

The core crate's sink (ENG-CORE, Logging) is unchanged: the log file with one backup, standard error, and the ring buffer for crash reports. This spec adds a fourth target, the development build's log panel (see Errors while playing), and limits that keep a misbehaving system from filling the disk.

Assumption: each line holds a timestamp since start, the level, the thread name, the crate or module, and the message, as plain text. A message that repeats the previous one exactly is written once, followed by a count when a different message arrives. A log file stops growing at 64 MB; the sink then writes one line saying so and keeps only errors, up to a further 16 MB.

### Full profiler

The full profiler records named spans on every thread, and GPU timings, and shows them on a timeline in an external viewer. It complements the per-phase timers (ENG-CORE), which ship in every build and measure budgets; the profiler answers why a budget is missed.

Code marks spans through the core crate's span macros, which wrap the `profiling` crate; profiling builds enable its Tracy backend (ADR-0033). Without the profiler feature the macros compile to nothing. GPU timings come from render's timestamp queries (ENG-REN), which core forwards to Tracy's GPU timeline.

- Every engine system is a span, named after the system, so a profile shows the same breakdown as the per-phase timers and below it. Worker jobs are spans named after their job kind.
- Tracy runs in on-demand mode: it records nothing until a viewer connects, listens on localhost only, and doesn't broadcast (ADR-0033).

Assumption: crates add spans inside their systems and jobs only where a profile shows the need, beyond the automatic ones above.

### Performance overlay and diagnostics view

Two displays read the per-phase timers that the core crate exposes (ENG-CORE, Per-phase timers):

- The **performance overlay** is for players and ships in every build. A player setting turns it on (ENG-UI, Settings mechanism). It shows frames per second, frame time with a short graph, and the CPU and GPU time of a frame. It is drawn with the UI toolkit, because egui is not in release builds (ADR-0029).
- The **diagnostics view** is for developers and exists only in development builds. It is drawn with egui (ADR-0029) and shows the time of each frame step and simulation subsystem against its budget (ENG-ARCH, Frame budget), current and peak memory per asset kind (ENG-ASSET, Lifetime and memory), and VRAM use.

### Debug views and the debug console

This spec owns the debug console and the switching of debug views. Each subsystem spec still defines what its own debug view draws, such as ENG-PHYS's colliders or ENG-CMB's view cones; this spec defines how views are registered, listed, and switched on and off, and how commands reach the console.

Both exist only in development builds and are compiled out of release builds, like the editor (ENG-GOAL-017). Console commands can change world state, so in a release build the console would be a cheat console that players come to rely on; the engine does not offer one. ENG-PLAT's engine-defined action that opens the console is registered only in development builds.

#### Debug views

A **debug view** is one switchable development display that a subsystem defines, such as ENG-PHYS's navmesh or ENG-TER's shading paths. A crate registers each of its views at startup with a dotted name, such as `physics.navmesh`, and a help line. While a view is on, its crate draws it, usually through render's debug drawing (ENG-REN, Render API). Views are listed and switched in the diagnostics view and by console command.

Assumption: the set of views that are on is kept across runs in the user data directory, so a developer debugging one system doesn't switch it on again after every restart.

#### Console commands

Engine and game crates register console commands in Rust at startup, as they register components: a name, typed parameters, a help line, and a function. Besides registered commands, the console has two built-ins that reach the content language (ADR-0003, ENG-DATA):

- `eval <condition>` evaluates a condition and prints its value.
- `do <effect>` applies an effect, written as in content (ENG-DATA, Effects in content), such as `do give_item(letter)` or `do asked = true`.

Every effect type a game registers is therefore usable from the console without its own command. Effects and commands that change world state are queued as UI commands and applied at the start of the next tick's pre-tick phase (ENG-LOOP, Pre-tick queue), so a console change is as reproducible as any other input.

Assumption: the console's condition context has the player as its subject and no conversation, so a name that needs a conversation fails with an error naming it. Tick freeze and step (ENG-LOOP, Tick debugging), switching debug views, and writing a bug report bundle are also console commands. The console keeps a history across runs in the user data directory.

#### Errors while playing

In a development build, a small badge in a corner of the screen shows the number of errors and warnings logged since start. Clicking it opens a log panel, drawn with egui, that filters by level and crate. A burst of errors, such as a hot reload of a broken file, raises the count instead of covering the screen.

### Crash reports

A crash is either a Rust panic, caught by the panic hook (ENG-ARCH, Error handling and panics), or a crash that is not a panic: a fault inside a C library, a stack overflow, running out of memory, or any other fatal signal or exception. A panic hook can't catch the second kind, and after a stack overflow or heap corruption code running inside the crashed process can't be trusted.

Crashes that are not panics are therefore handled by a **crash helper**: a small separate process that the game starts at boot and that watches it. When the game crashes, the helper writes a **minidump**, a file holding every thread's stack and registers at the moment of the crash, and a text report beside it. The crashed process does almost nothing itself, so the report is written even after a stack overflow or heap corruption. A minidump is read later with a debugger and the debug symbols of the build that crashed.

The helper is built on Embark's crash-handling crates (ADR-0032). It is the game executable started in a helper mode early in Boot, so nothing extra ships, and it talks to the game over a local socket. Panics use it too: the panic hook writes its text report as ENG-ARCH defines and also asks the helper for a minidump before the process aborts. On Windows this request is the only way a panic or an allocation failure gets a minidump, because Rust's abort there skips every in-process handler (ADR-0032, Consequences).

Assumption: the crash helper starts at step 4 of ENG-PLAT's startup order (ENG-PLAT, File system paths), when core receives the user data directory, so a crash during the rest of Boot is caught. The helper mode skips the startup order entirely, including the single-instance lock, and receives the report directory from the game. A crash in steps 1 to 3 gets only the panic hook's report.

**Hangs**: a deadlock or an endless loop freezes the game without crashing it. The crash helper also watches for these: if the main thread finishes no frame for 10 s outside Loading, the helper writes a minidump and a report marked as a hang, and leaves the game running. A native message box blocks the main thread on purpose, during startup (ENG-PLAT, File system paths) and in Exit (ENG-LOOP, Exit), so time while one is open doesn't count. The game tells the helper when it opens and closes one, through the same channel as the frame signal. A stall that recovers leaves only the report behind. Assumption: hang detection is off while a debugger is attached, so a breakpoint doesn't produce hang reports.

**Minidump size**: a minidump holds thread stacks, registers, the module list, and small regions of memory around the pointers they reference, not the process's whole memory. That keeps it to a few MB, small enough to attach to a bug report, and keeps most of what was in memory out of it. It can't show heap state.

**Report contents**: the text report of a panic, a crash that is not a panic, and a hang has the same form. It refines ENG-ARCH's assumed contents, which it keeps: the panic message or the signal or exception, a backtrace where one can be taken, the last 200 log lines, the build version, and the active mods with their load order.

Assumption: the report also names the OS and its version, the CPU, RAM, the GPU and its driver version, the application state, the active region, and the time since start. Each report and its minidump share a name made of the date, the time, and the kind (panic, crash, or hang). The user data directory keeps the 10 newest reports; writing an eleventh deletes the oldest.

**Privacy**: the log sink and the report writer replace the player's home directory in every path with `~` on Linux and `%USERPROFILE%` on Windows, so the OS user name never appears in a log, a report, or a bundle. Players post these files in public forums. A minidump's memory regions are not rewritten.

Reports stay on the player's machine; nothing is uploaded (ENG-GOAL, Non-goals). On the next start, the game tells the player that the previous run crashed and offers to open the folder holding the report, so the player can attach it to a bug report.

### Bug reports

A **bug report bundle** is one zip archive that holds what a bug report needs, written to the user data directory (ENG-PLAT, File system paths). The player asks for one, and the game writes it:

- the current log file and the previous run's backup (ENG-CORE, Logging);
- the crash reports and minidumps in the user data directory;
- the player settings and the mod list with its load order (ENG-MOD, Mod list and load order);
- a timing capture of the frames just before the request (ENG-CORE, Per-phase timers);
- a save of the current world, if a world is present, written for the bundle.

The save makes most world-state bugs reproducible.

Assumption: the bundle's save is requested like any save and serialized at the save point (ENG-LOOP, Save point), but it ignores the game's rules for when saving is allowed, is written into the bundle instead of a slot, and never appears in the save list (ENG-SAVE, Save files and slots). The timing capture covers the last 300 frames, kept in a ring buffer. The engine's default settings screen has an entry that writes a bundle; a game that replaces that screen calls the same function. Development builds also bind a key to it.

### Failures

| Failure | Result |
| --- | --- |
| The crash helper can't start | The game runs without it and logs a warning. Panics still write their report from the panic hook; crashes that are not panics and hangs leave no report. |
| The crash helper ends while the game runs | The game logs a warning and continues as above. |
| The user data directory can't be written | Reports go to the temporary directory, as ENG-ARCH defines for panics. |
| A bug report bundle can't be written, for example on a full disk | The partial archive is deleted, and the player sees a message naming the problem. |
| The bundle's save can't be serialized yet, because the surroundings the player needs aren't loaded | The bundle waits for them (ENG-LOOP-010). |
| No world is present when a bundle is requested | The bundle is written without a save. |
| A console command or `eval`/`do` input fails to parse or names something unknown | The console prints the error and changes nothing. |

Assumption: a bundle waits at most 30 s for its save; after that it is written without one, and its log notes why.

### Budget

The performance overlay ships in every build and counts toward the UI update budget (ENG-ARCH, Frame budget). The diagnostics view, the debug console, debug views, and the full profiler exist only in development and profiling builds; budgets are measured on release builds (ENG-CORE, Per-phase timers), so they don't count against them.

The crash helper runs in its own process. The game's only per-frame work for it is the signal that a frame finished, which hang detection reads.

Assumption: the performance overlay takes at most 0.1 ms of main-thread time per frame. The crash helper uses at most 16 MB of RAM and no measurable CPU while the game runs. Writing a bundle runs on the worker pool, apart from the save's capture, which has ENG-SAVE's capture budget.

## Requirements

- **ENG-DIAG-001** (MUST): A crash that is not a Rust panic writes a minidump and a text report.
  - Accept: On Linux and on Windows, debug commands in the test game that dereference a null pointer inside a C library call, overflow the main thread's stack, and abort on a failed allocation each leave a minidump and a report naming the signal or exception. Each minidump, opened with the build's debug symbols, shows the faulting thread's backtrace down to the debug command.
- **ENG-DIAG-002** (MUST): A main thread that finishes no frame for 10 s outside Loading and outside a native message box produces a minidump and a report marked as a hang, and the game keeps running.
  - Accept: A debug command that blocks the main thread for 15 s in Play produces one hang report within 12 s of the block starting, and the game accepts input again after the block ends. A native message box held open for 15 s in Exit, after a test hook forces a fatal error, produces no hang report.
- **ENG-DIAG-003** (MUST): A minidump holds thread stacks, registers, modules, and memory near referenced pointers, not the whole process memory.
  - Accept: The minidumps from the ENG-DIAG-001 tests, taken with the benchmark scene loaded, are each at most 16 MB.
  - Why: Assumption: the 16 MB ceiling.
- **ENG-DIAG-004** (MUST): Logs, crash reports, and bug report bundles never contain the OS user name in a path.
  - Accept: A test run under a user named `diagtestuser`, which logs a content error with a path, panics through a test hook, and writes a bundle first, leaves no file in the user data directory, and no file inside the bundle, that contains the string `diagtestuser`; minidumps are excluded.
- **ENG-DIAG-005** (MUST): The first start after a crash or hang report tells the player and offers to open the folder that holds it.
  - Accept: After a panic through a test hook, the next start shows the notice before the main menu, and its open-folder button opens the user data directory's report folder. The start after that shows no notice.
- **ENG-DIAG-006** (MUST): No diagnostics feature opens a network connection or listening socket in a release build.
  - Accept: A release build of the test game, run through the benchmark scene with a crash, a hang, and a bundle along the way, shows no socket other than local inter-process ones in the OS's socket list for the game or the crash helper.
  - Refs: ENG-GOAL, Non-goals
- **ENG-DIAG-007** (MUST): The user data directory keeps at most the 10 newest crash and hang reports.
  - Accept: After 12 panics through a test hook, the report folder holds the 10 newest reports and their minidumps.
  - Why: Assumption: the count.
- **ENG-DIAG-008** (MUST): A bug report bundle holds the current and previous log, the crash reports and minidumps, the player settings, the mod list with its load order, a timing capture, and, when a world is present, a save of it.
  - Accept: In Play with a test mod active, after one earlier panic, a requested bundle contains each of these. Loading its save in the test game restores the player's position and inventory as they were at the request, and the save list does not show it.
- **ENG-DIAG-009** (MUST): Writing a bug report bundle doesn't change the save list or any save slot.
  - Accept: The save slots' files are byte-identical before and after writing three bundles in Play.
- **ENG-DIAG-010** (MUST): A bundle that can't be written leaves no partial archive and tells the player why.
  - Accept: With the user data directory's drive full, requesting a bundle shows a message naming the problem and leaves no archive.
- **ENG-DIAG-011** (MUST): The performance overlay shows frames per second, frame time, and CPU and GPU frame time in every build.
  - Accept: In a release build, turning the overlay's setting on shows the four values, and its frame time matches the per-phase timers' frame time from a capture of the same 600 frames within 0.5 ms on average.
- **ENG-DIAG-012** (MUST): The performance overlay takes at most 0.1 ms of main-thread time per frame.
  - Accept: On the reference machine, the mean UI update time in captures of the benchmark run with the overlay on exceeds the mean with it off by at most 0.1 ms.
  - Why: Assumption: the 0.1 ms.
- **ENG-DIAG-013** (MUST): Release builds contain no diagnostics view, debug console, or debug view.
  - Accept: A CI check finds no egui symbols and no registered console commands or debug views in the release build, and the console's action is not registered.
  - Refs: ENG-GOAL-017, ADR-0029
- **ENG-DIAG-014** (MUST): The debug console applies any effect that content can contain, written as in content.
  - Accept: In a development build, `do asked = true` followed by `eval asked` prints true, and `do give_item(letter)` adds a letter to the player's inventory in the next tick.
  - Refs: ADR-0003
- **ENG-DIAG-015** (MUST): World changes from the console are applied at the start of a tick's pre-tick phase, like any UI command.
  - Accept: With the simulation frozen, `do tries = tries + 1` leaves `tries` unchanged until one step, after which it has risen by exactly 1.
  - Refs: ENG-LOOP, Pre-tick queue
- **ENG-DIAG-016** (MUST): Console input that fails to parse or names something unknown changes nothing and prints an error.
  - Accept: `do give_item(no_such_item)` and `do asked =` each print an error naming the problem, and the serialized world state is unchanged.
- **ENG-DIAG-017** (MUST): Every registered debug view can be switched on and off from the console and from the diagnostics view.
  - Accept: For each view registered in the test game, switching it on draws it and switching it off removes it, both from the console and from the diagnostics view's list.
- **ENG-DIAG-018** (SHOULD): In a development build, the count of errors and warnings logged since start is visible on screen.
  - Accept: Hot-reloading a test file with 20 invalid entries raises the badge's error count by 20 and opens no other on-screen element.
- **ENG-DIAG-019** (MUST): A log file grows to at most 80 MB.
  - Accept: A debug command that logs 1 KB info lines in a loop for 5 minutes leaves a log file of at most 80 MB, ending with errors logged after the 64 MB line.
  - Why: Assumption: 64 MB for all levels, then 16 MB for errors.
- **ENG-DIAG-020** (MUST): The game runs without the crash helper if the helper can't start.
  - Accept: With the helper's start made to fail by a test hook, the test game reaches the main menu, the log holds one warning, and a panic still writes its report.
- **ENG-DIAG-021** (MUST): A Rust panic writes a minidump besides its text report, on Linux and on Windows.
  - Accept: Debug commands that panic on the main thread and on a worker thread each leave a report and a minidump whose faulting thread's backtrace, read with the build's debug symbols, reaches the debug command.
  - Refs: ADR-0032
- **ENG-DIAG-022** (MUST): A release build without the profiler feature contains no profiler code.
  - Accept: A CI check finds neither Tracy symbols nor a `profiling` backend in the release build of the test game.
  - Refs: ADR-0033
- **ENG-DIAG-023** (MUST): In a profiling build, the profiler accepts connections from the local machine only.
  - Accept: With a profiling build running, a Tracy viewer on the same machine connects, and one on another machine in the same network finds and reaches no profiler.
  - Refs: ADR-0033
- **ENG-DIAG-024** (MUST): A profile shows every engine system and worker job kind as a named span, and every render pass on the GPU timeline.
  - Accept: A Tracy capture of 600 frames of the benchmark scene from a profiling build contains a span for each registered engine system and each worker job kind that ran, and a GPU span for each render pass of ENG-REN's GPU budget table.

## Open questions

None.

## References
