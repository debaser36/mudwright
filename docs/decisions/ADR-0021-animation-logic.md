---
id: ADR-0021
title: Drive animation from code through named cues, mapped to clips by clip-set entries
status: accepted
summary: Rust systems decide what a skeleton plays by naming cues and setting blend weights; a clip-set content entry maps each cue to clips; no animation-graph content kind and no clips named by asset path in code.
depends: [ENG-GOAL, ENG-ARCH, ENG-DATA, ADR-0003]
---

# ADR-0021: Drive animation from code through named cues, mapped to clips by clip-set entries

## Context

ENG-ANIM produces a pose per skinned instance every tick, from animation clips that arrive as glTF sub-assets (ENG-ASSET, Sub-assets). Something has to decide which clips play, how they blend, and when one gives way to another: walking into running, an attack over a run, a death. Engines usually put this in an animation graph authored as data, such as Unity's Animator or Unreal's Animation Blueprints, with states, transitions, blend spaces, and layers.

The forces:

- Simplicity ranks first and authoring productivity second (ENG-GOAL, Quality attributes). A clip change should hot-reload in seconds, but one part-time developer has to build and debug whatever evaluates the logic.
- Logic in content is declarative data with an engine-owned condition language (ADR-0003). An animation graph would need its own transition rules on top of it.
- Changes to engine or game code need a restart (ENG-GOAL, Tooling goals).
- Gameplay decides most of what a character does: AI, the player's input, combat, and routines (ENG-SIM) already run as systems in the tick phase.
- Mods can add content but not code (ENG-GOAL, Non-goals: mod scripting).

## Options

### Code logic with data clip sets

Rust systems, engine-provided ones such as locomotion and game ones such as combat, request named **cues** ("walk", "attack_heavy") and set blend weights. A **clip set**, an entry of an engine content kind, maps each cue to the clips that play it for a skeleton or a character.

- Pros: the smallest evaluator, and the logic is ordinary code that a debugger steps through. Swapping, adding, or retiming clips is a content edit that hot-reloads. A mod adds a creature that behaves like an existing one by writing a clip set.
- Cons: a new kind of behavior, such as a creature with moves no system knows, needs code and a restart. A mod can't add one.

### Data state machines

An animation-graph content kind holds states that play a clip or a blend space, transitions on parameters that code sets, and layers with bone masks.

- Pros: all animation logic hot-reloads, and mods can add creatures with new behavior.
- Cons: a sizable evaluator and a transition language beside ADR-0003's. Graphs are hard to write and review as TOML text before an editor panel exists. Gameplay still has to set the parameters in code, so most behavior is split between two places.

### Code only

Game code plays clips by asset path.

- Pros: the simplest engine side.
- Cons: every clip change needs a recompile and restart, against authoring productivity, and mods can't reskin a creature's animations.

## Decision

Code logic with data clip sets. It keeps the evaluator small and the logic in one place, the systems that already decide what characters do, while the part that changes most during authoring, which clip plays for which cue, stays in hot-reloadable content. The cost, new behavior needing code, falls where code changes are needed anyway: the AI and combat systems that request the cues.

## Consequences

- ENG-ANIM defines the clip set content kind, the cue interface that systems use, and the playback primitives systems combine: crossfades, layers with bone masks, and blending between clips by weight.
- ENG-ANIM's engine systems, such as locomotion and activities, request cues by name, and so does the combat spec's AI. Each name's meaning lives in the system that requests it, so the system documents the names it uses.
- The cooker can check a clip set against the skeleton its clips need, but not whether every cue a system requests exists in it. ENG-ANIM defines what happens when a requested cue is missing.
- An animation-graph content kind stays possible later, as one more source of cue requests, if mods need new creature behavior without code.
