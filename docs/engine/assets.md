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
- Out: the cooked format of each asset kind (the specs that own the kind: rendering, audio, physics and movement, animation and effects, UI); which areas load around the player (world and areas spec); data content formats, its validation, and its hot reload (data content spec); the mod list and conflict granularity (mods spec); GPU memory, uploads, and the policy for which mip levels are wanted (rendering spec).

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
- A **cook function**, which turns a source file into one or more cooked assets, each with a dependency list, and reports any other files it read.
- A **load function**, which turns cooked bytes into the kind's runtime value.
- A **placeholder**, or a declaration that the kind has none (see Failure handling).
- A **swap function**, which replaces a loaded asset's contents (see Asset hot reload).

A kind may instead add one named sub-asset to every file of other kinds, such as the collision of each glTF file (ENG-PHYS, Collision shapes): cooking the file runs its own kind's cook function and then the adding kind's on the same file.

Like other registries, the kind registry is complete after startup and never changes afterward (ENG-ARCH, Threading), so jobs may read it from any thread.

Render, audio, physics, and the UI toolkit sit above the assets crate (ENG-ARCH, Crate layering), so they register their kinds with it, and it never names their types.

A game can register its own asset kinds, in the same way as the engine. The cooker framework lives in the assets crate and reaches importers only through registered functions, so the crate needs no knowledge of glTF or PNG.

### Asset identity

Content refers to an asset by logical path, and cooked data and the runtime use the asset ID derived from it (ADR-0006). The cooker's checks on paths and references are listed in the requirements.

A source file can hold several things that content wants to refer to, such as the meshes and animations in a glTF file. Each named thing inside is a **sub-asset**, referred to by the logical path, a `#`, and its name: `models/orc#idle`. The file itself stays an asset at its logical path, and its table-of-contents entry lists its sub-assets (see Packages). A sub-asset's ID is the hash of that whole reference. The cook function decides what becomes a sub-asset, which may be of another registered kind than its file, such as a glTF file's materials; the specs that own the kinds define this for each source format.

- A character can use one animation from a pack without loading the others, and an animation file needs no splitting.
- A mod replaces the whole source file, so a replacement must still provide every sub-asset that content refers to. The reference check reports any that are missing.
- Renaming something inside a modeling tool changes its reference, and the cook reports it like any other broken reference.
- A glTF file's external textures are ordinary assets, referred to by logical path, so they are shared and stored once. Embedded textures become sub-assets.

The cooker normalizes names from source files: letters become lower case, and every character other than a lower-case ASCII letter, a digit, `_`, or `-` becomes `_`. `Armature|Idle` becomes `armature_idle`, so ordinary exports cook without renaming, and the check for names that normalize to the same sub-asset catches any clash. Something without a name in its source file can't be referred to on its own, unless the spec that owns its kind names it.

The cook function decides what the file-level asset holds, and loading it loads only what its dependency list names, so it can be empty.

Transforms carry only uniform scale (ENG-CORE, Hierarchy). So when a cook function imports a glTF node whose scale isn't uniform, it bakes that scale into the vertices of the node's meshes, sets the node's scale to 1, and warns, naming the file and the node.

### Import settings

Import settings control how a source file is cooked, such as marking a texture as a normal map or capping its resolution. Each asset kind defines which settings exist and their defaults, so a file with no settings at all still cooks.

An optional **import rules file** in a directory sets rules for the files in that directory and its subdirectories, selected by name patterns such as `*_n.png`. Rules merge per setting: a rule in a closer directory overrides one further up, and within one file a later rule overrides an earlier one, but only in the settings it names, so the others keep the value from the rule further up or earlier. Rules apply within their content root, so a mod's sources use only the mod's own rules files. Packages don't contain rules files; the cooker reads rules from sources in every caller.

This keeps new files free of extra work and lets one rule cover a whole asset pack, without any sidecar files, at the cost that a file's settings can come from anywhere above it. The cook cache key uses a file's resolved settings, not the rules file, so changing a rule re-cooks only the files whose settings actually change.

An import rules file uses the data content text format, named `import-rules` plus that format's extension. Patterns match the file name only, with `*` and `?` as wildcards. A rule that matches no file is a warning, not an error. The editor shows a file's resolved settings and which rule set each one.

