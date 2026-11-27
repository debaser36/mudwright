---
id: ENG-ENT
title: Entities and inventories
status: review
summary: Per-entity state, the content kinds that define entities, reaching entities that aren't loaded, items, stacks, item use, inventories, carrying, and equipment.
depends: [ENG-ARCH, ENG-CORE, ENG-DATA, ENG-WORLD, ENG-SAVE, ADR-0003, ADR-0012, ADR-0013]
---

# Entities and inventories

## Purpose

An RPG's world is full of things with their own state: a character's health, a locked door, a sword in a chest. This spec defines how content defines such entities, how content reads and changes their state, what an item is, and how entities carry items. The engine provides the mechanism; RPG rules such as stats and weight stay in each game.

## Scope

- In: the content kinds that define entities (character, item), per-entity state, reaching entities that aren't loaded, stacks, item use, inventories, carrying, pickup and drop, equipment, and the query functions and effect types these need.
- Out: daily routines and simulation (time and simulation spec); dropped items' physics (physics and movement spec); how worn items look on a skeleton (animation and effects spec); dialogue fields of a character (dialogue and quests spec); the inventory screen (UI spec); stats, damage, trading, crafting, and choosing what the player interacts with (each game).

## Design

### Engine and game

The engine knows no RPG rules (ENG-GOAL, Reusability). It has no attributes, health, damage, weight, or prices. A game adds such fields by attaching its own registered components to item and character entries, and adds their rules in its own systems.

So no rule of one game leaks into the engine, at the cost that each new game writes its own stats.

### Entity definitions

A **defining entry** is an entry that defines an entity, of a content kind registered as defining. The engine registers two such kinds, `character` and `item`, and a game can register more. Beside its kind's own fields, a defining entry holds a `components` table, by registered name (ENG-ARCH-015):

```toml
[[character]]
id = "guard"
name = "Guard"
body = "characters/human"
components = { game_stats = { health = 60 } }
items = [
  { item = "guard_armor", equipped = "torso" },
  { item = "iron_sword", equipped = "main_hand" },
  { item = "gold", count = 12 },
]
```

In a `components` table, a component's value is a table of its fields, a field left out takes the component's default, and an unknown component name, an unknown field, or a value that doesn't fit the field's type is invalid content. A field that refers to an entity or an entry can't be set there; game systems set it at run time.

A defining entry is a template: it can be placed or spawned any number of times. An entry with `unique = true` is a **unique entry**: its entity exists once, the cooker rejects a second placement, and content can name that entity by the entry ID.

So one kind covers the smith and ten bandits, at the cost of one more rule to learn.

The `unique` field is available on every defining kind. A unique entry must be placed exactly once, so effects can't spawn it, and no table of unique entities is needed at run time. A character who arrives late is placed in a conditional area (ENG-WORLD, Conditional areas).

The `character` kind's own fields are name and body (the bare appearance), both required, `items`, and notes, a text for the editor's character view that the cooker leaves out. ENG-SIM adds the daily routine and `pace`, and ENG-PHYS adds `movement`, the character's capsule, speeds, and limits. A character has no dialogue field: dialogue topics name the character instead (ADR-0015). Clothing has no field of its own: it is starting items that begin equipped (see Equipment).

Defining kinds load at Boot (ENG-DATA, Cooked form).

The game registers one unique character entry as the player's. It is the one unique entry that isn't placed: the engine spawns it when a new game starts, at the start position (ENG-WORLD, Place content kind). The bare name `player` in an entity parameter names it.

A unique entry's ID names its entity, so it must not mean anything else in an entity parameter: a unique entry whose ID equals another unique entry's ID in any defining kind, a bound name that a kind's logic binds, such as `user` and `item`, or `player`, is invalid content, and the error names both (ENG-DATA, Condition language).

### Per-entity state

Per-entity state lives in typed components, registered by the engine or the game (ENG-CORE, Component registry). Content reads and changes it through registered query functions and effects, such as `is_locked(door)` and `unlock(door)`, and names a specific entity through an entity value (ADR-0013). There is no second state mechanism and no per-entity variable.

The cost is that each new property needs Rust code, and a mod can't add per-entity state to a template entity. A unique entry can keep state in its own `vars` (ENG-DATA, World-state variables), such as `character.smith.met_player`, so most quest state needs no component.

### Entities that aren't loaded

Consequences reach across the world: a quest can check whether a far-away NPC is dead, or unlock a gate the player isn't near. So query functions and effects work on any persistent entity, loaded or not, and their result doesn't depend on which. The one exception, for an effect, is at the end of this section.

