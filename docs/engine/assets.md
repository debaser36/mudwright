---
id: ENG-ASSET
title: Assets and streaming
status: review
summary: The asset pipeline: asset kinds and identity, import settings, packages, cooking, running from sources in development builds, asset lifetime and memory, asset parts for partial loading, background loading and job length, streaming throughput, asset failures, and asset hot reload.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ENG-LOOP, ADR-0006, ADR-0007]
---

# Assets and streaming

## Purpose

Assets are too large to keep in memory all at once and too slow to prepare during a frame. This spec defines how an asset gets from its source file to memory: how it is identified, cooked, packaged, loaded in the background, kept, and released. It is the part of world streaming that moves bytes; deciding what to load is the world's job.

## Scope

- In: asset kinds and their registration, asset identity, packages, the cooker framework and cook cache, running from sources in development builds, asset lifetime and memory, asset parts, background loading and job length, streaming throughput, asset load failures, and asset hot reload.
- Out: the cooked format of each asset kind (the specs that own the kind: rendering, audio, physics and movement, animation and combat, UI); which areas load around the player (world and areas spec); data content formats, its validation, and its hot reload (data content spec); the mod list and conflict granularity (mods spec); GPU memory, uploads, and the policy for which mip levels are wanted (rendering spec).

## Design

### Overview

```mermaid
flowchart LR
    source[Source file] --> cooker[Cooker]
    cooker --> cooked[Cooked asset]
    cooked --> package[Package]
    cooked --> cache[Cook cache]
    package --> loader[Background loading]
    cache --> loader
    loader --> subsystem[Owning subsystem]
```

The cooker produces one runtime format. Release builds read cooked assets from packages. Development builds read them from the cook cache. Everything after that point is the same code in both.

### Asset kinds

An **asset kind** is a type of asset with its own cooked format, such as a texture, mesh, or sound. The spec of the subsystem that uses a kind defines its format. This spec defines only what every kind has in common.

Each kind is registered at startup with:

- The source file types it cooks from.
- A **cook function**, which turns a source file into one or more cooked assets, each with a dependency list.
- A **load function**, which turns cooked bytes into the kind's runtime value.
- A **placeholder** (see Failure handling).
- A **swap function**, which replaces a loaded asset's contents (see Asset hot reload).

Like other registries, the kind registry is complete after startup and never changes afterward (ENG-ARCH, Threading), so jobs may read it from any thread.

Render, audio, physics, and the UI toolkit sit above the assets crate (ENG-ARCH, Crate layering), so they register their kinds with it, and it never names their types.

Assumption: a game can register its own asset kinds, in the same way as the engine. The cooker framework lives in the assets crate and reaches importers only through registered functions, so the crate needs no knowledge of glTF or PNG.

### Asset identity

Content refers to an asset by logical path, and cooked data and the runtime use the asset ID derived from it (ADR-0006). The cooker's checks on paths and references are listed in the requirements.

A source file can hold several things that content wants to refer to, such as the meshes and animations in a glTF file. Each named thing inside is a **sub-asset**, referred to by the logical path, a `#`, and its name: `models/orc#idle`. The file itself stays an asset at its logical path. A sub-asset's ID is the hash of that whole reference. The cook function decides what becomes a sub-asset; the specs that own the kinds define this for each source format.

- A character can use one animation from a pack without loading the others, and an animation file needs no splitting.
- A mod replaces the whole source file, so a replacement must still provide every sub-asset that content refers to. The reference check reports any that are missing.
- Renaming something inside a modeling tool changes its reference, and the cook reports it like any other broken reference.
- A glTF file's external textures are ordinary assets, referred to by logical path, so they are shared and stored once. Embedded textures become sub-assets.

Assumption: the cooker normalizes names from source files to the logical path's character rules: lower case, with spaces replaced by `_`. Something without a name in its source file can't be referred to on its own.

### Import settings

Import settings control how a source file is cooked, such as marking a texture as a normal map or capping its resolution. Each asset kind defines which settings exist and their defaults, so a file with no settings at all still cooks.

