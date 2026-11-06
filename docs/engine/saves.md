---
id: ENG-SAVE
title: World state and saves
status: review
summary: How world state is stored in memory and in saves: changed state, the state of unloaded areas, the area and destroyed records, save files and slots, the save format, capture and write budgets, loading against changed content, versioning and migration, and edit-mode snapshots.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ENG-LOOP, ENG-ASSET, ENG-DATA, ENG-WORLD, ADR-0003, ADR-0011]
---

# World state and saves

## Purpose

World state is everything a running game must remember (see the glossary). ENG-WORLD decides which entities exist where and ENG-LOOP decides when a save is serialized; this spec decides what those bytes are. It defines how world state is held in memory, what a save file contains, how long saving may take, and how a save survives changes to the game, its content, and its mods.

## Scope

- In: how each part of world state is stored, what counts as changed state, the state of unloaded areas, storage of the area record and the destroyed record and the destroyed record's growth, the hierarchy of persistent entities, the deferred-effect queue's format, save files and slots, the save format, capture and write budgets, the save check, loading a save, content and mods that changed since a save, versioning and migration, and edit-mode snapshots.
- Out: the save point and how saves interact with transitions (ENG-LOOP); when a game allows saving and when autosave fires (each game); per-entity state, items, and carrying (entities and inventories spec); the in-game clock (time and simulation spec); save and load screens (UI spec); mod load order and conflicts (mods spec).

## Design

### World state in memory

| Part of world state | In memory | In a save |
| --- | --- | --- |
| Live persistent entities | Component storages | Delta records (see Changed state) |
| Stored state of unloaded areas | Stored blocks and the stored table (see Capture and write) | Entity sections (see File format) |
| World-state variables | A resource | Name and value of every variable |
| Active region | A resource | Its region entry's ID |
| In-game clock, random state, persistent-ID counter | Resources | Under their registered names |
| Deferred-effect queue | A resource | Each effect's type name and parameters, in order |
| Area record | Entries for exceptions only | The same entries |
| Destroyed record | Placed IDs only | The same IDs |

Serialization is canonical: two equal world states give equal uncompressed body bytes, whichever of their entities were live at the time. The header and listing differ between saves, and compressed bytes aren't compared. Anything keyed by a persistent ID or a name is written in ascending order, so the records need no order in memory. The writer sorts on its worker, which keeps this off the main thread.

Stored state stays in memory, not in a temporary file. At the default warning size below, it takes about 1 % of the RAM budget, and a save needs it at once.

The saved hierarchy is a parent's persistent ID on the child, held like a component. `Parent` stays transient (ENG-CORE, Component registry), and loading rebuilds it and `Children`, attaching children in ascending persistent-ID order.

`Transform` is local to the parent (ENG-CORE, Component registry), so a persistent entity whose parent has no persistent ID is saved detached, with its world transform as its `Transform`. It stays where it was and loses the relation. A child with no persistent ID isn't saved, as for any entity without one. A persistent child has its parent's holder, so a family stores and spawns as one unit (ENG-WORLD, Area record), and a parent is never missing when its child spawns, except for a carried entity. An entity with both a parent and a carrier follows its carrier. Its parent relation is saved only when the parent is the carrier or one of the carrier's descendants, such as a hand of the character carrying it; otherwise it is saved detached at its world transform, like a child of a parent without a persistent ID, and the relation isn't restored.

World state has no size limit. Everything a player leaves behind, such as dropped items or bodies, stays until game logic removes it, so an item is always where the player left it. A game that wants less clears it through its own effects. The cost is that a careless game can bloat its saves, so the engine logs the size of the serialized world state with each save, and warns once per process run, at the first save or load past a size the game sets.

The default warning size is 64 MiB of uncompressed world state.

### Changed state

A save holds what differs from content, per component. A component of a persistent entity is **changed** when its serialized bytes differ from what content defines for that entity. A save holds an entity's changed components, the components it gained at run time, and the names of the components it lost. Everything else comes from current content on load.

So a patched definition reaches an existing save wherever the player's game didn't change that value. An NPC the player moved keeps its new position and takes a rebalanced health value from the patch. The cost is that pinning is per component: a component the game changed stays at its saved value whole, whatever later content says, so a patched field doesn't reach a component whose other field changed in play. Every saved component must also be compared with content. Hot reload deliberately differs: there a changed definition overwrites the run-time value (ENG-WORLD, Hot reload), because a load must keep what the player did, while a hot reload applies the author's edit.

An entity with no changed component is pristine (ENG-WORLD, Spawning) and adds nothing to a save.

An entity spawned from a content entry records that entry and is saved as a delta against it, so a patched sword definition reaches swords already spawned. An entity spawned with no entry has nothing to compare with, so all its serializable components are saved.

World-state variables are not deltas. A save holds every variable, so a patched default never changes the quest state of an existing save. A variable declared after the save starts at its default (ENG-DATA, World-state variables).

A component is compared in the bytes its serialization functions produce, which cooked entries also use (ENG-WORLD, Hot reload). A component not written since its entity spawned needs no comparison, which change epochs show (ENG-CORE, Change detection). The cooked definition bytes capture compares against are in memory while their entity is live: defining entries that load at Boot, and place entries, which stay loaded with their area, so capture reads no file.

### Area and destroyed records

