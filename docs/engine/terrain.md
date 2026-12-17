---
id: ENG-TER
title: Terrain
status: review
summary: The height grid of ADR-0010: source format, grid spacing, cooking, holes, material layers, drawing and level of detail, ground cover, collision, memory, budgets, hot reload, and failures.
depends: [ENG-GOAL, ENG-ARCH, ENG-LOOP, ENG-ASSET, ENG-WORLD, ENG-REN, ENG-PHYS, ADR-0004, ADR-0007, ADR-0008, ADR-0010, ADR-0019, ADR-0020, ADR-0036]
---

# Terrain

## Purpose

Specifies a region's terrain: the one height grid per region that ADR-0010 chose, from its source files to the ground the player sees and walks on. Rendering and physics both read terrain and sit in one layer, so neither can own its format (ADR-0010); this spec owns it for both.

## Scope

- In: the terrain source files and how they are authored, grid spacing and height precision, cooking, holes, material layers, drawing and level of detail, ground cover such as grass (handed over by ENG-REN, Materials), terrain collision, memory, loading and uploads, the terrain's share of the GPU budget, hot reload, and failures.
- Out: sculpting and painting tools in edit mode (editor spec), which write the same source files; what surface tags mean for sounds (ENG-AUD), though this spec defines the field that holds them; water (ENG-PHYS, Water and swimming); procedural generation of terrain at run time; the region entry's other fields (ENG-WORLD).

## Design

### Overview

A region with terrain names one **terrain source** in its region entry (ENG-WORLD, Place content kind). The terrain source is a small text file that names the images that make up the terrain and sets its parameters. The images are made in external terrain and painting tools. The cooker turns the source and its images into the cooked terrain, which loads whole with the region (ADR-0010).

```mermaid
flowchart LR
    src[Terrain source] --> cook[Terrain cook]
    hm[Heightmap PNG] --> cook
    holes[Hole mask PNG] --> cook
    w[Weight images] --> cook
    cook --> col[Collision grid: physics]
    cook --> surf[Surface: render]
```

A `terrain` crate sits in layer 1 and depends only on core (ENG-ARCH, Crate layering), like the Recast wrapper (ENG-PHYS, Navigation). It owns the source format, its validation, the cook and load logic as functions over bytes, and the cooked terrain's plain-data types. The world layer registers the terrain asset kind with the assets crate using those functions, holds the terrain's owning handle, and hands render and physics the loaded data through their APIs. Render and physics depend on the terrain crate for its types and build their own GPU data and height field from them, so neither reads a format the other owns (ADR-0010).

The world is Y-up, as in glTF (ENG-GOAL, Other capabilities), so the grid spans X and Z, and heights are Y.

### Source files

Terrain is authored as images in common formats, so any terrain or painting tool can make it, such as Gaea, World Machine, Krita, or GIMP. Edit mode's terrain tools write the same files (ENG-EDIT, Terrain sculpt and paint).

| File | Format | Holds |
| --- | --- | --- |
| Terrain source | Data content text format (ADR-0008) | The fields in the table below. |
| Heightmap | 16-bit grayscale PNG | One height per sample. |
| Hole mask | 8-bit grayscale PNG, optional | One value per cell; nonzero is a hole. |
| Weight images | RGBA PNG, 8 bits per channel, optional | Four terrain layers' weights per image, at the weight resolution (see Material layers). |

The terrain source is the asset's source file, and the cook function reports the images, and the layers' base color and `orm` textures that it bakes into the color map, as other files it read (ENG-ASSET, Cooking), so changing any of them re-cooks the terrain.

Images map onto the grid the same way in every file:

- **Orientation**: pixel column c and row r, counted from the image's top-left pixel, is the sample at the grid's origin plus c samples along +X and r samples along +Z.
- **Heights**: heightmap value 0 is the bottom of the height range and 65,535 the top, linear in between, whatever the image's own darkest and brightest values are.
- **Holes**: the hole mask has the heightmap's size in pixels. The pixel at a sample marks the cell to its +X and +Z, and the last row and column are ignored.
- **Layers**: the weight images are a list, and the channel k (R, G, B, A = 0 to 3) of image i holds the weights of layer 4 × i + k. Up to four images hold the up to 16 layers.

