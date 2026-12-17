---
id: ENG-PHYS
title: Physics and movement
status: review
summary: The physics crate: physics library, colliders and the collision asset kind, collision layers and queries, character movement, loose objects, navigation and the route graph, determinism, streaming and hot reload, and the physics budget split.
depends: [ENG-ARCH, ENG-CORE, ENG-ASSET, ENG-WORLD, ENG-ENT, ENG-SIM, ENG-LOOP, ENG-PLAT, ENG-REN, ADR-0004, ADR-0010, ADR-0013, ADR-0014, ADR-0018, ADR-0019, ADR-0020]
---

# Physics and movement

## Purpose

Specifies collision, character movement, and navigation: how the world's static geometry, terrain, and entities collide, how characters move through it, and how NPCs find their way. It fulfills the movement capability of ENG-GOAL and the route contract that ENG-SIM (Routes) places on this spec.

## Scope

- In: the physics crate and its boundary with the world layer; the physics library; colliders for scenery, terrain, and entities; the collision asset kind; collision layers and the query API that other subsystems use; the character controller and its movement modes; water bodies; loose objects; triggers; the navmesh, authored navigation links, doors, local avoidance, and the route graph; determinism and what saves hold; streaming and hot reload of physics and navigation data; the split of the physics and movement budget.
- Out: the terrain format and its cooking (terrain spec, ADR-0010); ragdolls (animation and effects spec); hit detection, projectiles, and combat AI (combat spec), which build on the query API; daily routines and selection for full simulation (ENG-SIM); ladders, climbing, mantling, and any other movement mode a game adds.

## Design

### Overview

Physics covers three things:

| Part | What it does |
| --- | --- |
| Collision | Static scenery, terrain, and entities have colliders; other subsystems ask the physics world questions such as "what does this ray hit?" |
| Movement | A character controller moves the player and fully simulated NPCs through the world, and loose objects fall and tumble as rigid bodies. |
| Navigation | A navmesh built at run time around the player, with authored links, lets fully simulated NPCs find paths; the region's cooked route graph serves reduced simulation and derived positions (ENG-SIM). |

### Physics library

The physics crate builds on rapier3d at a pinned version, and no rapier or parry type appears in its public API (ADR-0019). Where rapier's character controller falls short, such as moving platforms, pushing loose objects, and pushing out of overlaps, this spec defines the behavior and the crate implements it.

### Physics crate and the world layer

The physics crate sits in layer 2 and doesn't depend on the ECS (ENG-ARCH, Crate layering). It holds one physics world for the active region, and offers its services through its own types. The world layer connects it to the ECS. It reads components and hands the physics crate what it needs, then writes the results back to components.

| Physics crate (layer 2) | World layer (layer 3) |
| --- | --- |
| Bodies and colliders, the solver, the character controller, queries, navmesh tiles and their builds, path planning, the crowd, the route graph and route reads. | Physics components and their sync, the movement intent, the player-movement system, the door and trigger state machines, NPC door use, conditions and effects (ADR-0003), and every system named below. |

Bodies reach physics by two paths:

| Source | Becomes | Path |
| --- | --- | --- |
| The region's terrain | One static height-field collider (ADR-0010) | Inserted directly when the region becomes active. |
| An area's scenery block | One static collider per asset item. Lights, decals, and interior volumes have no collision (ADR-0018). | Inserted directly in frame step 2, in the same time slices as the area's entities (ENG-WORLD, Spawning). Scenery has no entities, so it never passes through the ECS. |
| An entity with world presence and a collision asset | A body of the kind its components ask for | Created by Sync in (P1) when the collider component is added, and removed through the removal log (ENG-CORE, Change detection). |

"Frame step 2" below means step 2 of the frame sequence, which applies worker results (ENG-ARCH, Frame sequence). The tick's own physics steps are named P1 to P6.

Within the tick phase, physics runs these engine systems, in this order (ENG-ARCH, Data model):

1. **P1, Sync in**: create and remove entity bodies; copy the transforms of kinematic bodies moved by code since the last tick; apply door requests.
2. **P2, Navigation**: plan queued paths, update NPC door use, and update the crowd, whose output velocity becomes each navigating NPC's movement intent.
3. **P3, Characters**: each character controller moves its capsule by the character's movement intent.
4. **P4, Step**: the solver advances loose objects and moving platforms by one tick.
5. **P5, Triggers**: enter and exit are detected, and their effects queued.
6. **P6, Sync out**: the new transforms of characters, loose objects, and moving platforms are written to their components, with the state a save holds (see Determinism and saves).

Game systems that decide movement run before P1: AI sets an NPC's navigation target or its intent, and the player-movement system sets the player's intent. Transform propagation runs in post-tick as usual (ENG-ARCH, Frame sequence).

Each character has a **movement intent** component: a desired horizontal velocity, a vertical axis for swimming up and down, and jump and crouch requests. The controller never reads input itself, so the player and NPCs move through the same code. An NPC with a navigation target gets its intent from the crowd in P2; AI that sets the intent itself clears the target. The player's intent comes from the engine's **player-movement system**, which turns bindings into intent relative to the camera: two move axes, jump, crouch, and a run toggle (ENG-PLAT, Bindings). While swimming, holding jump rises and holding crouch dives. It is an ordinary engine system, so a game can remove it and register its own, for example for a first-person camera.

The intent's form keeps root motion and knockback possible: a displacement in place of the velocity, which the speeds don't limit, with a turn about the vertical axis, or an external velocity added to it. The animation and effects spec and the combat spec decide whether to use them.

Frame step 2 has one shared budget of 1.0 ms in 99 % of frames (ENG-ASSET-028), which physics work shares with spawning and asset results. Physics designs against a target of 0.5 ms of it: up to 0.3 ms inserting or removing scenery colliders, and up to 0.2 ms gathering tile input and adding finished tiles. ENG-ASSET-028 stays the binding limit. A large area's colliders therefore arrive over several frames, at least 50 per frame, so an area of 3,000 colliders is in within 60 frames. The area counts as loaded only once all of them are in (ENG-WORLD, Spawning).

### Rigid bodies

The engine simulates three kinds of body:

| Kind | Moved by | Used for |
| --- | --- | --- |
| Static | Nothing | Scenery, terrain, static entities. |
| Kinematic | Code, through the character controller or by setting its transform | Characters, doors, moving platforms. |
| Dynamic | The solver: gravity, contacts, impulses | Loose objects: dropped items, knockable props. |

Content makes an entity a static body, such as a barricade that an effect removes, with the component `static_body`. Its collider comes from the collision asset of its mesh's file, as a door's does (see Doors), and follows the transform that code or an effect sets.

Ragdolls are not specified here. The design keeps them possible: the library choice supports jointed dynamic bodies, and the animation and effects spec owns them if they are added.

### Collision shapes

Collision comes from the same glTF files as render meshes. The cooker turns each into a **collision asset**, an asset kind that physics registers (ENG-ASSET, Asset kinds), and the asset has no placeholder (ENG-ASSET, Failure handling). It is the sub-asset `collision` of its file, such as `models/rock#collision`, so whatever names a mesh file also has its collision.

- **Authored**: a glTF file may contain collision meshes, marked by name prefix: `UCX_` for a convex hull, `UTM_` for a triangle mesh. When it has any, they are the collision and the render mesh is ignored for collision.
- **Generated**: without authored collision, the cooker generates it from the render mesh: a triangle mesh for scenery and other static or kinematic bodies, and a convex hull for loose objects. The asset holds both, and a body takes the one its kind needs.

A collider takes the uniform scale of its entity's or scenery item's world transform when it is created, and a later change of that scale recreates it. A primitive (see below) is the bounding box, sphere, or capsule of its node's mesh, in the node's space. A file may mix `UTM_` and `UCX_` nodes only where it is used for a static or kinematic body.

Asset packs therefore collide without extra work, and an author who needs a simpler shape, such as a fence that shouldn't snag characters on every plank, adds one to the file.

Collision meshes are never drawn: the cooker leaves every prefixed node out of the render mesh asset (ENG-REN, Asset kinds), and a prefixed node's children are neither drawn nor collision. Several `UCX_` hulls in one file form one compound shape. A dynamic body can't use a triangle mesh, so a `UTM_` mesh in an asset used as a loose object is invalid content, reported at cook time. A triangle mesh has no inside either, so a trigger or water body whose shape is a collision asset takes its authored convex hulls and primitives, or its generated convex hull as a loose object does. An asset with a `UTM_` mesh used as such a volume is invalid content too, reported at cook time.