### Packages

A **package** is an archive file of cooked assets with a table of contents. Assets are addressable: the engine reads any one asset by its ID, without reading the rest of the package. A package groups assets for shipping, not for loading. An area is a list of asset IDs, not a package (the world and areas spec defines the list), and an asset shared by several areas is stored once.

Packages form a stack: the shipped packages first, then cooked mods in load order. When two packages hold the same asset ID, the later one wins, so replacing an asset is a table-of-contents override. A package that holds a file-level asset also hides every sub-asset of that file listed by earlier packages, so a replacement with fewer sub-assets never mixes old and new ones. A replacement must have the replaced asset's kind: mod cooking reports a mod asset whose ID matches an earlier package's asset of another kind, such as a sound replacing a texture, as invalid content naming both, and the mod's asset is left out.

Grouping by addressable assets gives up placing an area's assets next to each other for sequential reads. On the SSD baseline (ENG-GOAL) that costs little.

The package format is cooked output: the engine's own build regenerates shipped packages, and mods ship as sources (ENG-GOAL, Mods). Changing the format therefore touches only the cooker and the reader, and old formats are never read.

A game ships a small number of packages and declares each one required or optional. Voice packages are optional (ENG-LOC, Packages); the others are typically required. Cooked mods are packages in the cache directory (ENG-PLAT, File system paths). Packages also carry cooked data content, as entries the data content spec defines. Language-specific assets, such as voice clips, can sit in their own package, so a game can ship languages separately; the localization spec defines how they are named.

### Cooking

The cooker is a library that runs inside the game binary (ENG-ARCH, Engine/game boundary). It has three callers, all of which run the same cook functions:

- **Cook mode**: builds the packages of a release, then exits.
- **On-demand cooking**: a development build cooks an asset when it needs it (see Running from sources).
- **Mod cooking**: a release build cooks changed mods during Boot (ENG-GOAL-033).

Cooking a source file depends only on its inputs: the file, any other files the cook function read, such as a glTF file's external `.bin` buffers, its import settings, the versions of the cook functions of its kind and of any kind that adds a sub-asset to it, and the format version of packages and stored blocks. The **cook cache** stores each result, with all of the file's sub-assets and the list of other files read, under a hash of those inputs, so unchanged assets are never cooked twice. The cache holds only what can be regenerated. It lives in the cache directory (ENG-PLAT, File system paths), and deleting it costs only time.

Cook functions are deterministic: the same inputs give identical bytes, so a kind uses deterministic settings, or single-threaded compression inside its job. Every caller of the cooker therefore produces the same results.

The reference and dependency cycle checks work on the dependency lists stored with each result, so a cache hit doesn't skip them. They run in cook mode, in mod cooking, and, in development builds, each time a cached result is used.

A kind's cook version is bumped by hand whenever its cooked format or cook function changes, and the format version whenever the package or block format changes. A forgotten bump leaves stale results in the cook cache, so cook mode, which builds the packages that ship, never reads the cache: it cooks every asset from its sources.

### Running from sources

A development build cooks on demand instead of decoding sources directly. To load an asset, a job resolves the logical path to a source file, computes the cache key, and loads the cached result, so hashing never touches the main thread. On a miss, a worker cooks the asset first. Until the result exists, the asset is not ready, exactly as if it were still being read from disk. A cook counts as loading, so Loading and Hold wait for it, as they do for any other load.

Development builds therefore follow the same rules as release builds, use the same formats and loaders, and match their memory use, so budgets can be checked during development. Kinds without a safe stand-in, such as collision meshes, are never missing when play starts, because the surroundings check doesn't let play start while such an asset is still being cooked or has failed (ENG-ASSET-025, ENG-ASSET-046). The cost is a slow first run after a large change, such as a fresh clone, with progress shown on the loading screen.

Each source file is one cook job. One cook can take seconds and can't be split, so cook jobs occupy at most half of the workers at once, rounded down (see Background loading). A running cook job finishes at Exit, like any running job, so quitting can wait for it (ENG-CORE, Worker pool).

The engine scans the content root at startup to map logical paths to source files, and hashes a source file only if its size or modification time has changed since the last run. A cook job takes the priority of the load that needs it.