| Field | Type | Default | Rule |
| --- | --- | --- | --- |
| Heightmap | Logical path | Required | A 16-bit grayscale PNG. |
| Height range | Minimum and maximum, in meters | Required | Minimum below maximum, both within the region's bound (ADR-0004). |
| Origin | X and Z, in meters | The grid centered on the region's origin | The region-space position of the first sample; the whole grid lies within the region's bound. |
| Spacing | Meters | 1 | From 0.5 to 4 (see Grid and precision). |
| Hole mask | Logical path | No holes | The heightmap's size. |
| Weight images | List of logical paths | None: everything is layer 0 | At most 4, each the weight resolution's size: the grid's cells per side divided by 1, 2, or 4, plus 1, pixels per side. No channel beyond the last layer holds a nonzero weight. |
| Weight resolution | Full, half, or quarter | Half | See Material layers. |
| Layers | List of layer tables | Required | 1 to 16 entries; entry n is layer n. |
| Far shading distance | Meters | 150 | At least 60 (see Drawing and level of detail). |
| Cover distance | Meters | 60 | From 0 to 200 (see Ground cover). |

A layer table:

| Field | Type | Default | Rule |
| --- | --- | --- | --- |
| `base_color`, `normal`, `orm` | Logical paths | Required | The layer's textures (see Material layers). |
| `tiling` | Meters | Required | Positive: the size one repeat of the textures covers. |
| `cover` | List of ground cover entries | None | At most 4 (see Ground cover). |
| `surface` | Text | None | A surface tag for sounds (ENG-AUD, Sounds from animation, surfaces, and effects). |

A ground cover entry:

| Field | Type | Default | Rule |
| --- | --- | --- | --- |
| `mesh` | Logical path | Required | A mesh of at most 200 triangles. |
| `density` | Instances per square meter | Required | Above 0, at most 50. |
| `size` | Minimum and maximum scale | 1 and 1 | Both above 0, minimum not above maximum. |
| `min_weight` | 0 to 1 | 0.5 | The layer weight at which it starts to grow. |

The terrain source uses the extension `.terrain` and the data content text format, like an import rules file (ENG-ASSET, Import settings).

Its keys are the field names above in lower case with underscores: `heightmap`, `height_range` and `origin` (lists of two numbers), `spacing`, `hole_mask`, `weight_images` (a list of paths), `weight_resolution` (`"full"`, `"half"`, or `"quarter"`), `far_shading_distance`, and `cover_distance`. Each layer is a `[[layer]]` table and each of its ground cover entries a `[[layer.cover]]` table, with `size` a list of the minimum and maximum. A key that isn't named here is invalid content. A logical path names an asset without its file extension, so an image's file is the logical path with `.png`: `terrain/mudwood/height` is the file `terrain/mudwood/height.png`.

### Grid and precision

Each region's terrain source sets its own **grid spacing**, the distance between neighboring samples: from 0.5 m to 4 m, with a default of 1 m. A small, detailed region can use 0.5 m, and a wide wilderness can use 2 m to save memory.

Each side of the grid has a multiple of 32 cells, plus one sample, so the grid divides evenly into the square blocks that level of detail uses (see Drawing and level of detail). A side has at most 8,001 samples, which at 1 m covers the whole 8 km of a region's bound (ADR-0004). The two sides need not be equal. The grid's extent and its height range must lie within the region's bound; the cooker rejects a terrain that breaks any of these rules.

| Grid | Samples per side | Extent at 1 m | Extent at 2 m |
| --- | --- | --- | --- |
| Smallest | 33 | 32 m | 64 m |
| Largest at 1 m | 8,001 | 8,000 m | Beyond the bound |
| Largest at 2 m | 4,001 | 4,000 m | 8,000 m |

Heights are stored as 16-bit values over the terrain's height range, so a 1,000 m range has a precision of about 1.5 cm.

### Material layers

The ground's look comes from up to 16 **terrain layers** per region, such as grass, dirt, rock, and road. Each layer is a ground material that tiles across the terrain. Painted **weight images** say how strongly each layer covers each point; terrain tools export them directly as weight or splat masks.

The terrain source sets the **weight resolution**: full, half, or quarter of the grid's cells per side, with a default of half, so at 1 m spacing there is one **weight point**, one pixel of the weight images, every 2 m. A side's 32-cell multiple makes each of these a whole number of cells. Shading interpolates between weight points, so borders between layers stay soft. A large region saves memory, and a small one can paint at full detail.

| Weight resolution | Weight points per side, largest grid | VRAM |
| --- | --- | --- |
| Full | 8,001 | About 320 MB |
| Half (default) | 4,001 | About 80 MB |
| Quarter | 2,001 | About 20 MB |

The cooker keeps the four strongest weights at each point and renormalizes them, so at most four layers blend at any point, and the shading cost per pixel is fixed whatever the number of layers. A layer that loses at a point is not drawn there. Between equal weights, the lower layer index wins. A point whose weights are all zero, and every point of a terrain without weight images, is layer 0 alone. A slot of the four that has no weight holds the index of the point's strongest layer, so points that shade alike hold the same data.