The **area record** holds exceptions only. An entry exists for a spawned entity, a carried entity other than a starting item still with the carrier content gave it (ADR-0012), and a placed entity whose holder differs from its place entry's area (ENG-WORLD, Area record). A placed entity held by its own place entry's area needs none, however far it has walked within it, because content already says where it belongs. The player has an entry that names no holder. So the record grows with what the player changed, not with the size of the world.

The cooker adds a **placed-ID index** to the area tables (ENG-WORLD, Place content kind): every placed ID with its area. It tells a placed entity with no entry from an ID that matches nothing, so resolving can report "not loaded" or "unknown" (ENG-ARCH, Entity identity), and a load can find saved state whose placed entity is gone without reading any place entry. The mod cooker rebuilds it, and it grows with content, not with play.

The **destroyed record** must not grow with play (ENG-ARCH, Entity identity). It holds placed IDs only, so it can't exceed the number of placed entities in content. A spawned ID needs no entry, because the persistent-ID counter never reuses a value and the area record holds every spawned entity that exists: a spawned ID below the counter with no entry in the area record resolves to "gone". Destroying any number of arrows or dropped items therefore adds nothing to world state.

The cost is that the destroyed state of a spawned entity is implied rather than recorded, so ENG-WORLD's "in the destroyed record" means this rule for spawned IDs. It also means a spawned entity dropped because its content is gone (see Changed content and mods) resolves to "gone", not "unknown".

The placed-ID index covers all regions and loads at Boot, because a reference can cross regions and a load must check them all. An entry takes about 16 bytes, so 100,000 placed entities take about 2 MB, which the cooker's memory report includes (ENG-WORLD-012).

### Save files and slots

The engine owns the set of save files, in the user data directory (ENG-PLAT, File system paths). A game decides when to save, and the engine decides where it goes. A **save slot** is where a save request goes: the quicksave, the autosave rotation, an existing manual save the player chose, or a new manual save, which is a slot of its own for each request. ENG-LOOP's one pending save per slot (ENG-LOOP, Save point) counts slots this way. Saves belong to a **playthrough**: one new game and every save made from it. Loading a save continues that save's playthrough.

| Kind | Per playthrough | Rule |
| --- | --- | --- |
| Manual | Any number | A new file, or an atomic replace of one the player chose. |
| Quicksave | One | Each quicksave replaces the last. |
| Autosave | A number the game sets | Each autosave replaces the oldest. |

Rotation by playthrough means that a new game's autosaves never replace those of another playthrough. Replacing the oldest uses the same atomic replace as any save, so the newest saves stay intact if a write fails. The cost is a playthrough ID in every save, and some slot policy in the engine.

Each save holds a sequence number, one above the highest in its playthrough, assigned at capture, and "oldest" means the lowest. The file a save replaces, and the `n` of a new file's name, are chosen when its write starts. Rotation therefore doesn't depend on the system clock. When a game lowers its autosave count, the next autosave that succeeds deletes the extra files, oldest first, so the count is a real limit.

A game reads the save list, and deletes from it, through the engine. A list entry comes from a file's header and listing, so listing saves reads no world state. A file's listing, not its path, says which playthrough it belongs to. A file whose header or listing can't be read, or that is newer or from another game, still gets an entry, marked invalid with the reason, so the player can see why it won't load and can delete it.

The default autosave count is 3, and a count below 1 is a bug that panics at registration. A listing is at most 256 KiB, and a save past that loses its thumbnail, with a warning; the game's own value is limited to 16 KiB, and a larger one is a bug that panics. A thumbnail is the game's bytes with a format tag, which the engine stores and returns without interpreting.

A file's path is `saves/<playthrough ID>/<name>` under the user data directory, where the name is `quick`, `auto-<n>`, or `manual-<n>`, with `n` the lowest free number. A file keeps its name when it is replaced, and only the listing holds the sequence number, so replacing a manual save stays atomic. A playthrough ID is 128 random bits from the OS, not from the simulation's random state. The listing holds the playthrough ID, the save's kind, its sequence number, the time it was made, the time played, the build version, a small value the game defines, and an optional thumbnail the game supplies. The playthrough ID and time played aren't part of world state, since neither affects the simulation.

### File format

A save is one file that stands alone: it depends on no earlier save. Its encoding is a schema table followed by packed records (ADR-0011).

| Part | Holds |
| --- | --- |
| Header | Magic number, container version, game ID, game save version, the body's length, and its number of file blocks. |
| Listing | What a save list shows (see Save files and slots). |
| Mods | The active mods, their load order, and their versions (ENG-GOAL-022; ENG-MOD, What a mod is). |
| Schema table | Each saved component's, resource's, and effect type's name and fields. |
| Body | Resources, records, and entity sections, in file blocks. |

The header, the listing, the mods, and the schema table each have a checksum, and so does each **file block**. A save list therefore reads the first two parts alone, and the save check still verifies everything. The length and block count catch a body cut off at a block boundary, which no block's checksum would.

Field types are a closed set: boolean, integers and floats of fixed width, string, persistent ID, entry reference, asset reference, the core crate's math types, and lists and nested structures of these. An entry reference is stored as kind and entry ID, and an asset reference as a logical path (ENG-ASSET, Lifetime and memory), so neither depends on a cooked hash.

Entities are written in **entity sections**, one per holder: the player's first, then regions and areas in ascending order of entry ID. A section holds its families in ascending order of root persistent ID, each parent before its children, and a carried entity follows its carrier. Live and stored entities are written alike, so a file doesn't say which were live.