With mods running from sources (ENG-MOD, Mods in development builds), the roots stack as packages do: the game's root first, then the mods' in load order. A source file of a later root replaces the earlier ones at its logical path, sub-assets included, and a mod's file also replaces a package's. One whose kind differs from the kind it would replace is left out and reported.

### Lifetime and memory

An asset is reference counted through **owning handles**, built on the core crate's handles (ENG-CORE, Handles). Requesting an asset returns an owning handle at once, whether or not the asset is ready. The first request starts the load, and later requests share it. An asset holds owning handles to its dependencies, so a dependency cycle would never unload, and the cooker rejects one as invalid content.

An asset is unloaded when its last owning handle is dropped. What is in memory is therefore exactly what is in use, which keeps memory use easy to reason about and makes leaks visible. There is no cache of unused assets: returning to a place reads from disk again. Three things keep that from causing churn:

- An area stays loaded a little past its boundary, as the world and areas spec defines.
- When the player crosses into a new area, the new area takes its handles before the old one releases its own, so shared assets stay loaded. The world and areas spec owns this rule.
- Whatever uses an asset often but briefly, such as a footstep sound, holds an owning handle between uses.

Unloading happens in step 2 of the frame sequence (ENG-ARCH, Frame sequence). A load whose last handle is dropped before it finishes is discarded when its result arrives (ENG-CORE, Worker pool).

An owning handle counts on clone and drop, and counts only on the main thread, so jobs hold no owning handles and the count needs no atomics. A component may contain one: it stays plain data in that it has no behavior of its own, and despawning drops it. Render, audio, physics, and the UI toolkit don't depend on the ECS, so the world layer holds the owning handles and passes plain handles through their APIs. Saves store logical paths, never handles.

The assets crate tracks memory per asset kind for the diagnostics view: for each kind, the RAM its data holds now and the most it held at once. A part counts from the reads of its blocks, through its load function, whose value takes the place of its bytes, until it is unloaded; a loaded value counts as its part's bytes. A subsystem whose value hands data over to others sets what the value keeps, and whatever holds data built from an asset, such as the terrain's physics height field (ENG-TER, Cooked form and memory), counts it against the asset's kind. Workers count too, so the peak includes what a job holds while it runs. The rendering spec keeps a GPU resource alive until the frames in flight that use it have finished.

### Asset parts

A cooked asset consists of a **base part** and any number of **detail parts** (ADR-0007). The base part loads with the asset and stays until the asset unloads. The owning subsystem loads and releases detail parts one at a time, in any order, while the asset stays loaded.

The cook function decides how an asset splits into parts, and the table of contents lists each part's size, so a subsystem knows what a part costs before it asks. The assets crate stores, reads, and tracks parts without interpreting them.

| Kind | Base part | Detail parts |
| --- | --- | --- |
| Texture | Low mip levels and metadata | One per higher mip level |
| Most other kinds | Everything | None |

Long audio, such as music, also uses detail parts: the audio subsystem requests each one as playback approaches it, so playback never needs the whole file in memory.

Each subsystem hands over its own ordered wish list instead of single requests, and chooses its priority level. Textures use background, so detail never competes with what the player waits for. Long audio uses urgent, so music keeps playing during Hold.

The worker pool runs jobs of one level in submission order and can't reorder them (ENG-CORE, Worker pool), so for each list the assets crate keeps only a few detail reads queued at a time and submits more from the current list. A new list therefore takes effect within a few jobs, even when the camera turns and most of the old list no longer matters.

A wish list has at most 8 reads submitted and not yet finished.

### Background loading

Loading an asset runs through these stages. Only applying results touches the main thread.

1. **Read, verify, and decompress**: one job per stored block reads it, checks its checksum, and decompresses it.
2. **Load function**: when the last block of an asset's base part, or of a detail part, is applied in step 2, its apply function submits the load-function job, or the several jobs a long load function is split into. The job gets the part as its decompressed blocks, not joined, so a load function can read them in order and drop each once read instead of holding the part twice.
3. **Apply**: step 2 of the frame sequence makes the result available, and the asset becomes ready.

A job can't submit another (ENG-CORE, Worker pool), so every hop from one stage to the next goes through one step 2: an asset needs at least two frames from its first read to being ready, and a load function split into several sequential jobs adds one frame per job.

