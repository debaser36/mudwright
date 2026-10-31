---
id: ADR-0010
title: Use one height grid per region for terrain
status: accepted
summary: A region's terrain is one height grid with a per-cell hole mask, loaded whole with the region and not divided into tiles; a new terrain spec owns it.
depends: [ENG-GOAL, ENG-ARCH, ENG-ASSET, ADR-0004, ADR-0007, ADR-0009]
---

# ADR-0010: Use one height grid per region for terrain

## Context

Terrain had no owner in the spec order and no form. The choice shapes rendering, physics, the cooker, and the area model, and content built on it is costly to redo. The forces:

- Simplicity ranks first (ENG-GOAL).
- Interiors sit in place (ENG-WORLD), so cave mouths and cellars must open through the ground.
- Areas are authored and have no grid (ADR-0009), while a height grid is regular by nature.
- Only one region is loaded at a time, at most 8 × 8 km (ADR-0004, ENG-WORLD).
- The physics library is not chosen yet (ADR-0001), so the choice must work with both rapier3d and Jolt.
- ENG-ASSET lets one source file cook to several assets, and asset parts can stream detail (ADR-0007).

Facts below are as of 2026-10-31.

- parry3d 0.31.1, used by rapier3d 0.36.1, has per-cell hole flags on its height field and stores an f32 height and one status byte per sample, about 5 bytes ([parry height field](https://docs.rs/parry3d/latest/parry3d/shape/struct.HeightField.html), [source](https://raw.githubusercontent.com/dimforge/parry/master/src/shape/heightfield3.rs)).
- Jolt 5.6.0's height field marks holes with a reserved sample value and compresses samples, at an estimated 1.7 bytes per sample with 8-bit samples and block size 4 ([HeightFieldShape.h](https://raw.githubusercontent.com/jrouwe/JoltPhysics/master/Jolt/Physics/Collision/Shape/HeightFieldShape.h)). Bodies with a height field must be static, and enhanced edge removal works only for edges shared within one shape ([Jolt architecture](https://raw.githubusercontent.com/jrouwe/JoltPhysics/master/Docs/Architecture.md)).
- No source for either library documents seamless tiling of several height fields for a character controller. Parry's internal-edge fix uses adjacent triangles and can't see across shapes (inferred from the source above).
- Unity holes work at cell level and are removed from the Terrain Collider automatically ([Unity terrain holes](https://docs.unity.com/en-us/engine/current/manual/creating-environments/script-terrain/terrain-height/terrain-basic-sculpting/terrain-paint-holes)). Unreal makes landscape holes with a binary visibility mask ([Landscape visibility](https://dev.epicgames.com/documentation/en-us/unreal-engine/landscape-visibility-tool-in-unreal-engine)), and splits one landscape into streaming proxies for World Partition ([Landscape overview](https://dev.epicgames.com/documentation/unreal-engine/landscape-overview)). Godot's `HeightMapShape3D` treats a NaN height as a hole ([Godot docs](https://docs.godotengine.org/en/stable/classes/class_heightmapshape3d.html)).

Memory, calculated from the per-sample figures above, at 1 m spacing and 2ⁿ+1 samples per side:

| Region | Samples | parry | Jolt (estimate) |
| --- | --- | --- | --- |
| 1 × 1 km | 1 million | 5 MB | 2 MB |
| 8 × 8 km | 67 million | 340 MB | 115 MB |

## Options

### Terrain form: ordinary meshes

Ground is mesh and collision mesh assets placed in areas, with no terrain system.

- Pros: No engine code. Openings and overhangs need no support.
- Cons: No level-of-detail or compact collision for ground. Ground collision takes more memory than a grid.

### Terrain form: height grid

- Pros: Compact, with cheap collision and straightforward level of detail.
- Cons: A subsystem of its own, and it needs holes to reach below ground.

### Loading: one whole grid per region

- Pros: No tiles, so no seams to solve in drawing or collision, and no terrain streaming. The ground is never what Hold waits for.
- Cons: Memory scales with the region and stays in use. A crossing into a maximum-size region loads about 340 MB, about 1 s at the 300 MB/s of ENG-ASSET-027.

### Loading: tiles as generated areas

The cooker cuts the grid into tiles and generates one area per tile, so the normal load rule streams them.

- Pros: Memory follows the player. One streaming mechanism.
- Cons: Seams in collision and drawing become the engine's problem, with no documented fix.

### Loading: tiles listed by authored areas

- Pros: No generated content.
- Cons: The same seams, and a tile loads only if some area lists it, so a gap in the lists means no ground under the player.

## Decision

A region's terrain is one height grid, loaded whole with the region, with a per-cell hole mask that removes terrain from both drawing and collision. A new terrain spec owns it, placed after physics and movement in the subsystem spec order.

- **Height grid over meshes**: chosen by Nico in the ENG-WORLD interview. Assumption: the reason is compact ground with cheap collision and simple level of detail; confirm in review.
- **Whole grid over tiles**: no seams and no terrain streaming (rank 1). The memory cost is bounded by ADR-0004, and small regions pay almost nothing.
- **Hole mask**: cellars and pit entrances need openings below ground level, and both physics candidates support cell-level holes.
- **New spec**: terrain's source format, cooking, material layers, and level of detail serve both rendering and physics. Those two crates sit in one layer and can't depend on each other (ENG-ARCH, Crate layering), so neither can own a format the other reads.

## Consequences

- Easier: a character controller never crosses a terrain seam. The ground exists wherever the region is loaded, so areas need not provide it.
- Required: ENG-ARCH's spec order gains the terrain spec. It owns the source format, grid spacing, cooking, material layers, level of detail, and hole authoring.
- Required: openings follow the grid's cells, so a mesh frames each one to hide its jagged edge.
- Required: the collision grid's failure is a load failure, since terrain collision has no safe placeholder (ENG-ASSET, Failure handling).
- Possible: rendering may stream height detail as asset parts (ADR-0007) while physics holds the whole grid. The terrain spec decides this.
- Possible: ground could be drawn beyond the region's view distance, since its heights are always in memory. No goal asks for this.
- Harder: terrain memory can't be freed while its region is active, even for parts the player never approaches. A world that needs a larger or denser grid needs a new ADR to reintroduce tiles.
- A mod replaces a region's terrain as one whole asset.