An effect type's parameters are fields too, taken from its registered signature (ADR-0003). This extends ADR-0011's schema table to effect types, so a queued effect follows the same matching and migration as a component. A parameter that names an entity has the persistent ID type, so an entity without a persistent ID can't be passed to an effect at all, and no runtime ID reaches a save.

All numbers are little-endian with a fixed width, so a save made on Windows loads on Linux and back. File blocks hold at most 1 MiB, are compressed with zstd, and are checked with XXH3, as package data is (ENG-ASSET, Background loading). A file block's length comes first, so a reader can skip it, and an entity section may span several file blocks.

### Capture and write

**Capture** is the main-thread work at the save point (ENG-LOOP, Save point). It takes at most 10 ms on the reference machine, on the benchmark scene (ENG-GOAL, Benchmark scene). That can push one frame over its budget, to under 30 ms, which stays short of the 50 ms hitch (ENG-GOAL, Measurement definitions).

Meeting that budget means capture must not grow with everything the player has changed. Its work by part:

| Part | Capture's work |
| --- | --- |
| Live entities | Serializes the components that changed. Grows with the loaded world only. |
| Resources, including variables and the deferred-effect queue | Serializes them. Grows with declared variables and queued effects. |
| Area record, destroyed record, and stored table | One flat memory copy each, which grows with them; ENG-SAVE-022 bounds it up to 1,000,000 entries. |
| Stored blocks | Hands them to the writer without copying. |

Stored state is held in memory in its serialized form, as immutable **stored blocks**. The **stored table** says, for each stored entity, which block and byte range hold its state, and its holder is in the table too.

- Each slice of an unload serializes its families into a new block, and adds them to the table in the same step that despawns them. A slice of a spawn removes them from the table in the step that spawns them. So at every save point an entity is either live or in the table, never both and never neither, even mid-slice (ENG-WORLD-024). A save needs no special case for an area that is partly spawned or unloading.
- A change to stored state writes a new block and repoints the table, and a write in progress keeps its own copy of the table, so it holds the state as captured.
- Bytes the table no longer points at are dead. A worker job merges an area's blocks, and step 2 installs the result, repointing only the table entries that still point at the bytes it merged. So a change made during a merge wins, and the merge can't bring back old state.
- A block's memory is freed only when nothing refers to it: not the current table, a write's table copy, a waiting capture, or an edit-mode snapshot. Each of these holds a counted reference to the blocks it uses, so a merge or a change during a write never frees bytes the write still reads.

A merge runs once more than half of an area's stored bytes are dead.

The **write** runs on a worker, and play continues during it (ENG-ARCH, Frame sequence). It sorts entities into their sections, compresses the body, and replaces the file. A capture made during a write waits in memory, as a queued urgent job, so Exit waits for it (ENG-LOOP, Exit). Writes run one at a time, in capture order. At most one capture of each kind but manual waits, and a newer one replaces it, so autosaves can't outrun the disk. Each manual save waits, because the player asked for that one, up to 4 waiting manual captures; a fifth is rejected with an error to the game, as a failed write is.

The write has no time budget: nothing waits for it except a later save and quitting, so it gets a budget only if measurements show a need. Each save logs its capture time, write time, file size, and uncompressed world-state size.

Writing replaces a file atomically (ENG-GOAL-013), in these steps:

1. Write a temporary file, `<name>.tmp`, in the same directory.
2. Flush it to the disk.
3. Rename it over the target, which the OS does atomically.
4. On Linux, flush the directory, so the rename itself survives a power loss.

A failed write removes the temporary file and reports an error to the game, naming the save and the cause, and the previous save stays intact (ENG-GOAL-034). A killed process leaves a temporary file behind. The save list skips files ending in `.tmp`, and Boot deletes them.

On Windows, step 3 uses `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING` and `MOVEFILE_WRITE_THROUGH`.

### Save check and loading

The save check is a worker job that the load screen starts, and only it creates a checked save (ENG-LOOP, Loading). It reads the whole file into memory and prepares it, in this order:

1. **Verify**: the magic number and game ID match, neither version is newer than the build's, the game save version isn't older than the oldest supported, and the length, block count, and every checksum match.
2. **Convert**: decompress the body, run migration, and match fields (see Versioning and migration). The data is checked for consistency as it is read, since checksums only catch accidents and a save can be shared or edited: a declared length or count larger than the file, a file block that decompresses past 1 MiB, a directory byte range outside its block, a persistent ID that appears twice, and a cycle among parents or carriers each fail the check with an error naming the problem.
3. **Resolve**: check the result against current content (see Changed content and mods).
4. **Compare mods**: the result carries any difference from the active mods, so the load screen can warn before the world is unloaded (ENG-GOAL-022).

A failure at any step fails the check, and the world stays as it was (ENG-LOOP-024). Everything that can fail on the save's own data therefore runs before the world is unloaded, so a save that passed can't lose the player's game by failing later. A checked save holds the prepared state rather than a path, so a write that replaces the file after the check changes nothing about what loads. The cost is that the work runs while the old world is still in memory, and it counts toward the load budget (ENG-GOAL-006). A checked save is freed when Loading has installed it, or when the load screen closes without requesting Loading.

Loading then runs on enter:

