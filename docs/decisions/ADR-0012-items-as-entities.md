---
id: ADR-0012
title: Represent every item stack as a persistent entity, carried or not
status: accepted
summary: An item stack is one persistent entity wherever it is, an inventory is the set of entities a carrier carries, and there are no inventory rows.
depends: [ENG-ARCH, ENG-CORE, ENG-WORLD, ENG-SAVE]
---

# ADR-0012: Represent every item stack as a persistent entity, carried or not

## Context

An RPG's inventories hold many items, and most of them never change. The question is whether an item in an inventory is still an ECS entity.

The forces:

- ENG-WORLD and ENG-SAVE already speak of carried entities: the area record names a carried entity's carrier, and a carried entity loads with its carrier (ENG-WORLD-030, ENG-SAVE-055).
- ENG-SAVE stores a persistent entity's state per component. A component that names an entry that is gone leaves the delta whole, and takes content's value.
- A patched item definition should reach items already in the game (ENG-SAVE, Changed state). A disabled mod should remove its own items and nothing else.
- Items can have individual state, such as durability, and quest content can refer to one specific placed item.
- The loaded world holds a few thousand entities (ADR-0002). Sparse-set storage means an entity costs nothing in a system that doesn't query its components.
- Simplicity ranks first among the quality attributes (ENG-GOAL).

## Options

### Every stack is an entity

An inventory is the set of entities whose carrier is a given entity. A stack is one entity with a count.

- Pros: One representation wherever an item is, so every operation has one case. Individual state is ordinary components. Patched definitions, per-component deltas, and the disabled-mod rules apply as ENG-SAVE defines them. Fits the accepted docs, apart from the starting-item exception under Consequences.
- Cons: One entity per stack. For illustration, 50 NPCs with 10 stacks each add 500 entities. Starting inventories need derived IDs, or every NPC the player walks past would add to saves.

### Rows, plus entities when needed

An inventory component holds rows of item entry and count. Only items with individual state stay entities.

- Pros: A plain NPC inventory costs almost nothing.
- Cons: Every operation handles two representations. ENG-SAVE needs a special case: a row naming a gone entry would reset the whole component, so disabling a mod would empty the player's inventory.

### Rows only

Items are entities only in the world. While carried, they are rows with per-item data.

- Pros: One representation while carried.
- Cons: Reopens the carrying requirements in ENG-WORLD and ENG-SAVE. Per-item data needs a format of its own outside components. A specific placed item loses its identity on pickup, which matters for quest items.

## Decision

Every item stack is one persistent entity, whether it lies in the world or is carried. An inventory holds no rows: it is the set of entities a carrier carries.

The deciding reason: one representation keeps every inventory operation to one case and reuses the save, delta, and mod rules already accepted (rank 1). The cost, a few hundred extra entities, touches no system that doesn't query them.

## Consequences

- ENG-ENT defines carrying, stacks, and the derived IDs of starting items.
- A starting item still held by the carrier content gave it is pristine and has no area record entry, because content already says where it belongs. This refines ENG-SAVE's list of area record entries, which otherwise holds an entry for every carried entity.
- Item state goes in components, so it needs no inventory-specific save, reload, or migration format.
- Reading another entity's inventory while that entity is stored means reading stored state, as for any stored component.
- A carrier with a very large inventory is one large slice when it spawns, because a carried entity spawns with its carrier (ENG-SAVE, Save check and loading; ENG-WORLD, Spawning).