An optional **import rules file** in a directory sets rules for the files in that directory and its subdirectories, selected by name patterns such as `*_n.png`. A rule in a closer directory overrides one further up, and within one file, a later rule overrides an earlier one. Mods use the same files for their own sources.

This keeps new files free of extra work and lets one rule cover a whole asset pack, without any sidecar files, at the cost that a file's settings can come from anywhere above it. The cook cache key uses a file's resolved settings, not the rules file, so changing a rule re-cooks only the files whose settings actually change.

Assumption: an import rules file uses the data content text format, named `import-rules` plus that format's extension. A rule that matches no file is a warning, not an error. The editor shows a file's resolved settings and which rule set each one.

### Packages

A **package** is an archive file of cooked assets with a table of contents. Assets are addressable: the engine reads any one asset by its ID, without reading the rest of the package. A package groups assets for shipping, not for loading. An area is a list of asset IDs, not a package (the world and areas spec defines the list), and an asset shared by several areas is stored once.

Packages form a stack: the shipped packages first, then cooked mods in load order. When two packages hold the same asset ID, the later one wins, so replacing an asset is a table-of-contents override.

Grouping by addressable assets gives up placing an area's assets next to each other for sequential reads. On the SSD baseline (ENG-GOAL) that costs little.

The package format is cooked output: the engine's own build regenerates shipped packages, and mods ship as sources (ENG-GOAL, Mods). Changing the format therefore touches only the cooker and the reader, and old formats are never read.

Assumption: a game ships a small number of packages. Cooked mods are packages in the cache directory (ENG-PLAT, File system paths). Packages also carry cooked data content, as entries the data content spec defines. Language-specific assets, such as voice clips, can sit in their own package, so a game can ship languages separately; the localization spec defines how they are named.

### Cooking

The cooker is a library that runs inside the game binary (ENG-ARCH, Engine/game boundary). It has three callers, all of which run the same cook functions:

- **Cook mode**: builds the packages of a release, then exits.
- **On-demand cooking**: a development build cooks an asset when it needs it (see Running from sources).
- **Mod cooking**: a release build cooks changed mods during Boot (ENG-GOAL-033).

Cooking a source file depends only on its inputs: the file, its import settings, and the version of the kind's cook function. The **cook cache** stores each result, with all of the file's sub-assets, under a hash of those inputs, so unchanged assets are never cooked twice. The cache holds only what can be regenerated. It lives in the cache directory (ENG-PLAT, File system paths), and deleting it costs only time.

Assumption: cook functions are deterministic: the same inputs give identical bytes. A kind's cook version is bumped by hand whenever its cooked format or cook function changes.

### Running from sources

A development build cooks on demand instead of decoding sources directly. To load an asset, it resolves the logical path to a source file, computes the cache key, and loads the cached result. On a miss, a worker cooks the asset first. Until the result exists, the asset is not ready, exactly as if it were still being read from disk. A cook counts as loading, so Loading and Hold wait for it, as they do for any other load.

Development builds therefore follow the same rules as release builds, use the same formats and loaders, and match their memory use, so budgets can be checked during development. Kinds without a safe stand-in, such as collision meshes, are never missing when play starts. The cost is a slow first run after a large change, such as a fresh clone, with progress shown on the loading screen.

Assumption: the engine scans the content root at startup to map logical paths to source files, and hashes a source file only if its size or modification time has changed since the last run. A cook job takes the priority of the load that needs it. Cook jobs are limited to half of the workers at once, because one cook can take seconds and can't be split (see Background loading).

### Lifetime and memory

An asset is reference counted through **owning handles**, built on the core crate's handles (ENG-CORE, Handles). Requesting an asset returns an owning handle at once, whether or not the asset is ready. The first request starts the load, and later requests share it. An asset holds owning handles to its dependencies.

An asset is unloaded when its last owning handle is dropped. What is in memory is therefore exactly what is in use, which keeps memory use easy to reason about and makes leaks visible. There is no cache of unused assets: returning to a place reads from disk again. Two things keep that from causing churn:

- An area stays loaded a little past its boundary, as the world and areas spec defines.
- When the player crosses into a new area, the new area takes its handles before the old one releases its own, so shared assets stay loaded.