A layer names the textures of the standard material (base color, normal, and a combined occlusion, roughness, and metallic texture; ENG-REN, Materials) and a tiling size in meters. Layer textures stream their mip levels like any other texture (ADR-0007), and terrain shading reads them through texture binding arrays (ADR-0036). A weight point is stored in 5 bytes: four 4-bit layer indices and three 8-bit weights, the fourth being the rest to 1.

### Holes

The hole mask removes cells from both drawing and collision (ADR-0010). Holes are fixed at cook time: place entries can't cut them, and they don't change at run time. A mod that adds an opening replaces the region's terrain as a whole (ADR-0010), and an opening that appears during play, such as a sinkhole after a quest, is a hole that always exists, covered by a mesh in a conditional area until it opens (ENG-WORLD, Conditional areas).

The collision grid and the navmesh therefore never change while a region is active. Openings follow the grid's cells, so a mesh frames each one to hide its jagged edge (ADR-0010), and the same mesh's collision closes any gap between the cell edge and the opening's walls.

The drawing of a hole cell is discarded per pixel in every pass that draws terrain, so a hole's edge follows the cell boundary exactly in shadows and in the prepass. Physics marks hole cells in its height field, so queries and characters pass through them, and Recast sees no ground there (ADR-0020).

### Drawing and level of detail

Terrain is drawn with CDLOD (continuous distance-dependent level of detail). The grid is divided into a quadtree of square blocks. Every block is drawn with the same small grid mesh, whose vertices the vertex shader raises from a height texture that holds the whole grid. A near block is drawn at full resolution; a block twice as far away covers twice the area with the same mesh, so the ground has about the same triangle size on screen everywhere. Near the far edge of each level's range, vertices blend smoothly toward the next coarser level, so blocks of different levels meet without cracks and levels never pop.

The shared mesh is 32 × 32 quads, and the smallest block covers 32 × 32 cells. The finest level is drawn within 64 cells of the camera, and each coarser level's range is twice the previous one's; the root blocks, the coarsest, are drawn at any distance and never blend. The blend toward the next level covers the last 30 % of each range, so the finest level is drawn unblended within 44 cells. A vertex that has blended fully into the next level's grid goes on blending toward the level after it, over the last 30 % of that level's range, so the drawn ground depends only on the point and the camera, never on the level of the block that draws it: a block meets a neighbor of any coarser level without a crack, and a block that splits or merges doesn't move the ground. The root blocks are the largest that fit along the grid's shorter side, so a grid that isn't square with a power of two cells per side has several root blocks, and blocks at the grid's far edges may be partly outside it, where nothing is drawn.

Each frame, the CPU walks the quadtree, culls blocks against the view frustum or a shadow cascade's volume, and picks each block's level by its distance from the camera. The terrain is then drawn with one instanced draw call per pass. Only the terrain's own data is involved, so the cost doesn't depend on what the areas contain.

Terrain uses the engine's lighting function like any material (ENG-REN, Materials), so local lights, shadows, interior volumes, fog, and wetness apply to it. It is drawn in the shadow, prepass, and opaque shading passes, and receives decals.

Terrain is drawn out to the region's view distance and no farther, like everything else, and fog hides its edge (ENG-WORLD, Beyond the loaded areas). Its heights are in memory out to the region's edge, but areas beyond the view distance aren't loaded, so ground drawn there would be bare. Distant mountains stay ordinary always-loaded areas.

Near ground blends its terrain layers. Beyond the **far shading distance**, set by the terrain source, terrain shades from a **color map** alone: a low-resolution color and roughness texture of the blended layers, which the cooker bakes: each texel is the mean base color and roughness of each layer's textures, weighted by the layers' blended weights there. Distant ground then costs one texture sample per pixel instead of about twelve, and the layers' tiling doesn't repeat visibly across hillsides. The two blend over the last 30 m before the far shading distance, so the change isn't visible as a line.

The cooker stores each quadtree node's minimum and maximum height for culling. Normals are computed in the shader from neighboring heights, so no normal texture is stored. Shadow cascades draw terrain one level coarser than the main view; local lights' shadow maps don't draw it. The color map has one texel per 2 m, is block-compressed, and is a texture sub-asset of the terrain, so it streams its mip levels like any texture (ADR-0007). Along a side whose extent isn't a multiple of 8 m, its texels are a little smaller, so the side holds whole blocks of 4 texels, as block compression needs.

### Ground cover

