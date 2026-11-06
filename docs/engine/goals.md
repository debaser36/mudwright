---
id: ENG-GOAL
title: Engine goals
status: review
summary: What reusable means for Mudwright, target platforms and hardware baseline, performance budgets, ranked quality attributes, capability goals, and non-goals.
depends: []
---

# Engine goals

## Purpose

States what Mudwright must be good at and what it deliberately is not, so the implementation-language decision (ADR-0001) and the architecture doc have criteria to decide against. Every engine spec should trace its requirements back to a goal or budget stated here.

## Scope

- In: meaning of reusability, engine users, platforms and hardware baseline, performance budgets, ranked quality attributes, capability goals, tooling goals, non-goals.
- Out: how the engine meets these goals (architecture doc and subsystem specs); the implementation language (ADR-0001).

## Design

### Reusability

Mudwright is reusable for future 3D RPGs by the same author, not a public engine for other developers. The test: a new 3D RPG is built on Mudwright by supplying its own content and game code, without changing engine code. Engine code contains nothing specific to any one game.

Consequences:

- The engine/game boundary is strict. Anything a game needs from the engine is phrased as a game-agnostic capability.
- No stable public API, user documentation, versioning policy, or support obligations beyond what modding needs (see Capability goals).
- Genre scope is 3D RPGs. Other genres are a non-goal.

### Engine users

| User | Uses | Implication |
| --- | --- | --- |
| Engine author | Engine code, game code, content, tools | Tools may assume an expert user. |
| Modders | Content formats, and edit mode depending on Q-003 | Content errors are reported in terms a modder can act on, not as engine internals. |

Non-programming collaborators are not a target user. Tools may require editing text files or code.

### Platforms and hardware baseline

Target platforms: Linux and Windows, 64-bit x86. Other platforms are non-goals.

Minimum hardware baseline:

| Component | Baseline |
| --- | --- |
| GPU | GTX 1650 / RX 570 class, 4 GB VRAM |
| CPU | 4 cores, 8 threads |
| RAM | 8 GB |
| Storage | SSD |
| Display | 1920×1080 |

The SSD is part of the baseline because the engine streams the world (see Capability goals).

The budgets are verified on one reference machine:

| Component | Reference machine |
| --- | --- |
| GPU | GeForce GTX 1650, 4 GB GDDR5 |
| CPU | AMD Ryzen 5 3600 |
| RAM | 8 GB DDR4-3200, dual channel |
| Storage | SATA SSD |
| Display | 1920×1080 |
| OS | Dual boot: Windows and Linux, with the proprietary NVIDIA driver on Linux |

Every budget holds on both operating systems of the reference machine. SATA is the slow case for streaming and loading; NVMe only helps.

Not verified: AMD and Intel GPUs and Mesa drivers. Hardware in the baseline class is expected to perform similarly. The 4-core, 8-thread CPU floor is approximated on the reference machine, whose CPU has 6 cores and 12 threads, by limiting the process to 4 cores and their 8 threads (ENG-GOAL-040): two cores from each of the CPU's two core complexes, with their SMT siblings, the same set in every run.

Supported OS versions are set in ENG-PLAT.

### Performance budgets

All budgets apply on the reference machine at default settings and 1080p, measured on an optimized release build with cooked content, except the hot-reload budget, which applies to development builds running from sources. Default settings are the engine's defaults, which the test game doesn't change. The budgets cover the engine running the test game; a game built on the engine that changes the defaults checks its own defaults against them. The frame-rate target gives a frame budget of 16.6 ms, 1/60 s rounded down, which the architecture doc splits across subsystems. The frame-time limits below round 1/60 s up, to 16.7 ms, so a frame exactly on time passes.

A subsystem spec doesn't lower an engine default only to meet a budget; a budget that can't be met at the intended defaults is changed in this doc instead.

The hot-reload budget is measured on a build with the workspace's Cargo `dev` profile, which the dev shell's default build command uses.

| Budget | Limit on the reference machine |
| --- | --- |
| Frame rate | 60 fps average, 1% low ≥ 50 fps, 95th-percentile frame time ≤ 16.7 ms, and no hitch, over one benchmark scene run |
| Start to main menu | ≤ 10 s, median of 5 runs, and no run over 15 s |
| Loading a save | ≤ 10 s, median of 5 runs, and no run over 15 s |
| RAM (process) | ≤ 6 GB peak, over the benchmark scene run and the streaming crossing (ENG-GOAL-007) |
| VRAM | ≤ 3.5 GB peak, over the same runs |
| Data content hot reload | ≤ 2 s per edit |
| Fully simulated NPCs | 50 |
| Streaming traversal speed | 12 m/s |
| Hold | ≤ 5 s per hold |