1. The prepared resources, records, stored blocks, and stored table are installed.
2. The player and the entities held by the region spawn.
3. The load set is computed from the player's position in the active region, conditions are checked, and areas spawn as ENG-WORLD defines (ENG-WORLD, Spawning).

A failure after that lies in the game's own data, such as a corrupted area, and is a load failure (ENG-LOOP-025).

Every entity in a save arrives as stored state, and nothing is live until it spawns. So a saved world loads through the same path as a streamed one, and the save needs no list of which areas were loaded.

| Held by | On load |
| --- | --- |
| An area | Spawns with the area. A placed entity with no area-record entry finds its area in the placed-ID index. |
| The region | Spawns in step 2, because such an entity was live beside the player when the save was made (ENG-WORLD, Area record). |
| A carrier | Spawns with its carrier. |
| Nothing: the player | Spawns in step 2, because the load set needs its position. |

A loaded game is reproducible from its save: loading one save twice, with the same input per tick and no streaming, gives identical runs. It may differ from the run that made the save, because physics caches and other transient state are rebuilt (ENG-ARCH, Edit mode), so this spec doesn't tighten the query order rule (ENG-CORE, Queries and borrowing). ENG-LOOP-023 tests the deferred-effect queue in a scene with no physics, so this drift can't affect it.

The cost is that a bug that depends on rebuilt state can disappear after a load. Matching the original run would need entity visit order and physics solver caches in every save, against the capture budget and the choice of physics library.

In Loading, areas spawn in ascending order of entry ID, whichever finished loading first, and an area's entities spawn in the order of its entity section, so spawn order depends only on the save.

### Changed content and mods

A save may meet content that has changed since it was made. ENG-GOAL-022 warns the player before a load with a different set of mods. The save check's resolve step applies ENG-DATA's running-state rule (ENG-DATA, Hot reload) to everything a save holds, loaded or not:

| Saved state | Content now | Result |
| --- | --- | --- |
| Placed entity | Its ID isn't in the placed-ID index | Dropped, wherever it was stored. References to it resolve to "unknown" (ENG-ARCH-031). |
| Destroyed-record entry | Its ID isn't in the placed-ID index | Removed. |
| Entity spawned from an entry | The entry is gone | Dropped. References to it resolve to "gone". |
| Carried entity | Its carrier was dropped | Dropped too, down the chain. |
| Child entity | Its parent was dropped | Dropped too, as despawning a parent does (ENG-CORE-017). |
| Variable | Its declaration is gone | Dropped. |
| Variable | Its type changed, with no step | Resets to its default, as ENG-DATA does on hot reload. |
| Reference variable | The entry it holds is gone | Resets to its default, since there is no null (ENG-DATA, World-state variables). |
| Component with an entry reference | The entry is gone | The component leaves the delta, so it takes content's value, or is absent if content has none. Other changes in that component are lost. |
| Deferred effect | Its type or entry is gone | Dropped. The effects after it still run, in order. |
| Active region | Its entry is gone | The check fails with an error naming the region. |

The rows apply in table order, and an entity is counted once, in the first row it matches. Every result but the last logs a warning, one per row of this table per load, with a count and the first 10 IDs, so disabling a mod doesn't flood the log. Other running state ends as the kind that owns it defines.

Dropped state isn't carried along, so the running game and its next save hold no dead data. The save file that was loaded isn't touched, so re-enabling the mod and loading that file restores everything. The cost is that a save made after the load no longer has that state.

Finding a dead entry reference needs decoding. The schema table shows which types have such fields, so the check decodes only those, and only when the build or the mods differ from the save's, or in a development build, where content changes without a new build. A normal load in a release build pays nothing.

An entity section starts with a directory of each entity's persistent ID, spawn entry, parent or carrier, and byte range. Dropping therefore removes byte ranges without decoding any component, and the check builds the stored blocks and table from what remains.

### Versioning and migration

A save records the container's version and the game's save version, and a save newer in either is rejected (ENG-GOAL-025). Older saves go through two mechanisms (ADR-0011):

1. **Migration steps**, in version order. A step moves a save from one game save version to the next by editing generic records. A step can target one component or the whole save. It covers renames, type changes, and changes across components.
2. **Field matching**. A type whose schema still differs from the build's has its fields matched by name.

| Change since the save | Result |
| --- | --- |
| Field added | Marked absent in the record. Spawning fills it with the value content gives this entity, or the field's default if content gives none. No step needed. |
| Field removed | Dropped. No step needed. |
| Field renamed | Needs a step. Without one, it reads as one field removed and one added. |
| Field's type changed | Needs a step. Without one, it resets as for an added field, with a warning, as ENG-DATA does for a variable. |
| Component or resource removed | Dropped, with a warning. |
| Effect type's parameters changed | Needs a step. Without one, its queued effects are dropped, with a warning, because a parameter has no default. |

A warning here is logged once per type per load, not once per record.

An absent field waits for spawning because that is when the entity's content is read anyway, so the save check reads no place entry, and a changed entity still gets its authored value, not a generic one. This refines ADR-0011's "takes a default". The mark stays in the record, through any later saves, until the entity spawns, and the next capture of that entity writes a whole value.

A game registers its steps and the oldest version it supports. An older save is rejected with a clear error. Nothing is promised during development (ENG-GOAL, Capability goals), so a game can leave out steps until it has players.

Migration runs in the save check, on the bytes read, so it never touches the file. A step can return an error, which fails the check. The next save is written in the current version.

