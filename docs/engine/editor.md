---
id: ENG-EDIT
title: Editor
status: review
summary: Edit mode and its panels: how edits reach source files, undo, the edit-mode world, the viewport and panels, dedicated views, renames that rewrite references, play tests, failures, and budgets.
depends: [ENG-GOAL, ENG-ARCH, ENG-LOOP, ENG-ASSET, ENG-DATA, ENG-WORLD, ENG-SAVE, ENG-SIM, ENG-DLG, ENG-TER, ENG-LOC, ADR-0006, ADR-0008, ADR-0014, ADR-0015, ADR-0018, ADR-0029, ADR-0031]
---

# Editor

## Purpose

Edit mode is the engine's editor: a mode of the engine executable that edits content in place and switches to play and back (ENG-GOAL, Tooling goals). This spec defines how the editor changes content, what it shows, which tools and panels it has, and how play tests run from it. It refines the Edit mode contract in ENG-ARCH and the Edit state in ENG-LOOP.

## Scope

- In: how edits reach source files, undo, the edit-mode world, the viewport and selection, the panels and dedicated views, source rewriting and renames that rewrite references, play tests, hot reload and external edits, failures, and budgets.
- Out: whether players get edit mode, and mod tooling (Q-003, mods spec); debug overlays and the profiler (diagnostics spec); the Edit state's transitions and the snapshot itself (ENG-LOOP, ENG-SAVE).

## Design

### Tool sets

The editor has these tool sets, each specified below:

| Tool set | Covers |
| --- | --- |
| World editing | Viewport, selection, transform handles, snapping and drop to ground, outliner, inspector generated from content schemas, content browser, problems list. |
| Dedicated views | Character view (body, items, routine, notes, topics; ADR-0015) and item view (stats, descriptions), as ENG-GOAL's tooling goals name them. |
| Quest and dialogue workspace | Creating, browsing, and editing quests and dialogue entries. |
| Scenery scatter brush | Painting scenery items onto the ground with density and random variation. |
| Terrain sculpt and paint | Editing heights, material layers, and holes in the source files ENG-TER defines. |
| Renames | Renaming entries, entities, and assets, rewriting every reference in sources (ADR-0006, ENG-WORLD, Persistent entities). |

The Phase 3 milestones decide the order in which they are built.

### Content roots

Each editor session writes to one **target root**, a content root given when the editor starts, normally the game's. The target root keeps its place in the load order: the game's root comes first, and a mod's root takes its place in the mod list, or comes last when the list doesn't hold it. Content from every other active root is shown and can be selected, but is read-only. An entry from a root before the target in load order can be edited through a patch or a copy; an entry from a root after it has no edit or copy command, since a patch or replacement in the target root would load before the entry it changes, which is invalid content (ENG-DATA, Files and entries). Editing an entry from an earlier root writes a patch entry for it in the target root (ADR-0031), holding only the fields the target root changes; later edits to the same entry extend that patch. The editor never writes outside the target root.

Patches survive game updates to the fields they don't touch and combine with other mods' patches, which a whole copy would not. The inspector therefore shows the merged entry, marks each field that the target root's patch sets, and offers to revert a marked field, which removes it from the patch. A patch with no fields left is deleted.

A patch can't remove a field, a table key, or a sub-entry (ADR-0031). An edit that removes one asks first, then turns the patch into a copy of the merged entry with the replace marker (ENG-DATA, Files and entries) and applies the edit to it. From then on the entry is a replacement, and the inspector marks every field as the target root's.

So the editor can serve a mod's root as well as the game's, whatever Q-003 decides about giving players the editor.

The target root is a command-line option of the game binary in a development build, defaulting to the game's own content root. A patch, or a copied entry, goes into a file of the target root with the same relative path as its original's file. A dialogue entry, whose syntax has no patch form, is copied with the replace marker on its first edit.

### The edit-mode world

Entering Edit from Boot or Main menu loads the world as a new game sees it: content with no changed state (ENG-LOOP, Edit). No ticks run in Edit, so nothing in it moves unless the editor moves it.