An asset is **ready** when its base part and the base parts of all its dependencies are loaded, so a mesh never appears before its material does. Until then, the owning subsystem uses the kind's placeholder. A failed asset of a kind with a placeholder counts as ready on its placeholder, so anything that depends on it becomes ready too (see Failure handling). A failed asset of a kind with none is **failed**, not ready, and so is every asset that depends on it, directly or through other dependencies, each reported with the error of the asset that failed first.

Detail parts never count toward readiness, so Loading and Hold wait for base parts only. Load times stay short, and readiness doesn't depend on the renderer. Textures look blurry for a moment after each load or teleport and then sharpen. A game that wants to wait longer in Loading registers a ready gate (ENG-LOOP, Loading).

A **load group** is a set of assets requested together, such as everything an area needs. It reports how many assets are ready out of the total, which is what the world layer's loading status for Loading and Hold is built from (ENG-LOOP, Hold and Loading). Whether surroundings count as loaded is the world's decision; the group only reports facts. A group keeps at most twice the worker count of its jobs submitted and unfinished, and submits the rest as earlier ones finish, so a raised group's jobs never bury an urgent job submitted after them by more than that many. A group's priority can change: when Hold is entered, the world layer raises the group the player waits for to urgent, which cancels its queued jobs and resubmits them as urgent (ENG-CORE, Worker pool). A load group holds an owning handle to each of its assets, so dropping the group releases them.

**Priority**: a load runs at the highest priority requested so far, and every stage inherits it. When a more urgent request arrives for an asset that is already loading, its queued jobs are cancelled and resubmitted at that level, as when a group is raised.

**Job length**: a job that reads, decompresses, or runs a load function takes at most 5 ms on the reference machine, at the 99.9th percentile. This bounds how long a new urgent job waits for a free worker. Stored data is therefore split into blocks of at most 1 MiB, each compressed and checksummed on its own, and one job handles one block. A load function that would run longer splits its work into several jobs. Cook jobs are exempt, since cooking one texture can take seconds; the limit on cook jobs (see Running from sources) leaves workers free for urgent jobs instead. Three later specs add exempt jobs under the same kind of limit: navmesh tile jobs (ENG-PHYS, Navigation), terrain height field jobs (ENG-TER, Cooked form and memory), and language table jobs (ENG-LOC, Budget).

**Apply cost**: results are prepared on workers so that applying one is cheap. Applying results, each with its command buffer flush, is time-sliced at the slice ENG-ARCH sets per state and frame (ENG-ARCH, Frame sequence). No large copy or decode happens on the main thread.

Files are read with plain blocking positional reads on workers. There are no memory-mapped packages, because a read error in a mapped file arrives as a fault instead of an error value, which works against ENG-GOAL-032. Blocks are compressed with zstd, and their checksum is XXH3. All of this is cooked output, so it can change without touching content.

### Streaming throughput

The worker pool has no per-frame budget; its target is that streaming keeps up at the streaming traversal speed (ENG-ARCH, Frame budget).

A disc of radius r moving at speed v replaces the fraction 2v/(πr) of itself per second. With the benchmark scene's 6.5 GB of loaded content, a radius of 300 m, ENG-WORLD's default load distance, and 12 m/s, that is about 165 MB/s of decompressed data if nothing is shared between areas. Sharing lowers this, and texture detail can lag behind without holding the player.

The target is 300 MB/s of decompressed data, sustained, on the reference machine. At 2:1 compression, that is 150 MB/s from a SATA SSD that delivers about 500 MB/s, which leaves room for other reads.

Assumption: the test game's cooked content compresses at about 2:1 with zstd, and a 1 MiB block job stays within the 5 ms job length at the 99.9th percentile while every worker reads at once. ENG-ASSET-026 and ENG-ASSET-027 confirm both on the reference machine; if the job length fails, the block size drops to 256 KiB, which is cooked output and touches no content.

### Failure handling

