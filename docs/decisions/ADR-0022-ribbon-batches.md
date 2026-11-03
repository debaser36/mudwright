---
id: ADR-0022
title: Draw trails as ribbon batches, a per-frame render API object
status: accepted
summary: Render's API gains a ribbon batch, connected strips of points with widths, colors, and a material, drawn with particles in the transparent pass under its own limit; no trails built from particles.
depends: [ENG-GOAL, ENG-REN]
---

# ADR-0022: Draw trails as ribbon batches, a per-frame render API object

## Context

ENG-ANIM's visual effects include **trails**: ribbons that follow a socket, such as a sword swing or an arrow's streak. ENG-REN's render API draws particle batches, each particle a separate camera-facing quad, and has no drawable for a connected strip (ENG-REN, Render API). ENG-REN is accepted, and ENG-PHYS and ENG-TER, also accepted, depend on it, so moving it back to review would move them too; this ADR records the addition instead (conventions, Status lifecycle).

The forces:

- A swing trail must stay continuous at the speed of a sword tip, several meters per frame at 60 fps.
- Render bounds the cost of every per-frame input with a limit that drops the excess (ENG-REN, Render API).
- Transparent surfaces and particles can't write motion vectors, and write the reactive mask for TAA instead (ENG-REN, Anti-aliasing).

## Options

### Ribbon batch in the render API

A new per-frame object: strips, each a list of points with a width and a color per point, and a material. Render builds camera-facing geometry from them and draws them in the transparent pass with particles.

- Pros: continuous at any speed, few vertices, and the same material and sorting path as particles.
- Cons: one more drawable, geometry built every frame, and one more limit and requirement in an accepted spec.

### Trails from dense particles

Emitters spawn many small particles along the path.

- Pros: no change to ENG-REN.
- Cons: beaded at speed unless the spacing is tiny, which spends the 65,536-particle limit quickly.

### No trails

Trails stay possible for later.

- Pros: no change to any accepted doc.
- Cons: melee loses a cheap, readable cue for where a blow went.

## Decision

The ribbon batch. Trails are worth having for melee, which the engine's combat support includes (ENG-GOAL, Capability goals), and only a connected strip stays continuous at swing speed without spending the particle limit.

## Consequences

- ENG-REN's render API gains the ribbon batch, with a limit of 8,192 ribbon points per frame; batches submitted last are dropped (ENG-REN-079). Ribbons are drawn in the transparent pass, sorted with transparent surfaces and particles, within that pass's budget, and they write the reactive mask (ENG-REN-080).
- ENG-ANIM's trail part builds the strips from its effect instances and extracts them like particle batches.
- Assumption: the 8,192-point limit; ribbons share the transparent pass's 1.7 ms.