A terrain layer can name up to four kinds of **ground cover**: small meshes such as grass tufts, flowers, or pebbles, each with a density per square meter, a size range, and the minimum layer weight at which it grows. Ground cover is scattered on the GPU around the camera, from the layer weights, every frame. Nothing is stored or cooked, so dense grass across a whole region costs no memory beyond the ground cover's meshes and one frame's instances, a fixed buffer of about 6.4 MB at the cap whatever the region's size.

- Placement is a function of position, the layer weights, and the cover distance, never of what happened in earlier frames: a tuft stays where it is as the camera moves and reappears in the same place when the camera returns.
- Ground cover grows within a **cover distance** from the camera, set by the terrain source, and thins out toward its edge instead of ending in a line. The draw distance scale setting shortens it (ENG-REN, Graphics settings).
- At most 200,000 instances are scattered per frame. Beyond that, the scatter lowers its effective cover distance for that frame until the count fits, thinning toward the new edge as usual, so ground cover near the camera stays dense and the cost has a fixed bound, as particles do (ENG-REN, Render API).
- Ground cover meshes are vegetation (ENG-REN, Materials), so they sway in the wind by the sway weights of their import; a ground cover mesh imported without the `vegetation` setting stands still.
- Ground cover has no collision, isn't an entity, and can't be cut, trampled, or picked. Nothing grows in hole cells.

Ground cover grows wherever its layer is painted, including under buildings, so authors paint a layer without ground cover beneath floors that sit close to the ground.

The scatter is a compute pass in render's pass sequence, after skinning and before the shadow pass, and the ground cover is drawn in the prepass and opaque shading passes (ENG-REN, Frame and passes).

Ground cover receives shadows but doesn't cast them.

### Collision

The terrain is one static height-field collider in the world collision layer, inserted when the region becomes active (ENG-PHYS, Physics crate and the world layer). Physics builds it from the cooked heights and hole mask, so the ground that characters stand on is the ground that is drawn: where the finest level is drawn unblended, the drawn surface and the collider are the same triangles. Render splits each cell into two triangles along the same diagonal as physics' height field, so this holds inside cells too, not only at samples. In both, a cell's diagonal runs from its corner at the highest X and lowest Z to its corner at the lowest X and highest Z.

A query hit on the terrain names the terrain (ENG-PHYS-007) and also the strongest terrain layer at the weight point nearest the hit, so a game or the audio spec can, for example, choose a footstep sound for grass or rock, as a hit on scenery carries its collision asset (ENG-PHYS, Collision layers and queries).

The navmesh is built from the terrain's height field like any other static collider (ADR-0020), and the route graph is cooked from it (ENG-PHYS, Route graph).

The terrain keeps a map of the strongest layer at each weight point in RAM, one byte per point, for these hits. Cells beyond the grid's extent have no ground; authors keep the player inside the grid with scenery, as at the region's bound.

### Cooked form and memory

The cooker turns a terrain source into one cooked **terrain asset**, of an asset kind that the world layer registers with the terrain crate's functions (ENG-ASSET, Asset kinds). It holds the heights, the hole mask, the weights, the quadtree's height bounds, and the strongest-layer map, and depends on the color map, the layers' textures, and the ground cover meshes. It has a base part only: the whole grid loads with the region and stays until the region unloads (ADR-0010), and nothing about it streams except its textures' mip levels. The height texture is uploaded whole to VRAM, so the ground never looks coarse after a teleport.

The loaded asset hands its data over and keeps only what nobody else holds: physics takes the height field, render takes the height texture, weights, and hole mask, and the asset keeps the quadtree bounds and the strongest-layer map, which physics' hits share. Each copy exists once while the region is active. A terrain asset therefore serves one region at a time: a region whose terrain is the asset another region holds fails to load it (ENG-WORLD-033).

| Memory for an 8,001 × 8,001 grid, half weight resolution | RAM | VRAM |
| --- | --- | --- |
| Physics height field | About 320 MB | |
| Height texture | | About 128 MB |
| Weights | | About 80 MB |
| Hole mask, one bit per cell | | About 8 MB |
| Color map | | About 21 MB, streamed |
| Strongest-layer map and quadtree bounds | About 17 MB | |
| **Total while active** | **About 337 MB** | **About 237 MB** |

The terrain's VRAM counts with the base parts of textures in render's VRAM budget, so it shrinks the texture pool (ENG-REN, Texture residency and VRAM), and render never coarsens it. Layer textures and ground cover meshes count like any other texture and mesh, outside this table.