The prefixes follow Unreal's convention, so assets exported for Unreal work unchanged. Primitive prefixes (`UBX_` for boxes, `USP_` for spheres, `UCP_` for capsules) are accepted too. A generated triangle mesh is the full-detail render mesh, simplified with meshoptimizer to a Hausdorff distance of at most 2 cm from it. Simplification may close gaps narrower than that, which no character fits through anyway. A loose object's convex hull has at most 64 vertices. A `UCX_` node's mesh may have at most 4,096 vertices, so that its hull cooks within the cook budget (ENG-MOD, Budget); one with more fails the cook, naming the node.

### Collision layers and queries

Every collider belongs to one **collision layer**, and each layer has a list of layers it collides with. The engine defines its layers, and a game registers more at startup:

| Layer | Collides with | Detects without colliding |
| --- | --- | --- |
| World: terrain, scenery, static and kinematic entities | Character, loose object | Nothing |
| Character | World, character, loose object | Nothing |
| Loose object | World, character, loose object | Nothing |
| Trigger | Nothing | Character, loose object |
| Water | Nothing | Character, loose object |

So a door or platform moving through a trigger or water body never enters it. Collision is mutual: a layer a game registers collides with the layers it lists, and they with it, so a game layer that lists only the world layer stops on terrain and scenery without any engine layer listing it.

Other subsystems, such as combat, interaction, and AI, ask questions through **queries**: a ray cast, a shape cast with a sphere, capsule, or box, and an overlap test. Each takes a layer filter and entities to exclude, such as the asker. A hit names what was hit: an entity, a scenery item of an area, or the terrain, with the point and the surface normal. Queries read the state after the last step and run on the main thread, like everything that reads the world (ENG-ARCH, Threading).

There are at most 32 layers in all, which fits rapier's 32-bit collision groups. A hit on scenery carries the item's collision asset ID, so a game can, for example, choose a footstep sound by asset; a hit on the terrain carries the strongest terrain layer at the hit point (ENG-TER, Collision). A per-surface material tag on collision assets is left to the audio spec.

### Character movement

The engine's character controller provides these movement modes: walking, running, jumping, falling, climbing stairs and slopes, swimming, and crouching. Ladders, climbing, and mantling are not engine modes; a game that wants them adds them.

The controller is kinematic. It moves a capsule by sweeping it through the world and sliding along what it hits (collide and slide), rather than pushing a dynamic body with forces. This gives exact control over speed, stopping, and step height, which is what RPG movement expects.

The controller applies gravity itself, snaps to the ground when walking down slopes and stairs so the character doesn't hop (but falls off a drop deeper than its step height), and reports each character's state: grounded, falling, swimming, or crouching, and the ground it stands on. On landing it sends an event with the **impact speed**: the character's downward speed at the start of the tick in which it touches ground. The engine has no health (ENG-ENT, Engine and game), so fall damage is the game's.

A character entry sets its capsule size, speeds, jump height, and limits in its optional `movement` table, whose keys `radius`, `height`, `crouched_height`, `walking_speed`, `running_speed`, `crouched_speed`, `swimming_speed`, `jump_height`, `step_height`, and `max_slope`, in degrees, are the settings in the table below. Each must be positive, and the slope below 90°. A game sets defaults for all of them at registration, and the engine has defaults of its own; what an entry leaves out comes from the game's. The controller computes a jump's launch speed so that the apex, as integrated tick by tick, equals the jump height. A crouched character stands up only once there is room. A slope steeper than the limit makes the character slide down.

Gravity is integrated once per tick with semi-implicit Euler, so a test computes expected values tick by tick, not from the closed-form fall.

| Setting | Engine default |
| --- | --- |
| Gravity | 9.81 m/s² |
| Capsule radius, height | 0.3 m, 1.8 m |
| Crouched height | 1.2 m |
| Walking speed | 1.4 m/s, the routine pace of ENG-SIM (Reduced simulation) |
| Running speed | 5.0 m/s |
| Crouched speed | 1.0 m/s |
| Swimming speed | 1.5 m/s, horizontal and vertical |
| Jump height | 1.0 m |
| Step height | 0.35 m |
| Steepest walkable slope | 45° |

#### Overlap and push-out

A capsule can come to overlap solid geometry or another character without moving into it: a teleport onto an occupied spot, an NPC that enters full simulation in a doorway or inside another NPC after walking through it under reduced simulation, or a hot-reloaded collider. Whenever the controller finds its capsule overlapping at the start of a move, it first pushes the capsule out along the shortest way, at most 2 m/s, before applying the intent. When two characters overlap, each covers half the distance, each at most 2 m/s. Two capsules whose axes coincide, which have no shortest way, separate along the region's x axis: the one with the higher persistent ID toward +x. So overlapping characters separate within a second, and nothing pops visibly.

The terrain's height field is a surface, not a solid, so a capsule wholly beneath it touches nothing, and the shortest way out of one partly beneath it can lead down. A character inside the ground after a hot reload raises the terrain around it (ENG-TER, Hot reload) is therefore pushed straight up instead, at most 2 m/s, onto the new surface, with no gravity and no intent until it stands there. The world layer names these characters at the swap: those whose feet were on or above the old ground and are below the new one, which leaves out a character in a cave beneath the terrain.

A capsule that can't get free within 2 s, for example inside a closed room's wall, is moved to the nearest navmesh point within 10 m where it fits, with the teleported mark (ENG-ARCH, Main loop and timing), and a warning names it. A point fits where the capsule's axis, above its step height, is clear of solid geometry other than characters, which the push-out separates; this leaves out the navmesh that Recast builds on the floor inside a thick solid box, whose inside it doesn't see as solid. Where no point within 10 m fits, for example because the tile isn't built yet, the player returns to their last safe position in the post-tick phase (ENG-WORLD, Leaving the bound), an NPC with a routine goes to its derived position (ENG-SIM, Unloaded NPCs), and any other NPC stays where it is, with the warning. A capsule that stays stuck is reported again only after it gets free or is teleported.

#### Characters meeting characters

Characters, the player and fully simulated NPCs alike, are solid to each other and never push each other; only the push-out of an existing overlap moves one character because of another. The player slides around an NPC in the way. NPCs steer around each other and around the player with local avoidance (see Navigation). Rapier treats other characters as plain obstacles (ADR-0019), which is this behavior. The engine adds avoidance, so NPCs sidestep before they touch.

Only the player and fully simulated NPCs have a solid capsule. An NPC under reduced simulation ignores collision (ENG-SIM, Reduced simulation), and an inert NPC, such as a corpse (ENG-SIM, Inert NPCs), loses its capsule too, so characters walk through it and no corridor is ever blocked by bodies. A game that wants a corpse to be found by queries, for looting, gives it a collider on a layer that collides with nothing.

#### Water and swimming

A **water body** is an entity in a place entry with a water component: a shape, either a box or a collision asset with convex shapes, and a surface height. In content the component is `water`: `shape` is `box` with a `size` (the full size) or `asset` with an `asset`, as for a trigger, and `surface` is the surface's height in region space. A character whose capsule is deep enough below the surface swims; shallower water only slows it. Effects can raise or lower the surface, for example to drain a flooded cellar. The water's look is a mesh with a custom material (ENG-REN, Materials), which the entity carries like any other mesh.

Swim depth is measured from the lowest point of the standing capsule to the surface, so crouching doesn't change it. A swimming character moves by the intent's horizontal velocity and its vertical axis, and floats with the top of its capsule a little above the surface; it can't rise higher. With the vertical axis at rest it keeps its depth, and a swimmer above the float height, having just entered the water or because the surface fell, sinks to it at the swimming speed. A swimmer doesn't crouch. It stops swimming only when its feet touch walkable ground and the depth there is below the swim depth, so it never flickers between swimming and walking, or when the water falls away below its feet, and then it falls. Loose objects lighter than the water they displace float.

A character swims once the surface is above 70 % of its standing capsule height. A swimmer floats with its capsule top 0.2 m above the surface, and has no way to climb out over an edge higher than its step height. Leaving water is therefore an authoring rule: a water body needs a slope or steps that reach within step height of the shore wherever a swimmer should get out. Speed on foot, walking or running, falls linearly with depth, to half speed at the swim depth. A loose object's density comes from its collision asset's volume and its mass, and one less dense than water floats at the surface.

#### Pushing loose objects

A walking character pushes a loose object it walks into, if the object's mass is below the **push limit**. The push brings the object's velocity along the contact normal up to the character's, never beyond, so a barrel rolls and a bottle slides with the character, but nothing is launched. An object at or above the push limit blocks the character like a wall, and so does one pinned against something solid. The engine owns this rule rather than using rapier's push helper (ADR-0019). A loose object never pushes a character.

The push limit is 80 kg by default, and a game may change it.

#### Moving platforms

