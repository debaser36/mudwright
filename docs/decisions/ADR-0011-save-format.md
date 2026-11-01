---
id: ADR-0011
title: Store saves as a schema table with packed records, and migrate on generic records
status: accepted
summary: A save lists each component's fields once and holds packed binary records; fields match by name when schemas differ, and migration steps edit generic records, not old Rust types.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-DATA, ENG-WORLD, ADR-0003]
---

# ADR-0011: Store saves as a schema table with packed records, and migrate on generic records

## Context

ENG-GOAL-012 requires that every save records its format version and that the engine can migrate older saves. ENG-GOAL-025 requires rejecting newer and corrupt saves. Once saves exist in players' hands, their format is costly to change. The forces:

- Simplicity ranks first, robustness third (ENG-GOAL).
- Saves store components under their registered name (ENG-ARCH-006).
- Capture takes at most 10 ms (ENG-SAVE-004), and a save holds a delta against content, so saved bytes must be comparable with cooked bytes (ENG-SAVE, Changed state).
- The commonest change to a saved type is adding a field. With the game in development, that happens constantly.
- Old Rust types are gone from the build that must read an old save, unless someone keeps them.
- Only the engine and games register components. Mods have no code (ADR-0003), so a mod never introduces a schema.
- Content already sets components by registered name and field from TOML (ENG-WORLD, Place content kind), so the registry needs each such component's field names and types regardless of saves.

## Options

### Schema table and packed records

The file lists each component's and resource's fields, by name and type, once. Records after it are packed, with no per-record field names. If a type's schema matches the build's, records are read directly. If not, fields are matched by name.

- Pros: Adding or removing a field needs no migration. Reading in the normal case is as fast as raw packed data. Compact, because names appear once. Steps can work without old Rust types.
- Cons: A generic reader and a mapping path that normal play never exercises, so it needs its own tests. Every saved type needs a field description.

### Packed records with per-component versions

Each component has a version and a length, then opaque bytes.

- Pros: The least engine code and the fastest read. Unknown components are skipped by length.
- Cons: Every added field needs a version bump and a step, and each step must read old bytes by hand or keep the old Rust type. That cost falls on every game for every small change.

### Self-describing records

Every record carries its field names or tags with its values, as MessagePack or Protobuf-style encodings do.

- Pros: Handles added and removed fields as the schema table does. One record can be read alone.
- Cons: Larger and slower to write, which works against the capture budget. Cooked bytes would have to take the same form for the delta comparison.

### One version and raw bytes

Components are raw bytes, with one save-wide version, and a step transforms the whole file.

- Pros: Almost no format code.
- Cons: Any layout change anywhere needs a step and the old types. A component type that no longer exists can't be skipped without knowing its length.

### Text

Saves as TOML or JSON.

- Pros: Readable in a text editor.
- Cons: Larger and slower than binary, against the capture budget, and comparing with cooked bytes needs a second form. A development tool that dumps a save to text gives the readability without the cost.

## Decision

Use the schema table with packed records. The registry needs field descriptions for content anyway, so the schema table adds little, and it removes the commonest migration entirely.

- **Schema table**: for each saved component and resource, its registered name and its fields' names and types, in a closed set of field types.
- **Matching**: when a type's schema differs from the build's, fields match by name. A field the build has and the save lacks takes a default, and a field the save has and the build lacks is dropped. A component or resource the build doesn't have is dropped with a warning.
- **Migration steps** cover what matching can't: renames, type changes, and changes across components. A step moves a save from one version to the next, and it edits **generic records**, which are named fields with typed values, so a game keeps no old Rust types.
- **Versions**: a save records the container's version, set by the engine, and the game's save version, set by the game. A save newer in either is rejected (ENG-GOAL-025).

## Consequences

- Required: registering a serializable component or resource declares its fields, which refines ENG-CORE's serialization functions. A derive macro can generate this and the serialization functions together.
- Required: field types form a closed set that generic records can represent, which ENG-SAVE defines.
- Required: the mapping path and every migration step need their own tests, because normal play never runs them.
- Easier: adding or removing a field during development breaks no save.
- Limit: a step sees only what a save holds, so with a delta it sees only changed components. A step that splits one component into two can't assume an unchanged entity is present.
- Limit: a field with the same name and a new type, with no step, can't be converted. ENG-SAVE resets it, as ENG-DATA does for a variable.
- Possible: a development tool that dumps a save to text, since the schema table makes a file readable without the game.