#### Benchmark scene

The budgets are measured on the benchmark scene. It belongs to the test game (ENG-GOAL-001), uses only content that game owns, and contains at least the following:

- 50 fully simulated NPCs following their daily routines, all inside the default full-simulation radius (ENG-SIM).
- Combat between the player character and 10 of those NPCs, with melee, projectiles, and visual effects.
- Streaming in progress: the player character moves along a scripted path across the world at 6 m/s, about running speed, the typical case, with the camera following. Streaming follows the streaming focus, which is the player. ENG-GOAL-007 covers the 12 m/s worst case for streaming.
- Enough loaded content to use at least 4 GB of RAM and 2.5 GB of VRAM at peak, measured as Measurement definitions says. A run that stays below either floor is not a benchmark run.
- A scripted, repeatable 5-minute run at default settings.

The architecture doc may add to the scene but not weaken it.

The hold budget is half the save-load budget, since a hold loads only the surroundings the player needs rather than a whole save.

#### Measurement definitions

| Metric | Definition |
| --- | --- |
| Average fps | Frames divided by seconds over the run, at default settings except vsync off and no frame cap, set through the `--vsync off` and `--frame-cap 0` command-line options (ENG-REN, Presentation; ENG-PLAT, Timing). |
| 1% low | The frame rate equivalent of the 99th-percentile frame time over the run. |
| 95th-percentile frame time | The frame time that 95% of the run's frames don't exceed, measured like average fps. |
| RAM | The OS's peak counter for the process: `VmHWM` (peak resident set size, mapped files included) on Linux, `PeakWorkingSetSize` on Windows. The two counters differ in detail, such as how shared pages count; each OS is measured with its own, against the same limit. Runs start after a reboot with nothing started beyond the desktop session. On Linux, a run that uses swap for the process fails. On Windows, the same rule for the page file waits until the reference machine's idle desktop use is measured (Q-024). |
| VRAM | Peak video memory the engine has allocated, from render's own allocation total, sampled every frame. It is cross-checked once per second against the driver's per-process figure: `nvidia-smi` on Linux on the reference machine, and DXGI's `QueryVideoMemoryInfo` on Windows. On both OSes, the limit applies to the higher of the two figures. |
| Cold start | Launch after a reboot, so the OS file cache is empty, of the test game with all its content, the benchmark scene's included. Shader caches are filled from an earlier run, and the mod list is unchanged since the previous start, so no mod is cooked; mod cooking has its own budget (ENG-MOD). The first launch after installing is not measured. Ends when the main menu accepts input. |
| Loading a save | After a reboot, from confirming the load to the first frame in which player input moves the character. Every measured run follows its own reboot, as for cold starts. |
| Player held | The player is held while the application state is Hold; a test hook reports every entry into an application state. |
| Unloaded area visible | A test hook checks every submitted frame for geometry of an area that isn't loaded and counts such frames. |
| Hot reload | While the benchmark scene runs in a development build, from the moment the saved source file's write completes, as its modification time records, to the start of the first frame step that reads the reloaded entry's new version, as a test hook reports. The frames the result waits in the apply-worker-results step (ENG-ARCH, Frame sequence, step 2) count. The development build doesn't need to hold the frame-rate budget. |
| Hitch | A frame that takes longer than 50 ms. |

The streaming test world may be generated rather than handcrafted.

Along the ENG-GOAL-007 path, the streaming test world holds at least as much cooked content per meter of path as the benchmark scene's world along its path, and the crossing runs with the benchmark scene's 50 NPCs following their routines, without combat. The test world's density, as cooked bytes per meter of path counting everything within load distance of the path, is recorded with the test results; it is the density the streaming guarantee covers.

### Quality attributes

Ranked, highest first. When two attributes conflict, the higher-ranked one wins. The ranking chooses among designs that meet the requirements and budgets in this doc; it never overrides them. A budget changes only by changing this doc.