Their code goes through one **entity access** of the world layer, which finds a component wherever the entity is:

| Entity state (ENG-WORLD, Spawning) | Reading a component | Changing a component |
| --- | --- | --- |
| Live | From the ECS. | In the ECS. |
| Stored | Decoded from its stored block. | Writes a new stored block (ENG-SAVE, Capture and write). |
| Pristine | From content. | Writes a stored block with that component, so the entity becomes stored. |
| Destroyed, or "gone" or "unknown" on resolving | Reports it as absent. | Does nothing and logs a warning. |

Each query function states what it returns for an absent entity (see Content interface). "Unknown" also reports the content error of ENG-ARCH-031.

A placed entity in an area that isn't active, because of its condition, or in a region that isn't loaded, behaves as pristine: `exists` is true, and reads and changes go through entity access like any other. A pristine entity's definition is in its defining entry, which is in memory, or inline in its place entry, which may not be. Reading a place entry on demand would make the main thread wait for I/O, which ENG-ASSET-016 rules out for assets and the frame budget rules out here. So the cooker adds a **named-entity table** to the area tables: the definition, with its inline components and `items`, of every placed entity that a condition or effect names. It loads at Boot, the mod cooker rebuilds it, and it grows with what content names, not with the number of placed entities.

A not-loaded carrier's inventory must be found without scanning stored blocks. The **carried index** is a transient map from a carrier's persistent ID to the entities the area record says it carries, built on load and updated by each transfer. A carrier's inventory is that list plus the starting items in its definition, less any whose ID is in the destroyed record. Each of these then goes through entity access.

The cost is one more cooked table, one more index, and a decode for each read of stored state, all of which count toward the content logic budget (ENG-ARCH, Frame budget).

An entity value from a query function, such as `nearby_npcs()`, names a live entity. An effect queued with such a value can run after that entity's area has unloaded and left it pristine. If the entity then isn't in the named-entity table and has no defining entry, so its definition isn't in memory, the effect is dropped with a warning. This takes an effect outliving its area by chance, so it isn't worth holding every definition in memory.

### Items and stacks

The `item` kind's own fields are name, description, icon, mesh, stack limit, tags, `accepts` and `items` (see Container items), slots (see Equipment), and use (see Item use). Everything else is a component. Name and mesh are required, so every item can lie in the world.

An item is one persistent entity wherever it is (ADR-0012). A **stack** is one item entity with a count, so 50 arrows are one entity. Its count is a component, registered as `stack`, which every item entity has, so a changed count is an ordinary delta in a save.

The stack limit defaults to 1, so an item stacks only if its entry says so. A stack count is at least 1.

A moved stack **merges** into a stack that its new carrier already has, if both come from the same entry, neither is equipped, and neither has a changed component other than its count and `Transform`. The receiving stack keeps its ID, and the moved stack is destroyed. What exceeds the stack limit stays a separate stack. A sword with changed durability therefore never merges away, and an item with a stack limit of 1 keeps its identity, which is what quest content relies on. Moving only part of a stack **splits** it: the moved part is a new spawned entity, and the rest keeps its ID and its equipped mark. The moved part copies every component of the stack except its count and the equipped mark, so a changed component, such as durability, travels with it.

A stack limit below 1 is invalid content, and so is a `consume` below 0 or above the item's stack limit.

### Item use

An item entry may have a **use block**:

```toml
[[item]]
id = "healing_draught"
name = "Healing draught"
mesh = "items/draught"
stack_limit = 20
use = { when = "not poisoned(user)", effects = ['game_heal(user, 30)'], consume = 1 }
```

The use operation binds two entity values, `user` and `item`, so logic can name both (ADR-0013). New potions and readable letters therefore need no Rust, and a mod can add them. A game registers a new effect type only when the existing ones fall short.

A use is **unavailable** if the item has no use block, `user` doesn't carry the item at any level, `consume` exceeds the stack's count, or `when` is false. An unavailable use changes nothing, and the screen shows it as such.

Otherwise, the operation queues the effects in order and queues the removal of `consume` as the list's last effect, so the effects still find `item`, even on the last one in a stack. It sends one event, so game systems can react. If the stack has shrunk by the time the removal runs, it removes what is left. Availability counts the `consume` of uses of the same stack that are queued but not yet removed, so two uses of a last potion in one tick give one heal, and the second use is unavailable.

The `when` field is optional, and `consume` defaults to 0.

### Inventories and carrying

An **inventory** is the set of entities whose **carrier** is a given entity. It has no rows of its own (ADR-0012). The area record names a carried entity's carrier (ENG-WORLD, Area record), and while both are live, transient components hold the relation in both directions, as `Parent` and `Children` do (ENG-CORE, Component registry).