A step's position is its game save version, so two steps for one version run in registration order, and engine steps for the container's version run first.

### Edit-mode snapshots

An edit-mode snapshot is a capture kept in memory (ENG-ARCH, Edit mode). It is taken when the transition that starts a play test is applied (ENG-LOOP, Save point), and it uses the same capture and the same records as a save. It has no file, header, listing, or compression, and needs no field matching or migration, because the schemas can't change within a run.

Restoring a snapshot installs its resources, records, and stored blocks, as Save check and loading does, and resolves them against current content (ENG-DATA, Hot reload). Stored blocks are immutable, so a snapshot shares them with the running world until play changes them.

## Requirements

- **ENG-SAVE-001** (MUST): A save holds, for each persistent entity, no component that matches content.
  - Accept: In a test area of 100 placed entities, moving one entity gives a save whose entity data names only that entity, with one component.
- **ENG-SAVE-002** (MUST): On load, a component the save doesn't hold takes its value from current content.
  - Accept: A test NPC is moved and the game saved. Its health is changed in content and the content cooked again. After loading, the NPC stands at the moved position with the new health.
- **ENG-SAVE-003** (MUST): On load, a component the save holds keeps the saved value, even if content has changed since.
  - Accept: A test NPC's current health is changed at run time and the game saved. New values for both fields of that component in content, cooked again, leave both saved values after loading, including the maximum health the game never changed.
- **ENG-SAVE-004** (MUST): Capture takes at most 10 ms of main-thread time on the reference machine.
  - Accept: Over 100 saves spread across the benchmark scene's run, the longest capture measured by the per-phase timers is at most 10 ms, and an I/O counter shows no file read during any capture.
- **ENG-SAVE-005** (MUST): A placed entity whose ID isn't in the placed-ID index is dropped on load with a logged warning, whether its area was loaded or not.
  - Accept: A save holds a live test mod NPC and one stored in an unloaded area. Loading it with the mod disabled logs one warning with a count of 2 and both IDs, neither is in the world or in world state, and references to them resolve to "unknown".
- **ENG-SAVE-006** (MUST): The destroyed record holds placed IDs only.
  - Accept: Spawning and destroying 100,000 test entities leaves the destroyed record empty and the save within 1 KiB of its size before. Each of their IDs resolves to "gone".
  - Refs: ENG-ARCH-017
- **ENG-SAVE-007** (MUST): The area record holds no entry for a placed entity held by its own place entry's area.
  - Accept: In a test region of 1,000 placed entities, moving 3 into other areas and 5 within their own gives an area record of 3 entries, and each of the others resolves to "not loaded" while its area is unloaded.
- **ENG-SAVE-008** (MUST): A save loads without a migration step after a field is added to a saved component.
  - Accept: A build that adds a field to a test component loads a save from the build before. When they spawn, a placed entity takes the field's value from content, and an entity spawned with no entry takes the field's default. No step runs, no warning is logged, and the save check reads no place entry, as an I/O counter shows.
  - Refs: ADR-0011
- **ENG-SAVE-009** (MUST): A save loads without a migration step after a field is removed from a saved component.
  - Accept: A build that removes a field from a test component loads a save from the build before, and the component's other fields keep their saved values.
  - Refs: ADR-0011
- **ENG-SAVE-010** (MUST): A migration step edits generic records, and it needs no Rust type from an older build.
  - Accept: A test step renames a field and converts an integer field to a float, in a build where neither old type exists. The loaded values equal the expected ones, and a save made afterward is in the current version.
  - Refs: ENG-GOAL-012, ADR-0011
- **ENG-SAVE-011** (MUST): A field whose type changed, with no step, resets with a warning.
  - Accept: A build that changes a test field from integer to boolean, with no step, loads a save from the build before. The field takes its value as an added field would, and one warning names it.
- **ENG-SAVE-012** (MUST): A component or resource the build doesn't register is dropped on load with a warning.
  - Accept: A build without a test component loads a save that holds it. Each other component loads with its saved value, and one warning names the dropped component.
- **ENG-SAVE-013** (MUST): A save older than the game's oldest supported version is rejected with a clear error.
  - Accept: With version 3 set as the oldest supported, a save of version 2 fails the save check with an error naming both versions.
- **ENG-SAVE-014** (MUST): A save made on one supported OS loads on the other.
  - Accept: A save from the test game on Windows and one on Linux each load on the other OS, and their world states match after loading.
- **ENG-SAVE-015** (MUST): A deferred effect whose type or entry no longer exists is dropped on load with a warning, and the rest of the queue runs in order.
  - Accept: A save with three deferred effects, the second naming a removed entry, loads with one warning, and the first and third apply in order.
  - Refs: ENG-LOOP-023
- **ENG-SAVE-016** (MUST): Each playthrough has one quicksave, and a new quicksave replaces it.
  - Accept: Two quicksaves in one test playthrough leave one quicksave file, holding the second. Another playthrough's quicksave is byte-identical to before.
- **ENG-SAVE-017** (MUST): Autosaves rotate per playthrough, up to the number the game sets.
  - Accept: With the number set to 3, five autosaves leave the newest three. Autosaves in a second test playthrough don't change the first's files.
- **ENG-SAVE-018** (MUST): The save list reads only each file's header and listing.
  - Accept: Listing 100 test saves reads no body block, as an I/O counter shows. A save with a corrupted body still appears in the list, and the save check rejects it.