While a terrain loads, its render data waits in RAM until it is uploaded, and the cooked 16-bit heights, which are also the height texture's data, exist next to the height field being built from them. A loading maximum-size terrain therefore holds at most about 570 MB of RAM. While the engine prefetches the far side of a transition point (ENG-WORLD, Regions and region travel), the prefetched terrain holds only its cooked data, about 250 MB, next to the active terrain's 337 MB, since its height field is built only once its region is active. At the crossing, the old region's terrain is released before the new one's height field job runs, so terrain holds at most about 590 MB of RAM at any point of a crossing. The cooker's worst-case report includes both. The terrain kind's memory tracking (ENG-ASSET, Lifetime and memory) counts all of this: the asset, what it keeps once its grid is released, and the height field, from the allocation of its 32-bit matrix until physics lets go of the body.

Memory scales with the number of samples, so a 2 × 2 km region at 1 m costs one sixteenth of this.

The physics height field is built on workers from the loaded heights and then handed to physics by moving it, so the main thread's insert copies nothing. The build has two stages:

1. Block jobs expand the 16-bit heights into the 32-bit matrix that parry takes, within ENG-ASSET's job length. Parry holds the matrix by columns along Z and the cooked heights are stored by rows, so each job fills a run of whole columns, and the jobs write disjoint parts of the matrix.
2. One **height field job** passes the matrix to parry's constructor and marks the hole cells. The constructor scans every height for the bounds and allocates a status per cell in one call, which can't be split from outside the library (ADR-0019); for a maximum-size grid it takes tens of milliseconds.

The height field job is therefore exempt from the job length, like cook jobs and navmesh tile jobs, and counts with them toward the limit that keeps one worker free for urgent loads (ENG-PHYS, Navigation). It runs when a region becomes active, which happens only in Loading or Hold, when no ticks run, and in development builds on a hot reload, during Play. There the same two stages run on workers under the same limit, and the old height field stays in use until the new one is swapped in at step 2.

Heights are stored as 16-bit values in the cooked asset and expanded to 32-bit floats for physics, as parry stores them (ADR-0010). The load function reads the stored blocks in order into the terrain's buffers and drops each once read (ENG-ASSET, Background loading), so loading adds no full-size copy of the cooked data. The hole mask is uploaded as packed bits in an integer texture, since the GPU has no one-bit format.

### Uploads

Render uploads the terrain's GPU data in chunks, with a cap per frame, in every frame it draws: through its Uploads pass (ENG-REN, Frame and passes) in frames that draw the world, and before the 2D pass in frames that don't, such as those of Loading and Hold, which draw no world geometry (ENG-LOOP, Hold). It draws the terrain once the upload is complete.

The cap per frame:

| State | Cap per frame | A maximum-size terrain takes |
| --- | --- | --- |
| Loading and Hold | 64 MB | About 4 frames |
| Any other state (hot reload) | 4 MB | About 55 frames |

A region becomes active only in Loading or Hold (ENG-WORLD, Regions and region travel), where no ticks run, so a crossing is not lengthened noticeably. The terrain counts as loaded, for the surroundings the player needs (ENG-WORLD, Terrain), once its upload is complete and physics holds its height field.

Assumption: the 4 MB cap keeps a hot-reload upload, with the other uploads of the frame, within the Uploads pass's 0.5 ms (ENG-REN, GPU budget); the ENG-TER-021 hot reload, with the Uploads timer at most 0.5 ms in 99 % of its frames, confirms it.

### Budget

Terrain is drawn within the shadow, prepass, and opaque shading budgets of ENG-REN (GPU budget). Its shares, at High and 1080p on the reference machine:

| Work | Budget per frame |
| --- | --- |
| Terrain in shadow cascades | 0.5 ms of Shadows |
| Terrain in the prepass | 0.3 ms of Prepass |
| Terrain shading | 1.0 ms of Opaque shading |
| Ground cover scatter, prepass, and shading | 0.8 ms of Opaque shading |
| Quadtree walk and culling on the main thread | 0.2 ms of Culling, sorting, and recording GPU commands |

The terrain's and ground cover's draws inside these passes are timed with their own timestamp queries (ADR-0016), so their shares show in the per-phase timers separately from the rest of each pass.

The numbers in this table are tuned with ENG-REN's once the benchmark scene runs. The ground cover scatter pass and the ground cover's prepass draws count against Opaque shading, so ENG-REN's table needs no row of their own. Timestamp queries inside passes are an optional wgpu feature, which the reference GPU's Vulkan driver is assumed to support. The benchmark scene's region has terrain at 1 m spacing of at least 4 × 4 km, with at least 8 layers and ground cover along its camera path, dense enough on one stretch that the uncapped scatter would exceed 200,000 instances.

### Hot reload

