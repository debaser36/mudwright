# Documentation

Start here. The specs for the engine and the game live in this directory; the engine and game are implemented from them later.

| File | Purpose |
| --- | --- |
| [roadmap.md](roadmap.md) | Which docs get written, in which order |
| [conventions.md](conventions.md) | Format rules: front matter, IDs, requirements, ADRs |
| [glossary.md](glossary.md) | Every project term, defined once |
| [open-questions.md](open-questions.md) | Unresolved questions, parked until decided |
| [templates/](templates/) | Starting points for specs and ADRs |

## Index

Generated from front matter by `just index`; do not edit by hand.

<!-- index:start -->

### Engine

| ID | Doc | Status | Summary |
| --- | --- | --- | --- |
| ENG-ANIM | [Animation and effects](engine/animation.md) | accepted | Skeletons and animation clips, poses and the tick update, animation logic and blending, root motion, clip events, worn items on a skeleton, activities, procedural adjustments, ragdolls, visual effects and particle simulation, hot reload, failures, and the animation budget. |
| ENG-ARCH | [Engine architecture](engine/architecture.md) | accepted | How Mudwright is structured: engine/game boundary, crate layering, ECS data model, fixed-tick main loop, application states, threading, content logic, error handling, frame budget split, edit/play modes, and the order of subsystem specs. |
| ENG-ASSET | [Assets and streaming](engine/assets.md) | accepted | The asset pipeline: asset kinds and identity, import settings, packages, cooking, running from sources in development builds, asset lifetime and memory, asset parts for partial loading, background loading and job length, streaming throughput, asset failures, and asset hot reload. |
| ENG-AUD | [Audio](engine/audio.md) | accepted | The audio crate: audio library, the sound asset kind, how content names sounds, playback and voice limits, spatial sound, the mixer and its buses, music, voice-over playback, sounds from animation and surfaces, application states, output devices, hot reload, failures, and the audio budget. |
| ENG-CMB | [Combat](engine/combat.md) | accepted | Engine support for combat: the engine/game split, attacks and hit windows, hit detection, hits, knockback, projectiles, area hits, player attacks, hostility, perception, combat AI and its Rust API, when combat engages an NPC, determinism and saves, hot reload, and the combat budget. |
| ENG-CORE | [Core and ECS](engine/core.md) | accepted | The core crate's services (math, handles, errors, logging, timers, worker pool, transition requests) and the ECS in implementable detail, refining the contract in ENG-ARCH. |
| ENG-DATA | [Data content](engine/data-content.md) | accepted | The data content framework: the text format, files and entries, content kinds and their registration, references, validation and the fate of invalid content, cooked form, hot reload, the condition language, and world-state variables. |
| ENG-DLG | [Dialogue and quests](engine/dialogue-quests.md) | accepted | The dialogue and quest content kinds and their runtime: topics and the dialogue syntax, line tags, how conversations start, run, and end, how they engage and detain NPCs, barks, quest state, and the journal. |
| ENG-ENT | [Entities and inventories](engine/entities.md) | accepted | Per-entity state, the content kinds that define entities, reaching entities that aren't loaded, items, stacks, item use, inventories, carrying, and equipment. |
| ENG-GOAL | [Engine goals](engine/goals.md) | accepted | What reusable means for Mudwright, target platforms and hardware baseline, performance budgets, ranked quality attributes, capability goals, and non-goals. |
| ENG-LOOP | [Main loop and application states](engine/main-loop.md) | accepted | Refines the main loop and application-state contract in ENG-ARCH: tick timing, the state model and its registration, transition requests and conflicts, the lifecycles of the built-in states, the pre-tick queue, and the save point. |
| ENG-PHYS | [Physics and movement](engine/physics.md) | accepted | The physics crate: physics library, colliders and the collision asset kind, collision layers and queries, character movement, loose objects, navigation and the route graph, determinism, streaming and hot reload, and the physics budget split. |
| ENG-PLAT | [Platform](engine/platform.md) | accepted | The platform crate: windowing and OS events, input devices and bindings, timing sources, file system paths, supported OS versions, and how the Windows build is produced. |
| ENG-REN | [Rendering](engine/rendering.md) | accepted | The render crate: graphics API, the render API that render-extract feeds, frame structure and passes, cameras, meshes, materials, skinning, lighting with day–night and interiors, shadows, culling, sky and post-processing, texture residency and VRAM, presentation, shaders, and the GPU budget split. |
| ENG-SAVE | [World state and saves](engine/saves.md) | accepted | How world state is stored in memory and in saves: changed state, the state of unloaded areas, the area and destroyed records, save files and slots, the save format, capture and write budgets, loading against changed content, versioning and migration, and edit-mode snapshots. |
| ENG-SIM | [Time and simulation](engine/simulation.md) | accepted | The in-game clock, daily routines, how NPCs are selected for full simulation, how all other NPCs stay plausible while live and while unloaded, routine suspension, time skips, and how routines yield to world state. |
| ENG-TER | [Terrain](engine/terrain.md) | accepted | The height grid of ADR-0010: source format, grid spacing, cooking, holes, material layers, drawing and level of detail, ground cover, collision, memory, budgets, hot reload, and failures. |
| ENG-UI | [UI](engine/ui.md) | accepted | The UI toolkit and the engine's screens: toolkit model, text layout, screens and focus, navigation by mouse, keyboard, and gamepad, UI scale, the settings mechanism, the engine's default screens, themes, hot reload, failures, and the UI budget. |
| ENG-WORLD | [World and areas](engine/world.md) | accepted | The world's structure: regions and areas, terrain's place in them, in-place interiors, the place content kind, spawning from place entries, which areas load around the player, the surroundings the player needs, persistent-ID derivation, the area record, and hot reload of places. |

