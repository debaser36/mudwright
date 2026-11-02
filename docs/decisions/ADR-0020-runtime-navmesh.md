---
id: ADR-0020
title: Build navmesh tiles at run time around the player with Recast and Detour
status: accepted
summary: Worker jobs build navmesh tiles from the loaded collision around the player and fully simulated NPCs, using Recast and Detour through an own wrapper crate; only the region's route graph is cooked; no navmesh baked per area, and no pure-Rust navigation crates.
depends: [ENG-GOAL, ENG-ARCH, ENG-WORLD, ENG-SIM, ADR-0009, ADR-0014, ADR-0019]
---

# ADR-0020: Build navmesh tiles at run time around the player with Recast and Detour

## Context

Fully simulated NPCs find paths on a generated navmesh, with authored navigation links and doors whose passability follows their state (ENG-PHYS, Navigation). The forces:

- Areas may overlap, and a mod adds to a place with a new area over it (ADR-0009). Conditional areas swap one version of a place for another (ENG-WORLD, Conditional areas). A navmesh for one area doesn't know the walls of another.
- Only NPCs near the player get full simulation, at most 50 (ENG-GOAL, ENG-SIM). Reduced simulation and derived positions use the region's route graph, which is in memory whichever areas are loaded (ENG-SIM, Routes; ADR-0014).
- Simplicity ranks first, and authoring productivity second (ENG-GOAL). Native code is wrapped once, by one workspace crate (ENG-ARCH, Crate layering).
- Without streaming, the simulation is reproducible (ENG-ARCH-002).

Facts below are as of 2026-11-02.

- **Recast and Detour**: the latest release is 1.6.0, from 2023-05-21, and the last commit 2026-02-27 ([releases](https://api.github.com/repos/recastnavigation/recastnavigation/releases)). It is written in C++.
  - Detour adds and removes tiles at run time. It has off-mesh connections, and sets polygon flags and areas at run time without changing polygon references, so a query filter can exclude a locked door ([dtNavMesh](https://recastnav.com/classdtNavMesh.html)). DetourCrowd provides agents with path corridors and velocity-sampling avoidance ([dtCrowd](https://recastnav.com/classdtCrowd.html)).
  - Tiles can be built independently on threads. Mutating the navmesh needs synchronization, with one query object per thread ([mailing list, 2013](https://groups.google.com/g/recastnavigation/c/irmJ5uonNnM)).
  - From OpenMW's measurements, a 25.6 m tile at 0.2 m cells costs an estimated 30–45 ms of CPU, on unstated hardware ([OpenMW MR 5517](https://gitlab.com/OpenMW/openmw/-/merge_requests/5517)). OpenMW builds its navmesh at run time around the player ([OpenMW navigator settings](https://openmw.readthedocs.io/en/latest/reference/modding/settings/navigator.html)).
  - Its Rust bindings are stale or raw FFI ([crates.io search](https://crates.io/api/v1/crates?q=recast%20detour&per_page=10)).
- **rerecast** 0.5.0 (2026-10-26) is a Rust port of Recast whose core doesn't depend on Bevy. Its roadmap marks tile generation as not done, and it has no Detour-style runtime ([readme](https://raw.githubusercontent.com/janhohenheim/rerecast/main/readme.md)).
- **landmass** 0.9.3 (2026-10-11) is a Rust navigation runtime with ORCA avoidance and has one maintainer. Navmesh islands can be added and removed at run time, and are joined where their edges lie close ([changelog](https://raw.githubusercontent.com/andriyDev/landmass/main/CHANGELOG.md), [nav_data.rs](https://raw.githubusercontent.com/andriyDev/landmass/main/crates/landmass/src/nav_data.rs)). Its behavior with overlapping islands is undocumented.
- **Other engines**:
  - Unreal's navigation invokers build and drop tiles by radius around chosen actors, and only for loaded space ([invokers](https://dev.epicgames.com/documentation/en-us/unreal-engine/using-navigation-invokers-in-unreal-engine)). Its navmesh baked for World Partition is experimental ([World Partition navmesh](https://dev.epicgames.com/documentation/en-us/unreal-engine/world-partitioned-navigation-mesh)).
  - Godot's documentation advises against overlapping navigation regions, which often fail to connect ([Godot](https://docs.godotengine.org/en/stable/tutorials/navigation/navigation_connecting_navmesh.html)).

## Options

### Navmesh source: run-time tiles around invokers

Worker jobs build tiles from the loaded collision around **navigation invokers**: the player and the fully simulated NPCs.

- Pros:
  - The navmesh always matches what is loaded, including overlapping areas, conditional areas, mods, door positions, and hot-reloaded content.
  - No cooked navmesh data, and no cook time for it.
- Cons:
  - Worker time per tile, which is unmeasured.
  - An NPC may wait briefly for a tile.
  - The cooker still needs the generator, for the route graph.

### Navmesh source: cooked per area, joined at run time

- Pros: No generation at run time.
- Cons:
  - Where areas overlap, one area's navmesh crosses another's walls.
  - Every conditional variant needs its own navmesh.
  - Joining overlapping meshes is the case Godot warns about.

### Navmesh source: cooked region tiles, rebuilt where needed

- Pros: Mostly cooked.
- Cons: Two code paths. Tiles touched by conditional or mod areas need the run-time generator anyway.

### Library: Recast and Detour through an own wrapper

- Pros:
  - The most widely used solution, and the only one with every feature needed: tiles, run-time tile changes, off-mesh links, polygon flags, and crowd avoidance.
  - Small, built with the `cc` crate, with no CMake.
- Cons: A C++ dependency with its own wrapper crate. Releases have been quiet since 2023.

### Library: rerecast and landmass

- Pros: Pure Rust.
- Cons:
  - Both are pre-1.0, each with one maintainer.
  - rerecast doesn't build tiles yet, and run-time tiles need exactly that.
  - landmass's behavior with overlap and blocked links is unknown.

### Library: own implementation

- Pros: Full control.
- Cons: Months of work on a solved problem.

## Decision

Nico chose both parts in the ENG-PHYS interview.

- **Run-time tiles around invokers.** Overlapping and conditional areas make any navmesh baked per area wrong somewhere, and building from what is loaded is right by construction (simplicity, rank 1). It also needs no navmesh cooking after edits (authoring productivity, rank 2). The cooker builds only the region's route graph (ENG-SIM, Routes), with the same generator.
- **Recast and Detour through an own wrapper crate.** It is the only option that has tile building today. The part we use is a small API: building a tile, adding and removing tiles, path and point queries, polygon flags, and the crowd. So the wrapper stays small, unlike the Jolt wrapper that ADR-0019 rejected. As with rapier, no Recast type appears in the physics crate's public API.

## Consequences

- Required: ENG-PHYS defines invokers, the tile size and radius, when Loading waits for tiles, what an NPC does without a tile, and the worker cost per tile, with a benchmark once code exists. A tile build slower than its budget reopens the tile settings, not this ADR.
- Required: the Recast wrapper crate builds Recast's C++ sources with `cc` and is the only user of them (ENG-ARCH-012). `flake.nix` and the Windows build need a C++ compiler.
- Required: a finished tile is a worker result applied in step 2 of the frame sequence, like streaming. ENG-ARCH-002 excludes streaming, so a reproducibility test builds every tile before its first tick.
- Easier: doors, conditional areas, and mods need no navigation authoring. Locked doors are polygon flags, with no rebuild.
- Harder: worker load grows with the player's speed. At the streaming traversal speed, new tiles are needed continuously.
- Possible: if tile builds prove too slow, tiles of areas that no condition or overlap affects could be cooked later as a cache, without changing content.