A **moving platform** is an entity with a kinematic body that code or an effect moves, such as a lift, a ferry, or a drawbridge. A character standing on one moves with it, including the platform's rotation, and NPCs ride it as the player does. A platform carries the characters standing on it and the loose objects resting on it. The engine has no vehicles that the player steers. Code and effects give a platform a **target pose** for each tick, before P1. In P1, the engine sweeps the platform from its current pose toward the target and applies the part it reaches, so in P3 a rider takes the platform's pose for the current tick, with no lag.

Content makes an entity a moving platform with the component `moving_platform`, whose `crush` flag selects the crush mode below. Its body comes from the collision asset of its mesh's file, as a door's does (see Doors). The target pose is the transform that code or an effect sets before P1, and P6 writes back the pose the platform reached.

A platform that meets a character or loose object it doesn't carry acts by its **blocked mode**:

| Blocked mode | What the platform does |
| --- | --- |
| Stop (default) | The P1 sweep stops at the first pose where it would touch a character or loose object it doesn't carry, and the platform reports a blocked state in that tick to the code or effect moving it. It goes on once clear. Nothing is ever crushed or embedded. |
| Crush | It moves to its target. In P3, each character it touches is moved by the platform's actual displacement, beyond the push-out limit, and the solver pushes loose objects. When that displacement can't be applied because something solid is in the way, the engine sends a **crushed** event naming the platform and the pinned entity, and the two stop colliding until they separate. |

The engine has no health (ENG-ENT, Engine and game), so a crush has no consequence of its own: the game's handler of the crushed event decides, for example killing the NPC. A lift that crushes is therefore content plus one game handler.

### Loose objects

An item entity with world presence is a loose object, and content can make any other entity one by giving it the dynamic body component `dynamic_body`, such as a barrel or a chair. Its collision is the convex hull of its collision asset, the sub-asset of its mesh's file, unless the asset has authored shapes. Its body exists once that asset is loaded; until then it stays where it is, as a held one does, and it arrives for triggers only when its body does, so one that spawned with its area inside a trigger counts as inside without an enter. A dropped item is placed as ENG-ENT (Transfers) says and then falls.

A loose object at rest goes to sleep and costs nothing until something touches it.

A loose object must never fall through a floor that isn't there yet, or has just gone. So a loose object is **held**, frozen in place and not simulated, while any area whose bounds contain its position isn't fully loaded:

- A loose object spawns and loads held. It is released, and wakes, once every area containing its position counts as loaded, which means all their scenery colliders are in.
- When an area starts unloading, every loose object in its bounds that belongs to another, still-loaded area is held again, before any collider is removed. It stays held until the area is loaded again.
- A held object that something collides with acts as a static body.

Characters other than the player are held the same way: a held character takes no gravity and no movement intent and stays where it is, as an obstacle, until every area containing its position counts as loaded. The player needs no such rule, since Hold covers it. An area that isn't active never loads, so it holds nothing.

Sleep state isn't saved, so held release is what wakes loose objects after a load. An object resting on the floor doesn't move when it is released.

One that falls through the world anyway falls until it leaves the region's bound, which ENG-WORLD (Leaving the bound) handles. The controller's grounded state is what ENG-WORLD samples for the player's last safe position.

A loose object's mass comes from the `kg` of its `mass` component, by default 1 kg; a game may derive it from its own weight component. Loose objects use continuous collision detection, so a small fast object doesn't pass through a thin wall. At most 200 loose objects are awake at once. When more would wake, for example after a chest spills 1,000 items, the ones farthest from the player are put to sleep first, so the solver's cost stays bounded. A loose object put to sleep this way stays where it is until something touches it again.

### Triggers

A **trigger** is an entity in a place entry with a trigger component: a shape, a condition on which entities count, and effects run when a counting entity enters or leaves (ADR-0003). By default only the player counts. The condition is evaluated when the entity's overlap starts, and that result holds until the overlap ends, so an entity whose state changes while inside neither enters nor leaves. Triggers cover discovering a place, an ambush, or a gate that closes behind the player, with no game code. Like any component, the trigger component is written in the entity's components by registered name (ENG-WORLD, Place content kind).

Triggers detect characters and loose objects, by their colliders. An NPC under reduced simulation has no capsule, so it never enters a trigger. Enter and exit are detected in the tick phase, after movement, and their effects are queued like any other (ENG-ARCH, Logic in content). When several fire in one tick, they are queued in order of the trigger's persistent ID, then the entering entity's.

Which entities are inside is transient and not saved. How each event affects it:

| Event | Effect on an entity inside |
| --- | --- |
| The entity moves out, or is teleported out | Exit runs. |
| The entity despawns, including being picked up (ENG-ENT, Inventories and carrying) | Exit runs. |
| The trigger or its area despawns, or the region unloads | Nothing runs. |
| An effect disables the trigger | Nothing runs; the trigger forgets who was inside. |
| The trigger spawns, or is enabled again, with the entity already inside | It counts as inside without an enter. |
| The entity spawns with an area or from a loaded save, inside a spawned trigger | It counts as inside without an enter, so loading a save never repeats one. |
| The entity is spawned during play inside a spawned trigger, by an effect or game code, or dropped into it | Enter runs. |
| An NPC loses its capsule inside the trigger, by leaving full simulation or being marked inert | Exit runs, as if it had moved out, so enter and exit stay balanced. |
| An NPC gains its capsule inside the trigger, by entering full simulation | Enter runs. An NPC that arrives under reduced simulation (ENG-SIM, Unloaded NPCs) has no capsule until then. |

The shape is a box, a sphere, a capsule, or a collision asset, centred on the entity. In content the component is `trigger`: `shape` is `box` with a `size` (the full size), `sphere` with a `radius`, `capsule` with a `radius` and a `height` that includes the caps, along Y, or `asset` with an `asset`, a model whose file's collision asset is the shape, which the area's load group loads with its scenery's collision; `condition`, `enter`, and `exit` hold the logic. The condition and the effects name the entering or leaving entity `other`, an entity value (ADR-0013); in the exit effects of a despawned entity it names an absent entity, since that no longer exists. The disabled state is the saved component `trigger_disabled`, which the effects `disable_trigger(t)` and `enable_trigger(t)` set and clear.

### Navigation

Navigation uses Recast and Detour through their own wrapper crate, and no Recast type appears in the physics crate's API (ADR-0020). Fully simulated NPCs find paths on the navmesh. Reduced simulation and derived positions use the route graph (ENG-SIM, Routes).

The Recast wrapper crate sits in layer 1, below physics, and is used by physics and by the cooker through physics.

#### Navmesh tiles

The navmesh is built at run time in square **navmesh tiles**, by worker jobs, from the static collision that is loaded: the terrain, scenery, and static entities (ADR-0020). Water bodies are inputs too, so deep water is left out of the navmesh, and so are doorways, whose floors become a door's polygons (see Doors). The colliders of doors, moving platforms, characters, and loose objects are left out. It therefore always matches what is loaded, including overlapping areas, conditional areas, and mods, with no navigation authoring and no navmesh in the cooked content.

Tiles are built around **navigation invokers**: the player and every fully simulated NPC. A tile is wanted while an invoker is within the **navigation radius** of it, and dropped once no invoker is within that radius plus a margin.

- A finished tile is a worker result, applied in frame step 2 like streaming (ENG-ARCH, Frame sequence). ENG-ARCH-002 excludes timing-dependent worker results, so a reproducibility test pins the tile set through ENG-ARCH's test hook: every tile in the test scene is built before the first tick, and none is dropped or rebuilt during the run.
- An NPC whose path needs a tile that isn't built yet walks as far as the built tiles reach, then waits until the tile arrives, and then plans its path again. Neither Loading nor Hold waits for tiles, so after a load, NPCs near the player may stand for a moment before they walk.
- NPCs don't path onto moving platforms. One standing on a platform rides it, and a game that wants NPCs to board a ferry moves them with its own logic.

The navmesh is built for one **navigation agent**: the game's default character capsule, step height, and slope limit (see Character movement). A character entry whose capsule is wider or taller, or whose step height or slope limit is lower, gets a cooker warning naming it, because the navmesh may lead it where it doesn't fit. Smaller characters fit wherever the agent does.

#### Tile inputs and staleness

A job receives owned input (ENG-ARCH, Threading). For each tile it builds, the main thread gathers the static colliders, water bodies, and doorways that overlap the tile and its border: each one's transform and shape, each water body's surface height, and each doorway's box. Cooked shapes are immutable, and physics keeps them in shared, reference-counted buffers, so the input holds pointers to the shapes, not copies and not asset handles (ENG-ASSET, Lifetime and memory). The terrain's height field is shared the same way.

Each tile has an **input version**, which goes up whenever its inputs in the tile or its border change:

- an area that overlaps it finishes loading, or its colliders are removed as it unloads;
- a static entity's collider spawns, despawns, or moves, for example a barricade an effect removes;
- a water body's surface height changes, or a water body spawns or despawns;
- a hot reload changes a collision asset used there;
- a navigation link that starts in it spawns, despawns, or moves;
- a door's doorway appears, moves, or goes, as when the door spawns or despawns.

