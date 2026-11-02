---
id: ADR-0014
title: Derive where unloaded NPCs are from their routines
status: accepted
summary: Nothing simulates an unloaded NPC; its position is derived from routine, clock, and world state when an area spawns or its route nears the player, with no scheduled moves and no offline simulation.
depends: [ENG-GOAL, ENG-WORLD, ENG-SAVE, ENG-ENT]
---

# ADR-0014: Derive where unloaded NPCs are from their routines

## Context

ENG-GOAL-019 requires an NPC outside full simulation to be where its daily routine places it when the player meets it. The goal is plausibility on return: ENG-GOAL doesn't ask that the world actually run without the player. ENG-WORLD leaves it to the time and simulation spec to say where a stored NPC moves, and gives it an engine operation for moving one.

The forces:

- An area can hold NPCs whose routines place them elsewhere right now, and another area can be where an NPC held far away belongs. Either must be right by the time an area spawns.
- An area can also already be loaded when a routine sends an unloaded NPC into it, with the player watching.
- ENG-SAVE keeps the area record and changed state growing with what the player changed, not with the size of the world.
- Simulation has 1.5 ms per tick for AI and NPCs and 0.4 ms for content logic (ENG-ARCH, Frame budget), and both are already meant for what is near the player.
- ENG-ENT promises that query functions give the same result for an entity, loaded or not.
- Routines hot-reload within 2 s (ENG-GOAL-008), and a time skip jumps the clock forward (ENG-SIM).

## Options

### Derive on load

Nothing runs while an NPC is unloaded. Just before an area spawns, the world layer works out which NPCs belong there, from each routine, the clock, and current world state, and moves them with ENG-WORLD's operation. A cooked list says which routine NPCs can reach each area. While areas are loaded, a rolling check over those lists finds unloaded NPCs whose derived position has come near the player. Such an NPC spawns just past the view distance, out of sight, and walks in.

- Pros: No cost for NPCs that can't reach a loaded area, whatever the population. A time skip and a routine hot reload need no catch-up. Saves grow only with areas the player has been near. The player sees NPCs arrive.
- Cons: A routine has no memory of the time in between, so it can't express "stayed at the tavern because it rained at noon". Reading an unloaded NPC's position must go through its routine. One more cooked list. A route graph for a whole region must be in memory, whichever areas are loaded.

### Scheduled moves

A time-ordered queue holds each NPC's next routine change. When one comes due, the stored NPC moves at once.

- Pros: Stored state is always true, so position queries need no special path. A condition sees the world as it was at that moment.
- Cons: Every routine NPC gets a stored block and an area record entry, against ENG-SAVE's growth rule. Changes bunch up at round hours and need time-slicing. A time skip replays every change, and a hot reload rebuilds the queue.

### Offline simulation

Unloaded NPCs run a coarse simulation, about once per second, traveling a graph of places.

- Pros: Allows emergent events, such as two NPCs meeting offscreen.
- Cons: Far more than ENG-GOAL asks for. It takes a permanent share of the tick budget that grows with the population, and adds behavior nobody can watch to the things that need debugging.

## Decision

Derive on load. ENG-GOAL only requires an NPC to be right at the moment it is met, and this meets that without spending anything before then. Time skip and hot reload follow from it without their own mechanisms, and saves keep their growth rule. The cost a game pays is that routines can't remember the hours in between; a game that needs that records it in a world-state variable, which a routine's condition can read.

## Consequences

- ENG-SIM defines a routine so that its result depends only on the clock and on world state, and defines the cooked list and how spawning and the rolling check consult it. ENG-WORLD's row for stored entities moved by plausible simulation is then that operation, applied just before the spawn or the arrival.
- The physics and movement spec must provide a route graph for each region, in memory whichever areas are loaded, because the derived position of an NPC on its way is a point on its route.
- An NPC's stored position is stale until its area next loads, so ENG-SIM defines how position queries answer for an unloaded NPC, to keep ENG-ENT's promise.
- NPCs held by an area that is about to spawn are checked too, so an NPC doesn't spawn where its routine says it isn't.
- Moving an NPC this way makes it stored, with an area record entry, like any other move. A pristine NPC in an area the player never comes near stays pristine.
- If a game ever needs real offscreen events, they would be added as a separate mechanism that doesn't replace this rule.