A failed asset never crashes the engine (ENG-GOAL-032), and one with a placeholder doesn't interrupt play. In every build, an asset that can't be cooked, can't be read, fails its checksum, or fails its load function is reported, and the owning subsystem uses the kind's placeholder. One bad texture, in a mod or a damaged install, costs one checkered object. A request for an asset that doesn't exist fails in the same way, for example a logical path from a mod that is no longer active. A subsystem that asks for an asset that may be absent by design, such as a line's voice clip (ENG-LOC, Voice clips and language packages), requests it as optional, and its absence isn't reported as an error.

- **Placeholders**: a placeholder is built into the executable, so it can't fail to load. The spec that owns the kind defines what it is: a checkered texture, silence. A kind declares that it has none when a stand-in would be unsafe: a collision mesh with no collision would drop the player through the world.
- **Reporting**: the error names the asset through a content location (ENG-CORE) and is logged once per asset.
- **Load failures**: a failed asset with a placeholder doesn't stop Loading or Hold. It counts as finished in its load group, and is not a load failure (ENG-LOOP, Loading). A failed asset of a kind with no placeholder, and every asset failed through it, also counts as finished, but its load group reports it as failed, and it is a load failure if the surroundings the player needs depend on it. Whether they do is the world's decision.
- **Data content**: reading a data content entry from a package returns any error to the caller, with no placeholder. Damage to an area's own data, which the world needs in order to load the area at all, is a load failure.
- **Packages**: a required shipped package that is missing, or whose table of contents fails its checksum or has another format version, is a fatal environment error (ENG-ARCH, Error handling and panics). An optional package that is missing is skipped without a report (ENG-LOC, Packages); one with the same damage is skipped as if missing, with one error naming it. A cooked mod package with the same damage is cache data, so the engine discards it and cooks the mod again.
- **Detail parts**: a detail part that fails leaves the asset at the detail it already has, and is reported in the same way.

In release builds, a failure is permanent for that asset until it unloads. The engine doesn't retry, since failures indicate a damaged file. In development builds, a failed asset with owning handles counts as loaded for hot reload, so fixing its source file retries it.

The cost of this rule is that damage can go unnoticed if the player ignores a checkered object. The error in the log is what support and modders work from.

### Asset hot reload

Development builds reload changed assets of every kind while running. There is one mechanism, built on on-demand cooking:

1. A file watcher reports a changed source file, another file a cook read, or an import rules file.
2. A job cooks the affected files, as for any cache miss.
3. For each affected asset that is loaded, the new version loads in the background, including any new dependencies.
4. Once it is ready, step 2 of the frame sequence calls the kind's swap function.

A swap replaces the asset's contents in place, so its handles stay valid and nothing that holds one has to change. Each kind's owning spec defines what a swap does to running use: for example, a sound that is playing finishes with its old data, and the next play uses the new data. All detail parts are dropped by a swap, and the subsystem requests them again.

If the new version fails to cook or load, the previous version stays active and the error is reported (ENG-GOAL, Tooling goals). A failed asset has no previous version, so it stays on its placeholder. An asset that isn't loaded isn't reloaded; the cook cache picks up the change when it's next requested.

Hot reload is outside the frame budgets (ENG-ARCH, Frame budget), has no time budget of its own (ENG-GOAL, Tooling goals), and is excluded from reproducibility (ENG-ARCH-002). Reloading data content is the data content spec's job, and it shares the file watcher.

A deleted source file leaves the loaded version active and reports an error. The file watcher, and the swap path that uses it, are compiled out of release builds.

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
- **ENG-ASSET-008** (MUST): When two packages hold the same asset ID, the engine loads the asset from the later package in the stack, and a package that holds a source file hides every sub-asset of that file in earlier packages.
  - Accept: With a test mod that replaces one texture, that texture loads from the mod's package and every other asset loads from the shipped packages. Without the mod, the original texture loads. With a test mod that replaces `models/orc` without `idle`, a request for `models/orc#idle` fails as an asset that doesn't exist. A test mod whose sound has a shipped texture's logical path is reported as invalid content naming both, and the texture still loads.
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
  - Accept: With a read delay of 500 ms injected on every asset read, 1,000 requests in one frame take under 1 ms in total, and that frame isn't a hitch, in both a development and a release build.
- **ENG-ASSET-017** (MUST): An asset is ready only when its base part and the base parts of all its dependencies are loaded, or have failed and use a placeholder.
  - Accept: With a read delay injected on one texture, a material and mesh that depend on it report not ready until that texture's base part is loaded. With that texture corrupted instead, the material and mesh become ready, and the mesh shows the placeholder.