A tile that overlaps an area whose scenery or entities are still being inserted is pending: it isn't built until the area counts as loaded, so a large area costs one build per tile, not one per frame of insertion. Its last built version, if any, stays in use meanwhile. A build that finishes while its tile is pending is discarded too.

A changed version requests a rebuild. A finished tile whose version is no longer current is discarded, and its newer build replaces it. When a tile is replaced, every NPC whose path crosses it plans its path again, within the per-tick plan limit (see Local avoidance). A door's state and locked flag don't change the version, and neither do moving platforms, since their colliders are left out of tile building.

Tiles are 25.6 m square, with 0.2 m cells and a 1 m border. The navmesh keeps the navigation agent's radius from walls rounded down to whole cells, so a corridor 1 m wide stays walkable for the default capsule; the crowd keeps each capsule's center, and the end of each path, clear of the rest. The navigation radius is the full-simulation radius plus 20 m (ENG-SIM, Selection for full simulation), and a tile is dropped 10 m beyond it. An invoker farther from the player than the full-simulation radius plus the selection margin, such as an engaged NPC far away, wants only the tile it stands in and the 8 around it, and keeps a tile until it stands farther from it than one tile side plus 10 m along X or Z. Gathering one tile's input and adding a finished tile to the navmesh are counted against frame step 2's budget (see Physics crate and the world layer), not against the tick. Assumption: gathering one tile's input takes at most 0.1 ms, adding one at most 0.1 ms, and a build at most 45 ms on one worker of the reference machine; ENG-PHYS-062's spawning test confirms them with a per-job log. With the default radius of 40 m and the 5 m margin, NPC invokers near the player stand up to 45 m away and want tiles up to 105 m from the player. A 210 m square touches at most 10 tiles per axis, so at most 10 × 10 = 100 tiles, plus 9 for each far invoker. At the streaming traversal speed of 12 m/s (ENG-GOAL), the player crosses a tile row every 2.1 s, which wants at most 9 new tiles: about 4.3 tiles per second, or 0.2 s of one worker's time per second.

#### Tile jobs and the worker pool

A tile build is far longer than ENG-ASSET's job length limit (ENG-ASSET, Background loading), so tile jobs are exempt from it, like cook jobs. Cook jobs already occupy at most half of the workers (ENG-ASSET, Running from sources). Tile jobs, cook jobs, and terrain height field jobs (ENG-TER, Cooked form and memory) together occupy at most one fewer worker than the pool has, so an urgent load always finds a free worker within one job length: 5 ms (ENG-ASSET-026). They are long jobs, whose limit the pool keeps (ENG-CORE, Worker pool). Tile jobs run at the lowest level, below every load priority, and the tiles nearest an invoker are built first.

At most 4 tile jobs run at once, and fewer on a pool with 4 or fewer workers, within the one-fewer-worker limit above. After a teleport, the player's own radius of 60 m wants a 120 m square, at most 6 × 6 = 36 tiles, which the reference machine's 4 tile jobs build in 36 / 4 × 45 ms ≈ 0.4 s, and 3 on a 4-worker pool in about 0.54 s, while Hold waits for the surroundings anyway.

#### Navigation links

Authors add **navigation links** in place entries where generation can't infer a connection, such as a jump down from a ledge or a gap to step over. A link is a component on an entity with two end points and a kind; the engine's kinds are walk and jump, and a game registers more, such as a ladder, with the movement that crosses it. A link joins the tiles at its ends when both are built. A link is two-way unless its `bidirectional` field is false. Crossing it, an NPC is steered by the crowd to the link's start, the link kind's movement carries it to the end, and the crowd then takes over again; for the engine's walk kind, that movement is the character controller walking straight to the end.

#### Route graph

The cooker builds each region's route graph with the same generator and the same tile settings as the run-time navmesh, over the whole region, on all cores. It builds from the terrain, every area's scenery, and the static entities and water bodies that place entries define, with conditions ignored, so walls of all variants count. Water bodies count at the surface height their entry gives. It leaves out doors and deep water as at run time. Static entities that effects spawn, remove, or move, and water levels that effects change, aren't known to the cooker, so the route graph follows content as authored. Navigation links from place entries join it as at run time, every kind included, since reduced simulation and derived positions ignore collision and can follow any link. It then keeps only each polygon's outline, which locates a marker on the graph, the polygons' adjacency with the portal between each pair, and the links, and cooks the routes ENG-SIM (Routes) needs from it. The graph and the cooked routes load with the region and stay in memory while it is active.

Because the resolution and inputs are the same, two points connected on the run-time navmesh with content as authored are connected in the route graph, except where a variant's wall blocks the way in the graph. Routes are searched as run-time paths are, so with content as authored, a route turns at the corners of the run-time path between its two points. The cooker checks every marker pair a routine uses, and warns about a pair with no route, naming the routine and both markers. The route for such a pair is a straight line.

The cook cache keeps the route graph per tile, keyed by the tile's inputs, so a changed area rebuilds only the tiles it overlaps. The mod cooker rebuilds the tiles under every area a mod adds or changes, then the routes that cross them, together with the area tables (ENG-SIM, Saves and hot reload).

Assumption: the route graph of an 8 × 8 km region takes at most 64 MB, and cooking it with an empty cache takes at most 10 minutes on the reference machine; a cook of the test game's largest region, scaled to 8 × 8 km, confirms both. Because walls of all variants count, a route may detour around a building that only one variant has. A fully simulated NPC's walked path stays within 3 m of its route, measured as the largest distance from any point of the walked path to the route's polyline, except where a variant's wall, a locked door, or a change made by an effect forces it elsewhere. Avoidance stays within that distance.

#### Doors

A door is an entity with the engine's door component and a kinematic collider from its collision asset. The component holds:

| Field | Meaning |
| --- | --- |
| State | Closed, Opening, Open, or Closing. |
| Locked | The locked flag. |
| Opening | A box in the entity's space that covers the door's opening; the doorway and the navmesh polygons marked as a door are derived from it. |
| Open transform | The door's pose when open, relative to its closed pose, which the engine snaps to when no game animates the swing. |

A door's transform where it first appears is its closed pose, which the engine records in a saved component; one that appears Open is snapped to its open transform.

Its collider is left out of tile building, so the opening is walkable. A tile build gives the floors in its doorway (see below) polygons of their own, marked as the door's; a floor up to the navigation agent's step height below the doorway counts. Their passability follows whether the door is effectively locked (see below), updated on every change of the door's state or locked flag, with no rebuild.

| State | Collider | Next state |
| --- | --- | --- |
| Closed | Blocks the opening | Opening, on an open request |
| Opening | Moving, kinematic | Open, when the game reports the swing done, at once if the game doesn't animate doors, or after the maximum swing time |
| Open | Clear of the opening | Closing, on a close request |
| Closing | Moving, kinematic | Closed, as for opening. If a character or loose object is in the doorway, the door goes back to Opening. |

A request in a state it doesn't change is a no-op: an open request in Opening or Open, and a close request in Closing or Closed. An open request in Closing reverses the door to Opening, and a close request in Opening reverses it to Closing.

Anything may send an open or close request: an NPC, an effect, or a game system acting for the player. An open request to an effectively locked door is rejected: the door stays Closed, and the engine sends a **door locked** event naming the door and the requester, so the game can show a message or start lockpicking. An accepted request sends a swing event. A game handles it by animating the door's transform and reporting when the swing is done. The report names the swing's direction, so one for a swing the door has since reversed is ignored. A game declares at registration whether it animates doors. One that doesn't, such as a test, gets the door snapped to its open transform or closed pose in the same tick. A swing not reported done within the **maximum swing time** is completed by the engine, which snaps the door and logs a warning, so a missing report never leaves an NPC waiting. A door saved while Opening or Closing loads in the state it was moving to, Open or Closed, as does one respawned with its area, snapped to that state's pose. The engine owns the states and the NPC behavior; the game owns only how the swing looks.

A door is **effectively locked** when its locked flag is set and its state is Closed. Setting the flag on a door in any other state locks it once it next closes; until then it stays passable, to any NPC. An NPC already in the doorway therefore always finishes passing.

| Door | Path through it | What an NPC does |
| --- | --- | --- |
| Not effectively locked | Passable | At a closed door, sends an open request unless one is pending, waits until the door is open, then walks through. It closes the door only if it opened it, once the doorway is clear and no other NPC whose path crosses the doorway is within 3 m of the doorway's center. |
| Effectively locked | Blocked | Paths around it. If no other way exists, waits as ENG-SIM-033 says. |