In development builds, a changed terrain source or image re-cooks the terrain, and the new version replaces the old in place (ENG-ASSET, Asset hot reload). The old version stays drawn and collidable while the new one uploads; render and physics then switch to it in the same frame, at step 2 of the frame sequence. Render frees the old GPU data after the frames in flight (ENG-REN, GPU resource lifetime and hot reload). The old height field and the new version's grid, released once physics and render hold their copies, are freed by one release job, a long job at the lowest level: giving a maximum-size terrain's few hundred megabytes back to the OS takes tens of milliseconds where memory pages are small, which no frame step can spare. Physics pushes out any character now inside the ground, one that stood on the old ground and is below the new one (ENG-PHYS, Overlap and push-out), and rebuilds the navmesh tiles (ENG-PHYS, Hot reload).

The whole terrain re-cooks on any change, with no partial re-cook of the changed blocks, so a maximum-size terrain may take several seconds to show an edit. Assets have no hot-reload budget (ENG-GOAL, Tooling goals).

### Failures

The terrain asset has no placeholder, since ground without collision would drop the player through the world (ENG-ASSET, Failure handling). A terrain that fails to cook or load is a load failure (ENG-WORLD-033); surface and collision come from one cook and one asset, so there is no case in which one of them works without the other. A failed GPU allocation for the terrain's data follows ENG-REN (Failures), like any other failed GPU allocation that isn't a texture detail part.

A failed layer texture, color map, or ground cover mesh is an ordinary failed asset: it shows its kind's placeholder, and play goes on (ENG-ASSET, Failure handling). The cooker bakes a layer whose base color or `orm` texture doesn't decode, or has more than 8,192 texels on a side, into the color map as a neutral gray surface, and warns; the limit keeps the terrain's cook, which decodes every layer's textures, within the cook budget (ENG-MOD, Budget).

The cooker rejects, as invalid content, a terrain that breaks a rule in the field table or in Grid and precision: a heightmap that isn't a 16-bit grayscale PNG, a spacing or grid size outside its rules, a grid or height range outside the region's bound, an inverted height range, a hole mask or weight image of the wrong size, more than four weight images, a nonzero weight for a layer that doesn't exist, no layers or more than 16, a layer or ground cover field outside its rule, more than four ground cover entries in a layer, a far shading or cover distance outside its range, a path that resolves to no asset, and a source file that doesn't parse. Each error names the terrain source and, where one is at fault, the image (ENG-GOAL, Tooling goals).

## Requirements

- **ENG-TER-001** (MUST): The cooker cooks a terrain from a terrain source that names a 16-bit grayscale PNG heightmap, with value 0 at the bottom of the height range and 65,535 at the top, and image columns and rows along +X and +Z from the grid's origin.
  - Accept: A test heightmap with known values at 20 samples, none of them at the image's center or on a diagonal, cooks to heights at the matching grid positions that equal the expected heights within half of the height step.
- **ENG-TER-002** (MUST): A terrain's grid spacing is set per terrain from 0.5 m to 4 m, with a default of 1 m.
  - Accept: Test terrains at 0.5, 1, and 4 m cook, and one without a spacing cooks at 1 m; one at 0.25 m and one at 5 m fail the cook with an error naming the terrain source.
- **ENG-TER-003** (MUST): A grid side has a multiple of 32 cells plus one sample, at most 8,001 samples, and the grid and its height range lie within the region's bound (ADR-0004).
  - Accept: A grid of 8,001 samples per side at 1 m, centered on the origin, cooks. Grids of 8,033 samples per side, of 1,000 samples per side, of 8,001 per side placed 100 m off center, and with a height range reaching 4,100 m each fail with an error naming the terrain source.
- **ENG-TER-004** (MUST): A hole cell isn't drawn.
  - Accept: In a test terrain with a 4 × 4 cell hole above a colored test mesh, every pixel inside the hole's projected cells shows the mesh, in captures from 10 m and from 200 m.
- **ENG-TER-005** (MUST): A terrain has at most 16 terrain layers.
  - Accept: A test terrain with 16 layers cooks; one with 17 fails the cook with an error naming the terrain source.
- **ENG-TER-006** (MUST): At each weight point, the cooked terrain keeps the four strongest layer weights, renormalized to sum to 1, with the lower layer index winning a tie.
  - Accept: A test point painted with five layers at weights 0.3, 0.25, 0.2, 0.15, and 0.1 cooks to the first four layers, with weights matching 0.3, 0.25, 0.2, and 0.15 divided by 0.9, within 2/255 each, since the fourth is the rest to 1. A point with five layers at 0.2 each cooks to layers 0 to 3.