1. **Simplicity**: one part-time developer can understand, change, and debug any part of the engine after weeks away. Performance only has to meet the budgets, not exceed them. Checked in design and code review; it has no automated test.
2. **Authoring productivity**: changing content (dialogue, quests, characters, items, places) and seeing the result takes seconds, and content errors point at the content that caused them.
3. **Robustness**: no crashes, no corrupted saves, and bad content or mods produce clear errors instead of undefined behavior.
4. **Performance**: meets the budgets on the reference machine. Headroom beyond the budgets is not a goal.

### Capability goals

#### World streaming

The engine streams the world from the start: it loads and unloads parts of the world in the background as the player moves, so a world larger than memory can be played without loading screens. Whether a game needs this is up to the game; the engine provides it either way.

This deliberately trades against simplicity (rank 1): streaming brings in background loading and asset-lifetime management early, in exchange for not reworking the world and asset architecture later.

Up to the streaming traversal speed, streaming keeps up and the player is never held, for content no denser than the streaming test world (see Measurement definitions). Above that speed, or after a teleport within the world, the engine holds the player behind a fade or indicator whenever the surroundings the player needs (ENG-WORLD) are not loaded, until they are, and each hold stays within the hold budget; the player never sees or enters an unloaded area. Loading a save is a normal load with a loading screen.

12 m/s is about twice running speed.

#### Mods

Mods replace existing content and add new content: data content (characters, items, dialogue, quests, places) and assets. Several mods can be active at once, applied in a load order. When two mods change the same part of an entry, the engine reports the conflict and the load order decides which one wins; conflicts are per field path (ADR-0031). A save records the active mods and their load order. Mod scripting is not supported.

Mods ship as sources. Release builds include the cooker and cook the active mods whenever the mod list changes, keeping the result in a cache. Modders need no tools beyond the game itself.

Two mods that replace the same asset conflict like entries do: the engine reports the conflict, and the later mod in the load order wins.

Which of these a game exposes to its players is up to the game.

#### Kept possible

These are not goals now, but the design must not rule them out. The architecture doc keeps a review checklist that confirms each one stays possible; they have no requirements here.

- Mod scripting.
- Chinese, Japanese, and Korean text.
- Lip sync.
- A first-person camera.

#### Other capabilities

Each capability gets its own subsystem spec; the architecture doc sets the order. Capabilities without a requirement below are traced by their subsystem specs.