- **ENG-SAVE-019** (MUST): A save's bytes reach the disk before the file replaces the previous save.
  - Accept: A trace of a save on each OS shows the temporary file written and flushed before the rename, and on Linux the directory flushed after it.
  - Refs: ENG-GOAL-013
  - Why: The kill test in ENG-GOAL-013 can't show power-loss safety.
- **ENG-SAVE-020** (MUST): A temporary file left by a killed process is ignored by the save list and removed at the next start.
  - Accept: A process killed during a write leaves a `.tmp` file. After a restart, the list doesn't show it, and the file is gone.
- **ENG-SAVE-021** (MUST): Loading one save twice, with the same input per tick and no streaming, gives identical runs.
  - Accept: A test scene with the benchmark scene's NPCs and combat is saved, then loaded three times with the same scripted input and with ENG-ARCH-002's precondition, every navmesh tile and other timing-dependent worker result applied before the first tick and none arriving during the run, twice at a frame cap of 60 fps and once at 30 fps. After 3600 ticks, the serialized world state is identical in all three runs.
  - Refs: ENG-ARCH-002
- **ENG-SAVE-022** (MUST): Capture stays within its budget with up to 1,000,000 area-record entries in stored state.
  - Accept: ENG-SAVE-004's test, repeated with 100,000 and with 1,000,000 spawned test entities in stored state, each with an area-record entry, still measures at most 10 ms.
- **ENG-SAVE-023** (MUST): Each save logs its capture time, write time, file size, and uncompressed world-state size.
  - Accept: One test save logs one line with all four values, and each is above zero.
- **ENG-SAVE-024** (MUST): World state past the size a game sets logs one warning per process run, and the game keeps running.
  - Accept: With the size set to 1 MiB, a test save holding 2 MiB of world state logs one warning on load, naming both sizes. In a new game that grows past 1 MiB, the first save past it logs one warning, and later saves log none. With no size set, the warning comes past 64 MiB.
- **ENG-SAVE-025** (MUST): A save whose game ID differs from the build's fails the save check with a clear error.
  - Accept: A save from a second test game fails the check with an error naming both game IDs, and the world is unchanged.
- **ENG-SAVE-026** (MUST): Loading a save never changes its file.
  - Accept: Loading a test save that needs a migration step, with a test mod disabled, leaves the file byte-identical. Loading the file again with the mod enabled restores the mod's state.
- **ENG-SAVE-027** (MUST): A save restores the active region.
  - Accept: Saving in the second region of a test world and loading from Main menu enters Play in that region, with the player at the saved position.
- **ENG-SAVE-028** (MUST): Taking an edit-mode snapshot writes no file and adds nothing to the save list.
  - Accept: Starting and stopping a play test leaves the save directory byte-identical.
  - Refs: ENG-ARCH-007
- **ENG-SAVE-029** (MUST): A change to stored state during a write leaves the file with the state as captured.
  - Accept: With a write slowed by a test hook, moving a stored test NPC during the write gives a save that holds its position from before the move.
- **ENG-SAVE-030** (MUST): A save holds the components an entity gained at run time.
  - Accept: Adding a test component to a placed entity, then saving and loading, gives the entity that component with its value.
- **ENG-SAVE-031** (MUST): A save names the components an entity lost at run time, and loading leaves them off.
  - Accept: Removing a test component from a placed entity, then saving and loading, gives the entity without it, though content defines it.
- **ENG-SAVE-032** (MUST): A save made after a load holds nothing that load dropped.
  - Accept: A save holds a test mod's stored NPC, a live NPC, and a destroyed entity. After loading with the mod disabled, a new save's entity sections hold neither NPC, and its destroyed record lacks the third ID.
- **ENG-SAVE-033** (MUST): A save made after loading an older save records the build's versions.
  - Accept: Saving after loading a test save of an older version writes the build's container and game save versions.
- **ENG-SAVE-034** (MUST): A failed migration step fails the save check and leaves the world unchanged.
  - Accept: In Play, loading a save whose test step returns an error shows an error naming the step, the state stays Play, and the serialized world state equals the one from before the attempt.
  - Refs: ENG-LOOP-024
- **ENG-SAVE-035** (MUST): A checked save loads the state that was checked, whatever happens to its file afterward.
  - Accept: Replacing a test save's file after its check, and deleting it in a second run, each load the state as checked.
- **ENG-SAVE-036** (MUST): A save whose active region's entry is gone fails the save check.
  - Accept: A save made in a test mod's region, checked with the mod disabled, fails with an error naming the region, and the world is unchanged.
- **ENG-SAVE-037** (MUST): A saved variable with no declaration is dropped on load with a warning.
  - Accept: A build without a test variable loads a save that holds it, with one warning naming it.
  - Refs: ENG-DATA-020
- **ENG-SAVE-038** (MUST): A saved variable whose type changed, with no step, resets to its default with a warning.
  - Accept: A build that changes a test variable from integer to boolean loads a save that holds it. The variable holds its default, and one warning names it.
  - Refs: ENG-DATA-020
- **ENG-SAVE-039** (MUST): A saved reference variable whose entry is gone resets to its default with a warning.
  - Accept: A test variable that holds a mod's item, loaded with the mod disabled, holds its default, and one warning names it.