- **ENG-TER-007** (MUST): The weight resolution is set per terrain as full, half, or quarter of the grid's cells per side, with a default of half.
  - Accept: A 1,025-sample test terrain cooks with 1,025, 513, and 257 weight points per side for full, half, and quarter, and with 513 when unset.
- **ENG-TER-008** (MUST): Terrain blocks drawn at different levels of detail meet without gaps.
  - Accept: On a test terrain at 1 m spacing with heights from fractal noise of 50 m amplitude, a red clear color, no sky, and the camera pitched down so that terrain fills the view, a 60 s camera path at 12 m/s shows no red pixel in any frame.
- **ENG-TER-009** (MUST): Changing levels of detail moves no drawn terrain vertex abruptly.
  - Accept: On the test terrain of ENG-TER-008, along a camera path at 12 m/s at 60 fps, no drawn terrain vertex moves more than 5 cm between consecutive frames, measured from a debug capture of vertex positions.
- **ENG-TER-010** (MUST): Where the finest level of detail is drawn unblended, the drawn terrain and its collision match.
  - Accept: On the test terrain of ENG-TER-008, for 100 random points within 40 cells of the camera, including points inside cells away from any sample, the depth of the drawn surface and a ray cast hit along the same view ray agree within 1 cm.
- **ENG-TER-011** (MUST): No terrain block that lies wholly beyond the region's view distance is drawn.
  - Accept: In a test region with a 500 m view distance and no fog, a top-down debug capture from the camera's position shows no terrain block whose nearest point is more than 500 m away.
- **ENG-TER-012** (RETIRED): Duplicates ENG-WORLD-013, which owns the rule that a region's terrain stays loaded until the region unloads.
- **ENG-TER-013** (MUST): Beyond the far shading distance, terrain shades from the color map alone, blending to it over the last 30 m before that distance.
  - Accept: A shading-path debug view of a test terrain with a 150 m far shading distance shows layer shading only within 150 m and color-map shading only beyond 120 m.
- **ENG-TER-014** (MUST): Ground cover placement is a function of position, layer weights, and the cover distance, never of earlier frames.
  - Accept: Capturing a test patch of grass, moving the camera 500 m away and back to the same pose, and capturing again gives two images identical in the ground cover's pixels, with wind strength 0.
- **ENG-TER-015** (MUST): Ground cover grows only within the cover distance, scaled by the draw distance scale.
  - Accept: On a test terrain with a 60 m cover distance and fewer instances than the cap, a debug count of scattered instances finds none beyond 60 m at 100 % draw distance scale and none beyond 36 m at 60 %.
- **ENG-TER-016** (MUST): Ground cover has no collision.
  - Accept: Ray casts through 100 scattered grass instances on a test terrain all hit the terrain beneath them.
- **ENG-TER-017** (MUST): A query hit on the terrain names the strongest terrain layer at the weight point nearest the hit.
  - Accept: Ray casts at test patches painted fully with layers 0, 7, and 15 report those layers. On a sharp border between layers 2 and 5 at weight points, hits 0.1 cells on either side of the midpoint between two points report the layer of the nearer point.
- **ENG-TER-018** (MUST): Terrain is lit through the engine's lighting function, so local lights, shadows, interior volumes, and fog apply to it as to the standard material.
  - Accept: A point light and an interior volume placed over a test terrain each change the terrain's pixels inside their extent, and no pixel outside it, compared with a render without them.
- **ENG-TER-019** (RETIRED): Duplicates ENG-WORLD-033, which owns the rule that a failed terrain is a load failure.
- **ENG-TER-020** (MUST): A failed layer texture, color map, or ground cover mesh shows its kind's placeholder, and play goes on.
  - Accept: Loading a test region whose layer's base color texture is corrupt shows the checkerboard on that layer's ground, while the other layers show their own textures, and enters Play with the player standing on the terrain.
- **ENG-TER-021** (MUST): In development builds, an edited terrain image applies without a restart.
  - Accept: With the player standing on flat test ground, raising a 2 m mound beneath them in the heightmap of a 1,025-sample test terrain and saving the file shows the mound within 5 s, with the player standing on top, without leaving Play. Changing a layer's base color texture changes the color map's color for that layer within 5 s.
- **ENG-TER-022** (MUST): An active maximum-size terrain stays within its memory table.
  - Accept: A test terrain of 8,001 × 8,001 samples at half weight resolution, once its region is active, adds at most 355 MB of RAM to the process and at most 250 MB to render's counted VRAM, excluding layer textures and ground cover meshes.