- **Placed positions**: every placed entity stands at its placed position, as its place entry says, so what is shown is what is edited. Routine derivation (ADR-0014) is skipped when an area spawns in Edit.
- **Editor clock**: the editor sets the in-game clock's day and time of day directly, for light and sky. A play test starts at that time.
- **Routine preview**: a toggle shows where routines put each NPC at the editor clock, as ghosts that can't be selected or edited.
- **Streaming focus**: the editor camera is the streaming focus (ENG-WORLD, Load set).

Starting a play test moves NPCs to their derived positions in its first tick, together with the player's placement (see Play tests), as a time skip does for live NPCs (ENG-SIM, Time skip). Leaving play restores the snapshot, so NPCs return to their placed positions.

The routine preview draws each ghost with a line to its placed position, and its tooltip names the routine step that put it there.

### Edits reach sources on commit

The source files are the only truth, in edit mode as in a text editor. An editing action ends in a **commit**, such as releasing a transform handle or confirming a field. Each commit is written to its source files at once, and nothing in the editor is ever unsaved:

1. The editor holds each source file it has touched as a document that keeps comments and order (`toml_edit` for TOML, ADR-0008), applies the commit to it, and writes the file atomically.
2. It hands the changed files to hot reload as a reload batch directly, without waiting for the file watcher's quiet period (ENG-DATA, Hot reload). The watcher's later event for the same write is recognized by the file's content and ignored.
3. Hot reload validates and applies the change as it would a hand edit. The world shows it after step 2 of the frame sequence.

During a commit in progress, such as dragging a handle, the editor previews the change on the live entity or scenery item without writing anything. Releasing writes the commit; cancelling restores the previous value.

Because every edit goes through hot reload, an edit in the editor and the same edit by hand have the same result, during edit and during a play test alike (ENG-ARCH-019).

A commit that writes several files, as a rename does, writes them one by one, each atomically. If a write fails, the editor writes the before content back to the files it already wrote, so the commit leaves no file changed, and reports the file that failed. A process that dies in the middle of such a commit leaves some files written and the history step unrecorded; the next start's validation reports any references it broke.

Numbers are written as the shortest decimal text that reads back as the same value, so a handle's commit and a hand edit of the same value give the same text.

A field checks what it can before it commits, such as its schema type and the syntax of a condition, and refuses invalid input in place. Errors that depend on other entries, such as a reference to a missing entry, are written and reported through hot reload like any invalid hand edit: the entry keeps its previous version, and the problems list shows the error.

The file is re-read before each commit, so a hand edit made since the last commit is never overwritten.

### Undo

Undo and redo walk the editor's own history of commits. A history step records, for each file it changed, the content before and after, or for an image, the changed rectangle before and after and the file's hash after the step.

- Undoing a step writes its before content back, as a commit of its own. A new commit drops every step that could be redone.
- The history is a stack. If any file of the next step to undo has changed since that step, by hand or by another tool, the step can't be undone; the editor names the file, and every older step stays blocked behind it until the player discards the history up to that step.
- The history lasts for the editor session and survives play tests. Edits made during a play test are in it too.

The history holds the last 1,000 steps; a commit beyond that drops the oldest.

### Rewriting sources

The editor changes only the text its commit is about. How it does so depends on the format:

- **TOML**: the editor edits the file's `toml_edit` document and serializes it. Before writing, it compares the new text with the old outside the byte ranges of the entries the commit edits. An entry's byte ranges are those of its tables, each running from the comments and blank lines right above its header to the next such range. If anything outside them would change, as when `toml_edit` regroups the dotted keys of another entry that lie scattered between its other keys (ADR-0008), the commit is refused: nothing is written, the editor names the file, and offers to open it in the text pane so the layout can be tidied by hand once. Hand-written files are therefore never reformatted by the editor.
- **Dialogue**: the editor writes dialogue files only from the text pane, whose content is the file's (see Quest and dialogue workspace), and through span edits for renames. It never serializes dialogue from a parsed entry, so the dialogue parser needs no lossless tree (ADR-0008, Consequences).
- **Images**: the terrain tools write whole PNG files (see Terrain sculpt and paint).

A **span edit** replaces exact byte ranges that a parser reported, such as the positions of references, and leaves every other byte as it was, as the tagging command does (ENG-DLG, Line tags and voice). Renames use span edits in every format, so their result is the same in TOML and dialogue.

