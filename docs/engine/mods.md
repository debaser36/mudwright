---
id: ENG-MOD
title: Mods
status: review
summary: What a mod is on disk, its manifest and identity, installing and discovering mods, the mod list and load order, patch entries and conflicts, cooking mods in release builds, mods in development builds, mods across game updates, untrusted mod content, failures, and the mod cook budget.
depends: [ENG-GOAL, ENG-ARCH, ENG-DATA, ENG-ASSET, ENG-SAVE, ENG-LOC, ENG-UI, ENG-PLAT, ENG-LOOP, ADR-0031]
---

# Mods

## Purpose

ENG-GOAL makes mods a capability goal: they replace and add data content and assets, several at once in a load order, cooked by the release build itself. Other specs already define what a mod's content does once it is active. This spec defines the mod as a unit around that: what it is on disk, how the engine finds it, how the player orders it, when it conflicts with another mod, and when and how it is cooked.

## Scope

- In: the mod's form on disk and its manifest, mod IDs, installing and finding mods, the stored mod list and load order, dependencies, patch entries and conflict reports (ADR-0031), when mods are cooked again and what that reuses, mods in development builds, mods across game updates, mod content as untrusted input, failures, and the mod cook budget.
- Out: mod scripting (ENG-GOAL, Non-goals); replacing entries and the replace marker, invalid content, and references between mods (ENG-DATA); the package stack and asset replacement (ENG-ASSET); saves that meet changed mods (ENG-SAVE); translation mods (ENG-LOC); the mod list screen (ENG-UI); which content kinds a game lets mods change, and whether players get edit mode (each game).

## Design

### What a mod is

A mod is a content root (see the glossary) plus a **mod manifest**, and is installed in one of two forms:

- **Folder**: a directory holding the manifest and the mod's sources.
- **Archive**: a zip file with the same layout inside.

Folders are what a modder works in and what download services deliver. An archive is one file that is easy to share by hand. Both cook the same: ENG-ASSET's byte-identical rule holds whichever form the sources come in.

The manifest is `mod.toml` at the root of the folder or archive. An archive may instead hold one top-level directory with the manifest in it, since that is what most tools produce when zipping a folder. Archives are read in place and never unpacked to disk.

The manifest is TOML (ADR-0008) and holds:

| Field | Meaning |
| --- | --- |
| `id` | The **mod ID**, which identifies the mod everywhere: in the mod list, in saves (ENG-GOAL-022), in content locations (ENG-CORE), and as the root name of its text keys (ENG-LOC, Text keys). |
| `name`, `description`, `author` | Shown in the mod list. `name` and `description` are plain strings in the mod's own language, not text keys. |
| `version` | The mod's own version, shown in the mod list and recorded in saves. The engine compares versions only for equality. |
| `game_version` | The game version the mod was made for (see Mods across game updates). |
| `requires` | The mod IDs this mod needs (see Mod list and load order). |

`id`, `name`, and `version` are required, and any other field may be left out; a key not in the table makes the manifest invalid. A mod ID is 1–64 characters of lower-case ASCII letters, digits, and underscores, starting with a letter, so it is safe as a file name and a PO file name (ENG-LOC, Translation files). `game` and `engine` are reserved, and a game may reserve more. `version` and `game_version` are free strings; the engine never orders them.

An archive mod is read-only: an editor session can't use it as its target root (ENG-EDIT, Content roots), and hot reload treats a change to the archive as a change to every file in it.

### Installing and finding mods

A player installs a mod by placing its folder or archive in a **mod directory**. The engine never downloads or unpacks mods. There are two kinds of mod directory:

- `mods/` in the user data directory (ENG-PLAT, File system paths), which always exists. It survives reinstalls and needs no write access to the install directory.
- Directories the game registers at startup, such as a store's download folder for subscribed mods. Talking to a store is game code; the engine only reads the directories.

Boot scans every mod directory once. Each folder and each `.zip` file in it, except those whose name starts with a dot, is an installed mod, and one without a `mod.toml` where the engine looks for it is broken. Other files are ignored. An archive holds its `mod.toml` at its root or inside exactly one top-level directory, ignoring a `__MACOSX/` directory. A `.zip` that isn't a valid archive is broken, listed under its file name.

