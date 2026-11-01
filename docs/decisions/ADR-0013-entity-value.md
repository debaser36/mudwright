---
id: ADR-0013
title: Add a transient entity value type to the condition language
status: accepted
summary: Conditions and effects can hold a specific entity through a new entity value type that holds a persistent ID and can't be stored in a variable.
depends: [ADR-0003, ENG-ARCH, ENG-DATA]
---

# ADR-0013: Add a transient entity value type to the condition language

## Context

ENG-DATA's value types are boolean, integer, float, entry reference, and collections of these. Its own example, `any(n in nearby_npcs(): is_hostile(n))`, needs more: ten bandits from one defining entry share that entry, and a bandit spawned during play has no name that content could use.

ENG-DATA's rule that a reference variable always holds a valid entry, with no null, keeps every use of a variable checkable at cook time. A value that holds an entity can't promise that, because an entity can be destroyed at any time.

## Options

### Transient entity value

A new `entity` value type holds a persistent ID. It comes from query functions, quantifiers, and names bound by the entry that holds the logic. It is passed to query functions and effects, and compared with `==` and `!=`. A variable can't hold one.

- Pros: Content can tell entities apart. No variable can go stale, so the no-null rule stands.
- Cons: A quest can't remember which bandit the player spared, unless that bandit comes from a unique entry. One more type in the language.

### Entity value storable in variables

As above, and a variable can hold one.

- Pros: A quest can remember any entity.
- Cons: A stored entity can later be gone, so ENG-DATA needs a null or gone value, and every condition using such a variable must handle it. A larger change to an accepted spec.

### No entity type

Query functions return entries only.

- Pros: ENG-DATA stays as it is.
- Cons: Content can't tell apart entities from one template. `is_hostile(n)` could only read per-entry facts, so ENG-DATA's example works only for unique entries.

## Decision

Add a transient `entity` value type. It holds a persistent ID, and no variable can hold one.

The deciding reason: content needs to tell entities apart, and keeping the type out of variables preserves ENG-DATA's guarantee that a variable always holds a valid value (rank 3, robustness), at the cost of one type (rank 1, simplicity).

## Consequences

- ENG-DATA's value types include `entity`, and its variable rule excludes it.
- A parameter of type `entity` accepts a unique entry's ID, a placed entity as `<place entry>#<name>`, or a name that holds an entity. The cooker checks the first two.
- A queued effect can hold an entity value, so the deferred-effect queue saves its persistent ID like any other parameter.
- An entity value can name an entity that is not loaded or is gone by the time it is used. ENG-ENT defines what query functions and effects do then.