A new entry is appended at the end of the file chosen for it, after a blank line.

### Renames

A rename changes the ID of an entry or sub-entry, the name of a placed entity, or the logical path of an asset, and rewrites every reference to it in the target root's sources. Only what the target root declares can be renamed; the command is disabled, with a message, for anything another root declares.

| Renamed | Rewritten |
| --- | --- |
| Entry or sub-entry ID | The ID where it is declared, every reference in TOML fields, conditions, effects, and dialogue, and the derived text keys of its text fields in the target root's PO files (ENG-LOC). |
| Placed entity name | The name, and every reference `<place entry>#<name>`. Its persistent ID changes (ENG-WORLD, Deriving placed IDs). |
| Asset logical path | The source file is moved, and every reference to the path is rewritten (ADR-0006). If the move changes the file's resolved import settings, because other import rules apply in its new directory, the rename lists the settings that change (ENG-ASSET, Import settings). |

A rename is one commit, so one undo step, however many files it touches. Before it writes, the editor lists every file and reference it will change.

- References from other content roots aren't rewritten, since they are read-only (see Content roots). The rename lists them as references that will break.
- When the renamed thing can be held by saves, as an entry ID, a sub-entry ID, or an entity's persistent ID can, the rename warns that saves made before it lose the reference. A released game covers this with a migration step (ENG-SAVE, Versioning and migration); the editor writes none.
- Renaming to an ID or name that already exists is refused, as is a new ID that isn't valid (ENG-DATA, Files and entries).

### Viewport

The viewport shows the edit-mode world through the editor camera, which is not the game's camera entity, and draws editor overlays on top: icons for lights, sound emitters, and markers, boxes for interior volumes (ENG-REN, Lighting), area bounds on request, and the selection.

**Camera**: holding the right mouse button looks around, and W, A, S, D, Q, and E fly; the scroll wheel changes the flying speed while the button is held. Alt and the left mouse button orbit around the selection, and F frames it. These are bindings in their own action set, so they can be changed (ENG-PLAT, Action sets). Bindings have no combinations (ENG-PLAT-039), so the look button, the orbit modifier, and the orbit button are actions of their own, which the camera code combines.

**Selection**: a click selects the entity or scenery item under the cursor, Shift adds to the selection, and a drag draws a selection box. Everything selectable belongs to one place entry, so the selection always maps to source text.

**Transforms**: handles move, rotate, and scale the selection, in world or local space. Moves snap to a grid and rotations to a fixed angle while snapping is on. **Drop to ground** moves each selected object down onto the collision below it. Dragging an asset or entry from the content browser places it on the surface under the cursor.

**Editing objects**: duplicate, delete, and parent within a place entry. New and duplicated entities get a unique name within their place entry (ENG-ARCH-020). New objects go into the **active place entry**, which the outliner sets.

Picking tests the ray against loaded collision first, then against the bounds of objects without collision, such as decals and icons, so the editor needs nothing from render beyond what it draws. The grid is 1 m and the angle 15°, both adjustable.

### World-editing panels

- **Outliner**: the loaded world as a tree of regions, place entries, and their scenery items and entities, with a filter by name, kind, and content root. It sets the active place entry, and shows where areas overlap.
- **Inspector**: the selection's fields, generated from the schema of its content kind or the registered components of an entity (ENG-DATA, Content kinds; ENG-ARCH-015). Conditions and effects show as text with a parsed form beside them (ENG-DATA, Effects in content). An entry from a root before the target is edited through a patch, with the fields the patch sets marked, and a command copies it into the target root as a replacement; an entry from a root after the target is read-only (see Content roots). With several objects selected, it edits the fields they share.
- **Content browser**: entries by content kind and assets by logical path, with search. It creates new entries from templates, places assets and entries by dragging them into the viewport, and shows an asset's resolved import settings and which rule set each (ENG-ASSET, Import settings).
- **Problems**: every current content error and warning, from cooking, hot reload, and the editor's own checks, with its content location (ENG-CORE). Selecting one opens its place: the entry in the inspector, or the file in the text pane.