- **ENG-ASSET-018** (MUST): A load group reports its assets' progress, and counts a failed asset as finished.
  - Accept: A group of 10 assets, one of them corrupt, reports 10 of 10 finished and names the failed asset.
- **ENG-ASSET-019** (MUST): A subsystem loads and releases detail parts one at a time while the asset stays loaded.
  - Accept: Loading the top detail part of a test texture reads only that part. Releasing it frees that part's memory, and the base part stays usable.
- **ENG-ASSET-020** (MUST): A new detail wish list replaces the old one within a bounded number of reads.
  - Accept: With a wish list of 1,000 parts in progress and no other background jobs queued, a new list's first part starts within 8 more reads, and a per-job log never shows more than 8 of one list's reads submitted and unfinished.
  - Refs: ADR-0007
- **ENG-ASSET-021** (MUST): A failed asset of a kind with a placeholder is replaced by that placeholder and reported, in every build.
  - Accept: With a truncated texture source in a development build and a corrupted texture in a release build's package, the object shows the placeholder, one error names the asset, and the game keeps running.
- **ENG-ASSET-022** (MUST): A failed asset with a placeholder doesn't stop Loading or Hold, and isn't a load failure.
  - Accept: Teleporting into a test area with one corrupted texture ends Hold normally, and the player can move.
- **ENG-ASSET-023** (MUST): Corrupt stored data is detected before a load function receives it.
  - Accept: For each asset kind, changing one byte of a test asset's stored data in a package reports a checksum error naming the asset, and the kind's load function isn't called.
- **ENG-ASSET-024** (MUST): A detail part that fails leaves the asset at the detail it already has.
  - Accept: With a test texture's top detail part corrupted, the texture stays at the next lower level, and one error names the asset.
- **ENG-ASSET-025** (MUST): Loading and Hold wait for assets that are being cooked in development builds.
  - Accept: With an empty cook cache, the first frame of Play in the test game shows no placeholder, and the player character stands on the ground.
- **ENG-ASSET-026** (MUST): At the 99.9th percentile, a job that reads, decompresses, or runs a load function takes at most 5 ms on the reference machine.
  - Accept: In a benchmark scene run, a per-job log shows a 99.9th percentile of at most 5 ms for each of these job types.
- **ENG-ASSET-027** (MUST): Streaming sustains 300 MB/s of decompressed data on the reference machine.
  - Accept: A generated test world with a load that needs 300 MB/s runs for 60 s from a SATA SSD with an empty OS file cache. Hold is never entered, the bytes requested but not yet loaded never exceed 1 s of streaming at the target, 300 MB, and no hitch occurs.
- **ENG-ASSET-028** (MUST): In states that run ticks, step 2 of the frame sequence, which applies asset results, takes at most the per-frame slice of ENG-ARCH's step-2 slice table in 99 % of frames.
  - Accept: Per-phase timers show this over a benchmark scene run.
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
- **ENG-ASSET-034** (MUST): An import rule applies to matching files in its directory and subdirectories, and a rule in a closer directory or later in the same file overrides it.
  - Accept: A root rule that caps textures at 1024 pixels applies to a texture two directories down. A rule in that texture's directory that caps it at 512 pixels takes precedence, and the cooked texture has that size. With a later rule in the same file that caps it at 256 pixels, the cooked texture has that size instead.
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
- **ENG-ASSET-040** (MUST): A change to any input of a cook causes a new cook: the source file, another file the cook read, its resolved import settings, its cook version, or the format version.
  - Accept: Changing a test glTF's external `.bin` file during Play cooks that glTF again and reaches the running game. Changing the format version through a test hook cooks every asset again, including a cooked mod.
- **ENG-ASSET-041** (MUST): Reference and dependency cycle checks run even when a result comes from the cook cache.
  - Accept: Deleting an asset that an unchanged, cached asset refers to fails the next cook-mode run with the ENG-ASSET-005 error.
- **ENG-ASSET-042** (MUST): The cooker reports a dependency cycle as invalid content.
  - Accept: Two test assets that depend on each other fail the cook with an error naming both.
