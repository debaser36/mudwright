---
id: ADR-0036
title: Bind terrain layer textures as texture binding arrays
status: accepted
summary: Terrain shading reads its layers' textures through three non-uniformly indexed texture binding arrays of 16 entries, so render's minimum GPU features add texture binding arrays with non-uniform indexing.
depends: [ADR-0007, ADR-0016, ENG-GOAL, ENG-REN, ENG-TER]
---

# ADR-0036: Bind terrain layer textures as texture binding arrays

## Context

Decided by Claude during implementation of ENG-TER, Material layers.

A terrain has up to 16 layers, and each layer names three textures of the standard material: base color, normal, and `orm` (ENG-TER, Material layers). The terrain is drawn with one instanced draw per pass (ENG-TER, Drawing and level of detail), and each pixel blends the up to four layers its weight points hold, so one draw must reach all 48 textures and pick four layers per pixel. Layer textures are ordinary texture assets that stream their mip levels like any other texture (ADR-0007), so their sizes and resident levels differ from layer to layer and change during play.

Render's minimum GPU limits are wgpu's defaults, which allow 16 sampled textures per shader stage, fewer than 48. ADR-0016 notes that wgpu has texture binding arrays. The baseline GPUs, the GTX 1650 and RX 570 class (ENG-GOAL, Platforms and hardware baseline), support non-uniform indexing of sampled image arrays on Vulkan (descriptor indexing, core in Vulkan 1.2), as does Mesa's lavapipe, which the device tests run on.

## Options

### Texture binding arrays

Three `binding_array<texture_2d<f32>, 16>` bindings, one per texture kind, each entry a layer's own texture view, indexed by the pixel's layer indices.

- Pros: each layer texture stays the texture render already holds, with its own size, format, and resident levels, so streaming works as for every other texture. No copies, no extra VRAM. One bind group per terrain, rebuilt when a view changes.
- Cons: render's minimum features grow by two optional wgpu features and one limit, which a GPU without descriptor indexing lacks; such a GPU is below the baseline anyway.

### Texture arrays filled by copies

One 2D array texture per kind, its layers copied from the layer textures, with one size and format for all layers of a kind.

- Pros: no new GPU features.
- Cons: every layer of a terrain must share one texture size, a content rule that tools and authors must follow. Each streamed level must be copied into the array as it arrives, and the copy holds a second instance of every resident level, which costs VRAM the residency policy must count twice. The array's mip chain is shared, so a layer whose finer levels aren't resident needs a per-layer level clamp in the shader.

### Several draws per pass

Draw the terrain once per group of layers that fits within 16 textures.

- Pros: no new GPU features.
- Cons: breaks the one draw per pass (ENG-TER, Drawing and level of detail), multiplies the vertex work, and needs blending between the draws.

## Decision

Terrain layer textures are bound as texture binding arrays. Render's minimum features add wgpu's texture binding arrays and non-uniform indexing of sampled texture arrays, and its minimum limits allow 48 binding array elements per shader stage, three kinds of 16 layers.

The deciding reason: binding arrays keep every layer texture an ordinary streamed texture, with no content rule and no copies, while the hardware baseline supports them.

## Consequences

- Required: a Vulkan device without these features or that limit fails render's minimum features, which is a fatal environment error (ADR-0016).
- Required: an array entry whose layer the terrain doesn't have binds a texture all the same, since wgpu binds every entry of a binding array.
- Easier: other draws that need many textures at once, such as an instanced draw of mixed materials, can use the same features.
- Kept possible: if a baseline GPU turns out to lack non-uniform indexing, the copy option replaces the binding without changing the terrain's content.