Unloading happens in step 2 of the frame sequence (ENG-ARCH, Frame sequence). A load whose last handle is dropped before it finishes is discarded when its result arrives (ENG-CORE, Worker pool).

Assumption: an owning handle counts on clone and drop, and counts only on the main thread, so jobs hold no owning handles and the count needs no atomics. A component may contain one: it stays plain data in that it has no behavior of its own, and despawning drops it. Render, audio, physics, and the UI toolkit don't depend on the ECS, so the world layer holds the owning handles and passes plain handles through their APIs. Saves store logical paths, never handles.

Assumption: the assets crate tracks memory per asset kind for the diagnostics view. The rendering spec keeps a GPU resource alive until the frames in flight that use it have finished.

### Asset parts

A cooked asset consists of a **base part** and any number of **detail parts** (ADR-0007). The base part loads with the asset and stays until the asset unloads. The owning subsystem loads and releases detail parts one at a time, in any order, while the asset stays loaded.

The cook function decides how an asset splits into parts, and the table of contents lists each part's size, so a subsystem knows what a part costs before it asks. The assets crate stores, reads, and tracks parts without interpreting them.

| Kind | Base part | Detail parts |
| --- | --- | --- |
| Texture | Low mip levels and metadata | One per higher mip level |
| Most other kinds | Everything | None |

Assumption: long audio, such as music, also uses detail parts: the audio subsystem requests each one as playback approaches it, so playback never needs the whole file in memory.

The subsystem hands over an ordered wish list instead of single requests. The worker pool runs jobs of one level in submission order and can't reorder them (ENG-CORE, Worker pool), so the assets crate keeps only a few detail reads queued at a time and submits more from the current list. A new list therefore takes effect within a few jobs, even when the camera turns and most of the old list no longer matters.

Assumption: detail parts load at background priority, with at most 8 reads queued.

### Background loading

Loading an asset runs through these stages. Only the last one touches the main thread.

1. **Read**: a job reads the asset's stored bytes.
2. **Verify and decompress**: the job checks the bytes against their checksum and decompresses them.
3. **Load function**: a job turns the bytes into the kind's prepared value.
4. **Apply**: step 2 of the frame sequence makes the result available, and the asset becomes ready.

An asset is **ready** when its base part and the base parts of all its dependencies are loaded, so a mesh never appears before its material does. Until then, the owning subsystem uses the kind's placeholder (see Failure handling).

Detail parts never count toward readiness, so Loading and Hold wait for base parts only. Load times stay short, and readiness doesn't depend on the renderer. Textures look blurry for a moment after each load or teleport and then sharpen. A game that wants to wait longer in Loading registers a ready gate (ENG-LOOP, Loading).

A **load group** is a set of assets requested together, such as everything an area needs. It reports how many assets are ready out of the total, which is what the world layer's loading status for Loading and Hold is built from (ENG-LOOP, Hold and Loading). Whether surroundings count as loaded is the world's decision; the group only reports facts. A group's priority can change: when Hold is entered, the world layer raises the group the player waits for to urgent, which cancels its queued jobs and resubmits them as urgent (ENG-CORE, Worker pool).

**Job length**: a job that reads or decompresses takes at most 5 ms on the reference machine. This bounds how long a new urgent job waits for a free worker. Stored data is therefore split into blocks of at most 1 MiB, each compressed and checksummed on its own, and one job handles one block. A load function that would run longer splits its work into several jobs. Cook jobs are exempt, since cooking one texture can take seconds; the limit on cook jobs (see Running from sources) leaves workers free for urgent jobs instead.

**Apply cost**: results are prepared on workers so that applying one is cheap. Applying results is time-sliced at 1.0 ms per frame in states that run ticks (ENG-ARCH, Frame budget). No large copy or decode happens on the main thread.

Assumption: files are read with plain blocking positional reads on workers. There are no memory-mapped packages, because a read error in a mapped file arrives as a fault instead of an error value, which works against ENG-GOAL-032. Blocks are compressed with zstd, and their checksum is XXH3. All of this is cooked output, so it can change without touching content.

### Streaming throughput

The worker pool has no per-frame budget; its target is that streaming keeps up at the streaming traversal speed (ENG-ARCH, Frame budget).