### Game

| ID | Doc | Status | Summary |
| --- | --- | --- | --- |
| GAME-VIS | [Game vision](game/vision.md) | accepted | Pitch, pillars, audience, platforms, scope, and non-goals of Mudgrave, the first game built on the engine. |

### Decisions

| ID | Doc | Status | Summary |
| --- | --- | --- | --- |
| ADR-0001 | [Use Rust as the engine implementation language](decisions/ADR-0001-implementation-language.md) | accepted | Mudwright, and the game code built on it, are written in Rust on the stable toolchain. |
| ADR-0002 | [Write Mudwright's own ECS instead of using a library](decisions/ADR-0002-own-ecs.md) | accepted | The engine's ECS is written for Mudwright, scoped to what the engine needs, instead of using bevy_ecs, hecs, flecs, or another library. |
| ADR-0003 | [Express content logic as declarative data with an engine-owned condition language](decisions/ADR-0003-content-logic.md) | accepted | Logic inside data content uses declarative data, a small typed condition language owned by the engine, and a closed but extensible set of effect types; no embedded scripting language. |
| ADR-0004 | [Use f32 world coordinates, bounded to ±4 km per region](decisions/ADR-0004-world-coordinates.md) | accepted | World positions are 32-bit floats relative to their region's origin, and every position in a region stays within ±4 km of that origin; no floating origin, cell coordinates, or f64 positions. |
| ADR-0005 | [Use SDL3 for windowing and input, through an own wrapper over sdl3-sys](decisions/ADR-0005-windowing-input-library.md) | accepted | The platform crate builds on SDL3 for windows, OS events, keyboard, mouse, gamepads, text input, and timing, calling it through the generated sdl3-sys bindings and its own safe wrapper; no winit, gilrs, or sdl3 safe crate. |
| ADR-0006 | [Identify assets by logical path, hashed to a 64-bit ID when cooked](decisions/ADR-0006-asset-identity.md) | accepted | Content refers to an asset by its path under the content root; the cooker hashes that path to a 64-bit asset ID; no GUID sidecar files and no name registry. |
| ADR-0007 | [Stream texture mip levels from the start](decisions/ADR-0007-texture-mip-streaming.md) | accepted | Textures load their low-resolution mip levels first and their higher mip levels on demand, up to a VRAM budget, from the first version of the engine; all other assets load whole unless their kind opts in. |
| ADR-0008 | [Write data content in TOML, with a dedicated syntax for dialogue](decisions/ADR-0008-data-content-format.md) | accepted | Every content kind except dialogue is written in TOML; dialogue has a screenplay-like syntax with an engine-owned parser; no RON, YAML, KDL, or custom general format. |
| ADR-0009 | [Divide regions into authored areas, one per place entry](decisions/ADR-0009-authored-areas.md) | accepted | Each place entry is one area, with bounds the cooker computes from its contents and its own load distance; areas may overlap; no automatic grid and no separate mechanism for interiors. |
| ADR-0010 | [Use one height grid per region for terrain](decisions/ADR-0010-terrain-height-grid.md) | accepted | A region's terrain is one height grid with a per-cell hole mask, loaded whole with the region and not divided into tiles; a new terrain spec owns it. |
| ADR-0011 | [Store saves as a schema table with packed records, and migrate on generic records](decisions/ADR-0011-save-format.md) | accepted | A save lists each component's fields once and holds packed binary records; fields match by name when schemas differ, and migration steps edit generic records, not old Rust types. |
| ADR-0012 | [Represent every item stack as a persistent entity, carried or not](decisions/ADR-0012-items-as-entities.md) | accepted | An item stack is one persistent entity wherever it is, an inventory is the set of entities a carrier carries, and there are no inventory rows. |
| ADR-0013 | [Add a transient entity value type to the condition language](decisions/ADR-0013-entity-value.md) | accepted | Conditions and effects can hold a specific entity through a new entity value type that holds a persistent ID and can't be stored in a variable. |
| ADR-0014 | [Derive where unloaded NPCs are from their routines](decisions/ADR-0014-derive-unloaded-npc-placement.md) | accepted | Nothing simulates an unloaded NPC; its position is derived from routine, clock, and world state when an area spawns or its route nears the player, with no scheduled moves and no offline simulation. |
| ADR-0015 | [Gather an NPC's dialogue from topics that any dialogue entry can add](decisions/ADR-0015-dialogue-topics.md) | accepted | An NPC's dialogue is the set of topics offered for its character entry, gathered from every dialogue entry and filtered by their conditions, not one tree that the character entry names. |
| ADR-0016 | [Use wgpu on its Vulkan backend, with shaders in WGSL](decisions/ADR-0016-graphics-api.md) | accepted | The render crate uses wgpu, forced to the Vulkan backend on Linux and Windows, with shaders written in WGSL and compiled in-process; no ash, SDL_gpu, OpenGL, or DX12 backend. |
| ADR-0017 | [Shade with clustered forward rendering and a depth prepass](decisions/ADR-0017-clustered-forward.md) | accepted | Opaque and transparent surfaces are shaded in one forward pass, with local lights culled into a 3D grid of view-space clusters by a compute pass and a depth-and-normal prepass before shading; no deferred G-buffer. |
| ADR-0018 | [Place static lights, decals, and interior volumes as scenery items](decisions/ADR-0018-scenery-items.md) | accepted | A scenery item in a place entry is an asset, a light, a decal, or an interior volume, with an optional draw distance; glTF assets bring their own lights; the region entry holds sky and weather defaults; lights that must change are entities with a light component. |
| ADR-0019 | [Use rapier3d for physics, pinned and hidden behind the physics crate's API](decisions/ADR-0019-physics-library.md) | accepted | The physics crate builds on rapier3d at a pinned version, upgraded only on purpose, and no rapier or parry type appears in its public API; no Jolt, PhysX, Avian, or own solver. |
| ADR-0020 | [Build navmesh tiles at run time around the player with Recast and Detour](decisions/ADR-0020-runtime-navmesh.md) | accepted | Worker jobs build navmesh tiles from the loaded collision around the player and fully simulated NPCs, using Recast and Detour through an own wrapper crate; only the region's route graph is cooked; no navmesh baked per area, and no pure-Rust navigation crates. |
| ADR-0021 | [Drive animation from code through named cues, mapped to clips by clip-set entries](decisions/ADR-0021-animation-logic.md) | accepted | Rust systems decide what a skeleton plays by naming cues and setting blend weights; a clip-set content entry maps each cue to clips; no animation-graph content kind and no clips named by asset path in code. |
| ADR-0022 | [Draw trails as ribbon batches, a per-frame render API object](decisions/ADR-0022-ribbon-batches.md) | accepted | Render's API gains a ribbon batch, connected strips of points with widths, colors, and a material, drawn with particles in the transparent pass under its own limit; no trails built from particles. |
| ADR-0023 | [Find melee hits with attack volumes or swept weapon shapes, chosen per attack](decisions/ADR-0023-melee-hit-detection.md) | accepted | Each melee attack either overlap-tests a volume relative to the attacker or sweeps its weapon's hit shape along the socket's path, during the hit window its clip events mark; the player and engaged NPCs get pose adjustments at any distance, so neither mode depends on the camera. |
| ADR-0024 | [Ship one combat behavior as Rust systems, tuned by combat-style entries and game hooks](decisions/ADR-0024-combat-ai.md) | accepted | The engine's combat AI is one behavior written as Rust systems, tuned per character by entries of a combat_style content kind and adjusted by functions a game registers; a game may replace the systems; no behavior-tree content kind. |
| ADR-0025 | [Make engagement a set of reasons, each added and removed by its own engager](decisions/ADR-0025-engagement-reasons.md) | accepted | The transient Engaged component holds a set of named engagement reasons, such as conversation and combat; an NPC is engaged while the set isn't empty, and each engager removes only its own reason. |
| ADR-0026 | [Name sounds through sound-event content entries, not asset paths or middleware](decisions/ADR-0026-sound-events.md) | accepted | Code, clip events, and effects play a sound by naming an entry of a sound_event content kind, which picks the sound assets and sets variation, bus, spatial settings, and priority; no sound assets named in code and no FMOD or Wwise. |
| ADR-0027 | [Place ambient sounds as scenery items, choose ambience beds by condition, and give interior volumes a reverb preset](decisions/ADR-0027-ambient-sound.md) | accepted | A fifth scenery item kind, the sound emitter, places a looping or periodic sound event in a place entry; region- and interior-wide ambience beds are chosen by condition like music tracks; interior volumes name a reverb preset; sounds that must change are entities with an emitter component. |
| ADR-0028 | [Play audio through SDL3's audio output with an own mixer](decisions/ADR-0028-audio-library.md) | accepted | The audio crate outputs through SDL3's audio streams, reached via the existing sdl3-sys bindings, and mixes voices, buses, filters, reverb, and panning in its own Rust code; no kira, cpal, firewheel, or miniaudio. |
| ADR-0029 | [Build an own UI toolkit on taffy and parley for screens, and use egui for tools](decisions/ADR-0029-ui-toolkit.md) | accepted | Player-facing screens use an own toolkit, with its own widgets, focus navigation, themes, and draw list, built on taffy for layout and parley for text, both pinned and hidden behind its API; the editor and debug overlays use egui; no iced, Slint, or egui for player screens. |

<!-- index:end -->