Placing an asset creates a scenery item, and placing an entry that defines entities, such as a character or item, creates an entity that refers to it.

### Dedicated views

Dedicated views arrange inspector fields for one content kind and add what the generic inspector can't show (ENG-GOAL, Tooling goals):

| View | Shows |
| --- | --- |
| Character | Name, body, starting items, daily routine, notes (ENG-ENT, Entity definitions), and every topic offered for the character (see Quest and dialogue workspace). The routine is shown as a timeline of its steps, and selecting a step shows its place in the viewport. |
| Item | Its fields, including a game's stats through its field widgets, its descriptions in the default language, and where it is placed or carried in the target root's content. |

A game adds views for its own kinds, or for its components, as panels (see Panels and game extensions).

The routine timeline is editable. It shows one plan at a time, as its periods along the game's day. Dragging the boundary between two periods changes the later period's `at` time, kept between its neighbors, so periods never swap order or share a start time (ENG-SIM, Daily routines). A period is added by splitting one and removed from the timeline, except a plan's last one. Each drag or change is one commit. The selected period's other fields, such as its role and activity, are edited in the inspector.

Drags snap to 15 minutes of clock time, and a split divides a period at the clicked time into two copies of it.

### Panels and game extensions

The editor's UI is egui (ADR-0029), drawn on render's 2D path (ENG-REN, Boundaries). Every view is a **panel**: the engine's own, such as the outliner or the character view, and a game's alike.

A game registers panels and **field widgets** in Rust through the editor crate, behind the same cargo feature that leaves the editor out of release builds (ENG-GOAL-017):

- A panel draws with egui and reads and edits content through the editor's API, so its edits are commits like any other and enter the undo history.
- A field widget draws one schema field type, or one component's field, in the inspector. It replaces the generic widget for that type wherever the inspector shows it, including inside the dedicated views.

A field or component with no registered widget gets the generic widget for its schema type. So every content kind and component is editable from the start, and a game adds widgets only where the generic form is awkward.

Panels dock in a single window around the viewport, and the layout is stored per user, not in the content root.

### Quest and dialogue workspace

The workspace lists quests and dialogue entries, creates new ones from templates, and edits them.

**Dialogue** is edited as text, the form it is stored in (ADR-0008):

- A text pane shows the dialogue file with highlighting for the dialogue syntax, the errors of the last reload at their positions, and completion for entry IDs, sub-entry IDs, labels, query functions, and effect types from active content.
- Beside it, a **flow graph** generated from the parsed entry shows topics, nodes, choices, and jumps. It is read-only: clicking an element moves the text pane to it.
- Commands for a new dialogue entry, topic, node, or choice insert a text template at the caret.

The editor therefore never restructures dialogue it didn't write, and the dialogue parser needs no lossless tree (ADR-0008, Consequences). The text pane's content is the file's content, and a commit writes it whole. The pane remembers the file content it was opened or last committed from. If the file on disk differs at a commit, because of a hand edit or another tool, the commit is refused, and the pane offers to reload the file, dropping its own changes, or to commit its text over the file as a new step; so ENG-EDIT-004's promise holds for the text pane too.

**Quests** are TOML (ADR-0008), so the workspace edits them like any entry: forms for the quest and its steps, and a step graph that shows which step leads to which. Unlike the dialogue flow graph, the step graph edits: adding a step or a link between steps is a commit.

The **character view** lists every topic offered for its character, across all files and content roots, with each topic's condition, and opens the topic in the text pane (ADR-0015).

The text pane commits 500 ms after the last keystroke and when it loses focus. While it has focus, its own undo works per keystroke; each commit is one step in the editor's history.

### Scenery scatter brush

The scatter brush paints scenery items onto the ground under the cursor, into the active place entry. A brush preset sets the assets to choose from, with weights, the density per square meter, the minimum spacing between items, and random ranges for rotation about the vertical axis, scale, and sinking into the ground. An option aligns items to the ground's slope, and a slope limit keeps items off steep ground.

- Each painted item is an ordinary scenery item (ADR-0018), which can be selected, moved, or deleted like a placed one.
- One stroke is one commit, written when the mouse button is released.
- An erase mode removes scenery items of the preset's assets under the brush.