The route graph ignores door state (ENG-SIM, Routes), so only fully simulated NPCs see locks. The door's state and locked flag are saved components. How a door gets unlocked, by key, lockpick, or quest, is the game's.

The doorway is the door's opening extended 0.5 m on each horizontal side, and the maximum swing time is 3 s. A door has at most one open request per open cycle: NPCs that arrive while one is pending wait for it. An NPC's path crosses a doorway while the door's polygons are among the next 32 polygons of its path, counted from the one it stands on. An NPC sends its open request once its capsule comes within 1 m of the doorway, and waits with its capsule 0.1 m outside the doorway; one whose capsule's center is already in the doorway walks on. An opener more than 5 m from the doorway's center no longer closes the door. If the opener leaves the door open because another NPC was coming, no one closes it; doors left open are the cost of never closing one in someone's face.

#### Deep water

The navmesh covers ground and shallow water, never water deep enough for the navigation agent to swim in, so NPC paths go around lakes and over bridges. An NPC with a navigation target that ends up in deep water anyway, for example knocked in during combat, swims straight to the nearest point on the navmesh and plans its path from there; one without a target keeps its own intent (see Local avoidance). The route graph comes from the navmesh, so routes avoid deep water too.

#### Local avoidance

Fully simulated NPCs predict each other's and the player's movement over the next moments and adjust their velocity to pass without touching. Between those adjustments, a navigating NPC keeps to the straight legs of its path: pushed off one, it steers back onto it, and it swings at most 1 m wide of a corner, so its walked path stays near its route (see Route graph). While NPCs come toward it, it keeps right instead, up to 1.5 m right of its leg, and its next leg keeps that lane, so two opposite flows in a street pass in two lanes. It steers past a standing character ahead of it, on its right while it keeps right, otherwise on the side it already leans to, wherever the navmesh leads beside the character; one standing so close in front of it that passing takes a turn of more than 60° blocks it instead, as below.

Only an NPC with a navigation target is steered by the crowd. A fully simulated NPC without one, standing at its marker or driven by its AI, keeps its own intent and is an obstacle to the others, like the player.

A navigating NPC is **blocked** while it moves toward its next path point at less than 0.1 m/s and another character stands within 1 m ahead of it on its path. One blocked by a standing NPC, for example in a doorway or a narrow corridor, asks it to **step aside**. A standing NPC has no navigation target or is at its target; one waiting for a tile or a door still navigates. Unless the standing NPC is engaged (ENG-SIM, Selection for full simulation), it walks to the nearest free spot beside the blocked path, waits until the other has passed, and returns. Stepping aside is engine navigation, so for an NPC whose AI sets its intent, it replaces that intent until the NPC is back. With no free spot, the blocked NPC waits as ENG-SIM-033 says. The player is never asked. A navigating NPC blocked by the player or an engaged NPC waits, and after 3 s plans a way past the blocker, beside it, that treats it as an obstacle; with no room beside it, it waits as ENG-SIM-033 says and tries again every 3 s. Two navigating NPCs that block each other for 3 s, such as head-on in a corridor, resolve it as for a standing NPC: the one with the higher persistent ID steps aside, and once the other has passed it walks on to its target instead of returning.

An NPC asks a blocker to step aside after being blocked for 1 s, and the free spot is at most 2 m from the path. Avoidance uses DetourCrowd's velocity sampling (ADR-0020). Each fully simulated NPC is a crowd agent with its own capsule radius, and the player is an agent the crowd sees but doesn't steer. The crowd's output velocity becomes the NPC's movement intent, and the character controller then moves it, so collision always has the last word. An NPC leaving full simulation leaves the crowd. The crowd holds at most as many agents as the NPC budget (ENG-GOAL), plus the player. A path is planned when an NPC's target changes, its path crosses a replaced tile, a tile it waits for arrives, a door's polygons become impassable while its path crosses them, a door's passability changes while its path doesn't reach its target, or the NPC ends up more than 1 m from its path, as after a push-out or a teleport, at most 10 plans per tick. Others queue for the next tick, and the queue runs in order of persistent ID.

### Determinism and saves

Physics advances only in simulation ticks, by one fixed step each, so it doesn't depend on the frame rate. For ENG-ARCH-002 it must also give the same result for the same input on the same build and machine:

- Bodies are created and removed in a deterministic order: the order of the ECS queries and the scenery block, never the order in which worker jobs finish.
- The solver runs on the main thread only. Rapier's parallel feature is off.
- Paths are planned on the main thread in P2, in a fixed order (see Local avoidance), never by worker timing. The crowd updates its agents in order of persistent ID. Only tile arrival depends on worker timing, which the pinned tile set removes from tests.

Cross-platform determinism isn't required (ADR-0019).

A save holds, as components: transforms, the linear and angular velocity of awake loose objects, each character's vertical speed and movement state, the state of doors and moving platforms, and whether each trigger is enabled. Everything else is transient and rebuilt on load: the broad phase, contact caches, sleep state, paths, and avoidance state (ENG-ARCH, Edit mode). A loaded game is therefore reproducible from its save, but may differ from the run that made it (ENG-SAVE, Save check and loading).

A fully simulated NPC asks for a new path after a load, which takes effect within the tick's path budget.

### Hot reload

In development builds, a changed collision asset replaces the colliders of every scenery item and entity that uses it, at step 2 of the frame sequence (ENG-ASSET, Asset hot reload). A character inside a new collider is pushed out (see Overlap and push-out), and the navmesh tiles that use the asset are rebuilt (see Tile inputs and staleness). A changed place entry replaces its area's scenery (ENG-WORLD, Hot reload): the new scenery's colliders go in once the collision assets it names are loaded, and the previous ones stay until then.

### Budget

Physics and movement get 1.5 ms per tick (ENG-ARCH, Frame budget). The split below is measured in the benchmark scene with 50 fully simulated NPCs.

| Part | Budget per tick |
| --- | --- |
| Character controllers, 51 characters (P3) | 0.5 ms |
| Solver step, loose objects, platforms (P4) | 0.3 ms |
| Path planning and NPC door use (P2) | 0.3 ms |
| Crowd update (P2) | 0.2 ms |
| Triggers, sync in and out (P1, P5, P6) | 0.2 ms |
| **Total** | **1.5 ms** |

Tile building runs on workers and has no per-tick budget. Gathering tile input, adding finished tiles, and inserting scenery colliders count against frame step 2's per-frame budget, with the 0.5 ms share given in Physics crate and the world layer.

### Debug drawing

Development builds can draw colliders by layer, the navmesh and its links, each NPC's path and avoidance velocity, and triggers, through render's debug drawing (ENG-REN, Render API).

## Requirements

- **ENG-PHYS-001** (MUST): No rapier, parry, or Recast type appears in the physics crate's public API.
  - Accept: A CI job runs `cargo public-api` on the physics crate, on a pinned nightly toolchain used only for this check, and finds no item whose path leads into the rapier3d, parry3d, or Recast wrapper crates. The engine itself still builds on stable (ADR-0001).
  - Refs: ADR-0019, ADR-0020
- **ENG-PHYS-002** (MUST): The workspace pins exact versions of rapier3d and parry3d.
  - Accept: A CI check finds `=` version requirements for both crates in the workspace manifest.
  - Refs: ADR-0019
- **ENG-PHYS-003** (MUST): A glTF file's authored collision meshes, marked by name prefix, replace the render mesh as its collision.
  - Accept: A test glTF file with a `UCX_` box around a detailed fence cooks to a collision asset with exactly that convex hull, and a character walking along the fence slides along a flat surface.
- **ENG-PHYS-004** (MUST): Without authored collision, the cooker generates collision from the render mesh: a triangle mesh for static and kinematic bodies, and a convex hull for loose objects.
  - Accept: A test glTF file with no collision meshes, used as scenery and as a loose object, cooks to a triangle mesh within a Hausdorff distance of 2 cm of the render mesh, and a convex hull of at most 64 vertices.
- **ENG-PHYS-005** (MUST): The collision asset kind has no placeholder.
  - Accept: The asset kind's registration declares no placeholder, and ENG-ASSET-046's test passes with a corrupted collision asset.
- **ENG-PHYS-006** (MUST): A collider collides only with the layers its layer lists.
  - Accept: In a test scene, a loose object falls through a trigger and a water body and lands on the floor below them, and a character walks through both.
- **ENG-PHYS-007** (MUST): A query hit names what was hit: an entity, a scenery item of an area, or the terrain, with the hit point and surface normal.
  - Accept: Ray casts at a test door entity, a scenery rock, and open ground report the door's entity, the rock's area and collision asset, and the terrain, each with a point within 1 mm of the analytic one.
- **ENG-PHYS-008** (MUST): The character controller climbs steps up to the step height and slopes up to the steepest walkable slope, and goes no higher.
  - Accept: With default settings, a test character walks up 0.30 m stairs and a 40° ramp, and is stopped by a 0.40 m step and slides down a 50° ramp.
