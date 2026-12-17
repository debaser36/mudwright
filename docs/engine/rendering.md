---
id: ENG-REN
title: Rendering
status: review
summary: The render crate: graphics API, the render API that render-extract feeds, frame structure and passes, cameras, meshes, materials, skinning, lighting with day–night and interiors, shadows, culling, sky and post-processing, texture residency and VRAM, presentation, shaders, and the GPU budget split.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ENG-LOOP, ENG-ASSET, ENG-WORLD, ENG-ENT, ENG-SIM, ADR-0001, ADR-0004, ADR-0005, ADR-0007, ADR-0016, ADR-0017, ADR-0018]
---

# Rendering

## Purpose

Specifies the render crate (layer 2, ENG-ARCH Crate layering): how the engine turns what render-extract hands it into a presented image within the GPU budget, on the baseline hardware. It settles what ENG-ARCH, ENG-PLAT, ENG-ASSET, ADR-0007, ENG-WORLD, ENG-ENT, and ENG-SIM hand to the rendering spec.

## Scope

- In: the graphics API and shader language; the render API that the world layer extracts into; frame structure and passes; cameras as render sees them; the mesh, texture, and material asset kinds, their cooked formats and placeholders; GPU skinning and the combination of worn meshes per character (ENG-ENT); the GPU side of particles, ribbons, and visual effects; drawing 2D draw lists for UI, debug overlays, and the editor; lighting, including the day–night cycle (ENG-SIM) and indoor and outdoor lighting together (ENG-WORLD); decals; vegetation wind; shadows; culling; sky, fog, and post-processing; the texture residency policy and the VRAM split (ADR-0007); GPU memory and uploads (ENG-ASSET); presentation, vsync, render scale, and the Wayland case in ENG-PLAT; shaders, the shader cache, and warm-up; graphics settings; the GPU budget split across passes (ENG-ARCH, Frame budget); rendering failures.
- Out: terrain format and drawing, and grass scattered across the ground (terrain spec); animation and poses (animation and effects spec, which hands render bone matrices); effect definitions, emitters, and particle simulation (animation and effects spec, which extracts particles into render's API); UI layout, the toolkit's draw list, and text shaping (UI spec); camera control, which is game code; how assets of entities outside an area's asset list load (ENG-WORLD, Spawning).

## Design

### Boundaries

Render depends on core, platform, assets, and the terrain crate, whose plain-data types it builds terrain's GPU data from (ENG-TER, Overview), and not on the ECS (ENG-ARCH, Crate layering). Everything it draws arrives through its API as plain data, during render-extract and submission (ENG-ARCH, Frame sequence, steps 5 and 7):

- **Skinning**: render takes the previous and current tick poses per skinned instance, blends them, builds the bone matrices, and deforms meshes on the GPU (see Render API). The animation and effects spec produces the poses. Render also combines the worn meshes of one character (ENG-ENT, Equipment).
- **Particles**: render draws particle batches and ribbon batches (ADR-0022). Effects, emitters, trails, and particle simulation belong to the animation and effects spec, which extracts particles and ribbons into render's API like any other drawable.
- **2D drawing**: render draws plain 2D draw lists over the 3D image. The UI toolkit sits in the same layer, so it can't call render; it produces its own draw list, and a higher layer converts it. Debug overlays and the editor use the same path.

### Graphics API

Render uses wgpu on its Vulkan backend, on both OSes, with shaders in WGSL (ADR-0016). wgpu types stay inside the render crate: its API takes and returns its own handles and plain data, so the world layer, the UI path, and games never name a wgpu type.

Render keeps wgpu out of its API, so that switching backend or library touches only the render crate. A game that needs its own shaders gets them through custom materials (see Materials), not through raw wgpu access.

### Render API

Render keeps a retained scene: objects that persist between frames behind render's own handles. Render-extract systems in the world layer create, update, and remove them, driven by ECS change and removal detection (ENG-CORE, Change detection and Removal detection), so an object that doesn't change costs no extraction work.

| Object | Lifetime | Holds |
| --- | --- | --- |
| Mesh instance | Retained | Mesh, material and material overrides, transform, maximum draw distance, shadow casting, hidden parts, and for skinned meshes its tick poses (see below). |
| Scenery block | Retained | All scenery of one area, created and removed in one call each: meshes, and the lights, decals, and interior volumes that ADR-0018 makes scenery items. |
| Local light | Retained | Point or spot, color, intensity in candela, range, cone, and whether it casts shadows. Lights that must change at run time, such as a torch the player snuffs, are entities with a light component (ADR-0018). |
| Decal | Retained | Oriented box (position, rotation, size), decal texture, and for run-time decals, a fade-out time. |
| Interior volume | Retained | Oriented box (position, rotation, size), ambient color and intensity, exposure bias, whether the directional light is off inside, and the ID of the place entry that lists it with its position in that list, which break ties between equal boxes (see Lighting). |
| Camera, sky, weather, color grading | Retained | The main view's camera with a **cut** flag that the game sets for a frame in which the camera jumps, such as switching to a cutscene camera, the parameters in Sky and weather and Post-processing, and whether the engine is in Edit, where reflection probes are recaptured (see Lighting). |
| Particle batch | Per frame | Particles to draw this frame, with positions, sizes, colors, and a material. |
| Ribbon batch | Per frame | Connected strips to draw this frame, such as trails, each a list of points with a width and a color per point, and a material (ADR-0022). |
| Preview view | Per frame | A camera, a light setup, and up to 32 instances it shows, each with a mesh, materials, a transform, and hidden parts, and for skinned meshes its tick poses or the instance among them that wears it. A request beyond the fourth in a frame is refused and logged as a warning; instances beyond the 32nd are dropped, the last submitted first, and a size above 512×512 is clamped to it, each with a warning. |
| 2D draw list | Per frame | Textured triangles with vertex colors, such as quads and egui's meshes (ADR-0029), clip rectangles, and the textures they use: texture assets, preview views, and 2D images that their owner creates and updates in place, such as glyph atlas pages. |
| Debug drawing | Per frame | Lines, boxes, spheres, and text in world space, for development tools. |

Each frame, render-extract sends the interpolated world transforms of the instances that moved, and an instance marked as teleported is drawn at its current transform (ENG-ARCH-021) and writes no motion vectors. A carried entity has no world presence (ENG-ENT, Inventories and carrying), so its instances are removed like any other.

Animation runs per tick (ENG-ARCH, Frame sequence), so a skinned instance's pose is known only at ticks. Render takes its previous and current **tick poses**, each a translation, rotation, and scale per bone, sent whenever a tick changes them. The skinning pass blends the two with the frame's interpolation factor (ENG-LOOP, Accumulator), interpolating rotations along the shortest arc, and then builds the bone matrices. Characters therefore move as smoothly as transforms do (ENG-ARCH-021), at any frame rate, with no animation work per frame on the CPU. A teleported instance uses its current pose only.

After each frame, render reports which mesh instances it drew in any view, the main view, a shadow map, or a preview view, so animation can skip poses nobody sees (ENG-ANIM, Update rate). A preview view's instance may name the mesh instance it shows, such as the player's character on an equipment screen, which then counts as drawn, and a worn mesh drawn counts its wearer as drawn. A frame that doesn't draw the world leaves the report of the last one that did.

The worn meshes of a character (ENG-ENT, Equipment) are mesh instances bound to the character's skeleton: they use the character's poses instead of their own, so a coat or armor deforms with the body. A worn mesh's bones are matched to the skeleton's by name. A worn mesh with a bone the skeleton lacks is reported as an error naming the mesh and the bone, and isn't drawn, so it never shows torn geometry.

A skeleton has at most 256 bones, and a vertex is influenced by at most 4 of them. The cooker keeps the 4 strongest influences of a vertex that has more, and renormalizes their weights; a skeleton with more bones fails the cook.

A mesh instance's **hidden parts** list names primitives of its mesh that aren't drawn, such as the forearms under gauntlets, so the body doesn't poke through worn meshes. Render only applies the list; which parts an equipped item hides is content: the item's `hides` field (ENG-ANIM).

Light intensities use glTF's units: candela for point and spot lights, lux for the directional light, so lights imported with `KHR_lights_punctual` need no conversion.

Render limits its per-frame inputs, and drops the excess with a warning in development builds rather than overrunning its budget:

| Input | Limit per frame | Overflow |
| --- | --- | --- |
| Particles | 65,536 | Batches submitted last are dropped. |
| Ribbon points | 8,192 | Batches submitted last are dropped (ADR-0022). |
| Skinned instances drawn in any pass | 256 | Counted over every pass, shadow maps and preview views included. The preview views' posed instances count first; the others are ranked by distance to the camera, and the farthest are drawn in their bind pose without skinning. |
| Interior volumes in view | 64 | The farthest are left out. |

Debug drawing is compiled into development builds only.

#### GPU resource lifetime and hot reload

The world layer holds the owning handles of assets and passes render plain handles (ENG-ASSET, Lifetime and memory). When an asset unloads, or an object is removed from the retained scene, such as when its area unloads, render stops drawing it at once, and frees its GPU resources only after the frames in flight that used them have finished. Nothing the GPU still reads is ever freed.

A hot-reloaded texture, mesh, or material is swapped in place (ENG-ASSET, Asset hot reload): its handle stays valid, and the next frame draws the new version. The old version's GPU resources are freed like any other, after the frames in flight. A swapped texture has lost its detail parts, so the residency policy requests them again, and the texture looks blurry for a moment. A swapped mesh keeps its instances, which draw the new mesh with their own transforms and materials; a swapped material applies to every instance that uses it.

### Frame and passes

Surfaces are shaded by clustered forward rendering with a depth-and-normal prepass (ADR-0017). The engine owns the pass sequence; games extend it only through custom materials (see Materials). Each frame, after submission in step 7 of the frame sequence (ENG-ARCH), the GPU runs:

| Order | Pass | Notes |
| --- | --- | --- |
| 1 | Uploads | Staged data for this frame: instance data, tick poses, mip levels (see Texture residency and VRAM). |
| 2 | Skinning | Compute: blends tick poses and deforms skinned meshes once per frame, for every pass that draws them. |
| 3 | Ground cover | Compute: scatters ground cover around the camera from the terrain's layer weights (ENG-TER, Ground cover). |
| 4 | Reflections | Updates the sky cubemap and captures pending reflection probes, spread over frames (see Lighting). |
| 5 | Shadows | Cascades of the directional light, then shadowed local lights (see Shadows). |
| 6 | Prepass | Opaque and alpha-masked geometry: depth, normals, and motion vectors. |
| 7 | Clusters | Compute: assigns local lights and decals to clusters (ADR-0017). |
| 8 | SSAO | From the prepass's depth and normals. |
| 9 | Opaque shading | Each material's shader, lit through the engine's lighting function. |
| 10 | Sky | Drawn where the prepass left no geometry; then distance fog and the weather's fog density blend the opaque geometry toward the sky behind it, from the prepass's depth. |
| 11 | Transparent | Transparent surfaces, particles, and ribbons, sorted back to front, each fogged in its own shader as pass 10 fogs opaque geometry. |
| 12 | Volumetric fog | When enabled (see Post-processing). |
| 13 | Post-processing | Anti-aliasing resolve, bloom, tone mapping, color grading, at render scale, then upscaled to the output size. |
| 14 | 2D | Draw lists for UI, debug overlays, and the editor, at the output size. |
| 15 | Present | |

Skinning runs as a compute pass into a vertex buffer, rather than in every vertex shader that draws a skinned mesh, because a skinned mesh is drawn in the prepass, the shading pass, and several shadow maps per frame. The skinned positions of the previous frame are kept for motion vectors.

### Cameras and views

The camera is an entity whose components the game controls (ENG-ARCH, Kept-possible checklist). Render-extract hands render the camera's interpolated transform and its projection: vertical field of view, near and far planes. Render has no notion of a player, so a free camera, a third-person camera, a cutscene camera, and the editor camera are the same to it.

Each frame has one **main view**, drawn with every pass, and up to 4 **preview views**: small offscreen views of a few objects, such as an item turning in the inventory or the character on an equipment screen. A preview view renders into a texture that 2D draw lists show like any image. It has its own simple light setup instead of the world's lights, no shadows from the world, and tone mapping as its only post effect. Mirrors, picture-in-picture views of the world, and split screen are out of scope.

There are at most 4 preview views, at up to 512×512 each; a preview view is drawn only in frames in which a 2D draw list shows it. A first-person camera stays possible: a later version can add a draw layer with its own projection for first-person weapon models, drawn after opaque shading, without changing the pass sequence's other entries.

### Materials

Shading is physically based and uses glTF 2.0's metallic-roughness material model, the model of the primary 3D format (ENG-GOAL, Other capabilities). Assets authored for that model, including those in common asset packs, look as authored without being tuned for the engine. Lighting is computed in high dynamic range and tone-mapped to the display at the end of the frame.

Materials cover the glTF core material only (base color, metallic-roughness, normal, occlusion, emissive textures and factors; opaque, alpha-masked, and blended modes). Extensions such as clearcoat or transmission are added only when a need comes up.

A game can register **custom materials**: material shaders in WGSL, such as water, a magic shield, or a stylized NPC. A custom material plugs into the engine's passes through a fixed interface: it receives the vertex attributes and its own parameters, writes depth, normals, and motion vectors in the prepass, and computes its color by calling the engine's lighting function, so local lights, shadows, interior volumes, and fog apply to it as to the standard material. The pass sequence stays the engine's, so the GPU budget and graphics settings stay under engine control.

Custom materials are registered at startup like other registries (ENG-ARCH, Threading) and hot-reload in development builds. Mods can't add custom materials, since mods add data and assets only (ENG-GOAL, Mods).

Meshes flagged as **vegetation** sway in the wind: their vertex shader bends them by a global wind direction and strength, which is a weather parameter (see Sky and weather), weighted per vertex so trunks stay still and leaves move most. Foliage uses alpha-masked materials. Dense grass scattered across the ground belongs to the terrain spec, which owns the ground.

A mesh is flagged by its import setting `vegetation` (ENG-ASSET, Import settings), so one import rule can flag a whole asset pack. The sway weight comes from the red channel of the source's vertex colors, or, for a primitive without vertex colors, from its height above the mesh's origin as a share of the mesh's height. Sway is computed in the vertex shader of every pass that draws the mesh, including the prepass and shadows, so shadows sway with the leaves, and it writes motion vectors.

### Lighting

All lighting is computed at run time; nothing is baked by the cooker. That keeps the day–night cycle continuous, lets hot reload and edit mode show correct light at once, and keeps the cooker simple. Light comes from these sources:

| Source | Description |
| --- | --- |
| Directional light | The sun by day and the moon by night, along the paths in Sky and weather. Casts shadows (see Shadows). |
| Sky ambient | Diffuse indirect light from the sky, following the time of day. |
| Sky reflections | Specular indirect light: a cubemap rendered from the procedural sky, which glossy and metallic surfaces reflect outdoors. |
| Interior ambient | The diffuse ambient light of an interior volume, replacing sky ambient inside it. |
| Interior reflections | The volume's **reflection probe**, replacing sky reflections inside it. |
| Local lights | Point and spot lights, such as torches, fires, and spells. |

The sky cubemap is re-rendered continuously, one face per frame, so it is never more than 6 frames behind the sky. A reflection probe is a cubemap that render captures from the center of an interior volume when its area loads, with the local lights whose range reaches the volume's box and its own ambient, and recaptures in edit mode when anything in the volume changes: the volume itself, or a mesh instance or local light that its capture draws or that newly reaches its box, is added, changed, or removed. Captures are spread over frames, one face per frame, and a volume uses the sky's reflections dimmed by its ambient until its probe is complete: each color channel is scaled by the volume's ambient as a share of sky ambient's, at most 1, and is 0 where sky ambient is 0. Probes don't change with later light changes, such as a snuffed torch, until the area loads again.

The sky cubemap and probes are 128×128 texels per face and prefiltered for roughness; a probe draws the mesh instances whose bounds touch the volume's box, without decals, particles, or skinned meshes, and is black where it shows none of them; one probe is captured at a time, and further captures wait in a queue. Up to 42 probes exist at once, as many as the texture array layers of render's minimum GPU limits hold; a volume beyond them keeps the fallback until another volume is removed.

Interiors and dungeons sit in place in the region (ENG-WORLD, Interiors), so sky ambient would leak into rooms and caves that the sky can't reach. An **interior volume** stops that: a box that authors place, inside which sky ambient and sky reflections fade out and the volume's own ambient and reflection probe apply instead. Walls and ceilings block the directional light through shadows.

Interior volumes are scenery items (ADR-0018), and edit mode draws them as boxes. A volume can also switch the directional light off inside it, for dungeons deeper than the shadow cascades reach. Volumes are assigned to clusters like lights, so the shading of a surface finds the volumes that contain it. A volume's ambient light is its color times its intensity, an irradiance in lux like sky ambient's.

Each effect of a volume applies at its own point:

| Effect | Evaluated at |
| --- | --- |
| Ambient, reflections, directional light off, dryness (see Sky and weather) | The shaded surface point |
| Exposure bias (see Exposure) | The camera |

Within a margin of 1 m inside its edge, a volume's values fade toward the values outside it, so walking through a door changes the light smoothly. Where volumes overlap, the one with the smaller box volume wins, whether or not one contains the other, and inside its margin it fades toward the other volume's values instead of the sky's. Of two equal volumes, the one whose place entry ID sorts first by code point wins, and within one entry, the one listed first.

Local lights have no per-object limit: every surface receives every light whose range reaches it, up to the cluster limit below. A light is **in view** when the sphere of its range intersects the main view's frustum, whether or not the light itself is on screen. A compute pass assigns lights in view to **clusters**, the cells of a 3D grid that divides the view, each frame (ADR-0017). Up to 256 local lights in view are supported, enough for a village at night with a torch on every house, and a cluster holds up to 64 of them. Both limits rank lights by their **reach** at a point: intensity in candela divided by the squared distance to that point in meters, with the distance taken as at least 0.5 m.

- **More than 256 in view**: the lights with the lowest reach at the camera are left out, and development builds log a warning once per area that causes it.
- **More than 64 in one cluster**: the cluster keeps the 64 with the highest reach at its center, and development builds count the overflow in render's statistics.

A light without shadows shines through walls: a torch in one room lights the next room within its range. Authors prevent that by keeping ranges inside the room, or by marking the torch as shadow-casting, which only helps while it is among the nearest shadowed lights (see Shadows).

The cluster grid has 16 × 9 tiles on screen and 24 depth slices, with at most 64 lights per cluster. The slices divide the depth from the near to the far plane exponentially. A cluster's center, where the cluster limits measure reach and distance, is the point on its tile's central ray halfway between its slice's two depths. Statistics count a cluster's overflow once the GPU has finished its frame, so they lag the frame by up to the frames in flight.

### Decals

A **decal** is a box that projects a texture onto the surfaces it intersects, such as a blood splatter, a scorch mark, a footprint, or a poster on a wall. Decals are assigned to the same clusters as local lights, and the shading pass applies them before lighting, so a decal changes a surface's base color, normal, and roughness and is then lit like the surface. They need no pass of their own, and custom materials receive them through the engine's lighting function.

Authors place decals as scenery items (ADR-0018), and games spawn them at run time, for example where a hit lands. Run-time decals are transient: their opacity falls linearly to zero over a time the game sets, counted in simulated time so that a paused game's decals hold, then they are removed, and they are not saved. Up to 512 decals are supported in view. When more are in view, the run-time decals spawned earliest are removed first, then placed decals farthest from the camera are left out, and development builds log a warning. A cluster applies at most 16 decals and 4 interior volumes; beyond that, it keeps those whose centers are nearest the cluster's center, and development builds count the overflow in render's statistics, as for lights.

Decal textures share one atlas. A material can opt out of receiving decals, as skin and particles do.

### Shadows

The directional light casts shadows through cascaded shadow maps: several shadow maps, each covering a farther slice of the view at a coarser resolution, so near shadows are sharp and far ones still exist. Local lights cast shadows only when their author marks them, and of the marked lights in view, the N nearest to the camera cast shadows, where N is the shadowed local lights setting (4 at High; see Graphics settings); the rest light without shadows. A torch-lit dungeon therefore gets shadows from its nearest torches, and the GPU cost stays bounded. A light that casts shadows keeps them until another marked light is at least 10 % nearer to the camera than it, so two torches at similar distances don't swap their shadows back and forth.

Shadow maps are drawn from each light's point of view, so a caster outside the main view, such as a tree behind the camera, still casts into it when it lies inside a cascade or a shadowed light's range. Each shadow map culls against its own volume, not the main view's frustum. Shadow passes respect an object's maximum draw distance, scaled by the draw distance setting: an object stops casting when it stops being drawn.

At High, shadows use 4 cascades of 2048×2048 texels covering 150 m from the camera, with split distances that grow logarithmically, and shadowed local lights use 512×512 texels per cube face for point lights and 1024×1024 for spot lights. The number of cascades and shadowed lights are graphics settings, and these are the High values the budgets are measured at.

### Anti-aliasing

The player chooses the anti-aliasing mode in the graphics settings:

| Mode | How it works | Trade-off |
| --- | --- | --- |
| Off | | |
| SMAA | A filter that finds and smooths edges in the final image. | Cheapest; thin geometry still shimmers in motion. |
| TAA | Blends each frame with a reprojected history of earlier frames, with a sub-pixel jitter per frame. | Smooths all aliasing; can blur and ghost. |
| MSAA 2x, 4x (optional) | Hardware multisampling of geometry edges; alpha-masked surfaces use alpha-to-coverage. | Sharp and stable; doesn't smooth aliasing inside surfaces, such as shiny highlights. |

Off, SMAA, and TAA are required. MSAA is optional (ENG-REN-064): it may be built once the required modes work, and the pass design below keeps room for it. It is optional because it triples the pipelines that draw into the 3D image and needs its own resolve path, against simplicity's first rank (ENG-GOAL, Quality attributes), while TAA is the default anyway.

TAA is the default, so the GPU budget is measured with it. A world of foliage, fences, and shiny highlights needs aliasing smoothed inside surfaces too, and TAA costs less than MSAA with forward shading. Every player sees its ghosting, so tuning it is part of meeting this spec.

TAA needs **motion vectors**: the screen-space movement of every pixel since the previous frame. Every opaque and alpha-masked surface writes them in the prepass, including skinned meshes, vegetation, and custom materials. Transparent surfaces and particles can't, because they blend over what lies behind them; they write a **reactive mask** instead, which lowers the weight of the history where they are and, in the next frame, where they were, so a moving particle leaves no trail. Camera cuts and entities marked as teleported (ENG-ARCH, Main loop and timing) write no motion vectors and reset the history where they were and where they are, so a teleport leaves no ghost.

TAA's history is discarded for the whole image, and the next frame starts fresh, when the camera's cut flag is set, after a frame that render skipped (see Presentation), when the 3D image changes size, through a resize or a render scale change, and when the anti-aliasing mode changes.

If MSAA is built, the prepass and the opaque and transparent passes render multisampled, and the multisampled color is resolved before post-processing. The prepass's depth and normals are resolved to one sample per pixel, by taking the nearest sample's depth and its normal, for SSAO and the clusters. Every pipeline that draws into the 3D image exists once per sample count (1, 2, and 4), which triples those pipelines at Boot (see Shaders and pipelines).

### Post-processing

| Effect | Notes |
| --- | --- |
| Tone mapping | Maps the HDR image to the display. Always on. |
| Distance fog | Hides the region's view distance edge (ENG-WORLD, Beyond the loaded areas). Always on. |
| Bloom | Glow around bright sources such as fires and spells. Setting. |
| SSAO | Darkens creases and contact areas, which dynamic ambient light can't. Setting. |
| Color grading | A lookup table that sets the image's mood. Always on; the game chooses the table, and the engine's neutral table changes nothing. |
| Volumetric fog (optional) | Fog that local lights and the directional light scatter in, giving light shafts. May be built later (ENG-REN-065). If built, it is a setting, off in every preset, because its expected cost of 2–3 ms on the reference machine, to be measured when it is built, leaves the GPU budget no room at High. |

Color grading isn't a player setting, since it is part of how a game looks, not of how much the machine can do.

Games choose the color grading table through render's API, for example per region, per time of day, or for a poisoned state, and blend between two tables.

A color grading table is a texture of 1024×32 texels: 32 slices of 32×32 texels side by side. The texel in column r and row g of slice b holds the graded color of the color (r, g, b) / 31, both sRGB-encoded. A table cooks with the `ui` usage (see Asset kinds), since block compression would band its colors. A table in use wants its finest mip level in every frame (see Texture residency and VRAM), since it covers the whole image, and until that arrives it grades with the finest level loaded, whose slices are smaller. A table not loaded yet grades as the neutral table, and so does a texture of another size or usage, with a warning.

### Exposure

Exposure adapts automatically, like an eye: render measures the average brightness of the image and moves exposure toward a target over a second or two, within a clamped range. Walking from noon into a cellar, the image goes dark and then becomes readable. An **exposure bias** is an offset in stops added to the exposure that adaptation aims for. An interior volume carries one, which fades with the volume's ambient at its edge (see Lighting), so a dungeon can stay darker than full adaptation would make it. A game can add its own through render's API; the two biases add up.

The brightness is measured with a luminance histogram in a compute pass, ignoring the darkest and brightest 5 % of pixels. Adapting to brighter takes about 1 s and to darker about 3 s, as eyes do. The range spans about 10 stops, enough for noon to a single torch.

### Sky and weather

The sky is procedural: an atmospheric-scattering model computes its color from the directional light's angle, with a sun and a moon disc, stars at night, and a cloud layer from scrolling textures. Sky ambient and sky reflections (see Lighting) come from the same model, so the light on the ground always matches the sky.

The sun's and moon's paths come from the clock (ENG-SIM, In-game clock) and the region's **sky parameters**:

| Parameter | Effect | Engine default |
| --- | --- | --- |
| Sunrise and sunset | Clock times at which the sun crosses the horizon. | 6:00 and 18:00 of a 24-hour day |
| Sun elevation | The sun's highest angle above the horizon, reached halfway between sunrise and sunset. | 60° |
| Sun azimuth | The compass direction of sunrise, in the region's coordinates; the sun sets opposite it. | East |
| Sun side | The side of the sky the sun's arc leans toward: left or right of the line from sunrise to sunset, seen from above with sunrise at the bottom. | Left (south, with the defaults) |
| Moon cycle | Days from one full moon to the next, counted on the clock's day counter. | 28 |
| Cloud and star textures | Assets for the cloud layer and the night sky. | Textures built into the engine |

The cloud texture repeats across the cloud layer, and its red channel holds the clouds' density, which the cloud cover turns into cloud from the densest parts down. The stars turn once a day about the axis of the sun's path, the way the sun moves; the star texture maps them by the angle around that axis across and the angle from it down, and each texel is a star of its color.

Compass directions in a region's coordinates put north at −Z and east at +X, with +Y up. The sun's path is a great circle through its sunrise and sunset directions, tilted toward the sun side so that its highest point has the sun elevation. Sunrise and sunset lie opposite each other on it, so the circle has a day half above the horizon and a night half below. Between sunrise and sunset, the sun moves along the day half at constant angular speed; for the rest of the day, along the night half, also at constant speed, which differs from the day half's when day and night have different lengths.

The moon is where the sun was half a day earlier, on the same circle. With day and night of equal length, the moon rises at sunset and sets at sunrise. With unequal lengths, its crossings are shifted by half a day from the sun's: in a region with long days, the moon is up for part of the day and down for part of the night. This is intended, since real moons don't follow the sun either. The moon's phase follows the clock continuously, as the day counter plus the fraction of the day, divided by the moon cycle: full at the start of day 0 and every moon cycle after, new halfway between, so it never jumps at midnight.

The directional light is the sun while the sun is above the horizon, otherwise the moon while the moon is above it, with its intensity scaled by its phase, and otherwise there is none and only the sky lights the world. It fades between these over the half hour of clock time around each crossing: out over the quarter hour before each change of body, and in over the quarter hour after it. There is one sun and one moon.

For games whose day has other than 24 clock hours, the times above are expressed as fractions of a day.

Render has no weather system. It exposes the parameters a weather system needs: cloud cover, fog density, sky haze, wind direction and strength, a **wetness** factor that darkens surfaces and makes them glossier, and the color grading table. Rain and snow are particle effects (animation and effects spec). A system that changes the weather over time belongs to the game, or to a later engine feature.

The region entry holds the sky parameters and defaults for the weather parameters (ADR-0018), which the world layer passes to render; a game changes them at run time. Surfaces inside an interior volume stay dry whatever the wetness, fading at the volume's edge like its ambient.

### Culling and level of detail

The main view's passes draw only what intersects the view frustum, tested on the CPU per object and per scenery cluster. Each object also has a maximum draw distance, beyond which it isn't drawn in any pass. Shadow maps cull against their own volumes (see Shadows). There is no occlusion culling: the depth prepass keeps hidden pixels cheap, and hidden vertices are paid for. If the benchmark scene misses its GPU budget because of hidden geometry, such as dungeons below a village, occlusion culling is added then; nothing in the pass sequence rules it out.

A scenery item can override its maximum draw distance (ADR-0018).

When an area loads, the world layer splits its scenery block into spatial clusters of up to 64 objects, which are the unit of culling and batching; a cluster is drawn if any of its objects is, and culled per object inside. The default maximum draw distance is 150 times the object's bounding radius, the radius of the sphere around its mesh's bounds, at least 30 m, and never beyond the region's view distance, so a 1 m crate, with a radius of about 0.87 m, disappears at about 130 m and a house never does.

Meshes have discrete **levels of detail**: simpler versions for greater distances. The cooker generates them for every mesh that has none of its own, using meshoptimizer's simplifier through a pure-Rust port of it, so it builds no native code. A glTF file that contains its own levels of detail uses those instead: nodes named `<name>_LOD1`, `<name>_LOD2`, and so on, in any case, beside a node named `<name>` or `<name>_LOD0` under the same parent. Their primitives, in order, become the coarser levels of that node's primitives, and the nodes themselves are dropped; a missing level number fails the cook. Render picks a level by the object's size on screen.

Generated levels keep 50 %, 25 %, and 12.5 % of the triangles, and skinned meshes get them too. A mesh of fewer than 500 triangles gets no generated levels, and generation stops at a level that would have fewer than 100, or at one that the simplifier can't bring below 55 % of the previous level's triangles, with a warning. Levels switch without a crossfade when the object's bounding sphere covers less than 25 %, 12 %, and 6 % of the screen height; switching back to a finer level needs 10 % more, so an object at a threshold doesn't flicker between levels. Because the cooker runs in release builds for mods (ENG-GOAL, Mods), the simplifier ships in release builds.

### Texture residency and VRAM

Textures stream their mip levels (ADR-0007). The **residency policy** decides which levels each texture should have loaded:

- **Base part**: a texture's base part holds every mip level of 128×128 texels and smaller. A texture is always drawable with its base part alone.
- **Wanted level**: each frame, a share of the visible objects estimates, for each texture they use, the finest mip level that would be visible: from the object's distance, the camera's field of view, the resolution of the 3D image at the render scale, and the mesh's texel density, which the cooker stores per mesh. Below 100 % render scale, the estimate is one level finer per halving of the scale, so the upscaler has detail to work with. A texture's wanted level is the finest any object wants. Objects in preview views count too. A texture that no visible object has wanted for 2 s wants its base part only.
- **Requests**: textures whose wanted level, after any over-budget coarsening below, is finer than their loaded level are requested as detail parts from the assets crate (ENG-ASSET, Asset parts), the nearest objects first. Render never requests a level that doesn't fit in the pool.
- **Release**: levels finer than the wanted level stay loaded while the texture pool has room. When it is full, levels are released from the textures that went longest without wanting them. A level stays loaded for at least 5 s after it arrives, so a camera that hovers at a distance threshold doesn't load and release the same level over and over.
- **Over budget**: if the wanted levels don't fit in the texture pool, render sorts the textures by the distance of their nearest visible user, farthest first, and coarsens them in rounds. A round goes down the list and coarsens each texture by one level, stopping as soon as the wanted levels fit. A small deficit therefore costs only the farthest textures one level; a deficit larger than one round can cover reaches the nearest textures too, but never by more levels than the farthest. A texture never goes below its base part. Image quality drops; memory never exceeds the pool. Coarsening is undone only once the pool has room for the finer level plus 5 % of the pool, so textures don't refine and coarsen in turn at the limit.

Render counts the memory of every GPU resource it creates, since wgpu reports no VRAM use (ADR-0016). The **VRAM budget** is what render may count. It is the process's VRAM limit minus a **reserve** for memory that render can't count: the swapchain images, the driver's and wgpu's internal allocations, and the pipeline cache. On the reference machine, the limit is ENG-GOAL's 3.5 GB. The **texture pool** is the VRAM budget minus everything else render has counted: render targets, meshes, buffers, and the base parts of all textures, which can't be released while their texture is loaded. A texture whose loaded levels change gets a new GPU copy, and render counts the old copy until the frames in flight that use it have finished (see GPU resource lifetime and hot reload). So the pool also leaves out room for the largest texture's full copy, and render puts a texture's new copy on the GPU only once its old copy fits in that room beside the old copies still counted, and, if the texture gains levels, once they fit in the pool beside the levels the GPU holds. Until then, the texture draws its old copy.

If the base parts alone don't fit, the texture pool is empty: every texture shows its base part, and render logs a warning once. Render doesn't refuse to load base parts, so memory can then exceed the budget; whether the GPU can hold it is handled under Failures.

A failed GPU allocation for a texture detail part is treated like an over-budget pool, not as a failure (ADR-0007): the VRAM budget is lowered to the memory counted at that moment, for the rest of the run, and render logs a warning. Another desktop application holding VRAM therefore lowers texture quality instead of ending the game, wherever the driver reports the shortage as a failed allocation.

On Windows, the driver may move memory to system RAM instead of failing an allocation. Render's own count then still keeps it within its budget, but VRAM held by other applications only shows as lower performance, not lower texture quality.

The VRAM budget is the texture quality setting's cap, where it sets one, or else the VRAM limit minus the reserve, whichever is lower. On the reference machine the limit is 3.5 GB; on other cards, it is the card's dedicated memory minus 512 MB for other applications, and the reserve is subtracted from that too. Assumption: a reserve of 300 MB covers what render can't count, so the VRAM budget is 3.2 GB on the reference machine; ENG-REN-018's run confirms it. Objects estimate wanted levels over 4 frames in rotation, so a newly visible object's wanted level is known within 4 frames. Evaluation happens on the main thread, with its own per-phase timer and budget (see GPU budget).

### Asset kinds

Render registers three asset kinds with the assets crate (ENG-ASSET, Asset kinds) and defines their cooked formats and placeholders:

| Kind | Cooked form | Placeholder |
| --- | --- | --- |
| Texture | Block-compressed mip chain; the base part holds the levels of 128×128 texels and smaller, each finer level is a detail part (see Texture residency and VRAM). | A magenta and black checkerboard. |
| Mesh | Vertex and index data per level of detail, with a vegetation mesh's sway weights, bounds, texel density, the lights the source defines (`KHR_lights_punctual`, ADR-0018), and, for skinned meshes, bone weights and the skeleton's bind pose. | A 0.5 m checkered cube. |
| Material | Material type (standard or a custom material), parameters, and texture references. | The standard material with the checkerboard texture. |

A glTF or GLB file cooks to one mesh, its file-level asset: the nodes of its default scene with their transforms, the triangle primitives of their meshes, its `KHR_lights_punctual` point and spot lights, and the skin its meshes use. A file whose meshes use more than one skin fails the cook. A primitive's name, which hidden parts use, is its glTF mesh's name, with `_<n>` added for the n-th primitive after the first. Primitives that aren't triangle lists, and directional lights, are left out with a warning. The default scene lists only nodes without a parent, each once, as glTF requires; a file that breaks this fails. Collision nodes, marked by name prefix, are left out with their children (ENG-PHYS, Collision shapes). A light without a range gets the distance at which its reach falls to 0.1, and an imported light casts no shadows; a light that must is placed as a scenery item (ADR-0018).

Each material of a glTF file cooks to a material sub-asset of the file, named by the material's name, or `material_<n>` for the material at index n when it has none. Each primitive names the material it uses, and the mesh depends on those materials; a primitive without one uses glTF's default material. A material's external textures are PNG files referred to by logical path, which cook with their own import settings, so a normal map or a metallic-roughness texture needs its `usage` set by an import rule. An embedded PNG becomes a texture sub-asset, named by its image's name or `image_<n>`, and cooks with the usage of the first slot that uses it. A texture whose image isn't a PNG leaves its slot empty, and one that uses a texture coordinate set other than the first is sampled with the first, each with a warning.

Color textures use BC7, normal maps BC5, and single-channel textures BC4; UI textures may stay uncompressed. Textures cook from PNG files. Their import setting `usage` picks the format: `color`, the default, for BC7 in sRGB; `normal` for BC5, whose third component is rebuilt when sampled; `mask` for BC4 of the red channel; `data` for BC7 in linear, for channels packed into one texture such as glTF's metallic-roughness texture; and `ui` for uncompressed sRGB. The setting `max_size`, 8192 texels by default and at most that, caps the largest side: a larger source is halved until it fits. A source image may be at most 16,384 texels on each side; a larger one fails before it is decoded (ENG-MOD, Untrusted mod content). A compressed texture whose sides aren't multiples of 4 is resampled up to the next multiples, with a warning, since block compression needs whole blocks. Mip levels of color average in linear light, and those of normal maps renormalize. Detail part 1 holds the level just finer than the base part, part 2 the next finer, and so on. Meshes are imported from glTF 2.0 (ENG-GOAL, Other capabilities). If the texture compressor is a native library, it gets its own wrapper crate (ENG-ARCH, Crate layering); the choice is left to implementation.

One cook job cooks a glTF file's mesh, materials, embedded images, collision, and clips, so the file has limits that keep the job within the cook budget (ENG-MOD, Budget), and a file over one fails the cook with an error naming the limit:

| Limit | At most |
| --- | --- |
| JSON | 64 MiB |
| Buffers together, external ones included | 256 MiB |
| Nodes, and primitives placed by them | 16,384 each |
| Triangles placed by its nodes, and vertices | 1,048,576 each |
| Numbers read from its accessors, per asset kind | 134,217,728 |
| Embedded images together | 134,217,728 texels, as 8 images of 4096×4096, and 256 MiB |

What the nodes place counts with levels of detail and collision meshes, and a mesh that several nodes share counts once for each. An external image is a source file of its own and doesn't count.

### Shaders and pipelines

Every pipeline (a compiled shader plus its fixed GPU state) that the engine's passes and the game's custom materials can need is created at Boot. The set is finite because the pass sequence and the material types are fixed after startup, so play never waits on a pipeline. It grows with every material type, alpha mode, and, if MSAA is built, sample count, which is why the pipeline cache matters; if creating them on one thread misses ENG-REN-031, Boot creates them in parallel on worker threads. Render counts the pipelines it creates and times their creation, shader compilation included; the time at the end of Boot is Boot's pipeline creation time. The pipeline cache is stored in the cache directory (ADR-0016), so Boot after the first launch reads compiled pipelines instead of compiling them.

In development builds, a changed engine shader or custom material shader is recompiled and its pipelines recreated while running. A shader that fails to compile keeps its previous version and reports an error naming the file, line, and column (ENG-GOAL, Tooling goals). In release builds, shaders are compiled into the executable, and one that fails to compile is a bug.

The pipeline cache is keyed by the GPU, driver version, and build (the engine's version and build profile), and a cache that doesn't match or fails to load is discarded and rebuilt. Render writes it once Boot has created every pipeline.

### Presentation

The 3D image is drawn at the window's size in physical pixels (ENG-PLAT, Window and display) times the **render scale**, a setting from 50 % to 100 %, with each dimension rounded down to a whole pixel. Below 100 %, it is upscaled to the output size with a sharpening spatial upscaler before the 2D pass, so UI and text always stay at full resolution. Preview views ignore the render scale.

Vsync is a graphics setting, independent of the frame cap (ENG-PLAT, Timing). With vsync on, render presents at most one frame per display refresh and never tears. With it off, frames present at once and may tear. The `--vsync on|off` command-line option sets vsync for one run without changing the setting, in every build, like `--frame-cap` (ENG-PLAT, Timing); budget runs use it to turn vsync off. Up to two frames are in flight (ENG-ARCH, Frame budget); time spent waiting for a free frame or a surface image counts as waiting for the GPU (ENG-CORE, Per-phase timers).

**Present thread**: render draws each frame, 2D pass included, into one of two **output textures** at the output size, never directly into a surface image. The main thread then hands the finished texture to render's present thread (ENG-ARCH, Threading), which acquires a surface image, copies the texture into it, and presents it. wgpu's surface acquire waits up to a fixed 1 s that the caller can't shorten (ADR-0016), so the wait happens on the present thread, never on the main thread.

Before drawing a frame, the main thread waits until the present thread has taken the previous frame. That wait is what paces frames to the display with vsync on, as an acquire would. It counts as waiting for presentation (ENG-CORE, Per-phase timers), and it lasts at most until a deadline 50 ms after the frame started, like the frame cap's target end time (ENG-PLAT, Timing). Past the deadline, render skips drawing that frame and the frame sequence goes on; the previous frame stays queued and is replaced by the next drawn one.

While the window is hidden, render draws nothing (ENG-PLAT-007). On a Wayland compositor that reports neither minimizing nor occlusion, presentation can stall instead (ENG-PLAT, OS events): the present thread stays blocked in its acquire, and the main thread meets the deadline every frame. A stalled window therefore runs frames of about 50 ms, the same rate as the hidden frame cap, and the simulation keeps real-time speed, since a 50 ms frame runs 3 ticks, below ENG-ARCH's limit of 4.

The copy is a full-screen pass, since the surface's format can differ from the output texture's, and takes about 0.1 ms of GPU time at 1080p, counted in the 2D row of the GPU budget. The two output textures are counted in render's VRAM. A surface that the present thread finds outdated is reported to the main thread and reconfigured as below.

A skipped frame records and submits no GPU work for the 3D image or the 2D pass. Everything else continues: changes to the retained scene are applied, deferred frees whose frames have finished are carried out, the residency policy keeps requesting and releasing levels, and uploads wait for the next frame that draws. The next drawn frame discards TAA's history (see Anti-aliasing).

**Save thumbnails**: a save's listing holds a thumbnail (ENG-SAVE, Save files and slots). When a save is serialized, the world layer asks render for a thumbnail of that frame. Render copies the finished 3D image, after post-processing and before the 2D pass, so screens and menus never appear in it. It crops the copy to its centered 16:9 part, downscales it on the GPU, and reads it back without waiting, and the save's write job attaches the image when the readback completes, usually one or two frames later. A frame that draws no 3D image, because the window is hidden or the world is being unloaded, gives the save no thumbnail.

The thumbnail is 320 × 180 pixels, encoded as PNG by the write job. A readback not complete within 100 ms is dropped, and the save is written without a thumbnail.

The upscaler is a WGSL port of AMD FSR 1 (MIT license). Vsync on uses the FIFO present mode; vsync off uses immediate presentation where the driver offers it, and mailbox otherwise. Output is standard dynamic range (SDR); HDR displays are out of scope. The present thread configures the surface to each frame's output size and present mode, so a surface that becomes outdated, after a resize or a change of the display's scale factor, and a vsync change are both handled before the next acquire. Configuring waits for the GPU to go idle, which Vulkan requires to be synchronized with every submission, so the main thread's next submission waits for a reconfigure in progress.

### Graphics settings

The player picks a preset (Low, Medium, or High) or changes single settings, which makes the preset Custom. High is the default, and it is the setting the budgets are measured at on the reference machine (ENG-GOAL, Performance budgets). There is no hardware detection: a player below the baseline lowers the preset.

| Setting | Low | Medium | High (default) |
| --- | --- | --- | --- |
| Render scale | 67 % | 83 % | 100 % |
| Anti-aliasing | SMAA | TAA | TAA |
| Volumetric fog, if built | Off | Off | Off |
| Shadow cascades | 2 | 3 | 4 |
| Shadowed local lights | 0 | 2 | 4 |
| SSAO | Off | On | On |
| Bloom | On | On | On |
| Texture quality (VRAM budget) | 1.5 GB | 2.5 GB | Full (see Texture residency and VRAM) |
| Draw distance scale | 60 % | 80 % | 100 % |

Vsync and the frame cap (ENG-PLAT, Timing) are not part of the presets. Every setting takes effect without a restart. The view distance is the region's (ENG-WORLD, Beyond the loaded areas) and isn't a setting, since raising it would show unloaded areas; the draw distance scale shortens only objects' maximum draw distances.

Low and Medium are checked informally on weaker hardware; only High has budgets.

### GPU budget

ENG-ARCH gives rendering 13.5 ms of GPU time per frame, plus a 3.1 ms reserve, and 4.0 ms of main-thread time for render extraction and submission (ENG-ARCH, Frame budget). Per-pass GPU time is measured with timestamp queries (ADR-0016) and shown by the per-phase timers: render registers a detail timer (ENG-CORE, Per-phase timers) for each row of both tables below. Render doesn't wait for timestamps, so a frame's GPU times are those of the newest frame read back, usually two frames earlier; on a GPU without timestamp queries they stay zero.

| Pass | GPU budget at High, 1080p |
| --- | --- |
| Uploads and skinning | 0.5 ms |
| Shadows | 2.5 ms |
| Prepass | 1.0 ms |
| Clusters | 0.2 ms |
| SSAO | 0.8 ms |
| Opaque shading | 4.5 ms |
| Sky | 0.2 ms |
| Transparent, particles, and ribbons | 1.7 ms |
| Post-processing, including TAA and exposure | 1.2 ms |
| Reflections | 0.3 ms |
| 2D | 0.3 ms |
| Preview views | 0.3 ms |
| **Total** | **13.5 ms** |

Terrain is drawn within the shadow, prepass, and opaque shading budgets, and ground cover's scatter pass counts against opaque shading; ENG-TER (Budget) sets their shares.

| Main-thread work | Budget per frame |
| --- | --- |
| Render-extract | 1.2 ms |
| Wanted mip levels | 0.3 ms |
| Culling, sorting, and recording GPU commands | 2.5 ms |
| **Total** | **4.0 ms** |

The numbers in both tables are tuned once the benchmark scene runs, and changing them changes only these tables.

### Failures

| Failure | Handling |
| --- | --- |
| No Vulkan device with render's minimum features | Fatal environment error (ENG-ARCH, Error handling and panics; ADR-0016). |
| An asset that fails to load | Its kind's placeholder (ENG-ASSET, Failure handling). |
| A GPU allocation for a texture detail part fails | The VRAM budget is lowered (see Texture residency and VRAM). Not a failure. |
| The present thread's acquire times out after its 1 s | The frame isn't presented, and the next acquire tries again, as for a compositor that withholds images. |
| The surface is lost | Render configures the surface again once; if it is lost again, the device-lost row applies. |
| Device lost, or any other GPU allocation fails, including an out-of-memory error from acquire | Render stops drawing. In Play, and in Paused entered from Play, an autosave of the current state is written. In every other state, including Loading and Hold, where ENG-LOOP (Save point) would hold a save back until surroundings load that may never load, no save is written and the last save stands. The engine then requests Exit with a fatal error (ENG-LOOP, Exit), which shows a message naming the problem and exits with a non-zero code, without a crash report. |

The world is intact when the GPU fails, since the failure isn't a bug in engine code, so saving it is safe, unlike after a panic (ENG-ARCH, Error handling and panics).

The message uses SDL's native message box (ENG-PLAT), since render can't draw. The facade requests the autosave and then Exit, which waits for the write (ENG-LOOP, Exit).

## Requirements

- **ENG-REN-001** (MUST): Materials follow glTF 2.0's metallic-roughness model, including its alpha modes.
  - Accept: In an image test, renders of the Khronos glTF sample models MetalRoughSpheres and AlphaBlendModeTest match reference images made with the Khronos sample viewer within a mean absolute error of 3 % per pixel. Both renders use one directional light of the same direction and intensity, the same prefiltered environment cubemap as the only reflection and ambient source, no shadows or SSAO, and the same tone mapper.
- **ENG-REN-002** (MUST): Every surface receives every local light in view whose range reaches it, up to 256 lights in view and 64 per cluster.
  - Accept: In a test scene with 256 point lights in view, a surface within range of 20 of them matches a reference render that sums all 20 lights, within a mean absolute error of 1 % per pixel.
- **ENG-REN-003** (MUST): Inside an interior volume, sky ambient is replaced by the volume's ambient.
  - Accept: At in-game noon, the floor of a sealed test room inside an interior volume with zero ambient and no local lights has a mean scene luminance, measured before exposure, below 1 % of the same floor material outside.
- **ENG-REN-004** (MUST): The directional light casts shadows.
  - Accept: In a test scene at in-game noon, a 1 m cube on flat ground casts a shadow whose outline, within 10 m of the camera, matches the analytically expected one within 5 cm.
- **ENG-REN-005** (MUST): Of the local lights marked as shadow-casting and in view, the N nearest to the camera cast shadows, where N is the shadowed local lights setting.
  - Accept: In a test room with 6 marked torches in view, an occluder casts a shadow from each of the N nearest torches and from none of the others, with N set to 4, 2, and 0 in turn. With N at 4, moving the camera so that a different 4 are nearest, each by more than 10 %, changes which shadows appear within one frame.
- **ENG-REN-006** (MUST): The player can choose anti-aliasing from Off, SMAA, and TAA, and the choice takes effect without a restart.
  - Accept: In the test game, switching through the three modes in the settings changes the image within 2 frames of each switch. In an image test of a black edge on white, rotated 5° from horizontal, the number of pixels along the edge whose value differs from the edge's exact pixel coverage by more than 25 % is lower in every mode than with Off, measured after 16 frames with a still camera.
- **ENG-REN-007** (MUST): Opaque and alpha-masked surfaces, including skinned meshes and vegetation, write motion vectors.
  - Accept: With TAA, a skinned test character walking at 3 m/s crosses a high-contrast background. In each of the 10 frames after it passes, the pixels it covered 3 frames earlier and no longer covers in any part differ from a render of the background alone, with anti-aliasing Off, by under 2 % in mean luminance.
- **ENG-REN-008** (MUST): A game can register a custom material shader that is lit, shadowed, fogged, and anti-aliased like the standard material.
  - Accept: A test custom material that outputs the standard material's result through the engine's lighting function renders identically to the standard material, within a mean absolute error of 0.5 % per pixel, under local lights, shadows, an interior volume, fog, and each anti-aliasing mode.
- **ENG-REN-009** (MUST): Bloom and SSAO are graphics settings that take effect without a restart.
  - Accept: In the test game's settings, toggling each of the two changes the image within 2 frames, with no restart.
- **ENG-REN-010** (RETIRED): Folded into ENG-REN-038, whose settings table fixes the default of volumetric fog.
- **ENG-REN-011** (MUST): Besides the main view, render draws up to 4 preview views per frame into textures that 2D draw lists can show.
  - Accept: A test screen showing 4 turning item previews over the world draws each preview with its own light setup, and the world's lights and shadows don't change the previews' pixels.
- **ENG-REN-012** (MUST): The main view's passes don't draw objects and scenery clusters entirely outside the view frustum.
  - Accept: In a test scene at night with no shadowed lights, render's draw statistics count no main-view draw for 100 objects placed behind the camera.
- **ENG-REN-013** (MUST): The cooker generates levels of detail for every mesh of at least 500 triangles whose source has none, including skinned meshes.
  - Accept: A 10,000-triangle test mesh without levels of detail cooks to at least 3 extra levels, each with at most 55 % of the triangles of the level before it. A skinned test mesh gets levels that animate without detached vertices, and a 300-triangle test mesh gets none.
- **ENG-REN-014** (MUST): A mesh whose glTF source contains levels of detail uses those instead of generated ones.
  - Accept: A test glTF file with 2 authored levels cooks to exactly those 2 levels, with their triangle counts.
- **ENG-REN-015** (MUST): Render switches a mesh's level of detail by its size on screen, without flickering between two levels.
  - Accept: A test mesh moved away from the camera switches to each coarser level in turn. Held at a switching distance, with the camera jittering ±1 cm, it changes level at most once over 600 frames.
- **ENG-REN-016** (MUST): A texture's wanted mip level is loaded within 1 s of becoming wanted, while streaming keeps up at the streaming traversal speed (ENG-GOAL-007).
  - Accept: In the test game on the reference machine, a 2048×2048 test texture on a quad that comes to fill the screen at 1080p has its top mip level loaded within 1 s, as render's residency statistics show.
- **ENG-REN-017** (MUST): Texture memory never exceeds the texture pool.
  - Accept: With the VRAM budget lowered to 1 GB, a test scene that wants 2 GB of textures stays within the pool in every frame of a 60 s camera flight, per render's memory count.
- **ENG-REN-066** (MUST): When wanted levels don't fit in the texture pool, textures are coarsened in rounds, farthest first.
  - Accept: In a still test scene of 10 textures at increasing distances whose wanted levels exceed the pool by the size of one level of the 3 farthest, exactly those 3 lose one level and the other 7 keep theirs.
- **ENG-REN-018** (MUST): Render counts the memory of every GPU resource it creates.
  - Accept: On the reference machine, over the ENG-GOAL-003 run, the dedicated video memory that the GPU vendor's tools report for the process never exceeds render's memory count plus the reserve.
- **ENG-REN-019** (MUST): Exposure adapts to the image's brightness within a clamped range.
  - Accept: Walking the player from a test field at in-game noon into a test cellar lit by one torch, the final image's mean luminance comes within 20 % of its settled value within 4 s, and back outside within 2 s.
- **ENG-REN-020** (MUST): An interior volume's exposure bias offsets the exposure that adaptation aims for inside it, and fades with the volume's ambient at its edge.
  - Accept: In the test cellar, a volume bias of −2 stops gives a settled mean image luminance, after exposure and before tone mapping, a quarter, within 10 %, of that with no bias. Standing in the middle of the volume's fade margin gives a settled luminance between the two.
- **ENG-REN-021** (MUST): The sky and the directional light follow the in-game time of day.
  - Accept: At 12 sampled times of one in-game day, with the default sky parameters and with a test region's own, the sun or moon disc lies within 0.5° of the direction that the sun and moon path model in Sky and weather gives, and the directional light points the same way. Over a day run at 600× clock rate, the mean sky luminance, without the sun's and moon's discs, changes by at most 2 % from one frame to the next while the sun is more than 12° below or 3° above the horizon, and by at most 6 % in the twilight between.
- **ENG-REN-022** (MUST): Cloud cover, fog density, sky haze, wind, wetness, and the color grading table can be changed at run time.
  - Accept: Each parameter changed through render's API in the test game changes the image in the next frame, with no restart and no hitch (ENG-GOAL, Measurement definitions).
- **ENG-REN-023** (MUST): The 3D image renders at the render scale, each dimension rounded down to a whole pixel, and is upscaled to the output size.
  - Accept: At 50 % render scale in a 1920×1080 window, render's statistics report a 960×540 3D image, and at 67 % a 1286×723 one, each upscaled to 1920×1080.
- **ENG-REN-067** (MUST): 2D draw lists render at the output size, whatever the render scale.
  - Accept: An image test of a UI screen shows the same text pixels at 50 % render scale as at 100 %.
- **ENG-REN-024** (MUST): With vsync on, render presents at most one frame per display refresh.
  - Accept: At 60 Hz with vsync on and the frame cap unlimited, a 10 s capture of a test scene that renders above 60 fps without vsync shows 600 ± 1 presents and no tearing, and a capture of the benchmark scene shows at most 601 presents.
- **ENG-REN-025** (MUST): The main thread waits for presentation at most until 50 ms after the frame started.
  - Accept: With presentation withheld by a test compositor, or simulated by a test hook that never returns surface images, every frame ends within 52 ms of its start, and over 60 s the in-game clock advances 60 s ± 0.5 s.
- **ENG-REN-026** (MUST): The 3D image follows the window's size in physical pixels.
  - Accept: Resizing the test game's window, and moving it to a display with a scale factor of 1.5, each give a 3D image at the window's new physical size, at 100 % render scale, within 2 frames.
- **ENG-REN-027** (MUST): An object in render's retained scene that doesn't change costs no extraction work.
  - Accept: On the reference machine, with a still camera, the render-extract timer's mean per frame with 10,000 unchanged test scenery objects and entities loaded and in view is within 0.2 ms of its mean with none. The wanted-mip-levels timer is not part of the measurement.
- **ENG-REN-028** (MUST): A worn mesh deforms with the poses of the character that wears it.
  - Accept: A test character wearing a test coat plays a walk animation; every coat vertex stays within 1 mm of where skinning it with the character's blended pose puts it, in every frame.
- **ENG-REN-029** (RETIRED): Folded into ENG-REN-038, whose settings table fixes the default anti-aliasing mode.
- **ENG-REN-030** (MUST): After Boot, render creates no pipeline except when a shader is hot-reloaded.
  - Accept: Over the ENG-GOAL-003 run, render's pipeline-creation counter doesn't change after Boot ends.
- **ENG-REN-031** (SHOULD): With the pipeline cache filled by an earlier run, creating all pipelines at Boot takes at most 1 s.
  - Accept: On the reference machine, render's pipeline creation time at Boot (see Shaders and pipelines), after one earlier launch, reads at most 1 s on both OSes.
- **ENG-REN-032** (MUST): In development builds, a changed shader is applied while running.
  - Accept: Editing a test custom material's shader changes the image within 2 s of saving the file.
- **ENG-REN-068** (MUST): In development builds, a changed shader that fails to compile keeps its previous version and reports an error naming the file, line, and column.
  - Accept: Saving a syntax error in a test custom material's shader leaves the image unchanged and logs one error naming the file, line, and column.
- **ENG-REN-033** (MUST): A texture, mesh, or material that fails to load is drawn with its kind's placeholder.
  - Accept: With a test texture, mesh, and material each corrupted, a test scene shows the checkerboard texture, the checkered cube, and the checkerboard material in their places, and logs one error per asset.
- **ENG-REN-034** (MUST): When the GPU device is lost, or a GPU allocation other than for a texture detail part fails, in Play or in Paused entered from Play, the engine writes an autosave of the current state; in other states it writes none.
  - Accept: A test hook that simulates device loss in Play writes an autosave that loads to the state at the time of the loss. The same hook in the main menu, in Loading, and in Hold writes no save.
- **ENG-REN-069** (MUST): After a GPU device loss, or a failed GPU allocation other than for a texture detail part, the engine shows a message naming the problem and exits with a non-zero code, without a crash report.
  - Accept: The test hook for device loss, in Play and in the main menu, each shows a message naming the problem, exits with a non-zero code, and writes no crash report.
- **ENG-REN-035** (MUST): Decals change the base color, normal, and roughness of the surfaces they intersect, which are then lit like the surface.
  - Accept: A test decal over a wall and a custom-material test object darkens both where it overlaps them, by the same amount within 1 % per pixel, under a local light moved across it. A material that opts out shows no change.
- **ENG-REN-036** (MUST): A game can spawn decals at run time, which fade out after a time the game sets.
  - Accept: A test hit spawns a decal at the hit point, which is visible at once and gone 10 s later with a fade time of 10 s.
- **ENG-REN-037** (MUST): Meshes flagged as vegetation sway with the wind parameter, and their shadows sway with them.
  - Accept: A flagged test tree at wind strength 0 is still; at a nonzero strength, its leaves move and its trunk base moves less than 1 cm, and its shadow on flat ground moves in step with the leaves.
- **ENG-REN-038** (MUST): The player can choose the Low, Medium, or High preset, or change single settings; High is the default.
  - Accept: A fresh install of the test game has High selected with the values of the settings table, including TAA. Choosing Low applies its values without a restart; changing one setting afterward shows the preset as Custom.
- **ENG-REN-039** (SHOULD): Each pass stays within its GPU budget at High.
  - Accept: In the benchmark scene on the reference machine, the mean GPU time of each pass, from timestamp queries, is at or below its row in the GPU budget table.
- **ENG-REN-040** (MUST): Color grading is always applied, is not a player setting, and changes nothing with the neutral table.
  - Accept: The test game's settings offer no color grading option. With the neutral table, the final image equals one with grading skipped by a test hook, within 0.5 % per pixel.
- **ENG-REN-041** (MUST): A shadow caster outside the main view's frustum, within its scaled maximum draw distance, casts its shadow into the view when it lies inside a cascade or a shadowed light's range.
  - Accept: At in-game noon, a test tree behind the camera, 20 m away and within its draw distance, casts a shadow onto the ground in view whose outline, within 10 m of the camera, matches the analytically expected one within 5 cm.
- **ENG-REN-042** (MUST): A failed GPU allocation for a texture detail part lowers the VRAM budget to the memory counted at that moment, for the rest of the run, and logs a warning.
  - Accept: With a test hook that fails the next detail-part allocation, the test game keeps running, logs one warning, and render's statistics show a VRAM budget equal to the count at the failure; texture memory stays within the new pool for the next 60 s.
- **ENG-REN-043** (SHOULD): Opaque shading stays within its GPU budget with 256 local lights in view.
  - Accept: On the reference machine at High, a test village scene with 256 point lights in view, spread so that no cluster holds more than 64, shows a mean opaque-shading GPU time of at most 4.5 ms.
- **ENG-REN-044** (MUST): With more than 256 local lights in view, the lights with the lowest reach at the camera are left out, and development builds log a warning.
  - Accept: A test scene with 300 point lights in view draws the 256 with the highest reach at the camera, leaves out the other 44, and logs one warning naming the area.
- **ENG-REN-045** (MUST): A cluster with more than 64 lights keeps the 64 with the highest reach at its center, and development builds count the overflow.
  - Accept: 80 point lights within range of one test cluster light it with the 64 of highest reach at its center, and render's statistics report an overflow of 16 for that cluster.
- **ENG-REN-046** (MUST): With more than 512 decals in view, the run-time decals spawned earliest are removed first, then the placed decals farthest from the camera are left out.
  - Accept: With 500 placed decals and 12 run-time decals in view, spawning a 13th run-time decal removes the earliest one. With 520 placed decals and none spawned, the 8 farthest are not drawn, and one warning is logged.
- **ENG-REN-047** (MUST): A worn mesh with a bone that the wearing character's skeleton lacks is not drawn, and an error names the mesh and the bone.
  - Accept: Equipping a test helmet rigged with a bone missing from the test character's skeleton shows no helmet and logs one error naming the helmet's mesh and the missing bone.
- **ENG-REN-048** (MUST): The cooker keeps the 4 strongest bone influences of a vertex and renormalizes their weights.
  - Accept: A test mesh with 6 influences on one vertex cooks to its 4 strongest influences, whose weights sum to 1 within 1e-6.
- **ENG-REN-049** (MUST): A preview view requested beyond the fourth in a frame is refused, and a warning is logged.
  - Accept: A test screen that requests 5 preview views in one frame shows 4, and logs one warning. A preview view with 40 instances shows the first 32 submitted, and one requested at 1024×1024 is drawn at 512×512, each with one warning.
- **ENG-REN-050** (MUST): Lights that a glTF source defines are imported with its mesh and placed with every instance of it.
  - Accept: A test torch glTF with one point light, placed as 3 scenery items, gives 3 lit spots at the torches' positions, each with the light's color and range.
- **ENG-REN-051** (MUST): Lights, decals, and interior volumes placed as scenery items take effect when their area loads and stop when it unloads.
  - Accept: A test area with one scenery light, one decal, and one interior volume shows all three once it has loaded, and none of them once it has unloaded.
- **ENG-REN-052** (SHOULD): Render-extract and submission each stay within their main-thread budgets.
  - Accept: In the benchmark scene on the reference machine, the per-phase timers show a mean per frame of at most 1.2 ms for render-extract, 0.3 ms for wanted mip levels, and 2.5 ms for culling, sorting, and recording GPU commands.
- **ENG-REN-053** (MUST): Transparent surfaces and particles write the reactive mask.
  - Accept: With TAA, a test particle emitter moving at 3 m/s crosses a high-contrast background. In each of the 10 frames after it passes, the pixels its particles covered 3 frames earlier and no longer cover in any part differ from a render of the background alone, with anti-aliasing Off, by under 2 % in mean luminance.
- **ENG-REN-054** (MUST): TAA's history is discarded on a camera cut, a teleport where the teleported entity is, a skipped frame, a change of the 3D image's size, and a change of anti-aliasing mode.
  - Accept: For each of the five events, the first frame after it differs from a render of the same scene with a fresh history by under 1 % in mean luminance, over the whole image, or for a teleport, at the entity's old position.
- **ENG-REN-055** (MUST): No pass draws an object beyond its maximum draw distance, scaled by the draw distance setting.
  - Accept: Render's draw statistics count no draw in any pass, shadows included, for a test object 1 m beyond its maximum draw distance, at a draw distance scale of 100 % and again at 60 %.
- **ENG-REN-056** (MUST): The cooker fails a skeleton with more than 256 bones.
  - Accept: A test skeleton with 257 bones fails the cook with an error naming the asset.
- **ENG-REN-057** (MUST): Glossy and metallic surfaces reflect the sky cubemap outdoors and their interior volume's reflection probe inside it.
  - Accept: A test chrome sphere at in-game noon outdoors reflects a sky whose mean color matches the sky drawn behind it within 5 %. Inside a test room lit by one red torch, it reflects a mostly red room, with less than 1 % of the outdoor sky's luminance in its reflection.
- **ENG-REN-058** (MUST): An interior volume's reflection probe is captured when its area loads, over frames, and recaptured in edit mode when anything in the volume changes.
  - Accept: Loading a test area with one volume completes its probe within 6 frames of the area's spawn, with no frame over its GPU budget for reflections by more than 0.1 ms. In Edit, moving a light in the volume completes a new probe within 6 frames.
- **ENG-REN-059** (MUST): Render blends each skinned instance's previous and current tick poses by the frame's interpolation factor.
  - Accept: At 144 fps with 60 ticks per second, a test character's hand bone, rotating at a constant rate in its animation, moves by an equal angle within 5 % in every frame, and a teleported character shows its current pose in the frame after the teleport.
- **ENG-REN-060** (MUST): The sun's and moon's paths and the moon's phase follow the region's sky parameters, or the engine defaults where a region sets none.
  - Accept: A test region with sunrise at 4:00, sunset at 20:00, and 30° elevation has the sun at the horizon at 4:00 and 20:00 and at 30° ± 0.5° at 12:00. With a moon cycle of 4 days, the moon is full at the start of day 0 and day 4 and new at the start of day 2, and its phase changes by less than 1 % between the last frame of a day and the first of the next. With the default parameters, the sun at 12:00 lies due south in the region's coordinates, within 0.5°. With the default parameters, the moon is at the horizon at 18:00 and 6:00 and at 60° ± 0.5° at 0:00; in the test region, it is at the horizon at 16:00 and 8:00.
- **ENG-REN-061** (MUST): Render frees a GPU resource only after every frame in flight that uses it has finished.
  - Accept: With GPU validation on, unloading a test area every frame for 600 frames, while the GPU is slowed by a test hook so that two frames are always in flight, produces no validation error and no device loss.
- **ENG-REN-062** (MUST): A hot-reloaded texture, mesh, or material is drawn in its new version from the next frame, and its handle and instances stay valid.
  - Accept: In a development build, re-saving a test texture, mesh, and material source each changes the image within 2 s of the save, with every instance that used it showing the new version and no instance re-created.
- **ENG-REN-063** (MUST): A texture that no visible object has wanted for 2 s keeps only its base part wanted.
  - Accept: Turning the camera away from a test texture that had its top level loaded makes its wanted level its base part 2 s later, as render's residency statistics show; its finer levels are released once the texture pool needs room.
- **ENG-REN-064** (MAY): The player can choose MSAA 2x or 4x as the anti-aliasing mode.
  - Accept: With MSAA built, both modes appear in the test game's settings, take effect within 2 frames without a restart, and pass ENG-REN-006's edge test.
- **ENG-REN-065** (MAY): Volumetric fog is a graphics setting, off in every preset.
  - Accept: With volumetric fog built, the test game's settings toggle it, the image changes within 2 frames, and every preset has it off.
- **ENG-REN-070** (MUST): Tone mapping and distance fog are always applied and are not player settings.
  - Accept: The test game's settings offer neither. An HDR test pixel of 10 times display white is drawn below full white, and an object at the region's view distance is fully hidden by fog.
- **ENG-REN-071** (MUST): A camera that hovers at the texture pool's limit doesn't stream the same detail parts repeatedly.
  - Accept: With the VRAM budget lowered so that a test scene sits at the pool's limit, a camera moving back and forth by 1 m every second for 60 s reads less than 5 MB of texture detail parts after the first 5 s, per the assets crate's I/O counter.
- **ENG-REN-072** (MUST): Inside an interior volume, sky reflections are replaced by the volume's reflection probe, and both ambient and reflections fade over the 1 m margin.
  - Accept: Walking a test chrome sphere through a door into a test volume, the reflected luminance changes monotonically over the 1 m margin and is within 1 % of the probe's alone 1 m inside.
- **ENG-REN-073** (MUST): Where interior volumes overlap, the one with the smaller box volume applies, fading toward the other's values at its margin.
  - Accept: A small test volume with red ambient inside a large one with blue ambient shows red at its center, blue outside it but inside the large one, and a blend within the small volume's margin, with no sky ambient anywhere inside the large volume.
- **ENG-REN-074** (MUST): Of more than 64 interior volumes in view, the farthest are left out.
  - Accept: A test scene with 70 volumes in view applies the 64 nearest and logs one warning in a development build.
- **ENG-REN-075** (MUST): Of more than 65,536 particles in a frame, the batches submitted last are dropped whole until the rest fit.
  - Accept: Submitting 70,000 test particles in 7 batches of 10,000 draws the first 6 batches, drops the 7th, and logs one warning in a development build.
- **ENG-REN-078** (MUST): Of more than 256 skinned instances drawn in any pass, the farthest from the camera are drawn in their bind pose without skinning.
  - Accept: With 260 skinned test characters in view, the 4 farthest are drawn in their bind pose, and one warning is logged in a development build. With 250 in view and 10 more behind the camera inside a shadow cascade, the 4 farthest of all 260 are drawn in their bind pose, in the shadow maps too.
- **ENG-REN-079** (MUST): Of more than 8,192 ribbon points in a frame, the batches submitted last are dropped whole until the rest fit.
  - Accept: Submitting 9,000 test ribbon points in 9 batches of 1,000 draws the first 8 batches, drops the 9th, and logs one warning in a development build.
  - Refs: ADR-0022
- **ENG-REN-080** (MUST): Ribbons are drawn in the transparent pass, sorted with transparent surfaces and particles, and write the reactive mask.
  - Accept: With TAA, a test ribbon trailing a socket moving at 3 m/s crosses a high-contrast background. In each of the 10 frames after it passes, the pixels it covered 3 frames earlier and no longer covers in any part differ from a render of the background alone, with anti-aliasing Off, by under 2 % in mean luminance.
  - Refs: ADR-0022
- **ENG-REN-076** (MUST): A mesh instance's hidden parts aren't drawn.
  - Accept: A test character instance with its forearm primitive in the hidden parts list draws no forearm in any pass, shadows included.
- **ENG-REN-077** (MUST): Surfaces inside an interior volume stay dry whatever the wetness.
  - Accept: At wetness 1, a test floor outside a volume is darker and glossier than at wetness 0, and the same floor inside a volume matches its wetness-0 render within 0.5 % per pixel.
- **ENG-REN-081** (MUST): A save's thumbnail shows the 3D image of the frame the save is serialized in, without screens or menus.
  - Accept: A save requested from the test game's pause menu has a thumbnail that matches, within compression error, a downscaled capture of that frame's image before the 2D pass, and contains none of the menu's pixels. With 4:3 and 21:9 windows, the thumbnail is 320 × 180 pixels and shows the centered 16:9 part of the image. With the readback delayed to 150 ms by a test hook, the save is written without a thumbnail.
- **ENG-REN-082** (MUST): Capturing a save's thumbnail adds no wait to the frame sequence.
  - Accept: Over 100 quicksaves in the benchmark scene on the reference machine, no frame in which a thumbnail is captured or read back is longer than the frame before it by more than 0.5 ms of main-thread time, apart from ENG-SAVE's capture time.
- **ENG-REN-083** (MUST): The `--vsync on|off` option sets vsync for one run, in every build, without changing the setting.
  - Accept: A release build of the test game with vsync on in its settings, started with `--vsync off --frame-cap 0` and no test-hook option, runs its main menu above the display's refresh rate, and the settings file still holds vsync on afterward.
- **ENG-REN-084** (MUST): A cluster applies at most 16 decals and 4 interior volumes, keeping those whose centers are nearest its center, and development builds count the overflow.
  - Accept: 20 test decals and 6 test volumes overlapping one cluster apply the 16 decals and 4 volumes with centers nearest the cluster's center, and render's statistics report overflows of 4 and 2 for that cluster.
- **ENG-REN-085** (MUST): A mesh switches to a coarser level of detail when its bounding sphere covers less than 25 %, 12 %, and 6 % of the screen height, and back only at 10 % more.
  - Accept: A test mesh with three generated levels, moved away from and toward the camera, switches at screen-height fractions within 5 % of 25 %, 12 %, and 6 % going away, and of 27.5 %, 13.2 %, and 6.6 % coming back.
- **ENG-REN-086** (MUST): An object without its own maximum draw distance is drawn up to 150 times its bounding radius, at least 30 m, and never beyond the region's view distance.
  - Accept: A 1 m test cube stops being drawn at 130 m ± 1 m, a 0.1 m test cube at 30 m ± 1 m, and a test house whose rule gives more than the view distance at the view distance.

## Open questions

None.

## References

None yet.