Brush presets are entries of the editor-only `scatter_brush` content kind that the cooker leaves out, so they are shared through the target root. Every build registers the kind, so content holding presets validates without the editor. Each stroke uses a new random seed. The minimum spacing holds between the stroke's items and toward items of the preset's assets already in the place entry.

### Terrain sculpt and paint

The terrain tools edit the source files of the region's terrain (ENG-TER, Source files):

| Tool | Writes |
| --- | --- |
| Raise, lower, smooth, flatten to a height | The heightmap |
| Paint a terrain layer | The weight images, adding one if the layer has none |
| Cut and fill holes | The hole mask, created if the terrain has none |

One stroke is one commit, written when the mouse button is released. Since terrain hot reload re-cooks the whole terrain and may take seconds (ENG-TER, Hot reload), the editor previews each stroke at once in drawing and collision, and keeps the preview until the re-cooked terrain replaces it. A re-cook replaces the preview only if it includes the latest stroke; otherwise the preview stays, and a re-cook with every stroke so far follows. The undo or redo of a stroke is previewed as a stroke is.

An undo step for an image holds the changed rectangle of pixels, before and after, rather than the whole file.

A paint stroke moves the painted layer's weight toward full at each weight point under the brush, by the brush's strength and falloff, and shrinks every other layer's weight by the same share; a point with no weight, which is layer 0 alone, starts as layer 0 at full. A cut makes every cell whose center lies under the brush a hole, and a fill makes it ground again. A weight image or hole mask that a stroke creates is named after the terrain source, `<terrain>_weights<n>` or `<terrain>_holes`, and its undo removes the file and its line in the source.

The brush has a radius, a strength, and a falloff curve; heights are edited in the heightmap's 16-bit range, so a stroke can't exceed the terrain source's height range. The preview needs development-only calls on render's and physics' terrain data, which their crates expose behind the editor feature.

### Play tests

A play test starts in one of two ways:

- **From the camera** (default): the player is placed on the ground below the editor camera, facing the camera's direction.
- **From the new-game start**: the player is placed at the new-game start marker (ENG-WORLD, Place content kind).

The snapshot holds the edited world as it is, with the player where the edited world has it (ENG-LOOP, Save point). The editor queues the player's placement as a UI command after the snapshot, so it applies in the play test's first tick, and leaving play returns the player to where it was. The editor requests Play only once the surroundings at the start position are loaded, and shows that it is waiting until then, with a command that cancels the start (ENG-LOOP, Edit).

During a play test, the game runs in the viewport through the game's camera, and the panels stay open around it:

- Panels keep editing content. Their commits apply through hot reload, as in Edit, and stay after the play test (ENG-ARCH-019).
- The inspector also shows the live component values of a selected entity, read-only, updated each frame.
- A key toggles whether mouse and keyboard go to the game or to the panels. While the game has them, the panels take no input, and input reaches the simulation as in Play (ENG-ARCH-018). While the panels have them, the game's screens and simulation take no input from any device, and the mouse is released. A play test starts with the game holding input. Another key hides the panels, so the viewport fills the window.
- A key stops the play test from any state of it (ENG-LOOP, Edit).

From the camera, the editor first waits for the surroundings the player needs at the camera's horizontal position to load, then finds the ground by a ray straight down from the camera, taking its first hit. Only if it hits nothing within 1,000 m once they are loaded does the play test not start, and the editor says why. From the new-game start, the editor must have the start marker's region open; otherwise the play test doesn't start, and the editor says why. During a play test, an entity is selected by clicking it while the panels have input; the selection then follows the live entity.

### Opening the editor

The editor reopens the region and camera position of the user's last editor session. The first time, or if that region no longer exists, it opens at the new-game start marker.

A development build enters Edit when started with the `--editor` command-line option, and its main menu offers the editor too (ENG-ARCH, Application states). A build without the editor ignores the option with a warning, shows no editor button, and refuses a request for Edit as an invalid transition (ENG-GOAL-017). Editor state per user, such as the camera position, the panel layout, and snapping settings, is a file in the user data directory (ENG-PLAT, File system paths), never in a content root.

### Sound and drawing in Edit