Any persistent entity with the carrier component, registered as `carrier`, can carry, which every character has. A chest is a placed entity with that component, and a game can give it to anything but an item: an item carries only through `accepts`, so one with the carrier component in its `components` table is invalid content, and so is an `items` list on a placed entity whose definition has no carrier component. Only items can be carried. The engine sets no limit on an inventory.

#### Container items

A **container item** is an item with an `accepts` list, which can carry items that have at least one of those tags:

```toml
[[item]]
id = "keyring"
name = "Keyring"
mesh = "items/keyring"
tags = ["tool"]
accepts = ["key"]
items = [{ item = "cellar_key" }]
```

Only what `accepts` names can go in, so a keyring holds keys and refuses a sword, whoever is moving it. This applies to effects too, because it is what the entry says the item is. A container item moves with its contents, so a keyring can go into a chest or be dropped, and the keys stay on it. Reads of an inventory count what its container items hold: a key on the player's keyring counts for `has_item(key)`. Items don't move into a container item on their own, so a picked-up key lands in the top level until the player or a game moves it.

A container item can't go inside another container item, so a chain has at most two levels below a carrier that isn't an item: chest, keyring, key. The cooker enforces this: an `accepts` list that matches the tags of any item that has `accepts` is invalid content. The check covers all active content, so a mod can break it. Of the two entries, the later one in load order is the invalid one, and the error names both. Cycles are therefore impossible, and reads stay simple, at the cost that bags inside bags need a change here.

#### Starting items

A **starting item** is an item that content gives a carrier, through the `items` list of a defining entry or of a placed entity (ENG-WORLD, Place content kind). It is pristine until it changes, and needs no area record entry while it stays with that carrier (ADR-0012), so an NPC nobody has looted adds nothing to a save.

A starting item of a placed carrier has a placed ID, derived as in ENG-WORLD (Deriving placed IDs) from the string `<carrier>/<item entry ID>`, where `<carrier>` is the carrier's own `<entry ID>#<name>`, or a container item's own string if it is the carrier. The cooker enumerates these IDs into the placed-ID index. An entry ID can't contain `/`, so the string is unambiguous. It has no position in it, so reordering a list changes no ID, and an item entry appears at most once in a list, which is what `count` is for. A carrier spawned during play has a spawned ID, and so do its starting items, each with an area record entry.

A row's `count` defaults to 1, and one below 1 is invalid content. A row whose `count` exceeds the stack limit gives several stacks. The first has the ID above, and the others append `/2`, `/3`, and so on, so `{ item = "torch", count = 3 }` works with a stack limit of 1. A row that would give more than 1,024 stacks is invalid content.

Starting items come into being when their carrier first spawns, and spawn in the same slice (ENG-WORLD, Spawning).

A starting item that leaves its carrier takes a fresh spawned ID, keeps its state, and puts its old ID in the destroyed record. A later patch that removes the row therefore can't take a looted sword out of the player's inventory (ENG-SAVE, Changed content and mods), and the carrier doesn't get the item back when it spawns again. Nothing is lost, because content has no way to name a starting item by ID: an item that content must refer to is a placed entity of its own.

A unique entry can't appear in `items`, because a template's list repeats with every placement.

A placed entity's `items` add to its defining entry's. The same item entry in both is invalid content. A container item's `items` must match its `accepts`.

#### Transfers

All movement goes through one **transfer** operation of the world layer: pickup, drop, and moving between carriers. It runs these steps:

1. Checks the target's `accepts`, if the target is a container item.
2. For a UI command, runs the **transfer check**, if the game registered one. It can refuse and give a reason to show.
3. Removes the equipped mark of what moves: a whole stack loses its mark, and a split leaves the mark on the part that stays (see Items and stacks).
4. Splits the stack if only part moves, updates the area record, and merges into the target's stacks.

A player's action arrives as a UI command (ENG-ARCH, Logic in content). Only UI commands run the transfer check and the equip check; no effect does, including the effects of a use block that a UI command started, so a quest reward is never lost and the same effect behaves the same wherever it comes from. The cost is that a reward can put the player over a game's limit, which that game must handle.

The engine's UI commands for items each call the operation that the matching effect calls, apart from the checks:

| UI command | Operation |
| --- | --- |
| `pickup(stack, count)` | A transfer of up to `count` of a stack lying in the world to the player. |
| `drop(stack, count)` | A transfer of up to `count` out of the player's inventory into the world. |
| `move(stack, to, count)` | A transfer of up to `count` to another carrier or container item. |
| `equip(stack, slot)` | Equips, through the equip check. |
| `unequip(stack)` | Removes the equipped mark. |
| `use(stack)` | The use operation, with the player as `user`. |