- **ENG-SAVE-040** (MUST): A carried entity whose carrier is dropped on load is dropped with it.
  - Accept: A game item carried by a test mod's NPC is gone after loading with the mod disabled, and a warning names it. A starting item of a placed NPC of that mod is counted once, under the placed-entity row, not under the carried-entity row.
- **ENG-SAVE-041** (MUST): A saved deferred effect refers to entities by persistent ID.
  - Accept: A deferred effect that names a test NPC is saved, and new entities take the NPC's old runtime slot before loading. After loading, the effect applies to that NPC.
- **ENG-SAVE-042** (MUST): A deferred effect whose type's parameters changed, with no step, is dropped on load with a warning.
  - Accept: A build that adds a parameter to a test effect type loads a save with two such effects queued. Neither applies, and one warning names the type.
- **ENG-SAVE-043** (MUST): Two equal world states give equal uncompressed body bytes.
  - Accept: Moving test entities A and B in either order, to the same positions, gives equal bytes. A test area unloaded and loaded again, with no tick changing it, gives the same bytes as one never unloaded.
  - Refs: ENG-ARCH-002
- **ENG-SAVE-044** (MUST): A save restores the hierarchy of persistent entities.
  - Accept: A test chain of three persistent entities, parented in order, is saved and loaded. Each entity has its parent, `Children` lists match, and each world transform equals its value before the save.
  - Refs: ENG-ARCH-016
- **ENG-SAVE-045** (MUST): A persistent entity whose parent has no persistent ID loads detached, at the world transform it had.
  - Accept: A persistent test item parented to an entity with no persistent ID is saved and loaded. It has no parent, and its world transform equals its value before the save.
- **ENG-SAVE-046** (MUST): A save with a truncated body fails the save check.
  - Accept: Test saves cut within a file block and at a file block boundary each fail the check with an error, and the world is unchanged.
  - Refs: ENG-GOAL-025
- **ENG-SAVE-047** (MUST): Which autosave is oldest doesn't depend on the system clock.
  - Accept: Setting the system clock back one day between two autosaves still replaces the save with the lowest sequence number.
- **ENG-SAVE-048** (MUST): A save whose listing would pass its limit loses its thumbnail with a warning, and is written.
  - Accept: A test thumbnail of 1 MiB gives a complete save with no thumbnail and one warning.
- **ENG-SAVE-049** (MUST): A large save that needs field matching loads within the load budget.
  - Accept: ENG-GOAL-006's test, with a save holding 64 MiB of uncompressed world state in which every saved type's schema differs from the build's, gives a median load time ≤ 10 s.
  - Refs: ENG-GOAL-006
- **ENG-SAVE-050** (MUST): Deleting a save through the engine removes its file and its list entry.
  - Accept: Deleting one of three test saves leaves the other two byte-identical, and the list shows two.
- **ENG-SAVE-051** (MUST): A new game starts a new playthrough.
  - Accept: Two new test games give saves with different playthrough IDs.
- **ENG-SAVE-052** (MUST): Loading a save continues its playthrough.
  - Accept: Loading a test save and quicksaving replaces that playthrough's quicksave, and no other playthrough's.
- **ENG-SAVE-053** (MUST): The placed-ID index holds every placed entity of the active content, including mods.
  - Accept: A mod cook rebuilds the index, and a test mod's placed entity in an unloaded area resolves to "not loaded". With the mod disabled, its ID resolves to "unknown".
- **ENG-SAVE-054** (MUST): With content unchanged, a loaded world state equals the saved one before any tick runs.
  - Accept: For a test save with one deferred effect queued, the serialized world state in the first frame of Play after loading gives the same uncompressed body bytes as the save.
  - Refs: ENG-LOOP-023
- **ENG-SAVE-055** (MUST): The player, region-held entities, and carried entities each load intact.
  - Accept: A save with the player away from any area, a following NPC held by the region, and an item the NPC carries loads with all three present, each once, at their saved positions, and the item still carried. The player's persistent ID never resolves to "gone".
- **ENG-SAVE-056** (MUST): A save taken on any frame of a sliced spawn or unload holds each entity exactly once.
  - Accept: With an area of 5,000 test entities that is wanted but not required, so ENG-LOOP doesn't hold the saves back, a save on every frame of its spawn and of its unload each load to a world with every entity present once, with its state at the time of the save.
  - Refs: ENG-WORLD-024
- **ENG-SAVE-057** (MUST): A persistent child stores and spawns with its parent.
  - Accept: A test child parented at run time to an entity in another area unloads and loads with that entity, and at no time is live without it.
- **ENG-SAVE-058** (MUST): A child whose parent is dropped on load is dropped with it.
  - Accept: A game item parented to a test mod's NPC is gone after loading with the mod disabled, and one warning names it.
  - Refs: ENG-CORE-017
- **ENG-SAVE-059** (MUST): A save newer than the build in either version fails the save check, naming both.
  - Accept: A save with a higher container version, and one with a higher game save version, each fail the check with an error naming both versions, and the world is unchanged.
  - Refs: ENG-GOAL-025
- **ENG-SAVE-060** (MUST): A save with a wrong magic number or checksum fails the save check.
  - Accept: Changing the magic number, and changing one byte in each part and in one file block, each fail the check with an error, and the world is unchanged.
  - Refs: ENG-GOAL-025
- **ENG-SAVE-061** (MUST): The save check's result lists the mods added, removed, reordered, and updated to another version since the save.
  - Accept: A save with test mods A and B, checked with A removed, C added, then with A and B swapped, and then with B at another version, names each difference, the last with both versions.
  - Refs: ENG-GOAL-022
