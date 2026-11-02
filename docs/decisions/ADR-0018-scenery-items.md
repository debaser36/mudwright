---
id: ADR-0018
title: Place static lights, decals, and interior volumes as scenery items
status: accepted
summary: A scenery item in a place entry is an asset, a light, a decal, or an interior volume, with an optional draw distance; glTF assets bring their own lights; the region entry holds sky and weather defaults; lights that must change are entities with a light component.
depends: [ENG-GOAL, ENG-WORLD, ADR-0009]
---

# ADR-0018: Place static lights, decals, and interior volumes as scenery items

## Context

ENG-REN lights in-place interiors with interior volumes, supports up to 256 local lights in view, such as a torch on every house of a village, and has decals and per-object draw distances. Sky and weather parameters need per-region defaults. ENG-WORLD (Place content kind) defines a scenery item as an asset and a transform, and a region entry as terrain and a view distance, so none of these has an authoring path. ENG-WORLD marks its place-entry field table as an assumption.

The forces:

- Scenery exists so that an area spawns cheaply whatever its object count, and nobody names thousands of static objects (ENG-WORLD, Place content kind).
- Authoring productivity ranks second (ENG-GOAL, Quality attributes): tuning a light or resizing a volume should be an edit to the place entry, not to a separate file.
- Some lights must change at run time, such as a torch the player snuffs.

## Options

### Extend scenery items

A scenery item is one of several kinds: an asset, a light, a decal, or an interior volume, each with its own fields. A glTF asset's own lights come with it.

- Pros: static lights, decals, and volumes stay as cheap as rocks: baked into the scenery block, with no entities and nothing in saves. Authors tune them in the place entry.
- Cons: scenery is no longer only meshes, so the world layer hands render more than geometry, and physics must skip non-asset items.

### Lights only through assets

Lights come only from glTF assets; decals and interior volumes become asset kinds placed like meshes.

- Pros: no change to ENG-WORLD.
- Cons: a file for every decal and volume size, and tuning a light means editing a glTF file.

### Everything as entities

Lights, volumes, and decals are entities with render components.

- Pros: no change to ENG-WORLD's lists; effects can change any of them.
- Cons: a persistent entity per torch, with placed IDs and spawn time per area, which is the cost scenery exists to avoid.

## Decision

Scenery items have kinds: asset, light, decal, and interior volume. The deciding reason: static lights, decals, and volumes keep the cost of scenery, and authors tune them where they place them.

- **Asset** items keep their asset and transform, and gain an optional maximum draw distance (ENG-REN, Culling and level of detail).
- **Light** items are point or spot lights with color, intensity, range, cone, and whether they cast shadows (ENG-REN, Lighting).
- **Decal** items have a box and a decal texture (ENG-REN, Decals).
- **Interior volume** items have a box, an ambient color and intensity, an exposure bias, and whether the directional light is off inside (ENG-REN, Lighting).
- Lights defined inside a glTF asset (the `KHR_lights_punctual` extension) are imported with the asset and placed with every instance of it, so a torch mesh brings its flame's light.
- The region entry gains defaults for the sky and weather parameters (ENG-REN, Sky and weather). A changed region entry applies them at once, like its view distance.
- A light that must change at run time is an entity with a light component, which render-extract extracts like any other component (ENG-REN, Render API).

## Consequences

- Required: ENG-WORLD's place-entry field table and region entry description reflect this ADR.
- Required: the cooker bakes all four kinds into the area's scenery block, and the world layer hands render the lights, decals, and volumes along with the meshes. Physics ignores every kind but assets.
- Easier: a village's torches cost nothing per frame beyond rendering, and nothing in saves.
- Harder: a scenery light can't be switched by an effect. A light that a quest or the player changes must be authored as an entity.