A transfer works on a not-loaded carrier too, through entity access, so `move_items(smith, player, gold, 5)` works wherever the smith is.

A carried entity has no **world presence**: the transient components that draw it and give it collision are removed on pickup and rebuilt on drop, from its entry's mesh. Render and physics therefore need no check for carried entities, and nothing in them knows about carrying.

Dropping places the item in the world in front of the carrier. From there, ENG-WORLD's rules decide its holder, and it stays until game logic removes it (ENG-SAVE, World state in memory).

A stored carrier's drop uses its stored `Transform`, and the item stays stored with the carrier's holder, so it is there when that area loads.

The drop position is 0.5 m along the forward direction, local −Z with Y up, of the nearest carrier up the chain that isn't an item, at its center height. It isn't checked for collision; the physics spec lets the item fall or settle.

Destroying a carrier destroys what it carries, down the chain, matching ENG-SAVE's rule for a dropped carrier. Unloading a carrier stores what it carries with it. A game that wants the items to fall moves them first. A character that game logic treats as dead isn't destroyed by the engine: its entity stays until game logic removes it, so its inventory stays lootable.

### Equipment

Slots are declared in content, as entries of the engine's `slot` kind, and an item's `slots` field lists the ones it fits. Equipping puts an **equipped mark** naming the slot on the item entity. The mark is the only record, so a disabled mod's sword takes nothing else with it. Finding what is in a slot scans the carrier's items, which is a short list.

The mark is the state, and game systems derive what equipping means from it, for example computing a stat bonus from a character's marks when it spawns and when a mark changes. Each change of a mark sends one event, with the item, the carrier, and the slot: equipping, unequipping, a displaced item, a transfer that removes a mark, and an equipped item being destroyed. Spawning, unloading, and loading change no mark, so they send none. An event can be missed (ENG-CORE, Events), and a reader that derives from marks loses nothing. Each game must write that recomputation, but no game state can drift from the marks.

A slot holds one item per carrier, so equipping into a filled slot unequips the item that was there. Only an item its carrier holds directly can be equipped, not one inside a container item. A game may register an **equip check**, which works like the transfer check, for rules such as strength requirements or two-handed weapons.

A character's clothing is starting items with `equipped` set (see Entity definitions), so clothing needs no second mechanism, and armor can be taken from a defeated guard. The cost is a few more entities per NPC, and the renderer must combine worn meshes per character.

The cooker checks `equipped`: the item must list that slot, the row must give one stack, and two rows of a carrier can't fill one slot. The equip check doesn't run at spawn, because content has already said so.

An equipped mark whose slot entry no longer exists, or whose item's `slots` no longer lists it, after a load, a hot reload, or a mod being disabled, is removed with one warning naming the item and the slot. Like other changes on load, this sends no event, and readers that derive from marks recompute from what remains.

An equipped item's world presence comes back in worn form. The animation and effects spec defines how it attaches, and a slot entry names what that spec needs.

A slot entry holds a name for the screens, which is required, and the attachment fields that spec adds. The carrier of an equipped item is a character or anything else with the carrier component.

### Content interface

The engine registers the query functions and effect types below. A game registers more, and any function that reads or changes a component uses entity access.

A parameter's name gives its type: `item` is a reference to an item entry, `slot` to a slot entry, and `entry` to a defining entry, `count` is an integer, and `entity`, `from`, `to`, `user`, and `stack` are entity values, where `stack` is a carried item. So the bound name `item` of a use block is an entity value, and passing it where an item entry is expected is a type error at cook time.

| Query function | Returns | If the entity is absent | Meaning |
| --- | --- | --- | --- |
| `has_item(item)` | Boolean | Not applicable | The player carries at least one, at any level. |
| `item_count(item)` | Integer | Not applicable | How many the player carries, at any level. |
| `carries(entity, item)` | Boolean | False | As `has_item`, for any carrier. |
| `carried_count(entity, item)` | Integer | 0 | As `item_count`, for any carrier. |
| `carried_items(entity)` | Collection of entity | Empty | What it carries directly, in ascending order of persistent ID. |
| `exists(entity)` | Boolean | False | It resolves to loaded or not loaded. |
| `slot_filled(entity, slot)` | Boolean | False | An item is equipped there. |