A disc of radius r moving at speed v replaces the fraction 2v/(πr) of itself per second. With the benchmark scene's 6.5 GB of loaded content, a radius of 300 m, and 12 m/s, that is about 165 MB/s of decompressed data if nothing is shared between areas. Sharing lowers this, and texture detail can lag behind without holding the player.

The target is 300 MB/s of decompressed data, sustained, on the reference machine. At 2:1 compression, that is 150 MB/s from a SATA SSD that delivers about 500 MB/s, which leaves room for other reads.

Assumption: the 300 m radius, the 2:1 ratio, and the 300 MB/s target. The radius is a placeholder until the world and areas spec exists.

### Failure handling

A failed asset never ends the session. In every build, an asset that can't be read, fails its checksum, or fails its load function is reported, and the owning subsystem uses the kind's placeholder. One bad texture, in a mod or a damaged install, costs one checkered object.

- **Placeholders**: every kind registers one, built into the executable, so it can't fail to load. The spec that owns the kind defines what it is: a checkered texture, silence.
- **Reporting**: the error names the asset through a content location (ENG-CORE) and is logged once per asset.
- **Load failures**: a failed asset doesn't stop Loading or Hold. It counts as finished in its load group, and is not a load failure (ENG-LOOP, Loading). Only damage to an area's own data, which the world needs in order to load the area at all, is a load failure.
- **Detail parts**: a detail part that fails leaves the asset at the detail it already has, and is reported in the same way.

A failure is permanent for that asset until it unloads. The engine doesn't retry, since failures indicate a damaged file.

The cost of this rule is that damage can go unnoticed if the player ignores a checkered object. The error in the log is what support and modders work from.

### Asset hot reload

Development builds reload changed assets of every kind while running. There is one mechanism, built on on-demand cooking:

1. A file watcher reports a changed source file or import rules file.
2. A job cooks the affected files, as for any cache miss.
3. For each affected asset that is loaded, the new version loads in the background, including any new dependencies.
4. Once it is ready, step 2 of the frame sequence calls the kind's swap function.

A swap replaces the asset's contents in place, so its handles stay valid and nothing that holds one has to change. Each kind's owning spec defines what a swap does to running use: for example, a sound that is playing finishes with its old data, and the next play uses the new data. All detail parts are dropped by a swap, and the subsystem requests them again.

If the new version fails to cook or load, the previous version stays active and the error is reported (ENG-GOAL, Tooling goals). An asset that isn't loaded isn't reloaded; the cook cache picks up the change when it's next requested.

Hot reload is outside the frame budgets (ENG-ARCH, Frame budget), has no time budget of its own (ENG-GOAL, Tooling goals), and is excluded from reproducibility (ENG-ARCH-002). Reloading data content is the data content spec's job, and it shares the file watcher.

Assumption: a deleted source file leaves the loaded version active and reports an error. The file watcher, and the swap path that uses it, are compiled out of release builds.

## Requirements

- **ENG-ASSET-001** (MUST): A logical path gives the same asset ID in every build and on both operating systems.
  - Accept: A test computes the asset IDs of a fixed list of 1,000 logical paths in Linux and Windows builds, and both match the stored values.
  - Refs: ADR-0006
- **ENG-ASSET-002** (MUST): The cooker reports a logical path that breaks the naming rules as invalid content.
  - Accept: A source file named with an upper-case letter fails the cook with an error naming that file.
  - Refs: ADR-0006
- **ENG-ASSET-003** (MUST): The cooker reports two source files with the same logical path as invalid content.
  - Accept: `wood_01.png` and `wood_01.tga` in one directory fail the cook with an error naming both files.
  - Refs: ADR-0006
- **ENG-ASSET-004** (MUST): The cooker reports two logical paths with the same asset ID as invalid content.
  - Accept: Two paths whose IDs are forced to collide through a test hook fail the cook with an error naming both.
  - Refs: ADR-0006
- **ENG-ASSET-005** (MUST): The cooker reports a reference to a logical path with no asset as invalid content.
  - Accept: A test asset that references a missing asset fails the cook with an error naming the referring file and the missing logical path.
  - Refs: ADR-0006
