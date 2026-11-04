---
id: ADR-0027
title: Place ambient sounds as scenery items, choose ambience beds by condition, and give interior volumes a reverb preset
status: accepted
summary: A fifth scenery item kind, the sound emitter, places a looping or periodic sound event in a place entry; region- and interior-wide ambience beds are chosen by condition like music tracks; interior volumes name a reverb preset; sounds that must change are entities with an emitter component.
depends: [ENG-GOAL, ENG-WORLD, ENG-REN, ADR-0003, ADR-0018, ADR-0026]
---

# ADR-0027: Place ambient sounds as scenery items, choose ambience beds by condition, and give interior volumes a reverb preset

## Context

An RPG world needs ambient sound at two scales: local sources, such as a waterfall, a forge, or a tavern's murmur, and a bed that covers a whole place, such as wind in the hills or room tone in a cellar. Rooms should also sound like the space they are, and interiors sit in place in the region (ENG-WORLD, Interiors), so the listener walks from a street into a hall without a load.

ADR-0018 defines four scenery item kinds: asset, light, decal, and interior volume. None places a sound, and an interior volume carries only lighting. ADR-0026 names sounds through sound-event entries.

The forces:

- Scenery spawns cheaply whatever its object count, with no entities and nothing in saves (ENG-WORLD, Place content kind). A village can have dozens of ambient sources.
- Authoring productivity ranks second (ENG-GOAL, Quality attributes): an author tunes a sound where they place it.
- Some ambient sounds must change at run time, such as a fountain a quest turns off.
- Interior volumes already mark where the inside of a building or cave begins (ENG-REN, Lighting).

## Options

### Emitter scenery items and condition-chosen beds

A fifth scenery item kind, the **sound emitter**, places a sound event at a transform, played as a loop or at random intervals. **Ambience beds** are non-positional loops chosen by condition and priority, the same way as music tracks. Interior volumes gain a reverb preset.

- Pros: ambient sources cost what scenery costs, and authors place and tune them in the place entry. Beds reuse music's selection, so the region, interiors, time of day, and world state can all choose a bed without code. Reverb follows the volumes authors already place for lighting.
- Cons: scenery is no longer only visual and physical, so the world layer also hands audio its emitters. One more content kind, for beds.

### Entities only

Ambient sources are entities with an emitter component, placed as entities in place entries. Beds and reverb are game code.

- Pros: no change to ADR-0018. Every source can be switched by an effect.
- Cons: each source costs an entity, a persistent ID, and an area-record slot. Every game writes its own bed selection and reverb zones.

### Game code

The engine plays sound events; each game places and selects ambience itself.

- Pros: the smallest engine.
- Cons: every RPG needs ambience, so every game re-implements it, and mods can't add ambient sound to a place without code.

## Decision

Emitter scenery items and condition-chosen beds, with reverb on interior volumes. It treats ambient sound the way ADR-0018 treats static lights: cheap, placed and tuned where it is heard, and an entity only when it must change. Beds and reverb reuse mechanisms that already exist, music selection and interior volumes, instead of adding new ones.

This ADR extends ADR-0018's list of scenery item kinds; ADR-0018's decision otherwise stands.

## Consequences

- Required: ENG-WORLD's place-entry field table lists sound emitters among scenery items.
- Required: ENG-AUD defines sound emitters, ambience beds and their content kind, reverb presets, and an emitter component for entities.
- Required: interior volumes carry an optional reverb preset; ENG-REN's lighting fields are unchanged. The region entry gains a default reverb for the outside.
- Required: the cooker bakes emitters into the area's scenery block. Render and physics ignore them.
- Easier: a village's ambient sources cost nothing in saves or entity count.
- Harder: a scenery emitter can't be switched by an effect. A sound that a quest or the player changes is authored as an entity with an emitter component.
