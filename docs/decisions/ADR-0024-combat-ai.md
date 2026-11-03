---
id: ADR-0024
title: Ship one combat behavior as Rust systems, tuned by combat-style entries and game hooks
status: accepted
summary: The engine's combat AI is one behavior written as Rust systems, tuned per character by entries of a combat_style content kind and adjusted by functions a game registers; a game may replace the systems; no behavior-tree content kind.
depends: [ENG-GOAL, ENG-ARCH, ENG-DATA, ADR-0003, ADR-0021]
---

# ADR-0024: Ship one combat behavior as Rust systems, tuned by combat-style entries and game hooks

## Context

The engine's combat support includes combat AI (ENG-GOAL, Capability goals), and ENG-CMB settles what surrounds it: perception, the hostility check, attack entries with hints for the AI, and attack slots per target. Something has to decide, per NPC and tick, whom to fight, where to move, and which attack to start.

The forces:

- Simplicity ranks first and authoring productivity second (ENG-GOAL, Quality attributes).
- The benchmark scene has the player fight 10 NPCs (ENG-GOAL, Benchmark scene), so a working behavior must exist early, whoever writes it.
- Logic in content is declarative data with the condition language (ADR-0003); mods can't add code (ENG-GOAL, Non-goals).
- ADR-0021 puts animation logic in Rust systems and its tuning in content, on the grounds that gameplay systems already decide what characters do.
- The engine knows no combat rules (ENG-ENT, Engine and game), so decisions that depend on health or morale, such as fleeing, belong to the game.

## Options

### One Rust behavior, tuned by data

The engine ships one combat behavior as Rust systems: choose an opponent, approach or keep distance, circle while waiting for an attack slot, choose an attack by its hints, search for a lost opponent. A content entry per kind of fighter tunes it, and the game registers functions for rule-dependent decisions.

- Pros: one behavior to build, and it is ordinary code that a debugger steps through. Fights work in the test game and the benchmark scene without game code. Tuning is content that hot-reloads. Same split as ADR-0021.
- Cons: a new kind of behavior, such as a creature that burrows, needs Rust and a restart. Mods can tune and reuse behavior but not invent it.

### Building blocks only

The engine provides opponent tracking, attack selection, and movement helpers; each game writes the behavior.

- Pros: the thinnest engine, with no behavior guessed from one game.
- Cons: the benchmark scene and the test game need a behavior anyway, so it gets written regardless, outside the engine, and each new game repeats it.

### Behavior-tree content kind

Behavior is authored as trees in content, with condition-language leaves and a library of engine action nodes.

- Pros: mods can create new behaviors, and trees hot-reload.
- Cons: a tree evaluator and node library to build and debug, and logic split between data and code. The reasons ADR-0021 gives against an animation graph apply in the same way.

## Decision

One Rust behavior, tuned by data. The engine registers its combat AI as ordinary systems in the tick phase, with a **combat style** content kind that tunes it per character and registered functions through which a game adjusts decisions that depend on its rules. A game can remove the systems and register its own, as it can the player-movement system (ENG-PHYS, Character movement).

The behavior has to exist for the benchmark scene in any case, and putting it in the engine means every later game starts with working fights. Code keeps it debuggable, and content keeps the parts that change during authoring, distances, timings, and which attacks a fighter prefers, in hot-reloadable text.

## Consequences

- ENG-CMB defines the behavior's states, the combat style kind, the registered functions, and their defaults.
- Engine cues that combat AI requests are documented in ENG-CMB, as ADR-0021's consequences require.
- New behavior needs Rust and a restart; mods tune existing behavior and add fighters that use it.
- If modders later need new behaviors, a tree or utility layer can be added on top of the same perception, attacks, and movement, through a new ADR.