- **ENG-ASSET-006** (MUST): The engine reads one asset from a package without reading the other assets in it.
  - Accept: Loading one 1 MiB test asset from a package of 1,000 assets reads no more than the table of contents plus that asset's stored size, as an I/O counter shows.
- **ENG-ASSET-007** (MUST): An asset that several areas use is stored once in the packages.
  - Accept: A cook of two test areas that share a texture holds one table-of-contents entry for it, and the package's size grows by one copy of it.
- **ENG-ASSET-008** (MUST): When two packages hold the same asset ID, the engine loads the asset from the later package in the stack.
  - Accept: With a test mod that replaces one texture, that texture loads from the mod's package and every other asset loads from the shipped packages. Without the mod, the original texture loads.
- **ENG-ASSET-009** (MUST): All three callers of the cooker produce identical cooked bytes for the same inputs.
  - Accept: For every asset in the test game, the bytes in a cook-mode package, a development cook cache, and a test mod's cooked package are identical.
- **ENG-ASSET-010** (MUST): A development build cooks an asset on demand when the cook cache has no result for it.
  - Accept: With an empty cook cache, the test game reaches Play in a development build, every asset used is in the cache afterward, and the process logged no errors.
- **ENG-ASSET-011** (MUST): A development build doesn't cook an asset whose source file, import settings, and cook version are unchanged.
  - Accept: A second start of the test game, with no changes, reports 0 assets cooked. Changing one source file then reports 1.
- **ENG-ASSET-012** (MUST): Deleting the cook cache changes nothing except the time the next run takes.
  - Accept: The test game's benchmark scene run with a deleted cache gives the same serialized world state as a run with a full cache.
- **ENG-ASSET-013** (MUST): Release builds load content only from packages.
  - Accept: With no mods active and no source files on disk, the test game runs its benchmark scene in a release build, and a file access log shows that content is read only from package files.
- **ENG-ASSET-014** (MUST): An asset is unloaded once its last owning handle is dropped.
  - Accept: A test holds two owning handles to one asset. After dropping the first, the asset stays loaded. After dropping the second, its memory is released by the end of the next frame's step 2.
- **ENG-ASSET-015** (MUST): Requesting a loading or loaded asset again doesn't read it again.
  - Accept: 100 requests for one asset, across 10 frames, read its stored bytes once, as an I/O counter shows.
- **ENG-ASSET-016** (MUST): Requesting an asset never makes the main thread wait for I/O or cooking.
  - Accept: With a read delay of 500 ms injected on every asset read, 1,000 requests in one frame take under 1 ms in total, and that frame isn't a hitch.
- **ENG-ASSET-017** (MUST): An asset is ready only when its base part and the base parts of all its dependencies are loaded.
  - Accept: With a read delay injected on one texture, a material and mesh that depend on it report not ready until that texture's base part is loaded.
- **ENG-ASSET-018** (MUST): A load group reports its assets' progress, and counts a failed asset as finished.
  - Accept: A group of 10 assets, one of them corrupt, reports 10 of 10 finished and names the failed asset.
- **ENG-ASSET-019** (MUST): A subsystem loads and releases detail parts one at a time while the asset stays loaded.
  - Accept: Loading the top detail part of a test texture reads only that part. Releasing it frees that part's memory, and the base part stays usable.
- **ENG-ASSET-020** (MUST): A new detail wish list replaces the old one within a bounded number of reads.
  - Accept: With a wish list of 1,000 parts in progress, a new list's first part starts within 8 more reads.
  - Refs: ADR-0007
- **ENG-ASSET-021** (MUST): A failed asset is replaced by its kind's placeholder and reported, in every build.
  - Accept: With a truncated texture source in a development build and a corrupted texture in a release build's package, the object shows the placeholder, one error names the asset, and the game keeps running.
- **ENG-ASSET-022** (MUST): A failed asset doesn't stop Loading or Hold, and isn't a load failure.
  - Accept: Teleporting into a test area with one corrupted texture ends Hold normally, and the player can move.
