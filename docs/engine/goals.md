---
id: ENG-GOAL
title: Engine goals
status: review
summary: What reusable means for Mudwright, target platforms and hardware baseline, performance budgets, ranked quality attributes, capability goals, and non-goals.
depends: []
---

# Engine goals

## Purpose

States what Mudwright must be good at and what it deliberately is not, so the implementation-language ADR and the architecture doc have criteria to decide against. Every engine spec should trace its requirements back to a goal or budget stated here.

## Scope

- In: meaning of reusability, engine users, platforms and hardware baseline, performance budgets, ranked quality attributes, capability goals, tooling goals, non-goals.
- Out: how the engine meets these goals (architecture doc and subsystem specs); the implementation language (its own ADR).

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
| Modders | Content formats and, depending on Q-003, the tools | Content errors are reported in terms a modder can act on, not as engine internals. |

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

Other hardware in the baseline class, such as an RX 570, is expected to perform similarly but is not verified. SATA is the slow case for streaming and loading; NVMe only helps.

Assumption: the reference CPU (6 cores, 12 threads) is above the 4-core, 8-thread floor, so CPU-bound budgets are verified only above the floor.
Assumption: OS versions are Windows 10 22H2 or later and a current Linux distribution with Mesa or the proprietary NVIDIA driver; the exact Linux baseline is set in the platform spec.

### Performance budgets

All budgets apply on the reference machine at default settings and 1080p. The frame-rate target gives a frame budget of 16.6 ms, which the architecture doc splits across subsystems.

| Budget | Limit on the baseline |
| --- | --- |
| Frame rate | 60 fps average, 1% low ≥ 50 fps |
| Start to main menu | ≤ 10 s |
| Loading a save | ≤ 10 s |
| RAM (process) | ≤ 6 GB |
| VRAM | ≤ 3.5 GB |
| Data content hot reload | ≤ 2 s from saving a file to seeing the change |
| Fully simulated NPCs | 50 |

#### Benchmark scene

The budgets are measured on the benchmark scene. It belongs to the test game (ENG-GOAL-001), uses only content that game owns, and contains at least the following:

- 50 fully simulated NPCs following their daily routines.
- Combat between the player character and 10 of those NPCs, with melee, projectiles, and visual effects.
- Streaming in progress: a scripted camera path crossing the world at 6 m/s.
- Enough loaded content to use at least 4 GB of RAM and 2.5 GB of VRAM.
- A scripted, repeatable 5-minute run at default settings.

The architecture doc may add to the scene but not weaken it.

Assumption: the content volume, NPC count in combat, speed, and duration above.

#### Measurement definitions

Assumption: all of the following, for confirmation in review.

| Metric | Definition |
| --- | --- |
| Average fps | Frames divided by seconds over the run, with vsync off and no frame cap. |
| 1% low | The frame rate equivalent of the 99th-percentile frame time over the run. |
| RAM | Peak resident set size (Linux) or peak working set (Windows) of the process, including mapped files. |
| VRAM | Peak dedicated video memory used by the process, read from the GPU vendor's tools. |
| Cold start | Launch after a reboot, so the OS file cache is empty. Ends when the main menu accepts input. |
| Loading a save | From confirming the load to the first frame in which player input moves the character. |
| Hitch | A single frame that takes longer than 50 ms. |

### Quality attributes

Ranked, highest first. When two attributes conflict, the higher-ranked one wins.

1. **Simplicity**: one part-time developer can understand, change, and debug any part of the engine after weeks away. Performance only has to meet the budgets, not exceed them.
2. **Authoring productivity**: changing content (dialogue, quests, characters, items, places) and seeing the result takes seconds, and content errors point at the content that caused them.
3. **Robustness**: no crashes, no corrupted saves, and bad content or mods produce clear errors instead of undefined behavior.
4. **Performance**: meets the budgets on the reference machine. Headroom beyond the budgets is not a goal.

### Capability goals

#### World streaming

The engine streams the world from the start: it loads and unloads parts of the world in the background as the player moves, so a world larger than memory can be played without loading screens. Whether a game needs this is up to the game; the engine provides it either way.

This deliberately trades against simplicity (rank 1): streaming brings in background loading and asset-lifetime management early, in exchange for not reworking the world and asset architecture later.

