---
id: ADR-0031
title: Let mods patch listed fields of an entry, with conflicts per field path
status: accepted
summary: Besides replacing a whole entry, a mod can patch it with an entry marked `patch = true` that lists only the fields it changes; tables merge by key, sub-entry lists by sub-entry ID, and every other value is replaced whole; two mods conflict only where their changes overlap by field path.
depends: [ENG-GOAL, ENG-DATA, ENG-LOC, ADR-0008]
---

# ADR-0031: Let mods patch listed fields of an entry, with conflicts per field path

## Context

ENG-GOAL-021 requires a conflict report when two mods change the same entry, with the later mod in the load order winning, and left open whether that is per entry or per field. ENG-DATA makes the entry the unit a mod replaces: a mod declares the entry's kind and ID with the replace marker and provides the whole entry.

Whole-entry replacement has two costs for mods that change little:

- Two mods that each change one field of the same NPC conflict, and one change is lost. Games built this way, such as Bethesda's, rely on players building compatibility patches or using outside merge tools. ENG-GOAL wants modders to need no tools beyond the game.
- A replacement is a copy of the entry as it was when the modder took it. A game update that changes the entry's other fields is silently undone for every player with the mod, and nothing can detect it.

Other games patch below the record level; RimWorld's XML patch operations, for example, add, remove, and replace individual nodes.

The forces from accepted docs:

- Simplicity ranks first, authoring productivity second, and robustness third (ENG-GOAL, Quality attributes). Modders are authors.
- Release builds have no game sources. The mod cooker works from cooked entries and the lists of what they use (ENG-DATA, Cooked form).
- Every mod is cooked again whenever the mod list or the game build changes (ENG-DATA, Cooked form), so a mod's cooked result may depend on the mods before it.
- A cooked replacement overrides the earlier entry by package key (ENG-DATA, Cooked form; ENG-ASSET, Packages); the runtime sees one entry per kind and ID.
- Text keys are scoped by content root, and a replacement's text belongs to the mod's root (ENG-LOC, Text keys).

## Options

### Whole-entry replacement only

- Pros: no new concept. The cooker never merges, and the cooked form doesn't need to be readable back.
- Cons: both costs above. The fix for colliding tweak mods is a hand-made compatibility mod per pair.

### Implicit per-field merging of replacements

The cooker diffs each full replacement against the entry it replaces and merges only the changed fields.

- Pros: modders write nothing new.
- Cons: a field copied from an older game version looks like a deliberate change, and a missing optional field could mean "removed" or "never copied". Merges are hard to predict and to explain in an error.

### Patch entries alongside replacement

A mod entry with `patch = true` lists only the fields it changes.

- Pros: tweak mods that touch different fields stack without conflict, and a patch survives game updates to fields it doesn't name. Conflicts are reported exactly where changes overlap. One merge rule covers every kind.
- Cons: a merge stage in the cooker, and cooked entries must decode back into field trees, since release builds have no sources to merge with. Errors in a merged entry must point at two origins.

### Patch entries with list operations

As patch entries, plus operations that add, remove, or insert elements of plain arrays.

- Pros: covers changes such as adding one tag without restating the list.
- Cons: an operation syntax, and rules for matching array elements that have no ID. It can be added later on top of patch entries without changing them.

## Decision

Patch entries alongside replacement. The deciding reason is ENG-GOAL's promise that modders need no tools beyond the game: with whole-entry replacement, the common case of two small mods touching one entry needs a merge tool or a compatibility mod. Patches handle that case with one bounded merge rule, and the replacement's silent loss of game updates goes away for every mod that patches instead of copying.

The rules:

- **Marker**: `patch = true`, a fourth reserved key beside `id`, `replace`, and `vars` (ENG-DATA, Source formats). An entry with both `patch` and `replace` is invalid content.
- **Target**: like a replacement, a patch applies to the entry as it stands after all content before the mod in load order, including earlier mods' replacements and patches. A patch whose kind and ID match no such entry is invalid content, as for a replacement.
- **Merge**: a table field merges key by key, recursively. A list that holds sub-entries (ENG-DATA, Content kinds) merges by sub-entry ID: a sub-entry with an existing ID merges into it by these same rules, and one with a new ID is added. Every other value, including scalars, plain arrays, conditions, and effects, replaces the earlier value whole.
- **No removal**: a patch can't remove a field, a table key, or a sub-entry. Removal needs a replacement.
- **Validation**: the merged entry is validated as a whole, with every stage of ENG-DATA. If it is invalid, the patching mod is invalid content.
- **Conflicts**: a mod's change conflicts with an earlier mod's change to the same entry when their field paths overlap: the same path, or one inside the other. A replacement overlaps every path. Overlapping changes are reported (ENG-GOAL-021), and the later mod wins. Non-overlapping changes are not conflicts.
- **Cooked form**: the cooker writes the merged entry into the patching mod's package under the entry's package key, so the runtime sees one entry, as for a replacement.

## Consequences

- ENG-DATA's cooked form must decode back into a field tree by the kind's schema, so the mod cooker can merge with the game's entries in a release build. Compiled conditions and effects need no decoding, since a patch only replaces them whole.
- Each field of a merged entry keeps the content location it came from, so an error names the patch's file for a patched field, and the game's or an earlier mod's entry otherwise.
- ENG-LOC: a patch's text fields belong to the mod's root, and the entry's other text fields keep the root and translations they had.
- ENG-MOD defines the conflict report and its tests. The editor writes a patch when it edits an earlier root's entry, and a replacement only when an edit removes what a patch can't (ENG-EDIT, Content roots).
- List operations stay possible as a later addition, through a new ADR.