- **Sound**: ambience beds, sound emitters, and reverb play in Edit, and music plays only while the editor's music toggle is on (ENG-AUD-048). The toggle is part of the per-user editor state and is off by default.
- **Light**: the editor clock sets the time of day, so light and sky show as they will at that time (see The edit-mode world). Reflection probes recapture when anything in their volume changes (ENG-REN-058).
- **Overlays**: icons, boxes, area bounds, routine ghosts, and brush outlines are drawn by the editor over the world in Edit. During a play test, only the selection is drawn.

### Failures

| Failure | Result |
| --- | --- |
| Writing a file fails, for example on a full disk or a read-only file | The commit isn't applied, the history doesn't change, and the error names the file. The world keeps its previous state. |
| A commit would reformat text outside its entries | Refused (see Rewriting sources). |
| A written commit is invalid content | The file keeps the commit, and hot reload keeps the previous version active and reports the error (ENG-DATA, Hot reload). The problems list shows it until a later edit fixes it. |
| A file changed by hand since a history step | That step can't be undone (see Undo). |
| A file is changed by hand while a commit is being prepared | The file is re-read before the commit, so the hand edit is never overwritten. |
| Loading the world to edit fails | A load failure, ending in Main menu (ENG-LOOP, Edit). |
| A bug in an editor panel panics | The process aborts, as for every panic (ENG-ARCH-011). |

### Budget

Edit mode and play tests are outside the game's frame budgets (ENG-ARCH, Frame budget). The editor sets its own targets on the reference machine (ENG-GOAL, Platforms and hardware baseline):

- Edit mode holds at least 30 frames per second with the panels open in a busy area of the test game.
- A commit to a data entry shows in the world within 0.5 s of the commit. Terrain and other assets have no such target, as for asset hot reload (ENG-GOAL, Tooling goals).

A busy area is the test game's densest area, with 50 NPCs in view and the routine preview on.

## Requirements

- **ENG-EDIT-001** (MUST): Every commit is written to its source files when it is made; edit mode holds no unsaved changes.
  - Accept: Killing the process right after a commit and starting the editor again shows the committed change in the source file and in the edit-mode world.
- **ENG-EDIT-002** (MUST): A commit reaches the world through hot reload, with the same result as the same change made by hand in the source file.
  - Accept: Moving a placed entity with a handle, and editing its transform by hand to the same value, give byte-identical source text after the edit and identical cooked content.
- **ENG-EDIT-003** (SHOULD): A commit to a data entry shows in the world within 0.5 s.
  - Accept: On the reference machine, in the test game's densest area, 100 commits that each change one field of a placed entity all show within 0.5 s, measured from the commit to the first presented frame that shows the change.
- **ENG-EDIT-004** (MUST): The editor re-reads a file before each commit, so a commit never overwrites a hand edit.
  - Accept: A hand edit saved after the editor last read a file, and before a commit to another entry of that file, is present in the file after the commit.
- **ENG-EDIT-005** (MUST): A commit never changes source text outside the entries it edits.
  - Accept: For a set of test files with comments, mixed content kinds, and entries of one kind scattered between others, 1,000 random commits leave every byte outside the edited entries unchanged. A commit that `toml_edit` would reorder is refused, and the file stays byte-identical.
- **ENG-EDIT-006** (MUST): Undoing a history step restores every file it changed to the content it had before the step.
  - Accept: After 50 random commits across 10 files, undoing all 50 leaves every file byte-identical to its state before the first commit, and redoing all 50 gives the state after the last.
- **ENG-EDIT-007** (MUST): A history step whose file has changed since the step can't be undone, and the editor names that file.
  - Accept: After a commit, a hand edit to the same file makes undo of that commit fail with a message naming the file, and the file stays unchanged.
- **ENG-EDIT-008** (MUST): A failed write leaves the world and the history unchanged and names the file.
  - Accept: A commit to a read-only file reports an error naming it, the world shows the previous state, and the history's length is unchanged.
- **ENG-EDIT-009** (MUST): The editor writes content only inside its target root.
  - Accept: With a test mod's root as target, editing a field of a game entry creates a patch entry in the mod's root, and every file in the game's root has its previous hash. With the game's root as target and a test mod active, a mod entry offers no edit or copy command.