| Effect type | Meaning |
| --- | --- |
| `spawn_at(entry, entity)` | Spawns a defining entry at an entity's position and orientation, for example a marker's. |
| `give_item(item)` | Gives the player one. |
| `give_items(entity, item, count)` | Gives any carrier that many. |
| `take_item(item)` | Removes one from the player. |
| `take_items(entity, item, count)` | Removes up to that many. Fewer is not an error. |
| `move_items(from, to, item, count)` | A transfer of up to that many. |
| `drop_item(stack)` | Drops one carried stack. |
| `equip(stack, slot)` | Equips a carried item, with no equip check. |
| `unequip(stack)` | Removes its equipped mark. |
| `use_item(user, stack)` | Runs the use operation. |

`has_item(letter)` and `give_item(letter)` cover the player because that is the common case, as ENG-DATA's examples show.

An effect on an absent entity, or that names an entity that can't do what it asks, such as giving to one that has no carrier component, does nothing and logs a warning. So does a `count` of 0 or less. One effect makes at most 1,024 stacks, and the rest isn't given, with a warning, so a mistyped count can't fill the world with entities.

Removal and moves by item entry take the top level before container items, then unequipped stacks before equipped ones, then ascending persistent ID, so the choice is reproducible.

### Hot reload and removed content

A changed defining entry follows the same rules as a place entry (ENG-WORLD, Hot reload), applied to every entity spawned from it, live or stored: components are compared per component, and a changed definition applies to the entity. A changed `items` list works like a place entry's entities, by item entry ID: a removed row despawns that starting item, and a new row spawns it. A changed `count` or `equipped` applies to a starting item that is pristine and with its carrier. An item that has left its carrier has a spawned ID, so no change to a row reaches it. A removed entry that nothing refers to despawns its entities, with a warning (ENG-DATA, Hot reload).

The rules of ENG-SAVE (Changed content and mods) apply to items unchanged. An item whose entry is gone is dropped, with whatever it carries, even game items on a mod's keyring, and every other item stays as it was, equipped or not. This is the point of ADR-0012.

## Requirements

- **ENG-ENT-001** (MUST): A defining entry can be placed and spawned any number of times, and each entity takes its components from the entry.
  - Accept: A test character entry placed 3 times and spawned twice by `spawn_at` gives 5 entities, each with the entry's components and its own persistent ID. The two spawned ones stand at the given entity's position.
- **ENG-ENT-002** (MUST): A defining entry's `components` table sets game components by registered name.
  - Accept: A test game component in a test item and a test character appears on their spawned entities. An unregistered name is invalid content, reported with its position.
  - Refs: ENG-ARCH-015
- **ENG-ENT-003** (MUST): The cook fails if a unique entry is placed more than once.
  - Accept: A test character with `unique = true` placed twice fails the cook with an error naming the entry and both placements.
- **ENG-ENT-004** (MUST): Content names a unique entry's entity by the entry ID.
  - Accept: A condition with a test query function, naming a unique test character by its entry ID, reads that character's entity.
- **ENG-ENT-005** (MUST): The cook fails if a unique entry other than the player's is placed nowhere.
  - Accept: A unique test entry placed nowhere fails the cook with an error naming it.
- **ENG-ENT-006** (MUST): A query function's result doesn't depend on whether its entity is live, stored, or pristine.
  - Accept: A test query reads one component of a named placed entity, first with its area unloaded and the entity pristine, then live, then stored after a change and an unload. The first two results equal content's value, and the third equals the changed value.
- **ENG-ENT-007** (MUST): Apart from ENG-ENT-045, an effect on a not-loaded entity changes it when the effect is applied, as for a loaded one.
  - Accept: With a test gate's area unloaded, a test effect unlocks it. A query in the next tick reads it as unlocked, and when the area loads, the gate is unlocked, with its other components as content defines.
- **ENG-ENT-008** (MUST): Reading or changing a component through entity access makes the main thread wait for no I/O.
  - Accept: With file reads logged per thread, a query, an effect, and `carried_items` on a named pristine placed carrier whose area and place entry aren't loaded log no file read on the main thread. `carried_items` lists its starting items, including those listed inline in the place entry.
  - Refs: ENG-ASSET-016
- **ENG-ENT-009** (MUST): Entity access reports a destroyed, gone, or unknown entity as absent, and an effect on one does nothing.
  - Accept: Each query function that takes an entity, on a destroyed entity, gives the absent result that Content interface lists. A test effect on that entity changes no world state and logs one warning. On an unknown ID, the content error of ENG-ARCH-031 is reported too.
- **ENG-ENT-010** (MUST): The named-entity table holds the definition, with inline components and `items`, of every placed entity that a condition or effect names, and of no other.
  - Accept: In a test with 100 placed entities, of which a condition names 2 and an effect names 1, the table holds those 3. A test mod naming a fourth gets it into the table the mod cooker rebuilds.