When two installed mods have the same mod ID, wherever they are, all of them are broken, and each one's error names every location, so the player sees which copies to remove. Picking one silently would make the active content depend on scan order.

### Mod list and load order

The **mod list** is the player's stored list of installed mods in load order, each active or inactive. ENG-UI's mod list screen edits it, and changes take effect at the next start (ENG-UI-040).

The mod list is a TOML file in the user data directory, holding mod IDs in load order with their active flag. A listed mod that is no longer installed stays in the list, shown as missing, until the player removes it, so reinstalling it keeps its place. A newly found mod is inactive unless the game registers that new mods start active, for example for store subscriptions.

A mod's `requires` field lists the mods it needs. At Boot, before cooking, the engine checks each active mod: every mod it requires must be installed, active, and earlier in the load order. A mod that fails this check is disabled, and its error names the missing or misplaced mod. The check runs in load order, so a mod whose requirement was disabled is disabled too, with an error naming that mod, as ENG-DATA does for references (ENG-DATA-010). It runs again after validation and after the player skips mods, so a requirement disabled for any reason, a failed requirement, invalid data content, a skip, or a failed store, disables the mods that need it.

A mod in this run is in one of these states:

| State | Means |
| --- | --- |
| **Running** | Active in the list, cooked, and loaded this run. Saves list exactly the running mods. |
| **Skipped** | Active in the list, but its cook didn't finish this run (see Cooking mods). Not running. |
| **Disabled** | Active in the list, but taken out for this run by a failed requirement or invalid data content. Not running. |
| **Broken** | Never loadable as installed, such as with a missing manifest or an unsafe path. |

The engine never rearranges the player's order. It only places a newly installed mod: after the last mod it requires, or at the end of the list if it requires none. Several new mods found in one scan are placed in ascending mod ID order, each after the mods it requires; mods whose requirements form a cycle go at the end, and the requirement check then disables them. Declared requirements make the error say which mod is needed, where the reference check alone could only name a missing entry (ENG-DATA-041). The cost is that a modder who forgets to declare a requirement gets only the reference check's less helpful error, which still disables the mod safely.

A manifest's `requires` names mod IDs only, without version ranges. A required mod with a different version than the one the modder used is not detected; the reference check catches what breaks.

### Patches and conflicts

A mod can add, replace, and patch entries of every content kind, the engine's and the game's, and add and replace assets of every asset kind. The one exception is dialogue entries, which can be replaced but not patched, since the dialogue syntax has no patch form (ENG-DLG, Dialogue syntax). The engine has no other per-kind restriction. A single-player game has nothing to protect from its players, and a modder would rather take a risk than be blocked. Which kinds a game documents and supports for modders is each game's decision.

A mod changes an earlier entry in one of two ways (ADR-0031):

- **Replace**: the entry with the replace marker, which provides the whole entry (ENG-DATA, Files and entries).
- **Patch**: the entry with the **patch marker**, `patch = true`, which lists only the fields it changes.

This patch changes one sword's damage and leaves its name, model, and every other field as the content before the mod has them:

```toml
[[item]]
id = "iron_sword"
patch = true
components = { game_weapon = { damage = 14 } }
```

ADR-0031 defines how a patch merges, what it can't do, and how the merged entry is validated and cooked. As with the replace marker (ENG-DATA-025), a patch marker in the game's own content is invalid content, since nothing comes before it. A patch is the better choice for most mods: it keeps working when a game update changes the entry's other fields, and it stacks with other mods' patches to the same entry.

A **conflict** is two mods' changes to one entry whose field paths overlap, as ADR-0031 defines. A replace counts as a change at the entry's root path, and a patch as one change per field path its merge writes. An entry a mod adds isn't a change, so a later mod that replaces or patches it doesn't conflict with it. Each change conflicts with the most recent earlier change whose path overlaps it, so a chain of changes from N mods to one field gives N − 1 conflicts. A conflict names the shorter of the two paths, and a pair of mods gets one conflict per entry and path. A conflict is reported, and the later mod's value wins (ENG-GOAL-021). Each conflict names the content kind, the entry ID, the overlapping field path, and both mods, in the log and in the mod list. Changes that don't overlap aren't conflicts and produce no report.