- **ENG-EDIT-010** (MUST): A rename rewrites every reference to the renamed thing in the target root's sources as one commit.
  - Accept: Renaming a test entry ID referenced from a TOML field, a condition, an effect, a dialogue file, and a PO file's derived key, then cooking, reports no errors. One undo restores every touched file byte-identically.
- **ENG-EDIT-011** (MUST): A rename changes only the byte ranges of the renamed declaration and its references.
  - Accept: For the rename of ENG-EDIT-010, a diff of every touched file shows changes only inside those ranges.
- **ENG-EDIT-012** (MUST): Before a rename writes, the editor lists the references in other content roots that will break, and warns if saves can hold the renamed thing.
  - Accept: Renaming an entry referenced from a test mod lists the mod's reference. Renaming a placed entity shows the save warning; renaming an asset shows no save warning.
- **ENG-EDIT-013** (MUST): In Edit, every placed entity stands at its placed position, whatever its routine says.
  - Accept: A test NPC whose routine puts it in another area at the editor clock's time stands at its placed position in Edit. With the routine preview on, a ghost stands at its derived position.
- **ENG-EDIT-014** (MUST): A play test starts at the editor clock's time, with NPCs at their derived positions.
  - Accept: With the editor clock at 22:00, the first tick of a play test has the clock at 22:00, and the test NPC of ENG-EDIT-013 is at its derived position.
- **ENG-EDIT-015** (MUST): A play test started from the camera places the player on the ground below the editor camera, and one started from the new-game start places it at the start marker.
  - Accept: In each case, the player's position at the start of the first tick, before its movement, is within 0.1 m of the expected point.
- **ENG-EDIT-016** (MUST): Leaving a play test returns the player to its position in the edit-mode world.
  - Accept: After a play test started from the camera, the player entity in Edit is at its placed position.
- **ENG-EDIT-017** (MUST): During a play test, mouse and keyboard input goes either to the game or to the panels, never to both.
  - Accept: With the panels holding input, a movement key moves no character and types into a focused field; after the toggle, it moves the player, and the panels receive nothing.
- **ENG-EDIT-018** (MUST): The editor writes a dialogue file only with the text pane's content or through span edits.
  - Accept: A test dialogue file with unusual spacing and comments, after a rename and the insertion of a topic template, differs from its original only in the renamed spans and the inserted template.
- **ENG-EDIT-019** (MUST): The character view lists every topic offered for its character, across all dialogue files and content roots.
  - Accept: A test character with topics from three dialogue files in two content roots shows all of them, each with its condition.
- **ENG-EDIT-020** (MUST): Every schema field type and every registered component can be edited in the inspector without a registered field widget.
  - Accept: A test component with one field of each schema field type, and no field widget, can have each field edited in the inspector, and each commit writes the expected TOML value.
- **ENG-EDIT-021** (MUST): A registered field widget replaces the generic widget wherever its field appears.
  - Accept: A test widget registered for one field type appears for that field in the inspector, in the character view, and in the item view.
- **ENG-EDIT-022** (MUST): Edits made in a game's panel are commits and enter the undo history.
  - Accept: A test panel that changes a field produces one history step, which undo reverts.
- **ENG-EDIT-023** (MUST): One scatter stroke adds its items as individual scenery items of the active place entry, in one commit.
  - Accept: A stroke with a density of 0.1 per m² over a flat 100 m² adds 10 ± 3 scenery items, none closer than the preset's minimum spacing. One undo removes all of them.
- **ENG-EDIT-024** (MUST): A terrain stroke shows in drawing and collision in the frame after it ends, and the re-cooked terrain matches the preview.
  - Accept: After a raise stroke, a ray cast at the stroke's center in the next frame hits the raised height. After the re-cook, the height there differs from the preview by at most one heightmap step.
- **ENG-EDIT-025** (MUST): The editor reopens the region and camera position of the user's last editor session.
  - Accept: Closing the editor at a camera position and starting it again places the camera there, within 0.01 m.
- **ENG-EDIT-026** (SHOULD): Edit mode holds at least 30 frames per second.
  - Accept: On the reference machine, in the test game's densest area with the panels open and the routine preview on, a 60 s capture has no frame longer than 33.3 ms.
