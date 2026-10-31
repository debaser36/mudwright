---
id: ADR-0006
title: Identify assets by logical path, hashed to a 64-bit ID when cooked
status: accepted
summary: Content refers to an asset by its path under the content root; the cooker hashes that path to a 64-bit asset ID; no GUID sidecar files and no name registry.
depends: [ENG-GOAL, ENG-ARCH]
---

# ADR-0006: Identify assets by logical path, hashed to a 64-bit ID when cooked

## Context

Data content refers to assets: an item names its mesh, a character its textures, a dialogue line its voice clip. How it names them appears in every content file, so changing the scheme later touches all content, including mods. The forces:

- Data content is text that diffs cleanly in git and can be edited by hand (ENG-GOAL, Tooling goals).
- Mods replace existing assets and add new ones (ENG-GOAL-011). A modder ships sources and has no tools beyond the game (ENG-GOAL, Mods).
- Errors point at the content that caused them (ENG-GOAL, Quality attributes). A reference that resolves to nothing must be reported, not silently ignored.
- Simplicity ranks first (ENG-GOAL).

## Options

### Logical path, hashed when cooked

- Pros: Text content stays readable. A mod replaces an asset by using the same path, with no lookup. No extra files and no registry. The ID follows from the path, so every build computes the same ID.
- Cons: Moving or renaming a source file changes its identity, so references must be rewritten by the editor or a tool. Hash collisions are possible and must be caught. For 1,000,000 assets, the chance of any collision among 64-bit hashes is about 3 × 10⁻⁸.
- Implies: the data content spec stores logical paths. The cooker checks references. The editor offers a rename that rewrites references.

### GUID in a sidecar file

- Pros: Renames and moves are free. Identity never depends on the file's location.
- Cons: One more file per asset, kept in git. Content files show opaque IDs, which hurts hand editing and diffs. A modder must find the GUID to replace an asset. A lost or regenerated sidecar breaks references without any visible change to the asset. Copying a file with its sidecar duplicates the ID.
- Implies: the cooker needs sidecar generation and repair, and mods need a way to look up GUIDs.

### Symbolic names in a registry

- Pros: Renaming files is free, and names stay readable.
- Cons: Every asset needs a hand-maintained registry entry, which works against authoring productivity. Mods adding assets need a shared naming scheme, which paths provide for free.
- Implies: the data content spec gains a registry format that every new asset must pass through.

## Decision

An asset is identified by its **logical path**: its path under the content root, without the file extension, for example `textures/wood_01`. Content refers to assets by logical path. The cooker hashes the logical path to a 64-bit **asset ID**, which cooked data and the runtime use.

The deciding reason: only this option keeps text content readable and lets a mod replace an asset without any lookup. Its one real cost, renames, is a tooling problem that is caught at cook time, and a broken reference fails visibly instead of silently.

Assumption: logical paths use only lower-case ASCII letters, digits, `_`, `-`, and `/`. Windows file systems ignore case and Linux file systems usually don't, so a mixed-case path could work on one OS and break on the other. The hash is XXH3.

## Consequences

- Easier: content diffs stay readable. Mod replacement needs only a matching path, in the same way across all asset kinds.
- Required: the cooker rejects a logical path that breaks the naming rules, two source files with the same logical path, and two logical paths with the same asset ID. It reports each as invalid content (ENG-GOAL-010, ENG-GOAL-031).
- Required: the cooker reports a reference to a logical path with no asset as invalid content.
- Required: the editor spec includes a rename that rewrites references in sources. Until that exists, a rename means fixing the references that the cook reports.
- Required: the world state and saves spec defines how a saved reference to an asset, if any exists, survives a rename.
- Harder: renaming in a released game. A shipped path is effectively public for mods, so a rename breaks any mod that replaces the asset by that path.
- ENG-ASSET defines how one source file that yields several assets, such as a glTF file, maps to logical paths.