Assets are replaced whole (ENG-ASSET, Packages), so two mods that both provide one logical path conflict, and the report names the path. Translations conflict per key, and the later mod wins (ENG-LOC, Translation mods).

Translation conflicts appear in the log only, not in the mod list, because a fan translation that overlaps another can cover thousands of keys. The mod list counts them per pair of mods instead.

### Cooking mods

Release builds use only cooked content, so a release build cooks its active mods itself (ENG-GOAL-033), into packages in the cache directory (ENG-ASSET, Packages). A development build runs mods from sources like game content (see Mods in development builds).

At Boot, the engine compares the current state with the **mod cook record**, a file in the cache directory written by the last cook. It holds the game build's identity, a hash of the game executable computed once per start, the mods it cooked in load order, and a fingerprint of each mod's sources: the path, size, and modification time of every file the cooker reads, which are the manifest, translation files, import rules, and files with an extension of a registered content or asset kind; or, for an archive, the archive's size and modification time. The cooked mods are the running ones and those disabled by invalid data content, so an unchanged invalid mod isn't cooked again at every start. A cook in which mods were skipped writes no record, since the stored data content of later mods was merged with theirs, so the next start cooks again. If all three match, Boot uses the cooked packages as they are. Otherwise it cooks:

1. **Data content**: every active mod's data content is validated, merged, and cooked again, in load order (ENG-DATA, Validation and invalid content; ADR-0031). This always covers all active mods, since references and patches depend on the mods before them. It is fast compared with assets.
2. **Assets**: each active mod's assets go through the cook cache (ENG-ASSET, Cooking), so only changed source files are cooked. Reordering mods, or adding one, cooks no asset that was cooked before.
3. **Packages**: the cook record is deleted, then each mod's package is written to the cache directory with an atomic replace, then the new cook record.

A mod is active in this run only once its whole cook has succeeded, so a mod is never half cooked. Quitting during a cook leaves no record, so the next start cooks again, reusing every asset already in the cook cache, even if the mods were changed back in between.

A patch's merged entry is cooked into the patching mod's package (ADR-0031), so a mod's cooked data content depends on the mods before it. When an earlier mod is skipped, disabled, or can't be stored, every later running mod's data content is validated and merged again in memory, without it, and isn't stored.

**Progress and skipping**: while mods cook, the boot screen shows each mod's progress as files cooked out of files to cook. The player can start without the mods that are still cooking. Those mods are **skipped**: inactive for this run, but still active in the mod list, which marks them as skipped. Mods that require a skipped mod are disabled (ENG-MOD-004), and the data content of the remaining mods is validated and merged again without the skipped ones, as above. Queued cook jobs of skipped mods are dropped. Running ones finish, since a running job is never interrupted (ENG-CORE, Worker pool), and keep their results in the cook cache, so the next start resumes where this one stopped. A slow or huge mod therefore never locks the player out of the game.

**Modders in release builds**: release builds don't watch files or hot-reload (ENG-ASSET, Asset hot reload). A modder changes the mod's files and restarts; the changed fingerprint makes Boot cook the mod again, and the cook cache limits that to the changed files. The mod list offers the restart in one step (ENG-UI, Mod list). Whether players also get edit mode is each game's decision (Q-003).

### Untrusted mod content

Mods can't run code (ENG-GOAL, Non-goals), but they are downloaded files read by the archive reader, the TOML and dialogue parsers, and every asset kind's cook function. The engine treats them as untrusted: no mod file may crash the engine, hang it, or make it allocate without bound (ENG-GOAL, Quality attributes: Robustness). It doesn't sandbox the cook, and makes no promise against a crafted exploit in a third-party decoder beyond keeping those libraries updated.