- **Rendering**: full 3D with a free-moving camera and a third-person camera.
- **World**: a seamless world, interiors included, entered and left without loading screens during play.
- **Movement**: collision and character movement.
- **Entities**: entities with per-entity state and inventories.
- **Data-driven content**: dialogue trees, quests, characters, and item definitions are authored as content, outside engine and game code.
- **World state**: persistent state that records player choices, which content can query and react to.
- **Time and simulation**: an in-game clock with a day–night cycle, and NPCs following daily routines. Full simulation goes to NPCs within a radius around the player, a per-game setting, up to the NPC budget, a per-game setting that defaults to the budget of 50; a game that raises it checks its own frame budget, as for any changed default. NPCs engaged with the player get it first (ENG-GOAL-028, ENG-GOAL-035, ENG-GOAL-037). All other NPCs are simulated plausibly (ENG-GOAL-019). ENG-SIM defines the selection, tie-breaking, switching stability, and how routines react when world state gets in the way.
- **Saves**: saving and loading the full world state at almost any moment (ENG-LOOP, Save point, says when a save waits or is rejected), with quicksave and autosave. Saves are files. Every save records its format version, and the engine supports migration steps from older versions. Each game decides which older versions it supports; nothing is promised during development. Saves from a newer format version, and corrupt saves, are rejected with a clear error. Writing a save replaces the previous file atomically, so neither a killed process nor a power loss leaves a damaged save behind. The world state and saves spec sets how long saving may take.
- **Input**: keyboard and mouse, gamepads, and generic joysticks such as flight sticks and steering wheels.
- **UI**: in-game menus, a settings mechanism, and screens for dialogue and inventory.
- **Audio**: sound effects and music.
- **Localization**: multiple languages, built in from the start, not retrofitted. Player-visible text (any text that the UI and text systems draw in the game window outside edit mode and debug overlays, the engine's own messages included; text inside textures is asset content) is referenced by key, never hard-coded, and the language can be switched in settings. A missing translation falls back to the game's default language; a missing key shows the key itself and reports an error. Supported writing systems are Latin, Cyrillic, and Greek. Translators work outside the engine: text is exported to a standard translation exchange format and imported back. A game may ship a single language. Names supplied by modders and players, such as mod names and save names, are shown as given and need no key.
  - The exchange format is gettext PO (ADR-0030).
- **Voice-over**: each dialogue line can have one recorded clip per language, played together with its subtitle; when a clip exists, its length paces the line. A line without a clip for the current language shows its subtitle only, which is not an error. Whether a line advances on its own after the clip or waits for input is a per-game setting. Lip sync is out of scope. A game may ship without voice-over.
- **Combat support**: character animation, hit detection, projectiles, visual effects, and combat AI.
- **Asset import**: glTF 2.0 is the primary 3D format; other formats are added only when a need comes up.

Localization and voice-over trade against simplicity (rank 1) like streaming does. Localization is built in from the start because retrofitting keys later touches every piece of content. Voice-over costs the engine little (clip playback and line pacing), and a game can ship without it.

Data content text is keyed by its entry and field, not by hand-written keys (ENG-LOC, Text keys).

### Tooling goals

- **Data content as text**: data content lives in human-readable text files that diff cleanly in git and can be edited by hand or in the editor. Assets stay in their binary source formats, such as glTF, PNG, or Ogg.
- **Cooking**: a build step turns content sources into packages optimized for loading and streaming. Release builds load cooked packages only; development builds run straight from sources. Release builds include the cooker for mods (see Mods).
- **Hot reload**: development builds pick up changed data content while running, within the hot-reload budget. This includes logic that lives in content, such as dialogue conditions, quest steps, and the daily routines inside character definitions. Assets should hot-reload too, without a budget. An invalid edit keeps the previous version active and reports the error. ENG-DATA defines what happens to running state, such as an active quest, when its definition changes. Changes to engine or game code need a restart.
- **Editor as edit mode**: the editor is a mode of the engine executable that switches between editing and playing in place. Dedicated views, such as for characters (backstory, daily routine, clothing) or for equipment (stats, descriptions), are panels in edit mode.
- **Editor is separable**: editor code can be excluded from release builds at compile time. If Q-003 gives players edit mode, this goal is revisited.
- **Validation**: content is validated when it is cooked and when it is loaded. Errors name the file, the location within it (line and column in a text file, or a key path in structured data), the entry, and, for mod content, the mod. Corrupt assets are reported the same way, naming the asset file. ENG-DATA defines what happens to the invalid unit (the entry, the file, or the whole mod).

### Non-goals

- Genres other than 3D RPGs.
- Use by other developers as a public engine (see Reusability).
- Mod scripting (see Mods). Content formats leave room to add it later.
- Platforms other than Linux and Windows on 64-bit x86, including consoles, mobile, and macOS.
- Networking and multiplayer of any kind. The engine assumes one player in one local process.
- VR: no stereo rendering, no motion controllers.
- Right-to-left and complex-shaping scripts, such as Arabic, Hebrew, and Indic scripts. The shaping library kept for CJK (ENG-ARCH, Kept-possible checklist) leaves them possible later.
- Hot reloading engine or game code (see Tooling goals).

## Requirements

Budgets, the benchmark scene, and measurement definitions are in Performance budgets. "Reference machine" in an Accept means both of its operating systems.

- **ENG-GOAL-001** (MUST): Engine code contains no code specific to one game.
  - Accept: A test game, separate from any shipped game, builds and runs on the engine without changes to engine source, and ENG-ARCH-001's check finds no engine crate depending on it or on any other game crate. CI builds the test game and the shipped game from the same engine commit, and a CI check finds no cargo feature or `cfg` flag in any engine crate whose name contains the name of a crate declared `kind = "game"`. The test game contains the benchmark scene.
- **ENG-GOAL-002** (MUST): The engine builds and runs on Linux and Windows, 64-bit x86.
  - Accept: CI produces both builds, and each one, started on the reference machine under its own OS, runs the benchmark scene to completion.
- **ENG-GOAL-003** (MUST): The engine holds the frame-rate budget on the reference machine.
  - Accept: A run of the benchmark scene shows an average ≥ 60 fps, a 1% low ≥ 50 fps, a 95th-percentile frame time ≤ 16.7 ms, and no hitch.
- **ENG-GOAL-004** (MUST): The engine stays within the RAM and VRAM budgets on the reference machine.
  - Accept: During the ENG-GOAL-003 run, and during the ENG-GOAL-007 crossing, peak RAM ≤ 6 GB and peak VRAM ≤ 3.5 GB.
- **ENG-GOAL-005** (MUST): The engine starts to the main menu within the start budget on the reference machine.
  - Accept: Over 5 cold starts of the test game, the median start time ≤ 10 s, and no start takes more than 15 s.
- **ENG-GOAL-006** (MUST): The engine loads a save within the load budget on the reference machine.
  - Accept: Over 5 loads of a save made in the benchmark scene, the median load time ≤ 10 s, and no load takes more than 15 s.
- **ENG-GOAL-007** (MUST): Up to the streaming traversal speed, the engine streams the world without holding the player, even when the world is larger than the memory budgets.
  - Accept: The player character crosses a test world, whose cooked content is larger than the RAM budget and whose textures and meshes alone are larger than the VRAM budget, at 12 m/s along a scripted 4 km path. The state-entry hook reports no entry into Hold, the unloaded-area check counts no frame, no hitch occurs, and the frame-rate budget of ENG-GOAL-003 holds over the crossing.
- **ENG-GOAL-008** (MUST): Development builds hot-reload changed data content, including logic that lives in content, within the hot-reload budget.
  - Accept: While the benchmark scene runs in a development build, for each content kind (dialogue, quest, character including its daily routine, item, place), each of 5 edits to an entry in its source file reloads it within 2 s, as the hot-reload measurement defines, and the change is in effect in game, without a restart.
- **ENG-GOAL-009** (MUST): Data content is authored as human-readable text.
  - Accept: Every data content source file of the test game is UTF-8 text and opens and diffs as text in git.
- **ENG-GOAL-010** (MUST): At cook time, invalid content produces an error that names the file, the location within it, the entry when the error lies in one, and, for mod content, the mod.
  - Accept: For each content kind, a test file with a malformed entry fails the cook with an error naming that file, location, and entry, and a test file with a syntax error outside any entry fails it with an error naming the file, line, and column. The same files in a test mod also name the mod.
- **ENG-GOAL-011** (MUST): Mods replace existing content and add new content, applied in a load order.
  - Accept: A test mod that adds a new item and replaces an existing texture shows both in game.
- **ENG-GOAL-012** (MUST): Every save records its format version, and the engine can migrate saves from older versions.
  - Accept: A save written by format version N loads in a build with version N+1 that registers a migration step, and the migrated world state equals the expected state.
- **ENG-GOAL-013** (MUST): A killed process during saving never damages the previous save.
  - Accept: Killing the process during saving at 100 points drawn from a fixed seed over the save's duration always leaves a loadable save in the slot: the previous one, or the new one once the replace has completed, and never a partial file.
  - Why: Robustness (rank 3). Power-loss safety, which a kill test can't show, is ENG-SAVE-019's, through the atomic-replace steps. 100 runs is the test size.
  - Refs: ENG-SAVE-019
- **ENG-GOAL-014** (MUST): Player-visible text is referenced by key, never hard-coded.
  - Accept: With a pseudo-locale that rewrites every keyed string (for example, wrapping it in brackets), a scripted play-through of the test game that opens every screen the test game registers, including a disabled mod's warning, a rejected save, and a mod conflict in the mod list, finds no player-visible text that is not rewritten, other than names supplied by modders and players. A test hook checks every text run submitted for drawing and counts those not rewritten.
- **ENG-GOAL-015** (MUST): Text exports to and imports from a standard translation exchange format.
  - Accept: Exporting, translating one string in an external tool, and importing changes that string in game and nothing else.
- **ENG-GOAL-016** (MUST): A dialogue line with a voice clip for the current language plays the clip with its subtitle, paced by the clip.
  - Accept: A test line with a 4 s clip shows its subtitle for at least 4 s and does not advance before the clip ends unless the player skips it. The audio command that starts the clip is sent in the frame that first shows the subtitle.
- **ENG-GOAL-017** (MUST): Editor code can be excluded from release builds at compile time.
  - Accept: A release build links no editor module, and the input that enters edit mode in a development build has no effect.
- **ENG-GOAL-018** (RETIRED): Merged into the benchmark scene definition and ENG-GOAL-003; replaced by ENG-GOAL-028.
- **ENG-GOAL-019** (MUST): An NPC that is not fully simulated is, when the player meets it, where its daily routine places it at that in-game time, except where the routine's world-state rules (ENG-SIM) direct otherwise.
  - Accept: For 20 NPCs left outside the full-simulation radius for a full in-game day, run with the clock accelerated, each one, when the player first comes within 20 m of it with line of sight, with the full-simulation radius set to 10 m for the test so that the NPC isn't fully simulated before, is within 2 m of the position its routine gives for that time and is doing the routine's activity. One more NPC, whose routine a world-state rule overrides during the day (ENG-SIM), is where that rule places it.
- **ENG-GOAL-020** (MUST): Release builds load only cooked content.
  - Accept: A release build of the test game, started without content sources and with a test mod active, runs the benchmark scene with the mod's content. Started again with the base content's sources present and one item's value changed in them, it uses the cooked value, and a file-open trace shows no base source file opened.
- **ENG-GOAL-021** (MUST): When two active mods change the same part of an entry, or replace the same asset, the engine reports the conflict, and the later mod in the load order wins (ADR-0031).
  - Accept: Two test mods changing the same field of one item produce a conflict report naming both mods and the item, in the log and in the mod list. The game uses the later mod's value. Two test mods replacing the same texture produce a conflict report naming both mods and the texture, and the later mod's texture shows.
- **ENG-GOAL-022** (MUST): A save records the active mods and their load order, and loading it with a different set warns the player.
  - Accept: Loading a save with one of its mods disabled, with a mod added, and with two of its mods swapped in the load order each shows a warning naming the difference before the world is unloaded.
- **ENG-GOAL-023** (MUST): The player can switch the language in settings.
  - Accept: With a second test language containing Latin, Cyrillic, and Greek text, switching languages changes every player-visible string without a restart.
- **ENG-GOAL-024** (MUST): A missing translation falls back to the default language, and a missing key shows the key and reports an error.
  - Accept: In a test language missing one translation and one key, the first string shows in the default language, and the second shows its key and logs an error naming it.
- **ENG-GOAL-025** (MUST): Saves from a newer format version and corrupt saves are rejected with a clear error.
  - Accept: Loading a save with a higher format version, and a save with corrupted bytes, each shows an error naming the problem, and the game stays running.
- **ENG-GOAL-026** (MUST): A dialogue line without a voice clip for the current language shows its subtitle only, which is not an error.
  - Accept: A test line without a clip shows its subtitle, and no error or warning is logged.
- **ENG-GOAL-027** (MUST): An invalid hot-reloaded edit keeps the previous version active and reports the error.
  - Accept: Saving a malformed edit to a dialogue entry leaves the previous version in game and shows an error as defined by ENG-GOAL-031.
- **ENG-GOAL-028** (MUST): When more NPCs qualify for full simulation than the NPC budget allows, the engine gives it to NPCs engaged with the player first, then to the others nearest the player, up to the budget. NPCs inside the full-simulation radius around the player qualify, and so do NPCs engaged with the player wherever they are.
  - Accept: Starting with no NPC fully simulated, so that the selection margin (ENG-SIM) plays no part, in a test scene of the test game with 60 NPCs inside the radius and 2 more engaged in combat with the player from outside it, exactly 50 are fully simulated: the 2 engaged ones and the nearest 48 in the radius. The frame-rate budget of ENG-GOAL-003 holds over a 5-minute run of that scene. With 55 NPCs engaged, exactly the nearest 50 engaged ones are fully simulated.
- **ENG-GOAL-029** (SHOULD): Development builds hot-reload changed assets.
  - Accept: Replacing a texture and a glTF model on disk updates both in the running game without a restart.
  - Why: Authoring productivity (rank 2). No time budget, because asset sizes vary widely.
- **ENG-GOAL-030** (MUST): Whenever the surroundings the player needs aren't loaded, such as above the streaming traversal speed or after a teleport within the world, the engine holds the player until they are.
  - Accept: Right after a reboot, so the OS file cache is empty, teleporting the player 2 km within the ENG-GOAL-007 test world, to 10 distinct targets none of which has been loaded since the reboot, enters Hold and shows a fade or indicator, the player cannot move until the area is loaded, Hold ends within 5 s in each of the 10 teleports, the unloaded-area check counts no frame, and a test hook finds no tick that starts while the surroundings the player needs are missing. Moving the player at a scripted 30 m/s across the ENG-GOAL-007 test world enters Hold each time the surroundings it needs aren't loaded, as the state-entry hook and the world layer's loading status agree, and enters it at least once, no hold lasts more than 5 s, and the unloaded-area check counts no frame.
- **ENG-GOAL-031** (MUST): At load time, invalid content produces an error that names the file, the location within it, the entry when the error lies in one, and, for mod content, the mod.
  - Accept: For each content kind, a test file with a malformed entry, loaded from sources in a development build, yields an error naming that file, location, and entry, and a test file with a syntax error outside any entry yields one naming the file, line, and column. The same files in a test mod also name the mod.
- **ENG-GOAL-032** (MUST): Invalid content, including corrupt assets, never crashes the engine.
  - Accept: The ENG-GOAL-010 and ENG-GOAL-031 test files, plus a truncated PNG, glTF, and audio file each, leave the process running and report an error naming the file. 1,000 truncations and bit flips per content kind and asset format, drawn from a fixed seed, each leave the process running, with each load attempt ending within 10 s; a mutated file that loads without error is accepted, since a bit flip can leave valid data, and one that fails reports an error naming the file.
- **ENG-GOAL-033** (MUST): Release builds cook active mods from sources when the mod list changes, and reuse the cooked result otherwise.
  - Accept: Enabling a source-only test mod in a release build cooks it and shows its content; restarting without changes does not cook again.
- **ENG-GOAL-034** (MUST): A failed save write reports an error and leaves the previous save intact.
  - Accept: Saving to a full disk and to a read-only directory each shows an error, and the previous save still loads.
- **ENG-GOAL-035** (MUST): When fewer NPCs qualify for full simulation than the NPC budget allows, all of them are fully simulated.
  - Accept: With 30 NPCs inside the radius and 2 more engaged in combat with the player from outside it, all 32 are fully simulated.
- **ENG-GOAL-036** (MUST): The engine runs a session of about 2 hours without crashing.
  - Accept: The benchmark scene, looped 24 times on the reference machine, where one loop is the 5-minute scripted run, then a quicksave, then a load of that save that restarts the scripted run from the loaded state, completes without a crash, with RAM and VRAM within budget, and with the process's RAM, sampled once per second (resident set size on Linux, working set on Windows), peaking in the last loop at most 5% above its peak in the second loop, and the same for VRAM from render's allocation total.
  - Why: Robustness (rank 3). 24 loops of the 5-minute scene, with their saves and loads, last about 2 hours, the soak length, and 5% is the allowed growth. The first loop warms caches, so the second is the baseline.
- **ENG-GOAL-037** (MUST): A game can set the NPC budget; it defaults to 50.
  - Accept: With the test game's NPC budget set to 30, 40 NPCs inside the radius give exactly 30 fully simulated. ENG-GOAL-028 covers the default.
- **ENG-GOAL-038** (MUST): Whether a voiced dialogue line advances on its own after its clip or waits for input is a per-game setting.
  - Accept: With the setting on, a test line with a 4 s clip advances within 100 ms after the clip ends, without input. With it off, the same line is still shown 10 s after the clip ends, and advances on the next confirm input.
- **ENG-GOAL-039** (MUST): Every capability goal and tooling goal is exercised by the test game.
  - Accept: A coverage table in the test game maps every capability goal (World streaming, Mods, and each bullet of Other capabilities; Kept possible is excluded) and every bullet of Tooling goals to a test-game scene or test that exercises it, and names the requirement IDs that scene or test checks. No goal is unmapped or maps to no requirement ID, and every mapped scene and test runs and passes.
- **ENG-GOAL-040** (SHOULD): The frame-rate, RAM and VRAM, and streaming budgets hold with the CPU limited to 4 cores and 8 threads.
  - Accept: On the reference machine, with the process's CPU affinity limited to the 4-core set in Platforms and hardware baseline, the ENG-GOAL-003 run and the ENG-GOAL-007 crossing meet the ENG-GOAL-003, ENG-GOAL-004, and ENG-GOAL-007 Accepts, and the results are recorded with the test results.
  - Why: The worker pool and streaming are where fewer cores hurt first; a miss is investigated and documented.

## Open questions

- Q-024: whether the 6 GB RAM budget leaves enough room on Windows, once idle desktop use is measured.
- Q-003: whether a game publishes a modding build with the editor, which would give players edit mode. Affects whether edit mode must work on release-like builds.

## References

None.
