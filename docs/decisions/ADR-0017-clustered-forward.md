---
id: ADR-0017
title: Shade with clustered forward rendering and a depth prepass
status: accepted
summary: Opaque and transparent surfaces are shaded in one forward pass, with local lights culled into a 3D grid of view-space clusters by a compute pass and a depth-and-normal prepass before shading; no deferred G-buffer.
depends: [ENG-GOAL, ENG-ARCH, ADR-0016]
---

# ADR-0017: Shade with clustered forward rendering and a depth prepass

## Context

ENG-REN requires up to 256 local lights in view with no per-object limit, physically based materials, transparent surfaces such as glass, water, and particles, and SSAO. Games can register their own material shaders (ENG-REN, Graphics API and Materials). The GPU budget is 13.5 ms on a GTX 1650 at 1080p (ENG-ARCH, Frame budget), a card with 128 GB/s of memory bandwidth. Rendering uses wgpu, which has compute shaders (ADR-0016). Simplicity ranks first (ENG-GOAL).

Plain forward shading, where each object takes its nearest few lights, was ruled out when ENG-REN chose no per-object light limit.

## Options

### Clustered forward

The view is divided into a 3D grid of clusters, tiles on screen subdivided by depth. A compute pass lists the lights that touch each cluster. Each pixel is shaded once, in its material's shader, with the lights of its cluster. A depth-and-normal prepass draws opaque geometry first, so the shading pass shades each visible pixel once and SSAO gets its inputs.

- Pros: one shading path for opaque and transparent surfaces. Works with MSAA. A material shader is an ordinary forward shader, so custom materials need no G-buffer layout. Used by Doom (2016) and Bevy.
- Cons: opaque geometry is drawn twice, in the prepass and in shading. Per-pixel cost grows with the number of lights in a cluster.

### Deferred

Opaque surfaces write their material data into several screen-sized buffers, which a lighting pass then shades.

- Pros: lighting cost is independent of geometry. Screen-space effects get every material input for free.
- Cons: transparent surfaces need a separate forward path with its own light culling. MSAA is impractical. Every material must fit the G-buffer layout, which constrains custom materials. The G-buffer costs about 30–40 MB and much bandwidth at 1080p on a 128 GB/s card.

## Decision

Clustered forward shading with a depth-and-normal prepass.

The deciding reason: one shading path serves opaque surfaces, transparent surfaces, and custom materials alike, which is the simplest design that meets the light count. Deferred needs a forward path for transparency anyway, so it would mean two paths.

## Consequences

- Required: a compute pass assigns local lights to clusters every frame, before shading.
- Required: material shaders, including those a game registers, call one engine-provided lighting function that reads the pixel's cluster. They never loop over lights themselves.
- Required: a depth-and-normal prepass draws opaque and alpha-masked geometry. Its depth and normals feed SSAO.
- Easier: MSAA, and transparent surfaces lit like opaque ones.
- Harder: geometry cost is paid twice for opaque surfaces, which the GPU budget split accounts for.