- **ENG-SAVE-062** (MUST): A failed write leaves no temporary file.
  - Accept: A write made to fail by a test hook leaves the directory with only the previous save.
  - Refs: ENG-GOAL-034
- **ENG-SAVE-063** (MUST): A file that can't be loaded still appears in the save list, marked invalid with the reason.
  - Accept: Test files with a corrupted header, a corrupted listing, a newer version, and another game's ID each appear as invalid with a reason, and can be deleted through the engine. A `.tmp` file doesn't appear.
- **ENG-SAVE-064** (MUST): A destroyed-record entry whose ID isn't in the placed-ID index is removed on load.
  - Accept: A destroyed test mod entity, loaded with the mod disabled, leaves no entry in the destroyed record.
- **ENG-SAVE-065** (MUST): A spawned entity whose entry is gone is dropped on load, and references to it resolve to "gone".
  - Accept: A test mod's item spawned in play and stored, loaded with the mod disabled, is not in world state, and a reference to it resolves to "gone".
- **ENG-SAVE-066** (MUST): At most one capture of each kind but manual waits for a write, and a newer one replaces it.
  - Accept: With a write stalled by a test hook, 10 autosaves leave one waiting, the last, and 3 manual saves all complete once the write ends. Two new manual saves requested in one frame give two files with distinct names. With 4 manual captures waiting, a fifth is rejected with an error.
- **ENG-SAVE-067** (MUST): A checked save is freed when the load screen closes without requesting Loading.
  - Accept: Checking a 64 MiB test save and closing the load screen returns the memory counter to within 1 MiB of its value before the check.
- **ENG-SAVE-068** (MUST): A save holds every world-state variable, and loading keeps its saved value even if its default has changed.
  - Accept: A test variable left at its default is saved. A new default in content, cooked again, leaves the old value after loading.
- **ENG-SAVE-069** (MUST): A variable declared after a save starts at its default on load.
  - Accept: A build that declares a new test variable loads a save from the build before, and the variable holds its default, with no warning.
  - Refs: ENG-DATA-020
- **ENG-SAVE-070** (MUST): After a game lowers its autosave count, the next successful autosave leaves that many.
  - Accept: With 5 autosaves and the count lowered to 3, one autosave leaves the newest 3. With that write made to fail by a test hook, all 5 stay.
- **ENG-SAVE-071** (MUST): Replacing a manual save keeps its file name and is atomic.
  - Accept: Replacing a test manual save keeps its path and raises the sequence number in its listing. Killing the process during the replace, 100 times, always leaves one loadable file at that path.
  - Refs: ENG-GOAL-013
- **ENG-SAVE-072** (MUST): Exit writes every capture waiting for a write before the process exits.
  - Accept: With a write stalled by a test hook, a manual save and an autosave made, then quitting and releasing the hook, gives three complete files, each loadable, and exit code 0.
  - Refs: ENG-LOOP-011
- **ENG-SAVE-073** (MUST): A failed write reports an error to the game, naming the save and the cause.
  - Accept: Saving to a full disk and to a read-only directory each report an error naming the cause, and the previous save still loads.
  - Refs: ENG-GOAL-034
- **ENG-SAVE-074** (MUST): An area's dead stored bytes stay bounded.
  - Accept: 10,000 changes to one stored test entity, followed by 1 s, leave the area's blocks at most twice the size of the state the table points at.
- **ENG-SAVE-075** (MUST): A merge never replaces a newer change.
  - Accept: With a merge slowed by a test hook, moving a stored test NPC during the merge keeps the new position after step 2 installs the result.
- **ENG-SAVE-076** (MUST): A saved component whose entry reference is gone is reverted to content on load, with a warning.
  - Accept: A test NPC's changed component names a test mod's item. Loaded with the mod disabled, the component has content's value, and one warning names the type. On an entity whose content lacks that component, it is absent.
- **ENG-SAVE-077** (MUST): In a release build, a save check with the build and mods unchanged decodes no component.
  - Accept: Checking a test save in the build that made it, with the same mods, leaves a decode counter at zero.
- **ENG-SAVE-078** (MUST): An entity with both a parent and a carrier follows its carrier.
  - Accept: A test item carried by the player and parented to a test NPC stays with the player when the NPC's area unloads, and isn't stored. After a save and load, the item has no parent and keeps the world transform it had when saved.
- **ENG-SAVE-079** (MUST): An effect's entity parameter accepts only a persistent ID.
  - Accept: A compile-fail test that passes a runtime entity ID to a test effect's entity parameter doesn't compile.
- **ENG-SAVE-080** (MUST): A save whose checksums match but whose data is inconsistent fails the save check.
  - Accept: Test saves with correct checksums and, one each, a declared length larger than the file, a file block that decompresses past 1 MiB, a directory byte range outside its block, one persistent ID in two sections, and a parent cycle each fail the check within 10 s with an error naming the problem, and the world is unchanged.
  - Refs: ENG-GOAL-025
- **ENG-SAVE-081** (MUST): A stored block's memory is freed only once no table, write, waiting capture, or snapshot refers to it.
  - Accept: With a write slowed by a test hook, forcing a merge of a test area's stored blocks during the write gives a file that holds the captured state, and the stored-block memory returns to its level before the write within one frame after the write ends.

## Open questions

None.

## References

None.