- **ENG-PHYS-009** (MUST): A character walking down slopes and stairs within the limits stays grounded.
  - Accept: A test character walking at 5 m/s down 0.30 m stairs and a 40° ramp reports grounded in every tick.
- **ENG-PHYS-010** (MUST): The controller sends one landing event per landing, with the impact speed.
  - Accept: A test character that falls 5 m sends one landing event. Its impact speed equals the speed from integrating the default gravity tick by tick within 0.01 m/s, and lies within 0.3 m/s of the closed-form 9.90 m/s, which the start-of-tick convention and the integrator both lower by up to g × 1/60 s each.
- **ENG-PHYS-011** (MUST): A crouching character stands up only when there is room.
  - Accept: A test character crouched under a 1.5 m ceiling stays crouched while the stand request is held, and stands within one tick of leaving the ceiling.
- **ENG-PHYS-012** (MUST): A character swims when the water surface is above the swim depth, measured from its capsule's lowest point, and stops only on walkable ground below that depth.
  - Accept: A test character walking into a test pool reports swimming once the surface passes 70 % of its standing capsule height above the capsule's lowest point, and keeps swimming, with no tick of walking, until its feet touch ground shallower than that on the way out. Crouching at the threshold doesn't change the result. An effect that lowers the surface below the swim depth returns it to walking.
- **ENG-PHYS-013** (MUST): Characters never push each other.
  - Accept: The player walking into a standing test NPC at 5 m/s for 5 s moves it by less than 1 cm.
- **ENG-PHYS-014** (MUST): A character's push moves a loose object below the push limit with the character, never faster.
  - Accept: The player walking at 5 m/s into loose objects of 0.1 kg, 1 kg, and 79 kg gives none of them a speed above 5 m/s along the contact normal, and each reaches at least 4.5 m/s within 0.5 s.
- **ENG-PHYS-015** (MUST): A character standing on a moving platform moves and turns with it, using the platform's pose of the current tick.
  - Accept: A test character standing on a platform that moves 20 m and turns 90° over 10 s ends within 5 cm of the transformed start position, with its facing turned by 90 ± 1°, and stays grounded throughout. On a lift rising and descending at 4 m/s, it stays grounded in every tick.
- **ENG-PHYS-016** (MUST): The player-movement system can be removed and replaced by a game's own system.
  - Accept: The test game removes the engine's player-movement system and registers its own, and only the game's system sets the player's movement intent.
- **ENG-PHYS-017** (MUST): Player and NPCs move through the same character controller, driven only by movement intent.
  - Accept: A test NPC given the movement intents recorded from a player's run over 600 ticks follows the same path within 1 mm.
- **ENG-PHYS-018** (MUST): A dropped item falls and comes to rest on what lies below it.
  - Accept: An item dropped 1 m above a table comes to rest on the table within 3 s and goes to sleep.
- **ENG-PHYS-019** (MUST): A small fast loose object doesn't pass through a thin wall.
  - Accept: A 5 cm test object thrown at 50 m/s at a 5 cm wall, at 100 angles spread evenly between 0° and 80° from the wall's normal, never ends on the far side.
- **ENG-PHYS-020** (MUST): A trigger runs its enter effects once when a counting entity enters, and its exit effects once when it leaves.
  - Accept: The player walking through a test trigger runs its enter effects once and its exit effects once. An NPC that the condition doesn't count runs neither.
- **ENG-PHYS-021** (MUST): Loading a save never runs a trigger's enter effects for an entity that was already inside.
  - Accept: A save made with the player inside a test trigger, then loaded, runs no enter effects. Leaving and re-entering runs them once.
- **ENG-PHYS-022** (MUST): The navmesh around navigation invokers matches the loaded static collision, including overlapping and conditional areas.
  - Accept: A test house in a mod area overlapping a village area blocks NPC paths through its walls. After a refresh swaps a test village for its burned variant, paths follow the burned variant's walls and no others.
  - Refs: ADR-0020
- **ENG-PHYS-023** (MUST): Navmesh tiles are built by worker jobs, never on the main thread.
  - Accept: With a profiler capture of the benchmark scene, no tile build runs on the main thread.
  - Refs: ADR-0020
- **ENG-PHYS-024** (SHOULD): A navmesh tile builds within 45 ms on one worker of the reference machine.
  - Accept: In the benchmark scene, the 95th percentile of tile build times is at most 45 ms.
- **ENG-PHYS-025** (MUST): A fully simulated NPC passes a closed door that isn't effectively locked by opening it, and a door it opened is closed again once no one else needs it, as ENG-PHYS-075 defines.
  - Accept: In a game that doesn't animate doors, a lone test NPC whose path leads through a closed test door sends one open request, the door is Open before the NPC's capsule enters the doorway, and once the doorway is clear the door is Closed again. A door the NPC found open is left open.
- **ENG-PHYS-026** (MUST): Locking or unlocking a door changes paths without rebuilding a navmesh tile.
  - Accept: Locking and unlocking a test door 100 times starts no tile build, and every path planned after a change follows the door's new state.
- **ENG-PHYS-027** (MUST): An NPC crosses an authored navigation link by the movement of its kind.
  - Accept: A test NPC whose shortest path uses a jump link down a 3 m ledge jumps down it. A game-registered ladder link is crossed by the game's movement.
- **ENG-PHYS-028** (MUST): The navmesh doesn't cover water deep enough to swim in.
  - Accept: A test NPC with a target across a test lake paths over the bridge, not through the water. Placed in deep water, it swims to the nearest navmesh point.
- **ENG-PHYS-029** (MUST): Fully simulated NPCs steer around each other and the player without touching.
  - Accept: Two groups of 10 test NPCs walk through each other in a 4 m street, and past a standing player. In every tick, the gap between any two capsules is at least 5 cm, and no NPC moves slower than 0.1 m/s toward its target for more than 2 s.
- **ENG-PHYS-030** (MUST): The route graph and the cooked routes are in memory whenever their region is active, whichever areas are loaded.
  - Accept: With only the player's area loaded, a route read between two markers in unloaded areas succeeds, and an I/O counter shows no read.
  - Refs: ENG-SIM-035
- **ENG-PHYS-031** (MUST): The route graph avoids deep water and ignores door state.
  - Accept: A cooked route between markers on two shores of a test lake crosses the bridge. A route through a locked test door is the same as with the door unlocked.
- **ENG-PHYS-032** (MUST): A fully simulated NPC's walked path stays within 3 m of its route, by the measure and exceptions that Route graph gives.
  - Accept: For 100 random marker pairs in a test region with no conditional areas, no locked doors, and no changes made by effects, the walked path of a fully simulated NPC, with other NPCs avoiding it, stays within 3 m of the cooked route.
  - Why: ENG-SIM (Routes) bounds the difference at a few meters.
- **ENG-PHYS-033** (MUST): Physics gives the same result for the same input on the same build and machine.
  - Accept: ENG-ARCH-002's test, with the tile set pinned through the test hook, gives identical transforms and velocities for every character and loose object at all three frame caps.
- **ENG-PHYS-034** (MUST): A save holds the velocities of awake loose objects and each character's vertical speed and movement state.
  - Accept: A save made while a test crate slides across flat ice-like ground without turning, and the player is mid-jump, then loaded, continues the slide and the jump: after 30 ticks, positions match a run without the save and load within 1 cm.
- **ENG-PHYS-035** (MUST): Adding or removing an area's static colliders is time-sliced at a bounded cost per frame.
  - Accept: In the benchmark scene, test areas of 3,000 scenery colliders each spawn and despawn during the run. Collider insertion and removal take at most 0.3 ms in any frame.
- **ENG-PHYS-036** (MUST): A hot-reloaded collision asset replaces the colliders of every scenery item and entity that uses it.
  - Accept: In a development build, editing a test rock's collision mesh changes the collision of all 20 placed instances within 2 s of saving the file, and a character standing inside the new shape is pushed out.
  - Refs: ENG-GOAL-029
- **ENG-PHYS-037** (SHOULD): Physics and movement stay within 1.5 ms per tick.
  - Accept: In a capture of the benchmark scene, the mean time per tick of the physics and movement systems is at most 1.5 ms, and each part of the budget table is within its share.
  - Refs: ENG-ARCH-008
- **ENG-PHYS-038** (MUST): A query sees only the layers its filter names, and never the entities it excludes.
  - Accept: A ray cast filtered to the character layer through a wall in front of a test NPC hits the NPC. A ray cast from inside the NPC's capsule that excludes the NPC hits the wall behind it.
- **ENG-PHYS-039** (MUST): A game can register collision layers, each colliding only with the layers it lists.
  - Accept: A game-registered layer that lists only the world layer collides with terrain and scenery, and with no character or loose object.