- **ENG-TER-023** (MUST): Terrain and ground cover stay within their budget shares.
  - Accept: In the benchmark scene at High and 1080p on the reference machine, the per-phase timers show each row of the Budget table met in 99 % of frames.
- **ENG-TER-024** (MUST): A hole cell has no collision.
  - Accept: In the test terrain of ENG-TER-004, a downward ray cast through each hole cell's center hits the mesh, not the terrain.
- **ENG-TER-025** (MUST): No ground cover grows in hole cells.
  - Accept: A debug count of scattered instances over a test hole of 8 × 8 cells, painted with a grass layer, finds none inside the hole.
- **ENG-TER-026** (MUST): A kind of ground cover grows only where its layer's weight reaches the kind's minimum weight.
  - Accept: On a test patch painted with a grass layer at 0.4 and layer 1 at 0.6, with a grass kind whose minimum is 0.5, a debug count finds no instances of that kind.
- **ENG-TER-027** (MUST): Terrain receives decals.
  - Accept: A test decal over a test terrain changes the terrain's pixels inside its box and no pixel outside it.
- **ENG-TER-028** (MUST): The cooker rejects a terrain that breaks a rule of its field table or of Grid and precision, with an error naming the terrain source and, where one is at fault, the image.
  - Accept: One test terrain per rule (an 8-bit heightmap, an inverted height range, a hole mask and a weight image each one pixel too wide, five weight images, no layers, two weight images with 5 layers and a nonzero weight in layer 7's channel, five ground cover entries in a layer, a ground cover mesh of 300 triangles, a far shading distance of 40 m, and a cover distance of 250 m) each fails the cook, and each error names the source and, where one is at fault, the faulty image.
- **ENG-TER-029** (MUST): Channel k of weight image i holds the weights of layer 4 × i + k.
  - Accept: A test terrain with two weight images, painted solid in the second image's blue channel only, reports layer 6 for a ray cast hit.
- **ENG-TER-030** (MUST): A point whose weights are all zero, and every point of a terrain without weight images, is layer 0 alone.
  - Accept: A test terrain without weight images, and a test patch painted with all weights zero, each report layer 0 for ray cast hits and shade identically to a patch painted fully with layer 0.
- **ENG-TER-031** (MUST): Terrain uploads stay within their cap per frame: 64 MB in Loading and Hold, 4 MB in other states.
  - Accept: Loading a maximum-size test terrain in Hold, and hot reloading it in Play, shows in a per-frame upload log no frame above 64 MB and 4 MB of terrain uploads respectively.
- **ENG-TER-032** (MUST): At most 200,000 ground cover instances are scattered per frame, by lowering the effective cover distance for that frame.
  - Accept: A test terrain with a density that would scatter 400,000 instances within the cover distance scatters at most 200,000, as a debug count shows, every instance within 20 m of the camera that the uncapped scatter places is still present, and no instance lies beyond the frame's effective cover distance.
- **ENG-TER-033** (MUST): A loading maximum-size terrain holds at most 600 MB of RAM, and terrain holds at most 640 MB through a prefetch and crossing between two maximum-size terrains.
  - Accept: Memory tracking per asset kind (ENG-ASSET, Lifetime and memory) shows a peak of at most 600 MB while a test terrain of 8,001 × 8,001 samples loads, and at most 640 MB sampled every frame from the start of a prefetch of a second one through the end of the Hold after crossing to it.
- **ENG-TER-034** (MUST): Building the physics height field holds a worker beyond ENG-ASSET's job length only in its one constructor job.
  - Accept: A per-job log of activating a region with an 8,001 × 8,001 test terrain shows the height-expansion jobs within ENG-ASSET-026's job length, exactly one height field job longer than 5 ms, and that job running only in Loading or Hold. A hot reload of that terrain during Play shows the same jobs, then the release job, and no main-thread frame step longer than 5 ms from the swap.
  - Refs: ENG-ASSET-026, ENG-PHYS-060
- **ENG-TER-035** (MUST): The cooker bakes the color map from the layers' textures and the blended weights, as a texture sub-asset of the terrain.
  - Accept: A test terrain painted with layer 0 on its western half and layer 1 on its eastern half, whose layers' base color textures are solid red and solid blue and whose `orm` textures have roughness 0.25 and 0.75, cooks to a color map of one texel per 2 m that loads as a texture sub-asset of the terrain, whose texels more than 4 m inside each half match that half's color and roughness within 4/255.

## Open questions

None.

## References

- [Continuous Distance-Dependent Level of Detail for Rendering Heightmaps](https://github.com/fstrugar/CDLOD/blob/master/cdlod_paper_latest.pdf), Filip Strugar, 2010: the CDLOD technique.
