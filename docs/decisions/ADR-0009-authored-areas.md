---
id: ADR-0009
title: Divide regions into authored areas, one per place entry
status: accepted
summary: Each place entry is one area, with bounds the cooker computes from its contents and its own load distance; areas may overlap; no automatic grid and no separate mechanism for interiors.
depends: [ENG-GOAL, ENG-ARCH, ENG-ASSET, ENG-DATA, ADR-0004]
---

# ADR-0009: Divide regions into authored areas, one per place entry

## Context

An area is the unit that streaming loads and unloads as a whole. How a region is divided into areas shapes the place content kind, the load logic, hot reload, and how mods add to the world, so it is costly to change once content exists. The forces:

- Simplicity ranks first and authoring productivity second (ENG-GOAL).
- Worlds are handcrafted content with up to one 8 × 8 km region in memory (ADR-0004), and only one region is loaded at a time (ENG-WORLD).
- Interiors and dungeons sit in place, so a dungeon can lie directly under a town (ENG-WORLD). A cottage's interior is far less often needed than the street outside it.
- Placed entities already get persistent IDs from their place entry and name (ENG-ARCH, Entity identity), and moving an entry between files changes nothing (ENG-DATA).
- An area is a list of asset IDs, not a package, and shared assets are stored once (ENG-ASSET).
- Mods add and replace content at entry level (ENG-GOAL, Mods; ENG-DATA).

Facts below are as of 2026-10-31. Sources exist only for the engines named here: no citable material turned up on how Gothic, Risen, The Witcher 3, or Kingdom Come: Deliverance divide their worlds.

- Creation Engine exterior cells are 4096 × 4096 units on a per-worldspace grid; interiors are separate spaces entered by load door ([Creation Kit wiki, via search excerpts](https://ck.uesp.net/wiki/Exterior_Cells)). `uGridsToLoad` defaults to 5 ([STEP](https://stepmodifications.org/wiki/SkyrimSE:SkyrimPrefs_INI/General)). A new exterior cell at occupied coordinates merges into the existing cell as an override ([How Skyrim loads forms](https://davidjcobb.github.io/articles/how-skyrim-loads-forms)).
- Unreal Engine 5 World Partition assigns actors to cells of a runtime grid automatically. An actor that is not spatially loaded always loads, and referencing actors load together ([World Partition](https://dev.epicgames.com/documentation/en-us/unreal-engine/world-partition-in-unreal-engine)). A 2025 forum report describes a mesh larger than its cell streaming in late on 5.5.4 ([forum thread](https://forums.unrealengine.com/t/large-mesh-not-streaming-in-until-close-in-world-partition/2543613)). Epic warns that overusing Data Layers degrades streaming ([Data Layers](https://dev.epicgames.com/documentation/en-us/unreal-engine/world-partition---data-layers-in-unreal-engine)).
- Unity Entities 1.4 scene sections are authored and load independently; references into another non-zero section become `Entity.Null` ([scene sections](https://docs.unity3d.com/Packages/com.unity.entities@1.4/manual/streaming-scene-sections.html)).

## Options

### Authored areas

Each place entry is one area. The cooker computes its 3D bounds from its contents, and it has its own load distance. Areas may overlap.

- Pros: One mechanism for exteriors, interiors, and always-loaded scenery. No rules for objects that cross a border or exceed a cell. Bounds are 3D, so a dungeon under a town loads only when the player is near it. Persistent IDs and the mod model apply unchanged. Hot reload of a place entry maps to one area.
- Cons: Authors decide where to cut the world, and the size of what is loaded depends on that. Replacing an area means replacing all of it. Two overlapping areas can hold conflicting content with nothing to say which wins.
- Implies: the cooker reports area sizes and the worst-case loaded set, because authoring discipline alone can't keep memory within budget.

### Automatic grid

Authors place entities freely, and the cooker assigns them to fixed-size cells by position. Place entries stay the authoring unit, with no one-to-one link to areas.

- Pros: Authors never think about streaming. The load per step of movement is regular. The best-documented approach for large open worlds.
- Cons: Needs rules for entities that cross cells and entities larger than a cell. A 2D grid loads a dungeon together with the town above it, so in-place interiors need a third axis or layers. Moving an entity changes its cell, so a small edit can touch two areas' asset lists.
- Implies: the area's asset list is derived from a position query, and the cook of areas depends on all place entries in a region.

### Grid plus authored interiors

Exteriors use the automatic grid, and interiors and dungeons use authored units.

- Pros: Keeps the grid's regular load outdoors and solves stacked dungeons.
- Cons: Two mechanisms, with the grid's border and size rules still in place. In-place buildings are half outdoors, so authors must split them. The closest precedent, Creation Engine, relies on interiors being separate spaces, which ENG-WORLD rules out, and its mods conflict in shared cells.

## Decision

Each place entry is one area. The cooker computes the area's 3D bounds from its contents, each area has its own load distance, and areas may overlap. There is no automatic grid.

The deciding reason: one mechanism covers exteriors, in-place interiors, and always-loaded scenery, and it needs no border, oversize, or vertical-stacking rules (rank 1). Authoring a handcrafted world in named places also suits content authors (rank 2).

## Consequences

- Easier: the load logic is one rule, a distance check per area. Hot reload of a place entry affects one area. A mod adds to the world by adding an overlapping place entry, without touching a shared cell.
- Required: the cooker reports each area's size and the worst-case set of areas loaded at any point in a region, against the memory budgets (ENG-WORLD).
- Harder: authors must keep areas small enough to stream at the traversal speed. The load no longer has the regular shape behind the throughput estimate in ENG-ASSET, Streaming throughput, so that estimate holds only while the cooker's reports stay within budget.
- Harder: replacing one object in an area means replacing the whole place entry, unless the object is a placed entity, which a mod can patch alone (ADR-0031).
- If a future world proves too large to cut by hand, the cooker or the editor can generate place entries on a grid without changing the runtime model. This keeps an automatic grid possible as a tool, not as an engine concept.