- **ENG-ASSET-023** (MUST): Corrupt stored data is detected before a load function receives it.
  - Accept: For each asset kind, changing one byte of a test asset's stored data in a package reports a checksum error naming the asset, and the kind's load function isn't called.
- **ENG-ASSET-024** (MUST): A detail part that fails leaves the asset at the detail it already has.
  - Accept: With a test texture's top detail part corrupted, the texture stays at the next lower level, and one error names the asset.
- **ENG-ASSET-025** (MUST): Loading and Hold wait for assets that are being cooked in development builds.
  - Accept: With an empty cook cache, the first frame of Play in the test game shows no placeholder, and the player character stands on the ground.
- **ENG-ASSET-026** (MUST): A job that reads or decompresses takes at most 5 ms on the reference machine.
  - Accept: In a benchmark scene run, a per-job log shows a 99.9th percentile of at most 5 ms for read and decompress jobs.
- **ENG-ASSET-027** (MUST): Streaming sustains 300 MB/s of decompressed data on the reference machine.
  - Accept: A generated test world with a load that needs 300 MB/s runs for 60 s from a SATA SSD with an empty OS file cache, the loaded data keeps up with the demand, and no hitch occurs.
- **ENG-ASSET-028** (MUST): In states that run ticks, applying asset results stays within its budget.
  - Accept: In a benchmark scene run, step 2 of the frame sequence takes at most 1.0 ms in 99 % of frames, as per-phase timers show.
- **ENG-ASSET-029** (MUST): Loading and Hold don't wait for detail parts.
  - Accept: With a read delay of 10 s injected on every detail part, teleporting the player ends Hold as soon as the base parts are loaded, and the area shows its low mip levels.
  - Refs: ADR-0007
- **ENG-ASSET-030** (MUST): Content can refer to one sub-asset of a source file, and loads it without the file's other sub-assets.
  - Accept: Referring to `models/orc#idle` in a test file that holds 10 animations loads that animation's stored bytes only, as an I/O counter shows.
- **ENG-ASSET-031** (MUST): The cooker reports a reference to a sub-asset that doesn't exist as invalid content.
  - Accept: A test file that refers to `models/orc#missing` fails the cook with an error naming the referring file and the missing reference. A test mod that replaces `models/orc` without `idle` fails in the same way when content refers to `models/orc#idle`.
- **ENG-ASSET-032** (MUST): The cooker reports two names in one source file that normalize to the same sub-asset as invalid content.
  - Accept: A test glTF with animations named `Idle` and `idle` fails the cook with an error naming the file and both names.
- **ENG-ASSET-033** (MUST): A file with no matching import rule cooks with its kind's default settings.
  - Accept: A test texture in a directory without an import rules file cooks without errors, and its settings equal the kind's defaults.
- **ENG-ASSET-034** (MUST): An import rule applies to matching files in its directory and subdirectories, and a rule in a closer directory overrides it.
  - Accept: A root rule that caps textures at 1024 pixels applies to a texture two directories down. A rule in that texture's directory that caps it at 512 pixels takes precedence, and the cooked texture has that size.
- **ENG-ASSET-035** (MUST): The cooker reports an unknown setting in an import rule as invalid content.
  - Accept: A rule with a misspelled setting fails the cook with an error naming the rules file and the location within it.
- **ENG-ASSET-036** (MUST): Changing an import rule re-cooks only the files whose resolved settings change.
  - Accept: In a test directory of 100 textures, changing a rule that matches 3 of them reports 3 assets cooked.
- **ENG-ASSET-037** (MUST): In a development build, a changed source file of a loaded asset reaches the running game without a restart, for every asset kind.
  - Accept: For each asset kind in the test game, changing a loaded asset's source during Play logs that the reload is complete, the change is visible or audible, and handles held before the change stay valid.
- **ENG-ASSET-038** (MUST): If a changed asset fails to cook or load, the previous version stays active and the error is reported.
  - Accept: Saving a truncated version of a loaded test texture during Play keeps the texture on screen unchanged and logs one error naming the file. Saving a valid version then reloads it.
- **ENG-ASSET-039** (MUST): Release builds don't watch files.
  - Accept: A release build run under a system-call trace, with mods active, opens no file watch.

## Open questions

None.

## References

None.