- **Paths**: an archive entry with an absolute path, a drive letter or UNC prefix, a `\` separator, a `..`, `.`, or empty component, a name that isn't UTF-8, a Windows reserved device name such as `CON`, a trailing dot or space, or a link; two entries whose names are equal when compared without regard to case; an encrypted entry; and a folder link that leads outside the mod's root or to a folder, which could form a loop, make the mod broken. No mod file can be read from or written to outside its own root.
- **Sizes**: the archive reader and every cook function check declared sizes against limits before they allocate, and stop decompressing or decoding when the bytes actually produced reach a limit, whatever the sizes declared: an archive's total and per-file uncompressed size and its compression ratio, a source file's size, a TOML table's nesting depth, and each asset kind's own limits, such as an image's dimensions. A data file over a limit is invalid content. An asset over a limit is a failed asset with its kind's placeholder (ENG-ASSET, Failure handling).
- **Time**: a cook job can't be interrupted (ENG-CORE, Worker pool), so the limits are set so that one job within them finishes within the cook budget (see Budget).
- **Fuzzing**: the archive reader, the TOML and dialogue parsers, the message parser (ADR-0030), and each asset kind's cook function have fuzz targets that CI runs.

An archive may hold at most 4 GiB uncompressed in total, 1 GiB per file, and 65,536 entries, with a per-file compression ratio of at most 1:200. A TOML table may nest at most 64 levels deep. A source file of any kind may hold at most 256 MiB, and one over it fails before it is read. What a cook makes of a small file can still be large, so each asset kind's spec also limits that where it matters: an image's size, what a glTF file's nodes place, and how long a sound and a file's animations are. These limits hold for the game's own content too.

### Mods across game updates

Every mod is cooked again when the game build changes (ENG-DATA-049), and a mod that no longer validates is disabled with its errors (ENG-DATA, Validation and invalid content). The engine has no migration for mod sources. Keeping content formats stable across updates is each game's decision.

`game_version` exists only to make that failure readable: when a mod is disabled and its `game_version` differs from the running game's version, the mod list shows both versions next to the errors. A mod whose `game_version` differs but still validates is active, without a warning.

### Mods in development builds

A development build reads the same mod directories and mod list as a release build, and runs the active mods from sources like the game's content: assets cook on demand through the cook cache (ENG-ASSET, Running from sources), data content is validated at startup, and hot reload covers mod roots (ENG-GOAL-008). Invalid mod content disables the whole mod, as in a mod cook (ENG-DATA, Validation and invalid content). The mod cook record isn't used, since nothing is cooked into mod packages.

The `--mods <id>,<id>,…` command-line option replaces the mod list for one run with a list of mod IDs in load order, and doesn't write the stored list. Installed mods it doesn't name are inactive for the run, and an ID that names no installed mod is logged as an error and ignored. Tests and the test game use it, and a developer can try a mod without touching their own list.

So the game's author can open a mod's root in the editor (ENG-EDIT, Content roots), and the test game can exercise mods without a release build.

### Failures

| Failure | Result |
| --- | --- |
| Missing or invalid manifest, duplicate mod ID, or an unsafe path | The mod is broken: listed with its error, and never active (ENG-MOD-002, ENG-MOD-016, ENG-MOD-022). |
| A requirement isn't met | The mod is disabled for this run, with an error naming the required mod (ENG-MOD-003). |
| Invalid data content | The whole mod is disabled (ENG-DATA-009). |
| A failed asset | The kind's placeholder is used, and the mod stays active (ENG-ASSET, Failure handling). |
| A damaged cooked mod package | It is cooked again (ENG-ASSET-051). |
| A missing or damaged mod cook record | Treated as a mismatch, so every active mod is cooked again, reusing the cook cache. |
| A missing mod list file | An empty list; newly found mods are placed as usual. |
| A mod list file that can't be parsed | Kept as `<name>.bad`, with one error, and treated as missing. |
| A mod's files change during its cook | The fingerprint taken after the cook differs from the one taken before. The mod is active with what was cooked, and the record keeps the earlier fingerprint, so the next start cooks it again. |
| A registered mod directory is missing or unreadable | One warning is logged, and its mods are shown as missing. |
| The cache directory can't be written | Changed mods can't be stored, so they are skipped for this run, with the error in the mod list. Unchanged cooked mods are used, with the data content of those after a skipped mod merged again in memory (see Cooking mods). |

A mod error never stops the game from reaching the main menu: it takes that mod out, and the rest of the mod list stays usable.

### Budget

The budgets assume up to 200 active mods holding 100,000 source files between them, a heavy load order for a large RPG.

- **Unchanged mods**: with every fingerprint matching, the Boot check adds at most 1 s of wall-clock time to the cold start (ENG-GOAL-005). Reading 100,000 files' sizes and times one by one on a cold file cache would take longer, so the check runs on workers in parallel with loading the base content. Archives cost one file each.
- **Asset lookup**: the package stack of ENG-ASSET grows by one package per mod. Boot merges every package's table of contents into one lookup table, so finding an asset costs one hash lookup however many mods are active.
- **Data content**: cooking the data content of all 200 mods again takes at most 10 s, spread across the workers.
- **One cook job**: a single source file within the limits (see Untrusted mod content) cooks in at most 60 s, so skipping never waits on a job for long.
- **Mod list**: the mod list screen stays responsive with 200 mods and 10,000 conflicts. It groups conflicts by pair of mods, with a count, and lists a pair's conflicts on demand (ENG-UI, Mod list).

On Windows, the check enumerates directories with calls that return each file's size and time with its name, so it needs no separate call per file. On Linux, it reads file metadata on several workers at once. Assumption: the 1 s check, the 10 s for about 50,000 entries of data content, and the 60 s per cook job hold on the reference machine; ENG-MOD-031, ENG-MOD-033, and ENG-MOD-034 confirm them. Assets have no total cook budget: how long a texture takes to cook is up to its kind's spec, and the boot screen shows progress and lets the player skip.

## Requirements

- **ENG-MOD-001** (MUST): A mod installed as a folder and the same mod installed as a zip archive cook to identical packages.
  - Accept: The test mod, installed once as a folder and once as an archive, produces byte-identical cooked packages, and the game shows the same content.
- **ENG-MOD-002** (MUST): A mod without a readable manifest, or whose manifest is invalid, is listed as broken in the mod list with its error, and is never active.
  - Accept: A test mod folder without `mod.toml`, and one whose `id` is `Game!`, each show in the mod list with an error naming the manifest, and neither can be turned on.
- **ENG-MOD-003** (MUST): An active mod whose required mod is not installed, not active, or later in the load order is disabled, with an error naming the required mod.
  - Accept: Test mod B requires test mod A. With A inactive, and again with A after B, B is disabled and its error names A. With A before B, both are active.
- **ENG-MOD-004** (MUST): A mod disabled because of its requirements disables every mod that requires it, each with an error naming the mod it needs.
  - Accept: Test mods A, B, and C, where C requires B and B requires A. With A inactive, B and C are both disabled; B's error names A and C's error names B. The same holds with A disabled for invalid data content, and with A skipped during its cook.
- **ENG-MOD-005** (MUST): The engine never changes the relative order of mods already in the mod list.
  - Accept: Installing a new test mod into a list of 5 ordered mods leaves those 5 in the same relative order.
- **ENG-MOD-006** (MUST): A newly installed mod is placed after the last mod it requires, or at the end of the mod list if it requires none.
  - Accept: With mods A, B, C in that order, a new mod requiring A is placed between A and B, and a new mod with no requirements is placed after C. New mods `y` requiring new mod `x` and `z` with no requirement, found in one scan, are placed `x`, `y`, `z`.
- **ENG-MOD-007** (MUST): When a mod fails validation and its `game_version` differs from the running game's version, the mod list shows both versions with its errors.
  - Accept: A test mod with `game_version = "0.9"` and an entry using a field removed in game version 1.0 is disabled, and the mod list shows "0.9", "1.0", and the field error.
- **ENG-MOD-008** (MUST): A patch changes only the fields it lists, and the entry keeps every other field as the content before the mod has it.
  - Accept: A test mod patches a game item's damage. The item's damage is the patch's value, and its name, model, and every other field equal the game's. A test game update that changes the item's weight shows the new weight with the mod still active.
- **ENG-MOD-009** (MUST): A patch merges tables key by key and sub-entry lists by sub-entry ID, and replaces every other value whole.
  - Accept: A test patch to a quest sets one key of a component table, changes one field of an existing step, adds a new step, and sets a plain array of tags. The other keys and steps are unchanged, the new step exists, and the tags equal the patch's array exactly.
- **ENG-MOD-010** (MUST): A patch with no earlier entry of its kind and ID, an entry with both markers, and a patch in the game's own content are invalid content.
  - Accept: A test mod with a patch to a mistyped item ID, and one with an entry marked both `patch` and `replace`, are each disabled with an error naming the entry. Cook mode on a game root containing a patch fails with an error naming it.
- **ENG-MOD-011** (MUST): When a merged entry is invalid, the patching mod is invalid content, and the error names the patch's file for a patched field.
  - Accept: A test mod patches a game item's `slots` to name a slot that doesn't exist. The mod is disabled, and the error names the patch's file, line, and the `slots` field.
- **ENG-MOD-012** (MUST): Two mods whose patches to one entry change different field paths are both applied, with no conflict reported.
  - Accept: Test mod A patches an item's damage and test mod B its weight. Both values apply, and the log and the mod list show no conflict.
- **ENG-MOD-013** (MUST): A conflict report names the content kind, the entry ID, the overlapping field path, and both mods, in the log and in the mod list.
  - Accept: Test mod A patches an item's damage and test mod B patches it too. The game uses B's value, and the log and the mod list show one conflict naming `item`, the entry ID, `components.game_weapon.damage`, A, and B. With B replacing the item instead, the conflict names the whole entry. With A patching `damage`, B replacing the item, and C patching `damage`, two conflicts are reported: B with A, and C with B.
- **ENG-MOD-014** (MUST): Two mods that provide the same logical path are reported as a conflict naming the path and both mods, and the later mod's asset is used.
  - Accept: Test mods A and B both replace one game texture. The log and the mod list name the texture's logical path and both mods, and the game shows B's texture.
- **ENG-MOD-015** (MUST): The engine finds mods in `mods/` in the user data directory and in every mod directory the game registers.
  - Accept: With one test mod in `<user data>/mods/` and one in a directory the test game registers, the mod list shows both after a start.
- **ENG-MOD-016** (MUST): When two installed mods have the same mod ID, all of them are broken, and each one's error names every location.
  - Accept: The same test mod as a folder in `<user data>/mods/` and as an archive in a registered directory shows twice in the mod list, both broken, each error naming both paths, and neither's content appears.
- **ENG-MOD-017** (MUST): A release build whose game build, active mods and load order, and mod source fingerprints all match the mod cook record cooks nothing.
  - Accept: Two consecutive starts of a release build with 3 active test mods: the second start runs no cook job, and its log reports the cooked mods as reused.
- **ENG-MOD-018** (MUST): Changing the mod list, or a mod's files, cooks no asset whose inputs are unchanged.
  - Accept: With test mods A and B active, swapping their order cooks no asset, and changing one texture file in A cooks only that texture. Each start after a change cooks the data content again.
- **ENG-MOD-019** (MUST): A mod becomes active only after its whole cook has succeeded.
  - Accept: Killing the process halfway through cooking a test mod of 200 textures, then starting again, shows the mod's content only after the second start's cook finishes, and that cook skips the textures the first one finished. Killing it after the first of two mods' packages is written, then reverting that mod's change, makes the next start cook again.
- **ENG-MOD-020** (MUST): While mods cook at Boot, the boot screen shows each cooking mod's progress as files cooked out of files to cook.
  - Accept: Cooking a test mod of 200 textures shows a count that rises from 0 to 200 for that mod.
- **ENG-MOD-021** (MUST): The player can start without the mods still cooking, which are then inactive for this run and marked as skipped in the mod list.
  - Accept: Skipping a test mod mid-cook reaches the main menu without its content. The mod list marks it as skipped and still active, a save made in that run lists no skipped mod, and the next start cooks it again, without cooking the textures already finished.
- **ENG-MOD-022** (MUST): No mod file is read from outside its own root, and an archive entry or link that leads outside the root makes the mod broken.
  - Accept: A test archive with an entry `../x.toml`, one with an absolute path, one with `C:\x.toml`, one with `a\b.toml`, and a test folder mod with a link to `/etc`, are each broken with an error naming the entry, and a file access log shows no read outside the mods.
- **ENG-MOD-023** (MUST): A mod file over a size limit fails before the engine allocates its decoded size.
  - Accept: A zip bomb that declares 1 TiB uncompressed, an archive whose header declares 1 KiB for an entry that inflates past 1 GiB, and a PNG whose header declares 60000×60000 pixels, are each rejected with an error naming the file, and peak RAM during the cook rises by less than 64 MiB.
- **ENG-MOD-024** (MUST): CI runs fuzz targets for the archive reader, the message parser, and every asset kind's cook function; ENG-DATA-021 covers the TOML and dialogue parsers.
  - Accept: CI's fuzz job lists one target for the archive reader, the message parser, and each asset kind, and each runs for at least 10 minutes per release with no crash, hang, or out-of-memory.
- **ENG-MOD-025** (MUST): A mod can add, replace, and patch entries of every content kind, and add and replace assets of every asset kind.
  - Accept: A test mod patches an entry of an engine kind (`theme`), replaces an entry of a kind the test game registers, adds an entry of each, and replaces a texture and a sound. All of them take effect.
- **ENG-MOD-026** (MUST): A development build runs the active mods of the stored mod list from sources, and hot-reloads their data content.
  - Accept: In a development build with a test folder mod active, the mod's content appears without a cook, and editing one of its items during Play shows the change within the hot-reload budget.
- **ENG-MOD-027** (MUST): A command-line option replaces the mod list for one run in a development build, without changing the stored list.
  - Accept: Starting with `--mods B,A` loads B, then A, and the stored mod list afterward is byte-identical to before. An installed mod C it doesn't name isn't loaded, and `--mods B,X` with no mod X logs one error and loads B.
- **ENG-MOD-028** (MUST): A missing or damaged mod cook record makes Boot cook every active mod again, reusing the cook cache.
  - Accept: Deleting the record before a start with 3 unchanged test mods cooks their data content and no asset, and the game shows all 3 mods' content.
- **ENG-MOD-029** (MUST): When a mod's files change during its cook, the next start cooks it again.
  - Accept: A test hook changes a file of a test mod between two of its cook jobs. The next start detects the change and cooks the mod again, and the start after that cooks nothing.
- **ENG-MOD-030** (MUST): When the cache directory can't be written, changed mods are skipped for the run, with an error in the mod list, and unchanged cooked mods stay active.
  - Accept: With the cache directory made read-only after a cook of test mods A and B, changing a file of B and starting reaches the main menu with A's content, without B's, and with B's error in the mod list. With a third mod C after B that patches an entry B replaced, C's patch applies to the entry without B's replacement.
- **ENG-MOD-031** (MUST): With every mod unchanged, the mod check adds at most 1 s to the cold start.
  - Accept: On the reference machine, with 200 unchanged test mods holding 100,000 source files, the median of 5 cold starts is at most 1 s longer than without mods installed.
- **ENG-MOD-032** (MUST): Finding an asset takes one lookup, however many mod packages are active.
  - Accept: With 200 active test mod packages, the number of table lookups per asset request, read from a debug counter, is 1.
- **ENG-MOD-033** (MUST): Cooking the data content of 200 mods again takes at most 10 s on the reference machine.
  - Accept: With 200 test mods holding 50,000 entries in total, changing one mod's file makes the data content step take at most 10 s, as reported in the log.
- **ENG-MOD-034** (SHOULD): One source file within the size limits cooks in at most 60 s on the reference machine.
  - Accept: For each asset kind, a test file at its size limits cooks in at most 60 s.
  - Why: A cook job can't be interrupted, so this bounds how long skipping can wait.
- **ENG-MOD-035** (MUST): The mod list groups conflicts by pair of mods, with a count per pair, and lists a pair's conflicts when selected.
  - Accept: With 200 test mods and 10,000 conflicts, the mod list shows each conflicting pair with its count, opens a pair's list, and stays within the UI budget.

## Open questions

None.

## References

None.