- **ENG-ENT-011** (MUST): Apart from a merge (ENG-ENT-014) and a starting item leaving its carrier (ENG-ENT-041), an item keeps its persistent ID and its individual state through pickup, transfer, drop, and save and load.
  - Accept: A placed test item with a changed game component is picked up, moved to a chest, saved, loaded, taken back, and dropped. Its persistent ID and the component's value are the same at each step.
  - Refs: ADR-0012
- **ENG-ENT-012** (MUST): A stack is one entity with a count.
  - Accept: Giving the player 50 of a test item with a stack limit of 50 adds exactly one entity, with a count of 50.
- **ENG-ENT-013** (MUST): No stack exceeds its item's stack limit.
  - Accept: Giving the player 30 of a test item with a stack limit of 20 gives two stacks, of 20 and 10.
- **ENG-ENT-014** (MUST): A moved stack merges into a matching stack of its new carrier, up to the stack limit, and the receiving stack keeps its ID.
  - Accept: Moving 20 of a test item, picked up from the world, to a carrier holding 10, with a stack limit of 50, leaves one stack of 30 with the receiving stack's ID. The moved stack's ID resolves to "gone".
- **ENG-ENT-015** (MUST): Moving part of a stack leaves the rest as the same entity.
  - Accept: Moving 5 of a stack of 20 leaves the original persistent ID with a count of 15, and a new entity with a count of 5. With that stack equipped and a test component changed on it, the 15 keep the mark, and the 5 have no mark and the changed component's value.
- **ENG-ENT-016** (MUST): A starting item of a placed carrier, while it stays with that carrier, adds nothing to a save.
  - Accept: A save made after 20 placed test NPCs with starting items have spawned, with nothing changed, holds no entity and no area record entry for those items. An NPC spawned by `spawn_at` adds one area record entry per starting stack.
  - Refs: ADR-0012
- **ENG-ENT-017** (MUST): A starting item's persistent ID is stable across cooks and independent of its position in the list.
  - Accept: Two cooks and two new games give equal IDs. Reordering the test `items` list leaves them unchanged. Listing one item entry twice is invalid content, reported with its position.
- **ENG-ENT-018** (MUST): Inventory queries count what a carrier's container items hold.
  - Accept: With a test key on a keyring the player carries, `has_item(test_key)` is true and `item_count(test_key)` is 1. `carried_items(player)` lists the keyring and not the key.
- **ENG-ENT-019** (MUST): A container item takes only items with a tag in its `accepts` list.
  - Accept: A test keyring takes a key, and refuses a sword from both a UI command and an effect. A refused move changes no world state, and the effect logs a warning.
- **ENG-ENT-020** (MUST): A container item moves with its contents.
  - Accept: A test keyring with 3 keys is moved to a chest, the chest's area unloads and loads, the game saves and loads, and the keyring is dropped. The keyring holds the 3 keys at each step.
- **ENG-ENT-021** (MUST): Content in which a container item can hold another container item is invalid, and the later of the two entries in load order is the invalid one.
  - Accept: A test item with `accepts = ["bag"]`, where an item tagged `bag` has `accepts`, fails the cook with an error naming both. A test mod adding such an item is the one disabled, and the game's entry stays.
- **ENG-ENT-022** (MUST): A game's transfer check can refuse a player's transfer.
  - Accept: With a test check that refuses every transfer, a UI command to pick up an item changes no world state, and the screen receives the check's reason.
- **ENG-ENT-023** (MUST): Effects skip the transfer check.
  - Accept: With the same test check, `give_item` adds the item.
- **ENG-ENT-024** (MUST): A carried entity has no world presence, and a dropped one has it again.
  - Accept: A picked-up test item is no longer drawn and no longer collides. Dropped, it is drawn and collides, within 1 m horizontally of the carrier. A key dropped from the player's keyring lands within 1 m horizontally of the player.
- **ENG-ENT-025** (MUST): Destroying a carrier destroys what it carries, down the chain.
  - Accept: Destroying a test chest that holds a keyring with a key resolves all three to "gone".
- **ENG-ENT-026** (MUST): The use operation runs an item's effects in order, and only then removes the consumed count.
  - Accept: Using the last one of a test potion whose effect reads `item` reads it without a warning, and the potion is then gone. From a larger stack, the count falls by `consume`.
- **ENG-ENT-027** (MUST): A use block's logic can name the user and the item.
  - Accept: A test NPC using a test potion whose effect names `user` changes the NPC, not the player.