- **ENG-PHYS-040** (MUST): Collision meshes are never drawn.
  - Accept: A test glTF file with a render mesh and `UCX_`, `UTM_`, and `UBX_` nodes renders the same as the file without those nodes.
- **ENG-PHYS-041** (MUST): A triangle mesh in an asset used as a loose object is invalid content.
  - Accept: A test item whose glTF file has a `UTM_` node is reported at cook time, naming the file and the item.
- **ENG-PHYS-042** (MUST): A capsule that starts a move overlapping solid geometry or another character is pushed out along the shortest way, at most 2 m/s.
  - Accept: A test NPC switched to full simulation while overlapping a wall by 0.2 m, and the player teleported onto a standing NPC, separate within 1 s, with no frame moving either by more than 2 m/s.
- **ENG-PHYS-043** (MUST): A trigger runs exit effects when a counting entity inside it is teleported out or despawns.
  - Accept: The player teleported out of a test trigger runs its exit effects once. An item inside it that is picked up runs them once.
- **ENG-PHYS-044** (MUST): Triggers firing in one tick queue their effects in order of the trigger's persistent ID, then the entity's.
  - Accept: Three overlapping test triggers entered in the same tick queue their enter effects in persistent-ID order over 10 runs, whatever their spawn order.
- **ENG-PHYS-045** (MUST): A tile whose static collision changes is rebuilt, and a build result whose inputs have changed since it started is discarded.
  - Accept: An effect that despawns a static barricade entity leads to a rebuilt tile, and an NPC paths through the gap within 2 s. An area that spawns while a tile under it is building leads to that result's discard and a new build, and the navmesh never shows a tile without the area's walls once the area is loaded.
- **ENG-PHYS-046** (MUST): An NPC whose path crosses a replaced tile plans its path again.
  - Accept: With a test NPC walking a path across a tile, a barricade spawned on that path makes the NPC take another way, and it never walks into the barricade.
- **ENG-PHYS-047** (MUST): An NPC whose path needs an unbuilt tile walks as far as the built tiles reach, waits there, and plans its path again when the tile arrives.
  - Accept: With a test hook that delays one tile's build by 5 s, a lone test NPC stops at that tile's edge and walks on within 1 tick of the tile's arrival. With 30 NPCs waiting on the tile, they walk on as ENG-PHYS-068's plan limit allows.
- **ENG-PHYS-048** (MUST): Two points connected on the run-time navmesh, with content as authored, are connected in the route graph, unless only a variant's wall separates them.
  - Accept: In a test region with a 0.9 m doorway, a 1.0 m bridge, and a static entity wall placed in a place entry, cooked routes pass through the doorway and over the bridge and go around the wall, and run-time paths and cooked routes connect the same set of 100 random marker pairs. A marker on a ledge reachable only by a jump link has a cooked route that uses the link, and the cooker gives no warning for it.
- **ENG-PHYS-049** (MUST): The cooker warns about a routine's marker pair with no route.
  - Accept: A test routine whose two markers lie on islands with no connection gives one warning naming the routine and both markers.
- **ENG-PHYS-050** (SHOULD): The route graph of a maximum-size region stays within its memory limit.
  - Accept: The test game's 8 × 8 km region's route graph takes at most the memory that Route graph gives.
- **ENG-PHYS-051** (MUST): The mod cooker rebuilds the route graph tiles under every area a mod adds or changes.
  - Accept: A test mod that adds a wall across a cooked route gives a route around the wall after the mod is cooked, and leaves routes elsewhere in the region byte-identical.
- **ENG-PHYS-052** (MUST): The cooker warns about a character entry whose capsule doesn't fit the navigation agent.
  - Accept: A test character entry with a 0.5 m radius, one with a 2.5 m height, and one with a 0.2 m step height each give a warning naming the entry. One with a 0.2 m radius gives none.
- **ENG-PHYS-053** (MUST): Walking speed in water falls linearly with depth, to half speed at the swim depth.
  - Accept: A test character walking at 1.4 m/s moves at 1.4, 1.05, and 0.7 m/s ± 2 % at water depths of 0 %, 50 %, and 100 % of the swim depth.
- **ENG-PHYS-054** (MUST): A swimming character moves vertically by its intent's vertical axis, and floats no higher than the float height.
  - Accept: In a 5 m deep test pool, a character whose capsule top is 3 m below the surface, holding the vertical axis at full up, reaches the float height, capsule top 0.2 m above the surface, within 2.2 s, and stays there within 2 cm while the axis is held.
- **ENG-PHYS-055** (MUST): A loose object less dense than water floats at the surface.
  - Accept: A test crate of 0.5 g/cm³ dropped into a test pool comes to rest at the surface within 5 s. One of 2 g/cm³ sinks to the bottom within 5 s.
- **ENG-PHYS-056** (MUST): A save holds each door's state and locked flag.
  - Accept: A save made with a test door open and its locked flag set, then loaded, has the door open with the flag set, and it is effectively locked once it next closes.
- **ENG-PHYS-057** (MUST): A door is effectively locked only when its locked flag is set and it is Closed.
  - Accept: A test NPC opens a closed, unlocked test door, and the flag is set while the NPC is in its doorway. The door stays passable, and a second NPC arriving while it is open passes too. The first NPC closes it once the doorway is clear, and a third NPC then finds it locked.
- **ENG-PHYS-058** (MUST): A closing door reopens if a character or loose object is in its doorway.
  - Accept: A test door told to close with a barrel in its doorway goes back to Opening and ends Open, and no collider overlaps the barrel.
- **ENG-PHYS-059** (MAY): Development builds draw colliders, the navmesh, paths, avoidance velocities, and triggers.
  - Accept: A development build with each debug view enabled draws it for the test scene, and a release build contains none of them.
- **ENG-PHYS-060** (MUST): Tile jobs, cook jobs, and terrain height field jobs together never occupy every worker, and tile jobs run below every load priority.
  - Accept: In a development build with an empty cook cache and a teleport that wants 40 new tiles at once, with 4 workers, no more than 3 tile and cook jobs run together at any moment, and every urgent load job starts within 5 ms of its submission plus one scheduling pass.
- **ENG-PHYS-061** (MUST): A changed water surface rebuilds the tiles it covers, so NPC paths follow the new depth.
  - Accept: An effect that raises a test ford from wading depth to swimming depth makes a test NPC that was crossing it re-plan over the bridge within 2 s. Lowering it again lets NPCs path through the ford.
- **ENG-PHYS-062** (MUST): A tile overlapping an area that is still inserting colliders is built once, after the area counts as loaded.
  - Accept: Spawning a test area of 3,000 scenery colliders over several frames causes exactly one build of each tile it overlaps, and no NPC path crosses its walls once it is loaded.
- **ENG-PHYS-063** (MUST): A door saved while opening or closing loads in the state it was moving to.
  - Accept: Saves made with a test door Opening and Closing load it Open and Closed, and an NPC waiting at it walks on within 1 s of the load.
- **ENG-PHYS-064** (MUST): A swing not reported done within the maximum swing time is completed by the engine, with a warning.
  - Accept: With a game handler that never reports, a test door asked to open is Open 3 s later, one warning names it, and the NPC that asked walks through.
- **ENG-PHYS-065** (MUST): A trigger or water body whose shape has no convex shapes or primitives is invalid content.
  - Accept: A test trigger and a test water body whose collision asset holds only a triangle mesh are each reported at cook time, naming the entry and the asset.
- **ENG-PHYS-066** (MUST): A walking character stays on the ground across a drop up to its step height, and falls off a deeper one.
  - Accept: With default settings, a test character walking at 5 m/s off a 0.30 m drop stays grounded in every tick, and off a 0.40 m drop reports falling.
- **ENG-PHYS-067** (MUST): A jump's apex, integrated tick by tick, equals the character's jump height.
  - Accept: At 60 ticks per second, with engine defaults on flat ground, a jump's highest capsule position over all ticks is 1.0 m ± 1 cm above the start.
- **ENG-PHYS-068** (MUST): At most 10 paths are planned per tick, and queued plans run in order of persistent ID.
  - Accept: 30 test NPCs given new targets in the same tick get their plans over 3 ticks, in persistent-ID order, whatever order the targets were set in.
- **ENG-PHYS-069** (MUST): A loose object at or above the push limit doesn't move when a character walks into it, and stops the character.
  - Accept: The player walking at 5 m/s into an 81 kg test object for 3 s moves it by less than 1 cm and doesn't pass it.
- **ENG-PHYS-070** (SHOULD): Cooking the route graph of a maximum-size region with an empty cache stays within its cook-time limit.
  - Accept: Cooking the test game's 8 × 8 km region's route graph with an empty cache takes at most the time that Route graph gives, on the reference machine.