- **ENG-ASSET-043** (MUST): A load runs at the highest priority requested so far, in every stage.
  - Accept: With a test asset's read queued at background, an urgent request for it makes all its remaining jobs, those queued and those not yet submitted, run at urgent, as a per-job log shows.
- **ENG-ASSET-044** (MUST): A load group keeps its assets loaded until it is dropped.
  - Accept: With no other handles, a test group's assets stay loaded until the group is dropped, and their memory is released by the end of the next frame's step 2.
- **ENG-ASSET-045** (MUST): Each subsystem chooses the priority level of its own detail wish list, and each list has its own read limit.
  - Accept: During a Hold with urgent area jobs queued and a texture wish list of 1,000 parts in progress, a test track streamed at urgent plays without a gap.
- **ENG-ASSET-046** (MUST): A failed asset of a kind with no placeholder is a load failure if the surroundings the player needs depend on it.
  - Accept: Teleporting into a test area with a corrupted collision mesh under the player ends in Main menu with an error naming the file, and the process keeps running. A test asset that depends on a test asset that depends on the corrupted collision mesh reports failed, not ready, with an error naming the collision mesh's file.
- **ENG-ASSET-047** (MUST): A failed read of a data content entry returns the error to its caller and uses no placeholder.
  - Accept: Reading a corrupted test entry from a package returns an error naming the entry.
- **ENG-ASSET-048** (MUST): In a development build, a changed source file of a failed asset with owning handles retries that asset. Release builds never retry.
  - Accept: With a truncated test texture showing its placeholder during Play, saving a valid version replaces the placeholder, and handles held before the change stay valid. In a release build, a corrupted asset with live handles is read once, as an I/O counter shows.
- **ENG-ASSET-049** (MUST): Cook jobs occupy at most half of the workers at once, rounded down.
  - Accept: With an empty cook cache and 4 workers, a per-job log of the test game's first start never shows more than 2 cook jobs running at once.
- **ENG-ASSET-050** (MUST): A missing or damaged required shipped package is a fatal environment error; a missing or damaged optional one is skipped.
  - Accept: Starting a release build with one required shipped package removed, and again with another's table of contents corrupted, shows a message naming the package each time and exits with a non-zero code. With an optional test package's table of contents corrupted, the game starts, and one error names the package.
- **ENG-ASSET-051** (MUST): A damaged cooked mod package is cooked again.
  - Accept: Corrupting a cooked test mod's table of contents makes the next start cook the mod again and show its content.
- **ENG-ASSET-052** (MUST): A request for an asset that doesn't exist is a failed asset.
  - Accept: Loading a save that names an asset of a disabled test mod shows the placeholder, one error names the logical path, and the game keeps running.
- **ENG-ASSET-053** (MUST): Owning handles stay on the main thread.
  - Accept: The owning handle type is neither `Send` nor `Sync`. A compile-fail test that moves one into a worker job does not compile.
- **ENG-ASSET-054** (MUST): The cooker lower-cases sub-asset names and replaces every other disallowed character with `_`.
  - Accept: A test glTF with an animation named `Armature|Idle` cooks without errors, and content loads it as `models/orc#armature_idle`.
- **ENG-ASSET-055** (MUST): Import rules apply only within their content root.
  - Accept: In a development build, a shipped rule doesn't change the cook of a test mod's matching file, and a rule in the mod doesn't change the cook of a shipped file.
- **ENG-ASSET-056** (MUST): A glTF node scale that isn't uniform is baked into the node's mesh vertices at cook time, with a warning naming the file and the node.
  - Accept: A test glTF whose node is scaled (1, 2, 1) cooks with one warning naming the file and the node; the cooked mesh's bounds are twice as tall as the source mesh's, and the node's imported transform has scale 1.
- **ENG-ASSET-057** (MUST): Cook mode cooks every asset from its sources and never reads the cook cache.
  - Accept: A cook-mode run with a cook cache filled with altered results for every asset gives packages byte-identical to a run with an empty cache.
- **ENG-ASSET-058** (MUST): Import rules that set different settings for one file both apply.
  - Accept: A root rule that caps a test texture at 512 pixels and a rule in its directory that marks it as a normal map give a cooked texture that is both capped at 512 pixels and a normal map.

## Open questions

None.

## References

None.