- **ENG-ENT-028** (MUST): A slot holds one item per carrier.
  - Accept: Equipping a second test sword in a filled slot removes the first sword's equipped mark.
- **ENG-ENT-029** (MUST): An item can be equipped only in a slot it lists, and only if its carrier holds it directly.
  - Accept: Equipping a test sword in an unlisted slot, or one that sits in a container item, changes no world state and logs a warning.
- **ENG-ENT-030** (MUST): Equipping changes only equipped marks.
  - Accept: Equipping a test item in the Paused state changes the serialized world state in that item's mark alone. Into a filled slot, it changes that mark and the displaced item's.
  - Refs: ENG-ARCH-022
- **ENG-ENT-031** (MUST): A game's equip check can refuse equipping.
  - Accept: With a test check that refuses every item, a UI command to equip changes no world state, and the screen receives the check's reason. The `equip` effect, and a use block run by a UI command whose effects equip or move an item, equip and move it despite a refusing equip check and transfer check.
- **ENG-ENT-032** (MUST): A transfer of an equipped item removes its equipped mark.
  - Accept: Moving an equipped test sword to a chest leaves it with no equipped mark, and the slot empty.
- **ENG-ENT-033** (MUST): A starting item with `equipped` set is equipped when its carrier first spawns.
  - Accept: A test guard spawns with its armor equipped. After a transfer of the armor to the player, the player can equip it, and the guard's slot is empty.
- **ENG-ENT-034** (MUST): Disabling a mod removes that mod's items from an inventory, with what they carry, and nothing else.
  - Accept: A test player with a test mod's sword equipped, a mod's keyring holding a game key, and 5 game items, one equipped, is loaded with the mod disabled. The sword, the keyring, and the key are gone, the 5 items and the equipped mark remain, and the warnings of ENG-SAVE's resolve rules name them.
  - Refs: ADR-0012
- **ENG-ENT-035** (MUST): A patched defining entry reaches carried and stored entities in components the game didn't change.
  - Accept: A carried test sword with one changed game component loads under a patched entry. The changed component keeps its saved value, and another component takes the patched value.
  - Refs: ENG-SAVE
- **ENG-ENT-036** (MUST): Hot reload of a defining entry applies to every entity spawned from it, live or stored.
  - Accept: Changing a game component in a test item's entry updates a live copy, a carried copy, and one in an unloaded chest within 2 s. Adding a row to a test character's `items` gives a live test character that item in the same time, removing the row removes it, and changing a row's `count` changes a pristine starting stack. An item already looted from that character is unchanged.
  - Refs: ENG-GOAL-008
- **ENG-ENT-037** (MUST): The engine registers the query functions and effect types of Content interface.
  - Accept: The test game has a test for each one, with a carrier that is live and one that is stored.
- **ENG-ENT-038** (MUST): `carried_items` lists entities in ascending order of persistent ID.
  - Accept: Two runs of a test with the same inputs give the list in the same order, and the order doesn't change after a save and load.
  - Why: A quantifier's first match must not depend on the order of arrival (ENG-ARCH-002).
- **ENG-ENT-039** (MUST): The cook fails if an effect spawns a unique entry or an `items` list names one.
  - Accept: Each case fails the cook with an error naming the position.
- **ENG-ENT-040** (MUST): A stack with a changed component other than its count and `Transform`, or an equipped stack, doesn't merge.
  - Accept: With a changed game component on the moved test stack, two stacks remain. With the receiving stack equipped, two stacks remain.
- **ENG-ENT-041** (MUST): A starting item that leaves its carrier takes a fresh spawned ID and keeps its state, and its old ID enters the destroyed record.
  - Accept: A test guard's sword, with a changed game component, is looted and saved. The guard's area reloads, and the guard doesn't have the sword. With its row removed from the guard's `items`, the save loads with the sword in the player's inventory, with the changed component, and with no warning about it.
- **ENG-ENT-042** (MUST): A starting row whose count exceeds the stack limit gives several stacks, each with a stable ID of its own.
  - Accept: `count = 3` with a stack limit of 1 gives 3 stacks with distinct IDs, equal across two cooks. `count = 50` with a limit of 20 gives stacks of 20, 20, and 10. A row that would give more than 1,024 stacks is invalid content.
- **ENG-ENT-043** (MUST): A container item can have starting items, which match its `accepts`.
  - Accept: A test chest with a starting keyring with 2 starting keys spawns all four, and a save made with nothing changed holds none of the three items. A starting key that the keyring doesn't accept is invalid content.