#### Mods

Mods replace existing content and add new content: data content (characters, items, dialogue, quests, places) and assets. Several mods can be active at once, applied in a load order. When two mods change the same entry, the engine reports the conflict and the load order decides which one wins; whether a conflict is per entry or per field is open (Q-008). A save records the active mods and their load order. Mod scripting is not supported, but content formats must not rule it out later.

Which of these a game exposes to its players is up to the game.

#### Other capabilities

Each capability gets its own subsystem spec; the architecture doc sets the order. Capabilities without a requirement below are traced by their subsystem specs.

- **Rendering**: full 3D with a free-moving camera. Third-person and first-person cameras are both possible.
- **World**: a seamless world, interiors included, entered and left without loading screens during play.
- **Movement**: collision and character movement.
- **Entities**: entities with per-entity state and inventories.
- **Data-driven content**: dialogue trees, quests, characters, and item definitions are authored as content, outside engine and game code.
- **World state**: persistent state that records player choices, which content can query and react to.
- **Time and simulation**: an in-game clock with a day–night cycle, and NPCs following daily routines. NPCs within a radius around the player get full simulation; the radius is a per-game setting. The engine caps full simulation at the NPC budget and gives it to the nearest NPCs; all others, inside or outside the radius, are simulated plausibly: whenever the player meets one, it is where its routine says it should be at that time. How routines react when world state gets in the way (a dead NPC, a locked door) is open (Q-009).
- **Saves**: saving and loading the full world state at almost any moment, with quicksave and autosave. Saves are files. Every save records its format version, and the engine supports migration steps from older versions. Each game decides which older versions it supports; nothing is promised during development. Saves from a newer format version, and corrupt saves, are rejected with a clear error. Writing a save replaces the previous file atomically, so neither a killed process nor a power loss leaves a damaged save behind. How long saving may take, and whether it may hitch, is open (Q-010).
- **Input**: keyboard and mouse, and gamepads.
- **UI**: in-game menus, a settings mechanism, and screens for dialogue and inventory.
- **Audio**: sound effects and music.
- **Localization**: multiple languages, built in from the start, not retrofitted. Player-visible text (any text shown in the game window outside edit mode and debug overlays) is referenced by key, never hard-coded, and the language can be switched in settings. A missing translation falls back to the game's default language; a missing key shows the key itself and reports an error. Supported writing systems are Latin, Cyrillic, and Greek; font handling and text layout must not rule out adding Chinese, Japanese, and Korean later. Translators work outside the engine: text is exported to a standard translation exchange format and imported back. A game may ship a single language.
  - Assumption: the exchange format is gettext PO or XLIFF; the localization spec picks one.
- **Voice-over**: each dialogue line can have one recorded clip per language, played together with its subtitle; when a clip exists, its length paces the line. A line without a clip for the current language shows its subtitle only, which is not an error. Whether a line advances on its own after the clip or waits for input is a per-game setting. Lip sync is out of scope, but the animation system must not rule it out. A game may ship without voice-over.
- **Combat support**: character animation, hit detection, projectiles, visual effects, and combat AI.
- **Asset import**: glTF 2.0 is the primary 3D format; other formats are added only when a need comes up.

### Tooling goals

- **Data content as text**: data content lives in human-readable text files that diff cleanly in git and can be edited by hand or in the editor. Assets stay in their binary source formats, such as glTF, PNG, or Ogg.
- **Cooking**: a build step turns content sources into packages optimized for loading and streaming. Release builds load cooked packages only; development builds run straight from sources.
- **Hot reload**: development builds pick up changed data content while running, within the hot-reload budget. This includes logic that lives in content, such as dialogue conditions, quest steps, and routine rules. Assets should hot-reload too, without a budget. An invalid edit keeps the previous version active and reports the error. What happens to running state, such as an active quest, when its definition changes is open (Q-007). Changes to engine or game code need a restart.
- **Editor as edit mode**: the editor is a mode of the engine executable that switches between editing and playing in place. Dedicated views, such as for characters (backstory, daily routine, clothing) or for equipment (stats, descriptions), are panels in edit mode.
- **Editor is separable**: editor code can be excluded from release builds at compile time.
- **Validation**: content is validated when it is cooked and when it is loaded. Errors name the file, the location within it, the entry, and, for mod content, the mod. What happens to the invalid unit (the entry, the file, or the whole mod) is open (Q-008).

