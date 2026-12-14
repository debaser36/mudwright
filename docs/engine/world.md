---
id: ENG-WORLD
title: World and areas
status: review
summary: The world's structure: regions and areas, terrain's place in them, in-place interiors, the place content kind, spawning from place entries, which areas load around the player, the surroundings the player needs, persistent-ID derivation, the area record, and hot reload of places.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-LOOP, ENG-ASSET, ENG-DATA, ADR-0004, ADR-0007, ADR-0009, ADR-0010]
---

# World and areas

## Purpose

ENG-ASSET moves bytes; this spec decides which bytes the world needs. It defines how a world is divided into regions and areas, how content describes them, which areas are loaded around the player, how an area's entities come and go, and how entities keep their identity while their area is not in memory.

## Scope

- In: the region and area model, region travel and leaving the bound, how terrain relates to regions, interiors, the fields of the place and region content kinds, spawning and despawning areas, the load set, the surroundings the player needs (the trigger for Hold, and the world layer's loading status), what lies beyond the loaded areas, persistent-ID derivation, the destroyed record's use when loading, the area record, and hot reload of place entries.
- Out: how the area record and the state of unloaded areas are stored, and the destroyed record's growth (world state and saves spec); per-entity state, items, and inventories (entities and inventories spec); plausible simulation, routines, and which NPCs get full simulation (time and simulation spec); mesh and collision formats (rendering spec, physics and movement spec); the terrain format, its drawing, and hole authoring (terrain spec); editor panels for places (editor spec); mod conflict granularity (mods spec).

## Design

### Overview

| Concept | What it is | Loaded |
| --- | --- | --- |
| World | One or more regions. | Always, as content. |
| Region | One continuous play space with its own origin, terrain, and view distance. | One at a time. |
| Area | One place entry: scenery and entities, with bounds and a load distance. | By distance from the player. |

### Regions and region travel

A world consists of one or more regions. Exactly one region is loaded at a time, the active region, so every entity in memory shares one coordinate origin (ADR-0004), and nothing in the engine ever converts between regions.

Regions connect at authored transition points, such as a mountain pass, a ship, or a cave. Crossing one is a teleport into the other region: the old region's areas unload, the new region's load, and the player waits in Hold until the surroundings they need are loaded (ENG-ARCH, Application states). This is a Hold, not a loading screen, so ENG-GOAL's seamless world holds with one short cut at each crossing.

As the player approaches a transition point, the engine prefetches the far side, so that Hold is usually brief: the target region's terrain, and the assets of the areas that would be required at the target position. The cooker records each transition point's target position in its region's area table, so the prefetch needs no entry of the other region. Prefetching only loads assets; no entity of the other region spawns until the crossing. One prefetch runs at a time, for the nearest transition point whose prefetch distance holds the focus; it loads at background priority and is raised to urgent on crossing, like the groups Hold waits for. The prefetch is released once the focus is past the prefetch distance plus the load set's margin. While it lasts, two regions' assets share memory, so the cooker's worst-case report includes it.

A transition point is a placed entity with a component that names its target region and a target entity there, plus a prefetch distance, default 100 m. The crossing itself is an effect. An NPC changes region only if an effect moves it; entities carried by the player go with the player.

#### Leaving the bound

Every position in a region lies within the bound of ADR-0004, and content validation rejects placements outside it. An entity can still leave at run time, for example by falling through the world after a physics bug.

- The player returns to their last safe position, and a warning is logged. The return is an ordinary teleport, so it enters Hold if that position's surroundings have unloaded. The safe position starts at the spawn or arrival position after a load, a teleport, or a region crossing.
- A game can register an out-of-bounds hook at startup. The bound check calls it for every entity that leaves the bound, the player first, with the entity, and the hook returns whether it handled the case, for example by killing the player. Only for an entity it didn't handle does the engine's rule here apply.
- Any other entity is despawned, with its descendants (ENG-CORE-017), and a warning names it. A persistent entity is recorded as destroyed, so it stays gone. If the player is a descendant of that entity, such as a rider on a mount, the player is detached first and handled as the player.

The cost is that a quest item lost to a physics bug is gone for good, though the log names it. Tracking a safe position for every moving entity, or leaving the rule to each game, would cost more than that rare case is worth.

The last safe position is sampled once per second while the player stands on the ground. The bound check runs in the post-tick phase, on entities whose world transform changed.

### Area model

Each place entry is one area (ADR-0009). The cooker computes the area's 3D bounds as the union of the transformed bounding boxes of its scenery and placed entities, and the area has its own load distance. A sealed cellar may load at 40 m and a hillside at 300 m. An interior visible through a door or window follows the first authoring rule in Surroundings the player needs. An always-loaded area loads with the region and stays until the region unloads. A place entry with no bounds, because it holds nothing, is invalid content unless it is always-loaded.

Bounds are fixed at cook time. An entity that moves out of them stays with its holder area under the rules in Area record.

Areas may overlap. The engine gives overlap no meaning: an area holds what it lists, wherever that lies. A mod therefore adds to a village with a new place entry over it, without replacing the village's entry.

The cooker reports each area's size and the worst-case set of areas loaded at any point in the region, against the memory budgets.

Bounds are an axis-aligned box. The worst case is computed on a 10 m grid of positions at terrain height, or at the bottom of the region's content where it has no terrain, plus the center of every area's bounds, so dungeons below ground and upper floors are sampled too. It ignores conditions, so variant areas count twice and the report errs high. Exceeding a budget is a warning, not an error, because hardware and settings may differ from the reference machine.

### Terrain

A region's terrain is one height grid, loaded whole with the region (ADR-0010). Terrain belongs to the region and not to any area, so the ground exists wherever the region is loaded, and no area provides it. It counts as part of the surroundings the player needs, so a load failure in its collision ends in Main menu (ENG-ASSET-046). Its format and drawing belong to the terrain spec.

Terrain is optional, so a region made only of meshes has none.

### Interiors

Interiors and dungeons sit in place: at their real coordinates in the region, with no separate space behind a door. A door is a real opening, and a dungeon lies below ground, reached through a hole in the terrain (ADR-0010) framed by a mesh. NPCs therefore walk in and out with the same movement and navigation as anywhere else, and the player sees through doors and windows. There is no door-crossing logic anywhere in the engine.

This has costs. A dungeon must physically fit in the region, terrain needs openings, and the rendering spec must handle indoor and outdoor lighting and culling together.

A game that wants a far-off space, bigger on the inside than its entrance, places it elsewhere in the region and links the two with an ordinary teleport, with Hold if its surroundings aren't loaded. This needs no engine feature.

### Place content kind

A place entry holds two lists:

| List | Holds | At run time |
| --- | --- | --- |
| Scenery | Static objects such as rocks, trees, and walls, and static lights, decals, and interior volumes (ADR-0018). Unnamed. | Built into one block per area from the place entry when the area loads, which the world layer hands to render and physics directly. No entities, no state, and nothing in saves. |
| Entities | Named objects that can change, such as a door, an NPC, or a chest. | Spawned as persistent entities (see Persistent entities). |

Spawning an area therefore stays cheap, whatever its object count, and nobody names 3,000 rocks. The cost is two concepts, and anything that must change, such as a breakable door, has to be an entity. Scenery can't be queried by conditions or changed by effects.

A place entry and its fields are:

| Field | Meaning |
| --- | --- |
| Region | The region entry it belongs to. |
| Load distance | In meters, default 300, or a marker that the area is always loaded. |
| Condition | Optional (see Conditional areas). |
| Scenery | A list of items, each a transform and one of: an asset with an optional maximum draw distance, a light, a decal, an interior volume (ADR-0018), or a sound emitter (ADR-0027). |
| Entities | A sub-entry list (ENG-DATA), so the name is the sub-entry ID and other content refers to `village_square#smith_door`. Each has a transform, an optional parent named in the same entry, either a reference to an entry that defines it, such as a character or item, or components by registered name (ENG-ARCH-015), and optionally the items it starts with, which the entities and inventories spec defines. |

All transforms are relative to the region's origin. In a TOML place entry, a transform is `position = [x, y, z]` in meters, an optional `rotation = [x, y, z]` in degrees, applied about Y, then X, then Z, and an optional uniform `scale`. The always-loaded marker is `always_loaded = true`, which takes no `load_distance`. A scenery item is one of an `asset`, a `sound` (ENG-AUD, Ambience), or a `volume`, and an item with more than one is invalid content. An interior volume's `volume` table holds `size = [x, y, z]`, the box's full extent in meters before the item's scale, each above 0; `ambient_color`, a linear color, `[1, 1, 1]` by default; `ambient_intensity` in lux, 0 by default; `exposure_bias` in stops, 0 by default; `directional_off`, false by default; and the reverb fields of ENG-AUD, Reverb. An entity names its defining entry in `defines` and its parent in `parent`; `defines` holds an entry ID, so an ID that entries of two defining kinds share can't be named there, and naming it is invalid content. A transition point is a placed entity with a `transition` table: the target `region`, the `target` placed entity there as `<place>#<name>`, and an optional `prefetch_distance`; content can't set components by name until ENG-ENT, so the table stands in for the component. A **region entry** is an entry of a separate content kind:

| Field | Meaning |
| --- | --- |
| Terrain | Optional; the region's terrain source (ENG-TER). |
| View distance | In meters, default 250, so that areas at the default load distance of 300 m meet the first authoring rule (see Surroundings the player needs). A value that isn't positive, or exceeds the bound of ADR-0004, is invalid content. |
| Sky and weather defaults | As ADR-0018 and ENG-REN define them. |
| Default reverb | As ADR-0027 and ENG-AUD define it. |

Region entries load at Boot, and place entries load on demand (ENG-DATA, Cooked form). So that the engine can check distances without reading every place entry, the cooker builds an **area table** per region: each area's bounds, load distance, condition, and asset list. The mod cooker rebuilds it. ENG-SAVE adds a placed-ID index to these tables.

The new-game start position and teleport targets are placed entities, used as markers. Naming a marker in a dropped place entry is a load failure (ENG-DATA, Validation and invalid content).

#### Conditional areas

A place entry may have a condition, which makes an area's presence depend on world state (ENG-GOAL, World state: content reacts to player choices). A village that burns down is two overlapping areas with opposite conditions. This covers scenery too and needs no per-object logic, at the cost that a variant repeats whatever the two versions share, unless that goes in a third area.

Conditions are checked only at safe moments: when a world loads, on entering a region, and by the **refresh effect**. A condition that names an entity reads it through entity access (ENG-ENT), which works whether the entity is spawned or not, so a check at world load, before any area has spawned, has a defined result. An **active area** is one whose condition held at the last check, or that has none. Between checks, nothing about the set of active areas changes, whatever happens to world state, so the two versions of a village never appear together and walking never changes what a place contains.

A check that changes the result works like any other load-set change. An area that is no longer active unloads at once, and a newly active one enters the load set if it is wanted, with Hold covering any required area left missing. Far from the player, a refresh therefore shows nothing. Near the player, it fades through Hold if a required area is missing. A refresh that only removes an area needs no Hold, so a game covers that with its own fade.

The cost is that a quest step that changes the world must run the refresh effect. If it doesn't, the change waits until the next load or region entry, and a save and load shows it where the running game didn't.

### Load set

The **load set** is the set of areas loaded or loading. The world layer updates it from the area table:

- An area enters when it is wanted (see Surroundings the player needs).
- An area leaves once the focus is further than its load distance plus a margin, or it stops being active, or its region stops being active. The margin keeps an area from reloading when the player walks back and forth along its edge (ENG-ASSET, Lifetime and memory).
- An update requests the new areas' load groups before it drops the old ones, so assets they share stay loaded (ENG-ASSET, Lifetime and memory).
- Areas load at background priority. When Hold is entered, the groups of all the areas the player waits for, and the terrain's, are raised to urgent (ENG-ASSET, Background loading). Loading submits at urgent from the start (ENG-LOOP, Loading).

The load set updates in the post-tick phase in states that run ticks, and once per frame, after step 2, in Loading, Hold, and Edit. Entering Loading or Edit computes it from the start position, so always-loaded areas and required areas load without a tick having run. Paused doesn't update it: the focus doesn't move, and work in progress finishes.

In states that run ticks, the update comes every 15 ticks and after any teleport. Distances are measured from the streaming focus, which is the player unless a game moves it, for example to a cutscene camera, and is the editor camera in Edit. A game moves it with the world layer's call that sets the focus to a position or an entity, or back to the player; the call counts as a teleport of the focus, so the load set updates and the Hold check measures from the new focus at once. The margin is 20 m.

### Spawning

Loading an area runs in these stages:

1. A job reads the place entry.
2. A load group requests the area's asset list.
3. Once the group is ready, step 2 of the frame sequence hands the scenery block to render and physics, then spawns the entities through the command buffer.

An area's entities are those the area record assigns to it, except the ones in the destroyed record. That includes entities that have moved here and excludes placed entities that have moved away. A spawned entity takes its stored state, if it has any, and is marked as teleported (ENG-ARCH, Main loop and timing).

**Entities outside the asset list**: an area's cooked asset list covers its place entry and its routine visitors (ENG-SIM), but an area can also hold entities the cooker never saw, such as an NPC who followed the player and was stored there, or an item dropped there. Their assets are loaded in two ways:

- **Stored entities**: when an area loads, its load group also requests the assets of every entity the area record assigns to it from elsewhere, read from their defining entries. They are ready when the area's other assets are, so the area spawns as it would with a complete list.
- **Run-time spawns**: an entity spawned during play, by `spawn_at` (ENG-ENT), a drop, or game code, spawns at once in the simulation and requests its own assets. Each subsystem attaches its part when the asset is ready: render its mesh instance, physics its collider from a collision asset. The simulation never waits for a disk read, so whether an entity exists in a tick doesn't depend on loading speed.

Until its collider is ready, a loose object stays where it spawned and is not simulated, and an item can't be picked up before its mesh is drawn. A run-time spawn whose assets are already loaded, the usual case for items the player carries, attaches its parts in the frame it spawns.

Spawning is time-sliced like the rest of step 2, at the slice ENG-ARCH's step-2 slice table sets for the state, so in Play and Paused a large area spawns over several frames (ENG-ARCH, Frame sequence). An area counts as loaded once its last entity has spawned and every subsystem has finished its own per-area work in step 2, such as physics inserting the area's scenery colliders (ENG-PHYS, Physics crate and the world layer).

Unloading reverses this: changed state is stored, the entities despawn, scenery is removed, and the load group is dropped. It runs in step 2 and is time-sliced too.

An area moves through these states:

| State | Means | When it leaves the load set | When it is wanted again |
| --- | --- | --- | --- |
| Loading | Its entry and assets are being read. | Its load group is dropped, and late results are discarded. | Not applicable. |
| Spawning | Its entities are spawning in slices. | Spawning stops, and what has spawned unloads. | Not applicable. |
| Loaded | All of it is present. | It starts Unloading. | Not applicable. |
| Unloading | Its entities are despawning in slices. | Not applicable. | Unloading finishes, then it loads again. |
| Failed | Its data or a no-placeholder asset failed. | Not applicable: a failed area is out of the load set, though it can stay wanted. | It loads again only once required, and a failure then is a load failure. |

A failed area drops its load group, which releases its assets, so loading it again reads them afresh even though ENG-ASSET keeps an asset failed until it unloads.

Each persistent entity is in exactly one of these states, so a save taken while an area is partly spawned sees each entity once. A save holds the stored entities and the live ones; the others need nothing, or an entry in the destroyed record.

| State | Means |
| --- | --- |
| Pristine | Placed entities only: defined only by content, with no state of its own. A placed entity is here until it first spawns, and returns here if it despawns unchanged. |
| Live | Spawned in the world. Any stored state ended when it spawned. |
| Stored | Not in the world, with state that differs from content, or moved elsewhere. An entity spawned during play is stored whenever it isn't live, even unchanged, since its record is its only definition. |
| Destroyed | In the destroyed record. |

One entity with its descendants is the smallest unit of a slice. The world state and saves spec defines what counts as changed state.

### Surroundings the player needs

An area is in these relations to the player, measured from the streaming focus to the area's bounds:

| Relation | Holds when | Consequence |
| --- | --- | --- |
| **Wanted** | The area is active, and the focus is within its load distance. | The area enters the load set. |
| **Required** | It is wanted, and the focus is within its load distance minus the **lead**. | The area must be loaded; otherwise the player is held. |

Active always-loaded areas are always wanted and required, as is the active region's terrain. The surroundings the player needs are all required areas and the terrain. This is the loading status the facade reads (ENG-LOOP, Hold).

So Hold fires only if loading has fallen a full lead behind the player. Walking never triggers it while streaming keeps up (ENG-GOAL-007). A teleport or a region crossing puts the player next to unloaded areas at once, so they are required at once (ENG-GOAL-030).

Two authoring rules keep an unloaded area out of sight:

- An area visible from outside has a load distance of at least the region's view distance plus the lead.
- A load distance shorter than the lead leaves no time to load, so it draws a cooker warning. Such an area is required once the focus touches its bounds.

The first rule stays with authors, because the cooker can't tell what is visible from where.

A load failure is what ENG-LOOP defines. A required area whose data or no-placeholder asset fails is one; a wanted area that isn't required yet is logged, enters the Failed state, and loads again when it becomes required (ENG-LOOP, Loading).

The Hold check runs in the post-tick phase of every tick, so Hold takes effect right after that tick (ENG-ARCH-030). It runs again at the start of render-extract in every frame with a world present, outside Edit, so a frame without ticks never draws unloaded surroundings (ENG-LOOP, Hold). It uses the area table and the load set as they stand, and doesn't wait for the next load-set update.

The lead is 3 s at the streaming traversal speed of 12 m/s, so 36 m.

### Beyond the loaded areas

The engine has no far-view system. Each region sets a view distance that stays inside the loaded set, and fog or terrain hides its edge, so an unloaded area is never visible (ENG-GOAL, World streaming). Distant scenery, such as the mountains that bound a region, is an ordinary always-loaded area.

The cost is that a game can't show a far-away town unless it keeps that town loaded. Low-detail stand-ins for unloaded areas could be added later as an optional field, without changing existing content.

### Persistent entities

#### Deriving placed IDs

A placed entity's persistent ID comes from the UTF-8 string `<entry ID>#<name>`, hashed with XXH3-64 (ADR-0006) and the default seed. The low 63 bits are kept, and the top bit is set to mark the ID as placed; spawned IDs leave it clear (ENG-ARCH, Entity identity). The file an entry lives in plays no part (ENG-DATA), and a mod that replaces the entry keeps the IDs of the names it keeps.

Renaming an entity, or moving it to another place entry, gives it a new ID, and references to the old one resolve to "unknown" (ENG-ARCH-031). That is an authoring cost the editor can soften with a rename that updates references.

Scenery has no persistent ID, and neither do entities that nothing can save or reference.

#### Area record

World state records the **holder area** of each persistent entity (ENG-ARCH, Entity identity). The world state and saves spec stores this; the rules below decide what it says.

| Case | Holder area |
| --- | --- |
| Placed entity, never moved | Its place entry's area. |
| Moving live entity | The nearest loaded area, measured from the entity's position to the area's bounds. Always-loaded areas don't count, so a backdrop whose bounds span the region holds nothing. Standing inside several areas is a tie at distance 0. A tie keeps the current holder if it is one of them, and otherwise goes to the entry ID that sorts first, comparing the IDs' bytes. |
| Live entity with no loaded area to go to | The region. It stays live while within the default load distance of the focus, and passes to a loaded area as soon as one exists. Beyond that distance, or when the region stops being active, it is stored, with the nearest area in the area table as its holder. |
| Entity spawned during play | Set by the same rules at spawn. |
| Stored entity moved by plausible simulation | The area the time and simulation spec sets, through an engine operation that moves a stored entity. If that area is loaded, the entity spawns there. |
| Entity carried by another | None. The record names the carrier, and the entity follows it. The entities and inventories spec defines carrying. |
| Child of a persistent entity | Its parent's holder, so a family stores and spawns as one unit. An entity with both a parent and a carrier follows its carrier. |
| Player | None. The player never unloads while a world is present. |

A **moving entity** is a live persistent entity that isn't carried and has no persistent parent, whose position changed since its last check. A **loaded area** here is one in the Loaded state; Loading, Spawning, Unloading, and Failed areas don't count. The check runs for moving entities about once per second, and for all of an area's live entities just before it unloads, so nothing is stored merely because the periodic check hadn't reached it. Only loaded areas count, so an NPC isn't held by an unloaded cottage it walks past.

An NPC following the player out of a village therefore passes to whichever loaded area is nearest, or to the region in open wilderness, and never vanishes beside the player. Overlap and gaps need no extra rules. The cost is a periodic distance check for each moving entity, and an NPC can despawn a little earlier or later than the eye expects, which stays out of sight as long as the authoring rules hold. A stored wilderness NPC also returns only when its holder area loads, even if the player passes closer to where it stood.

An entity whose holder unloads is stored, and it stays where it stood until something moves it. Loading an area skips placed entities in the destroyed record (ENG-ARCH, Entity identity).

### Hot reload

A changed place entry follows ENG-DATA (Hot reload). Its reload function rebuilds the scenery block and matches entities by name, comparing each definition per component. The rules below implement ENG-DATA's running-state rule (ENG-DATA-013, ENG-DATA-014):

| Entity | Result |
| --- | --- |
| No component changed | Nothing happens. |
| Components changed | The new values apply to the entity, live or stored, and all its other state stays. Destroyed stays destroyed. |
| Name removed | Despawned if live, dropped from the stored state if stored. Its running state ends with a warning. Destroyed stays in the destroyed record. |
| New name | Spawned, if the area is loaded; otherwise nothing happens until the area loads. |

Moving a chest in the file therefore shows at once and keeps the chest's contents, and a killed NPC stays dead. An edit to a component that also changes at run time overwrites the run-time value, so moving an NPC's placed position moves the NPC.

Bounds and load distance take effect at the next load-set update. A changed condition takes effect at the next check, since an edit is not a safe moment. A changed place entry that isn't loaded updates the area table and its stored entities by the same rules. A new place entry's condition is checked as it is applied. A removed place entry removes its entities as removed names are, and its area unloads.

A changed region entry applies its view distance, and its sky and weather defaults, at once. A changed terrain follows ENG-ASSET (Asset hot reload).

Components are compared by their cooked bytes. An entity that takes its definition from another entry, such as a character, follows that kind's reload rules for changes to that entry.

## Requirements

- **ENG-WORLD-001** (MUST): Exactly one region is loaded at a time.
  - Accept: A test crosses between two test regions 20 times. After each Hold ends, every loaded area and entity belongs to the target region, apart from entities carried by the player.
- **ENG-WORLD-002** (MUST): Crossing a transition point holds the player in Hold, not Loading, until the target's surroundings are loaded.
  - Accept: Crossing in the test game enters Hold and returns to Play. Loading is never entered, and the world-state variables and the in-game clock are the same before and after.
- **ENG-WORLD-003** (MUST): Approaching a transition point prefetches the far side's assets without spawning its entities.
  - Accept: Inside the prefetch distance, an I/O counter shows the target region's terrain and required areas' assets loaded, while no entity of the target region exists. With the prefetch complete before a following crossing, its Hold ends within 1 s of the crossing in the test region, a test size. Between two transition points whose prefetch distances overlap, only the nearer one's target is prefetched.
- **ENG-WORLD-004** (MUST): A player who leaves the bound returns to their last safe position, unless a game overrides this through the event.
  - Accept: Disabling the ground under the test player until they cross the bound puts them within 1 m of the last recorded on-ground sample, and logs one warning. Doing so right after a teleport puts them within 1 m of the arrival position. With a test hook that reports the case as handled, the player stays where the hook puts them. A test player riding a test mount that falls through the world is detached and returned to the last safe position, and the mount is despawned.
- **ENG-WORLD-005** (MUST): Any other entity that leaves the bound is despawned, and a persistent one is recorded as destroyed.
  - Accept: A test item dropped through the world despawns at the bound, with one warning naming it. Its persistent ID then resolves to "gone", and the item doesn't return when its area reloads.
- **ENG-WORLD-006** (MUST): Content that places anything outside the bound is invalid content.
  - Accept: A test entity and a test scenery object placed at 4001 m on one axis are each reported as invalid content, naming the location, at cook time and at load time.
  - Refs: ADR-0004
- **ENG-WORLD-007** (MUST): The test game includes a region that reaches the bound.
  - Accept: A scripted 100 m walk and fight within 10 m of the bound never fires the bound rules. The walk's end position differs from the same script run at the region's origin, offset by the same distance, by at most 5 mm. The distance and tolerance are test sizes.
  - Refs: ADR-0004
- **ENG-WORLD-008** (MUST): The cooker computes each area's bounds from its contents.
  - Accept: Moving one test entity 50 m past a test area's edge grows the area's cooked bounds to include the entity's whole bounding box, with no other change to the entry.
  - Refs: ADR-0009
- **ENG-WORLD-009** (MUST): An area loads when the streaming focus comes within its load distance.
  - Accept: With test areas with load distances of 40 m and 300 m, the player's approach starts each area's load within one load-set update of crossing that distance.
- **ENG-WORLD-010** (MUST): An always-loaded area is loaded for as long as its region is active.
  - Accept: After a fresh Loading with no tick run, a test area marked always-loaded is loaded when Play begins, and it stays loaded while the player crosses the region.
- **ENG-WORLD-011** (MUST): Overlapping areas load independently and neither affects the other.
  - Accept: A test mod adds a place entry overlapping an unchanged game area, and both areas' entities appear. Disabling the mod removes only the mod's entities.
  - Refs: ADR-0009
- **ENG-WORLD-012** (MUST): The cooker reports each area's size and the worst-case loaded set in a region.
  - Accept: The cook of a test region lists each area with its size, and the worst-case set of areas with its total. A test region whose worst case exceeds the RAM budget produces a warning naming the position. A test dungeon area 60 m below a town, with a 40 m load distance, appears in the worst-case set of a position inside it.
- **ENG-WORLD-013** (MUST): A region's terrain stays loaded until the region unloads.
  - Accept: A walk across the whole test region reads no terrain data after Hold ends, as an I/O counter shows, and the terrain is released after the next crossing.
  - Refs: ADR-0010
- **ENG-WORLD-014** (MUST): An NPC enters and leaves an interior with the same movement as anywhere else, without a teleport.
  - Accept: A test NPC whose routine leads through a doorway into an in-place interior is never marked as teleported on the way, and is visible through the open door throughout.
- **ENG-WORLD-015** (MUST): Scenery creates no entities and adds nothing to world state.
  - Accept: Adding 3,000 scenery objects to a test area leaves the entity count and the serialized world state unchanged, and the objects are visible and collidable.
- **ENG-WORLD-016** (MUST): The player is held in the first tick in which a required area or the region's terrain is not loaded.
  - Accept: With a read delay injected on a test area, a walking player enters Hold in the tick in which they come within load distance minus lead. With a read delay on the terrain and every area ready, Hold after a crossing lasts until the terrain is loaded.
  - Refs: ENG-GOAL-007, ENG-GOAL-030
- **ENG-WORLD-017** (MUST): The cooker warns about a load distance shorter than the lead.
  - Accept: A test area with a load distance of 20 m produces a warning naming the entry, and its area becomes required when the player touches its bounds.
- **ENG-WORLD-018** (MUST): An area stays loaded until the player is past its load distance by the margin.
  - Accept: A player walking back and forth across a test area's load distance by 10 m for 60 s causes one load and no unload, as an I/O counter shows.
- **ENG-WORLD-019** (MUST): A load-set update requests new areas before it releases old ones.
  - Accept: Two test areas share a texture. Crossing from one to the other with the texture in both reads its base part once, as an I/O counter shows.
  - Refs: ENG-ASSET
- **ENG-WORLD-020** (MUST): An area whose condition was false at the last check isn't wanted, and a change of world state alone changes no area.
  - Accept: With a test variable false, an area conditioned on it doesn't load with the player inside its bounds. Setting the variable true changes nothing, including after walking away and back. Loading a save of that state, entering the region again, or running the refresh effect then makes it active.
- **ENG-WORLD-021** (RETIRED): Replaced by ENG-WORLD-020 and ENG-WORLD-022; conditions are checked only at safe moments, so there are no stale areas and nothing to block.
- **ENG-WORLD-022** (MUST): The refresh effect re-checks conditions, unloads areas that are no longer active, and loads newly active ones that are wanted.
  - Accept: Two overlapping test areas with opposite conditions: flipping the variable and running the effect with the player inside enters Hold and ends with the new area loaded and the old one gone, and no frame draws both. The same with the player beyond both load distances enters no Hold.
- **ENG-WORLD-023** (MUST): Spawning an area skips entities in the destroyed record.
  - Accept: Destroying a test entity, unloading its area, and loading it again doesn't spawn the entity, and resolving it reports "gone".
  - Refs: ENG-ARCH-017
- **ENG-WORLD-024** (MUST): Every persistent entity is exactly one of pristine, live, stored, or destroyed.
  - Accept: Saves taken in every frame of a partly spawned test area, with one entity in each state, each load to a world with every entity of the area present exactly once, or absent if destroyed, with its state at the time of the save. An unchanged entity spawned during play, whose area unloads, is stored, and returns when the area loads.
- **ENG-WORLD-025** (MUST): Wherever ENG-ARCH's step-2 slice table gives the 1.0 ms per-frame slice, spawning and unloading an area are time-sliced at that slice (ENG-ARCH, Frame sequence).
  - Accept: A test area of 5,000 entities spawns over several frames, none of them a hitch, while ENG-ASSET-028 holds, in Play and in Paused. In Hold, the same area spawns in one pass.
- **ENG-WORLD-026** (MUST): A placed entity's persistent ID is the XXH3-64 hash, with the default seed, of the UTF-8 string `<entry ID>#<name>`, with the top bit set.
  - Accept: A test computes the IDs of 1,000 entry and name pairs in Linux and Windows builds. Both match values computed independently by a reference XXH3 tool, and the top bit is set on each.
  - Refs: ENG-ARCH-025
- **ENG-WORLD-027** (MUST): A moving persistent entity's holder area is the nearest loaded area that isn't always-loaded.
  - Accept: A test NPC walks with the player from one area across a gap into another. Its holder changes while both are loaded, and the NPC is present throughout. An NPC walking past an unloaded test cottage keeps its holder. An NPC inside two overlapping areas, neither its holder, goes to the entry ID that sorts first on every run. An NPC next to an area that is still Spawning, Unloading, or Failed doesn't pass to it.
- **ENG-WORLD-028** (MUST): An entity whose holder area unloads is stored, and it returns with that area, where it stood.
  - Accept: A test NPC stops at a position, its area unloads and reloads, and the NPC stands at that position with its state, resolving to "not loaded" in between.
  - Refs: ENG-ARCH-017
- **ENG-WORLD-029** (MUST): A stored entity moved to a loaded area spawns there.
  - Accept: Moving a stored test NPC to a loaded area spawns it at the given position by the end of the next frame's step 2, and its holder area is that area.
- **ENG-WORLD-030** (MUST): An entity carried by another follows its carrier, whatever area it came from.
  - Accept: A test item picked up in one area and carried to another stays with the player while its first area unloads. It isn't stored and doesn't respawn in that area.
- **ENG-WORLD-031** (MUST): Hot reloading a place entry applies only the changed components, to live and stored entities alike, and keeps all other state.
  - Accept: With two test NPCs, one of them killed, and a chest holding an item in one area, moving the chest in the file shows the new position within 2 s, and the chest still holds the item. The live NPC's state is unchanged, and the killed NPC stays dead after a change to its definition. Removing the live NPC's name despawns it and logs a warning. Removing the name of a stored NPC drops its stored state with a warning, and removing the killed NPC's name leaves its ID in the destroyed record.
  - Refs: ENG-GOAL-008, ENG-DATA-013, ENG-DATA-014
- **ENG-WORLD-032** (MUST): Hot reloading a place entry updates its scenery in the running game.
  - Accept: Adding one rock to a loaded test area's scenery shows it within 2 s, collidable, without a restart.
  - Refs: ENG-GOAL-008
- **ENG-WORLD-033** (MUST): A failed load of a region's terrain collision is a load failure.
  - Accept: Crossing into a test region with a corrupted collision grid ends in Main menu with an error naming the file, and the process keeps running.
  - Refs: ADR-0010, ENG-ASSET-046
- **ENG-WORLD-034** (MUST): An area that isn't required yet doesn't hold the player.
  - Accept: With a read delay injected on a test area, a player who stops 1 m further out than load distance minus lead stays in Play for 60 s.
  - Refs: ENG-GOAL-007
- **ENG-WORLD-035** (MUST): The load set is computed on entering Loading and Edit, and every frame in Loading, Hold, and Edit, without ticks.
  - Accept: A new game, a loaded save, and entering Edit each load the required and always-loaded areas at their start position. In Edit, moving the camera 500 m loads the areas around it.
- **ENG-WORLD-036** (MUST): An area that leaves the load set mid-load or mid-spawn stops, and an area wanted again during unloading finishes unloading before it loads.
  - Accept: A test area left during its load drops its group with no entity spawned. Left during a slice, it ends with no entity of its own and no scenery. Wanted again during unloading, it ends loaded with each entity present once.
- **ENG-WORLD-037** (MUST): A wanted area that failed is loaded again once it becomes required, reading its assets afresh.
  - Accept: With a test area's collision mesh corrupted, approaching logs one error and Play continues. With the file restored before the player becomes close enough to require it, the area loads and no load failure occurs. Left corrupted, reaching that distance ends in Main menu with an error.
  - Refs: ENG-LOOP
- **ENG-WORLD-038** (MUST): A place entry with no bounds is invalid content, unless it is always-loaded.
  - Accept: An empty test entry is reported as invalid content, naming the entry, at cook time and at load time. The same entry marked always-loaded is valid.
- **ENG-WORLD-039** (MUST): A live entity with no loaded area to go to is held by the region and stays live within the default load distance of the focus.
  - Accept: A test NPC follows the player from a village 500 m into wilderness with no areas. The village unloads and the NPC stays beside the player. When the player teleports away, the NPC is stored, and its holder is the nearest area in the area table.
- **ENG-WORLD-040** (MUST): Holder areas are re-checked for an area's live entities just before it unloads.
  - Accept: A test NPC is moved next to a loaded area in the tick before its old area unloads, and passes to the loaded area without despawning.
- **ENG-WORLD-041** (MUST): An entity spawned during play gets a holder area at spawn.
  - Accept: A test item dropped in a loaded area is held by that area, and after the area unloads and reloads, the item is there.
- **ENG-WORLD-042** (MUST): A prefetch is released once the focus is past the prefetch distance plus the margin.
  - Accept: Approaching a transition point and turning back releases the prefetched terrain and assets, as the asset memory counter shows, and doesn't cross.
- **ENG-WORLD-043** (MUST): An area's load group includes the assets of the stored entities its area record assigns to it from other areas.
  - Accept: A test NPC whose mesh is used by no other entry follows the player into a test area, is stored there, and the area unloads. When it loads again, the NPC's mesh is loaded before the area counts as loaded, and the NPC is drawn in the first frame it is spawned.
- **ENG-WORLD-045** (MUST): Setting the streaming focus updates the load set and the Hold check from the new focus at once.
  - Accept: Moving the focus to a position 1 km from the player starts loading the areas there within the frame of the call, and Hold is entered if their required areas aren't loaded. Setting it back to the player loads the player's surroundings the same way.
- **ENG-WORLD-046** (MUST): A region entry whose view distance isn't positive, or exceeds the bound, is invalid content.
  - Accept: Test region entries with view distances of 0 and 5,000 m are each reported as invalid content naming the entry, at cook time and at load time, and one without a view distance uses 250 m.
- **ENG-WORLD-044** (MUST): A run-time spawn exists in the simulation from the tick that spawns it, whether or not its assets are loaded.
  - Accept: With asset reads delayed by 500 ms through a test hook, `spawn_at` of an entry whose assets aren't loaded makes the entity visible to a condition in the next tick; its mesh is drawn once the delayed read completes.

## Open questions

None.

## References

None.