- **ENG-ENT-044** (MUST): The cook fails if `equipped` on a starting row names a slot the item doesn't list, the row gives more than one stack, or two rows of a carrier fill one slot.
  - Accept: Each case fails the cook with an error naming the row. A test equip check that refuses everything doesn't stop a valid row from being equipped at spawn.
- **ENG-ENT-045** (MUST): An effect holding an entity value whose entity has become pristine, with its definition not in memory, is dropped with a warning.
  - Accept: A test effect queued with a `nearby_npcs()` value applies after that entity's area has unloaded and left it pristine. World state doesn't change, and one warning names the entity.
- **ENG-ENT-046** (MUST): A not-loaded carrier's inventory is read without scanning stored state.
  - Accept: With 10,000 stored entities, `carried_items` on a stored test carrier with 5 items decodes at most 5 stored entries and visits no other entry of the stored table, as test counters show.
- **ENG-ENT-047** (MUST): Dropping from a stored carrier leaves the item stored with that carrier's holder.
  - Accept: A test effect drops an item from a stored chest. No entity spawns, and when the area loads, the item lies beside the chest.
- **ENG-ENT-048** (MUST): The cook fails if an item has no name or no mesh.
  - Accept: A test item with no mesh fails the cook with an error naming the entry. So do a test slot with no name and a test character with no name or no body.
- **ENG-ENT-049** (MUST): An unavailable use changes nothing.
  - Accept: Each of these leaves world state unchanged: a test item with no use block, `when` false, `consume` above the stack's count, and a `user` that doesn't carry the item. Two `use_item` effects on the last test potion of a stack, queued in one tick, run its effects once. A test item with `consume` above its stack limit, or a stack limit of 0, fails the cook.
- **ENG-ENT-050** (MUST): Each successful use sends one event.
  - Accept: A test system reads one event per use, naming the user and the item.
- **ENG-ENT-051** (MUST): Each change of an equipped mark sends one event, and spawning, unloading, and loading send none.
  - Accept: Equipping sends one event, equipping into a filled slot two, and moving or destroying an equipped item one each. Sent in Paused, they reach a test system once ticks resume (ENG-CORE, Events). Unloading and reloading the area, and saving and loading, send none.
- **ENG-ENT-052** (MUST): Only items can be carried, and an item carries only through `accepts`.
  - Accept: A test transfer of a non-item changes no world state and logs a warning. A test item with the carrier component in its `components` table is invalid content, and so is a placed test entity without the carrier component that has an `items` list.
- **ENG-ENT-053** (MUST): A count of 0 or less does nothing, and one effect makes at most 1,024 stacks.
  - Accept: `give_items` with a count of 0 and of -1 changes no world state and logs a warning each. With a count of 1,000,000 on a test item with a stack limit of 1, it makes 1,024 entities and logs one warning.
- **ENG-ENT-054** (MUST): Removal and moves by item entry follow one fixed order.
  - Accept: With a test item on the top level, one in a container item, and one equipped, `take_items` removes the unequipped top-level stack first, then the equipped one, then the one in the container item.
- **ENG-ENT-055** (MUST): The engine spawns the game's registered player entry when a new game starts, and the name `player` names it.
  - Accept: A new test game has one entity from that entry, at the start position, and `carries(player, test_item)` reads it. A unique entry named `player` that isn't the registered one is invalid content, and so are a unique test character and a unique test item that share an ID, and a unique test item with the ID `user`.
- **ENG-ENT-056** (MUST): The cooker leaves a character's notes out of cooked content.
  - Accept: A test character's notes text doesn't appear in the cooked package, and it appears in the character view in a development build.
- **ENG-ENT-057** (MUST): An equipped mark whose slot is gone, or that its item no longer fits, is removed on load, hot reload, and mod disable, with one warning and no event.
  - Accept: A save with a sword equipped in a test mod's slot, loaded with the mod disabled, has the sword carried and unequipped, logs one warning naming the sword and the slot, and sends no equip event. Removing that slot from the sword's `slots` by hot reload does the same to a live equipped sword.
- **ENG-ENT-058** (MUST): The engine's item UI commands call the same operations as the matching effects, with the transfer and equip checks.
  - Accept: A `pickup` UI command for 5 of a stack of 20 arrows lying in the world gives the player a stack of 5 and leaves 15 lying; with a test transfer check that refuses it, nothing moves and the screen receives the reason.
- **ENG-ENT-059** (MUST): A placed entity in an area that isn't active, or in a region that isn't loaded, behaves as pristine for queries and effects.
  - Accept: A test chest in an area whose condition is false reads `exists` as true, and `give_items` on it, followed by setting the condition true and running the refresh effect, shows the items in the chest.

## Open questions

None.

## References

None.