### Non-goals

- Genres other than 3D RPGs.
- Use by other developers as a public engine (see Reusability).
- Mod scripting (see Mods). Content formats leave room to add it later.
- Platforms other than Linux and Windows on 64-bit x86, including consoles, mobile, and macOS.
- Networking and multiplayer of any kind. The engine assumes one player in one local process.
- VR: no stereo rendering, no motion controllers.
- Hot reloading engine or game code (see Tooling goals).

## Requirements

Thresholds in `Accept:` lines that are not stated in the Design section are assumptions, marked as such, for confirmation in review. Budgets, the benchmark scene, and measurement definitions are in Performance budgets.

- **ENG-GOAL-001** (MUST): Engine code contains no code specific to one game.
  - Accept: A test game, separate from any shipped game, builds and runs on the engine without changes to engine source. It contains the benchmark scene, and it exercises every capability goal, including streaming, mods, saves, localization, and voice-over.
- **ENG-GOAL-002** (MUST): The engine builds and runs on Linux and Windows, 64-bit x86.
  - Accept: CI or a manual release checklist produces both builds, and each one runs the benchmark scene to completion.
- **ENG-GOAL-003** (MUST): The engine holds the frame-rate budget on the reference machine.
  - Accept: A run of the benchmark scene shows an average ≥ 60 fps and a 1% low ≥ 50 fps.
- **ENG-GOAL-004** (MUST): The engine stays within the RAM and VRAM budgets on the reference machine.
  - Accept: During the ENG-GOAL-003 run, peak RAM ≤ 6 GB and peak VRAM ≤ 3.5 GB.
- **ENG-GOAL-005** (MUST): The engine starts to the main menu within the start budget on the reference machine.
  - Accept: Over 5 cold starts of the test game, the median start time ≤ 10 s.
- **ENG-GOAL-006** (MUST): The engine loads a save within the load budget on the reference machine.
  - Accept: Over 5 loads of a save made in the benchmark scene, each after a reboot, the median load time ≤ 10 s.
- **ENG-GOAL-007** (MUST): The engine streams the world, so a world larger than the memory budgets plays without loading screens.
  - Accept: The player character crosses a test world, whose cooked content is larger than the RAM budget, at 6 m/s. Input is never blocked for loading, RAM and VRAM stay within budget, and no hitch occurs.
  - Why: Assumption: the test world may be generated rather than handcrafted.
- **ENG-GOAL-008** (MUST): Development builds hot-reload changed data content, including logic that lives in content, within the hot-reload budget.
  - Accept: For each data content kind (dialogue, quest, character, item, place, routine), editing an entry in its source file shows the change in the running game within 2 s of saving, without a restart.
- **ENG-GOAL-009** (MUST): Data content is authored as human-readable text.
  - Accept: Every data content source file of the test game is UTF-8 text and opens and diffs as text in git.
- **ENG-GOAL-010** (MUST): Invalid content produces an error that names the file, the location within it, the entry, and, for mod content, the mod, and it does not crash the engine.
  - Accept: For each content kind, a test file with a malformed entry yields an error naming that file, location, and entry, at cook time and at load time, and the process does not crash. The same file in a test mod also names the mod.
- **ENG-GOAL-011** (MUST): Mods replace existing content and add new content, applied in a load order.
  - Accept: A test mod that adds a new item and replaces an existing texture shows both in game.
- **ENG-GOAL-012** (MUST): Every save records its format version, and the engine can migrate saves from older versions.
  - Accept: A save written by format version N loads in a build with version N+1 that registers a migration step, and the migrated world state equals the expected state.
- **ENG-GOAL-013** (MUST): Neither a killed process nor a power loss during saving damages the previous save.
  - Accept: Killing the process at random points during saving, 100 times, always leaves the previous save loadable.
  - Why: Robustness (rank 3). The kill test cannot show power-loss safety; the saves spec covers that through its atomic-replace design. Assumption: 100 runs is the test size.