- **ENG-EDIT-027** (MUST): Editing a field of an entry from another content root writes a patch entry in the target root that holds only the changed fields.
  - Accept: With a test mod as target, changing one field of a game item in the inspector writes a patch with `patch = true`, the item's ID, and that one field. After a test game update changes a different field of the item, the merged item has both changes.
  - Refs: ADR-0031
- **ENG-EDIT-028** (MUST): The inspector marks the fields a target root's patch sets, and reverting the last marked field deletes the patch.
  - Accept: After two fields of a game item are changed, the inspector marks exactly those two. Reverting both restores the game's values and leaves no patch for the item in the target root.
- **ENG-EDIT-029** (MUST): An edit that removes a field, table key, or sub-entry from a foreign entry asks before replacing the patch with a copy of the merged entry.
  - Accept: Removing a sub-entry of a patched game item shows a confirmation; confirming writes a replacement holding the merged entry without that sub-entry, and cancelling leaves the patch unchanged.
- **ENG-EDIT-030** (MUST): The editor requests Play for a play test only once the surroundings the player needs at the start position are loaded.
  - Accept: Starting a play test from a camera above an unloaded area shows that the editor is waiting, enters no Play until the area is loaded, and then enters Play with the player on the ground below the camera. Cancelling while it waits leaves Edit as it was.
- **ENG-EDIT-031** (MUST): Dragging a period boundary on the routine timeline changes the later period's start time in the source file.
  - Accept: In a test character's plan with periods starting at 08:00 and 12:00, dragging the boundary to 13:00 writes `13:00` as the second period's start, hot-reloads the character, and adds one history step, which undo reverts to 12:00. Dragging it before 08:00 stops at the first period's start plus one snap step.
- **ENG-EDIT-032** (MUST): A commit that writes several files changes either all of them or none.
  - Accept: Renaming a test entry referenced from 5 files, with the third made read-only by a test hook, reports the read-only file, and all 5 files are byte-identical to before.
- **ENG-EDIT-033** (MUST): The text pane refuses a commit when its file changed on disk since the pane read it.
  - Accept: With a dialogue file open in the text pane, a hand edit saved to the file and then a keystroke in the pane lead to no write after 500 ms; the pane offers reload or overwrite, and reloading shows the hand edit.
- **ENG-EDIT-034** (MUST): The history holds the last 1,000 steps, and a new commit drops the steps that could be redone.
  - Accept: After 1,001 commits, 1,000 undos succeed and the 1,001st reports nothing left. After two undos and a new commit, redo reports nothing to redo.
- **ENG-EDIT-035** (MUST): A rename to an ID that already exists, or that breaks the ID rule, is refused, and so is a rename of something another root declares.
  - Accept: Renaming a test item to an existing item's ID, and to `Iron-Sword`, each write nothing and name the reason. With a test mod as target, the rename command on a game entry is disabled.
- **ENG-EDIT-036** (MUST): A paint stroke writes the painted layer into the terrain's weight images and a hole stroke writes the hole mask, each in one commit whose undo step holds only the changed rectangle; a stroke adds the weight image or the hole mask to the terrain source when it has none.
  - Accept: On a test terrain whose weight images hold no layer 2, a paint stroke of layer 2 adds a weight image to the terrain source, and after the re-cook layer 2 is the strongest layer at the stroke's center; one undo restores both files. On a test terrain without a hole mask, a hole stroke creates one, and in the next frame a ray cast at the stroke's center passes through the terrain; one undo removes the mask and its line in the source.
- **ENG-EDIT-037** (MUST): A paint or hole stroke shows in drawing in the frame after it ends, including the first one on a terrain without weight images or a hole mask, until the re-cooked terrain replaces it.
  - Accept: On a test terrain without weight images or a hole mask, after a paint stroke of layer 2, the next frame draws layer 2's base color at the stroke's center; after a hole stroke there, the next frame draws no terrain at its center. After the re-cook replaces the preview, the pixel at the center is the same as in the preview's frame.

## Open questions

- Q-003: whether players get edit mode. If they do, ENG-GOAL-017 is revisited, and the editor must work on release-like builds against cooked content.

## References

None.