- **ENG-PHYS-071** (MUST): A trigger runs no effects when it is disabled or despawns with an entity inside.
  - Accept: Disabling a test trigger with the player inside, then enabling it again, runs neither enter nor exit. Unloading its area with the player inside runs neither.
- **ENG-PHYS-072** (MUST): A save holds each moving platform's transform and velocity.
  - Accept: A save made with a test lift halfway up and moving at 2 m/s, then loaded, has the lift at the same transform within 1 mm, with the same velocity.
- **ENG-PHYS-073** (MUST): A save holds whether each trigger is enabled.
  - Accept: A save made with a test trigger disabled, then loaded, has it disabled, and walking through it runs no effects.
- **ENG-PHYS-074** (MUST): Walking, running, crouched, and swimming speeds match the character's settings.
  - Accept: With engine defaults, held intents give steady speeds of 1.4, 5.0, 1.0, and 1.5 m/s ± 1 %, walking, running, crouched, and swimming.
- **ENG-PHYS-075** (MUST): A door has at most one open request per open cycle, and an NPC closes a door only if it opened it and no other NPC's path crosses the doorway within 3 m.
  - Accept: Two test NPCs reaching a closed door 1 s apart cause one open request. The first doesn't close the door while the second is within 3 m of the doorway's center, and the door is never closed while either capsule is in the doorway. An NPC arriving while the door is Closing reverses it to Opening with its open request and passes.
- **ENG-PHYS-076** (MUST): An inert NPC has no solid capsule.
  - Accept: A test NPC marked inert in a 1 m corridor doesn't stop the player or a navigating NPC from walking through the corridor.
- **ENG-PHYS-077** (MUST): A standing NPC that blocks a navigating NPC's path steps aside, unless it is engaged or the player.
  - Accept: A navigating test NPC meets a standing NPC in a 1 m corridor with a 2 m alcove: the standing NPC moves into the alcove within 2 s, the other passes, and the standing NPC returns to its spot. An engaged standing NPC doesn't move, and the navigating NPC re-plans or waits.
- **ENG-PHYS-078** (MUST): A platform in stop mode halts while a character or loose object it doesn't carry blocks it, and reports a blocked state.
  - Accept: A test lift whose target pose descends at 4 m/s onto a crate stops at the pose where it touches the crate, without overlap, reports blocked in that tick, and continues within 1 tick after the crate is removed.
- **ENG-PHYS-079** (MUST): A platform in crush mode sends a crushed event for each entity pinned against something solid, and stops colliding with it until they separate.
  - Accept: A test lift in crush mode descending at 4 m/s onto an NPC standing on the floor sends one crushed event naming the lift and the NPC, reaches the bottom without stopping, and the NPC is not teleported by push-out. A test platform in crush mode sliding at 4 m/s into a standing NPC moves the NPC with it, and sends one crushed event when the NPC meets a wall.
- **ENG-PHYS-080** (MUST): At most 200 loose objects are awake at once; beyond that, the ones farthest from the player sleep first.
  - Accept: Spilling 1,000 test items near the player leaves at most 200 awake in every tick, and every item more than 30 m away sleeps once the count is reached.
- **ENG-PHYS-081** (MUST): A trigger evaluates its condition only when an entity's overlap starts.
  - Accept: The player enters a test trigger whose condition requires a quest item without the item, then is given the item inside: no enter runs. Leaving and re-entering with the item runs enter once.
- **ENG-PHYS-082** (MUST): An NPC that gains its capsule inside a trigger, by entering full simulation, enters it.
  - Accept: A reduced test NPC standing inside a trigger that counts it runs enter once in the tick it enters full simulation, and none while reduced.
- **ENG-PHYS-083** (MUST): A swimming character doesn't switch to walking until its feet touch walkable ground below the swim depth.
  - Accept: A test character swims from deep water into water 1.36 m deep, 0.1 m more than the default swim depth, until its feet rest on the floor. It reports swimming in every tick over 600 ticks there, and walking within one tick of reaching water 1.16 m deep.
- **ENG-PHYS-084** (MUST): Triggers and water bodies detect only characters and loose objects.
  - Accept: A kinematic test door swinging through a trigger and a water body runs no trigger effects and never reports swimming. A character and a loose object entering each are detected.
- **ENG-PHYS-085** (MUST): An area's scenery colliders are all inserted within 60 frames of the area becoming ready to spawn.
  - Accept: In the benchmark scene, every test area of 3,000 scenery colliders has all of them inserted within 60 frames of its load group becoming ready.
- **ENG-PHYS-086** (SHOULD): Spawning and despawning areas doesn't lower the frame rate below the budget.
  - Accept: In the benchmark scene run of ENG-PHYS-035, the 1 % low stays at or above 50 fps (ENG-GOAL-003).
- **ENG-PHYS-087** (MUST): A loose object is held until every area containing its position counts as loaded.
  - Accept: A save made with 100 items resting on the floors of a 3,000-collider test area, loaded 10 times, loses none, and every item ends within 1 cm of its saved position.
- **ENG-PHYS-088** (MUST): Loose objects in an area that starts unloading, but that belong to a still-loaded area, are held before any collider is removed.
  - Accept: An item belonging to area A rests on a floor of an overlapping area B. Walking away so that B unloads first leaves the item in place and held. Returning loads B and releases it, at the same position within 1 cm.
- **ENG-PHYS-089** (MUST): An NPC that loses its capsule inside a trigger, by leaving full simulation or being marked inert, runs the trigger's exit effects.
  - Accept: A test NPC that the trigger counts stands inside it. It goes from full to reduced simulation and back three times: enter and exit each run exactly three more times, alternating. Marking it inert inside runs exit once.
- **ENG-PHYS-090** (MUST): An open request to an effectively locked door is rejected with a door locked event.
  - Accept: The player's open request to a closed, locked test door leaves it Closed and sends one door locked event naming the door and the player.
- **ENG-PHYS-091** (MUST): A capsule that can't get free of an overlap within 2 s is moved to the nearest navmesh point with the teleported mark.
  - Accept: A test NPC placed with its capsule wholly inside a wall is, 2 s later, standing at the nearest navmesh point, marked as teleported, and one warning names it. With no navmesh within 10 m, a test NPC with a routine goes to its derived position instead. Two test NPCs placed at one position separate along the x axis, the one with the higher persistent ID toward +x.
- **ENG-PHYS-092** (MUST): A navigating NPC blocked by the player or an engaged NPC for 3 s plans a path around the blocker.
  - Accept: The player standing still in a test NPC's way in a 4 m street makes the NPC plan around them 3 s after it first stops, and it reaches its target. In a 1 m corridor with no other way, it waits as ENG-SIM-033's test requires.
- **ENG-PHYS-093** (MUST): NPCs don't plan paths onto moving platforms.
  - Accept: A test NPC whose target lies across a river crossed only by a ferry platform gets no path to it and waits as ENG-SIM-033's test requires.
- **ENG-PHYS-094** (SHOULD): All physics work in frame step 2 takes at most 0.5 ms in 99 % of frames.
  - Accept: In the ENG-PHYS-035 run, the per-phase timers show physics' share of frame step 2 at most 0.5 ms in 99 % of frames.
  - Why: The share leaves the rest of the 1.0 ms slice to spawning and asset results; ENG-ASSET-028 stays the binding limit.
- **ENG-PHYS-095** (MUST): A character other than the player is held, with no gravity and no intent, while an area containing its position isn't loaded.
  - Accept: A fully simulated test NPC spawned with a test area of 3,000 scenery colliders stays within 1 cm of its spawn position until the area counts as loaded, then walks. An NPC standing on another area's floor when that area starts unloading doesn't fall.
- **ENG-PHYS-096** (MUST): Two navigating NPCs that block each other for 3 s resolve it by the one with the higher persistent ID stepping aside.
  - Accept: Two test NPCs walking head-on in a 1 m corridor with a 2 m alcove pass each other within 10 s, and the one with the higher persistent ID is the one that used the alcove.

## Open questions

None.

## References

- [Rapier character controller](https://rapier.rs/docs/user_guides/rust/character_controller/): autostep, slopes, snap-to-ground, and its limits.
- [Rapier determinism](https://rapier.rs/docs/user_guides/rust/determinism/).
- [Recast and Detour](https://recastnav.com/): tiled navmesh, off-mesh connections, polygon flags, and DetourCrowd.
- [Unreal navigation invokers](https://dev.epicgames.com/documentation/en-us/unreal-engine/using-navigation-invokers-in-unreal-engine): building navmesh tiles around chosen actors.
- [OpenMW navigator settings](https://openmw.readthedocs.io/en/latest/reference/modding/settings/navigator.html): run-time navmesh in an open-world RPG.