- **ENG-GOAL-014** (MUST): Player-visible text is referenced by key, never hard-coded.
  - Accept: A scan of engine and test game code finds no string literal that reaches player-visible text.
- **ENG-GOAL-015** (MUST): Text exports to and imports from a standard translation exchange format.
  - Accept: Exporting, translating one string in an external tool, and importing changes that string in game and nothing else.
- **ENG-GOAL-016** (MUST): A dialogue line with a voice clip for the current language plays the clip with its subtitle, paced by the clip.
  - Accept: A test line with a 4 s clip shows its subtitle for at least 4 s and does not advance before the clip ends unless the player skips it.
- **ENG-GOAL-017** (MUST): Editor code can be excluded from release builds at compile time.
  - Accept: A release build contains no edit-mode symbols, and edit mode cannot be entered.
- **ENG-GOAL-018** (RETIRED): Merged into the benchmark scene definition and ENG-GOAL-003; replaced by ENG-GOAL-028.
- **ENG-GOAL-019** (MUST): An NPC that is not fully simulated is, when the player meets it, where its daily routine places it at that in-game time.
  - Accept: For 20 NPCs left unobserved over a full in-game day, each one, when the player reaches it, is within 2 m of the position its routine gives for that time and is doing the routine's activity.
  - Why: Assumption: 20 NPCs and the 2 m tolerance. Exceptions caused by world state depend on Q-009.
- **ENG-GOAL-020** (MUST): Release builds load only cooked content.
  - Accept: A release build of the test game, started without content sources, runs the benchmark scene.
- **ENG-GOAL-021** (MUST): When two active mods change the same entry, the engine reports the conflict, and the later mod in the load order wins.
  - Accept: Two test mods changing the same item produce a conflict report naming both mods and the item, in the log and in the mod list. The game uses the later mod's version.
  - Why: Assumption: the report goes to the log and the mod list.
- **ENG-GOAL-022** (MUST): A save records the active mods and their load order, and loading it with a different set warns the player.
  - Accept: Loading a save with one of its mods disabled shows a warning naming that mod before the load proceeds.
- **ENG-GOAL-023** (MUST): The player can switch the language in settings.
  - Accept: With a second test language containing Latin, Cyrillic, and Greek text, switching languages changes every player-visible string without a restart.
  - Why: Assumption: switching does not require a restart.
- **ENG-GOAL-024** (MUST): A missing translation falls back to the default language, and a missing key shows the key and reports an error.
  - Accept: In a test language missing one translation and one key, the first string shows in the default language, and the second shows its key and logs an error naming it.
- **ENG-GOAL-025** (MUST): Saves from a newer format version and corrupt saves are rejected with a clear error.
  - Accept: Loading a save with a higher format version, and a save with corrupted bytes, each shows an error naming the problem, and the game stays running.
- **ENG-GOAL-026** (MUST): A dialogue line without a voice clip for the current language shows its subtitle only, which is not an error.
  - Accept: A test line without a clip shows its subtitle, and no error or warning is logged.
- **ENG-GOAL-027** (MUST): An invalid hot-reloaded edit keeps the previous version active and reports the error.
  - Accept: Saving a malformed edit to a dialogue entry leaves the previous version in game and shows an error as defined by ENG-GOAL-010.
- **ENG-GOAL-028** (MUST): When more NPCs are inside the full-simulation radius than the NPC budget allows, the engine fully simulates only the nearest ones, up to the budget.
  - Accept: With 60 NPCs inside the radius, exactly the nearest 50 are fully simulated, and the frame-rate budget holds.
- **ENG-GOAL-029** (SHOULD): Development builds hot-reload changed assets.
  - Accept: Replacing a texture and a glTF model on disk updates both in the running game without a restart.
  - Why: Authoring productivity (rank 2). No time budget, because asset sizes vary widely.

## Open questions

- Q-003: which mod capabilities a game exposes, and whether players get edit mode. Affects whether edit mode must work on release-like builds.
- Q-007: running state when hot-reloaded content changes its definition.
- Q-008: mod conflict granularity and handling of invalid content.
- Q-009: how daily routines react when world state gets in the way.
- Q-010: how long saving may take, and whether it may hitch.

## References

None.
