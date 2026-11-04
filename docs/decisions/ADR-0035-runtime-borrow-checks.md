---
id: ADR-0035
title: Check ECS borrows at run time
status: accepted
summary: Every component storage and resource carries a run-time borrow state, and a conflicting access panics naming both types; systems stay plain functions without declared access.
depends: [ADR-0001, ADR-0002, ENG-ARCH]
---

# ADR-0035: Check ECS borrows at run time

## Context

ADR-0002 has Mudwright write its own ECS but doesn't say how it keeps two borrows of one component storage or resource from conflicting, such as `&mut Position` while another query holds `&Position`. The choice shapes every system in engine and game code and is costly to reverse. The forces:

- Simplicity ranks first (ENG-GOAL, Quality attributes).
- Systems run one at a time on the main thread, in a fixed list, with no parallel scheduler (ENG-ARCH, Data model). Conflicts can therefore only arise inside one piece of code, never between two systems.
- Storages are type-erased, so the compiler can't tell two of them apart without trait machinery.
- ADR-0001 asks for fast incremental builds and notes that some compile errors become run-time panics in an engine built on handles.
- Gameplay code often iterates one storage mutably while reading other entities' components, such as AI writing its own state while reading a target's position.

## Options

### Run-time borrow checks

Each storage and resource carries a borrow state: any number of shared borrows, or one exclusive borrow. A conflicting access panics, naming both types.

- Pros: Systems stay plain `fn(&mut World, &mut Context)` and open queries wherever they need them. No macros or trait machinery, so builds stay fast and compiler errors stay readable. A conflict is deterministic: it panics every time its code path runs with the same data.
- Cons: A conflict is found only when its code path runs, so a path that tests don't reach can ship. Each access does a cheap counter check.

### Exclusive mutable queries

Any query with `&mut` takes `&mut World`, and shared queries take `&World`, so the compiler rejects overlapping borrows.

- Pros: No run-time panics and no borrow state.
- Cons: Code can't iterate one storage mutably while reading other entities' components, so common gameplay patterns collect and copy in two passes, which costs readability and some performance.

### Declared system access

Systems declare their access in their signature, as system parameters, and the engine checks each system's declarations for conflicts at startup.

- Pros: Conflicts within a system's declared access are found at startup, even on paths that never run. Dependencies are visible in signatures.
- Cons: Heavy trait and macro machinery, slower builds, and harder compiler errors. Access made inside a system's body outside its parameters still needs another check. The approach mainly pays off for a parallel scheduler, which the engine doesn't have.

## Decision

The ECS checks borrows at run time.

The deciding reason: with one thread and a fixed system list, the only conflicts left are inside one function, so the machinery of declared access would buy little, while exclusive queries would make common gameplay code clumsier. Run-time checks keep systems plain and readable (simplicity, rank 1), and their conflicts are deterministic enough for tests to catch.

## Consequences

- ENG-CORE (Queries and borrowing) specifies the borrow states, the panic message, and the requirements that test them (ENG-CORE-003, ENG-CORE-043).
- Structural changes still take `&mut World`, so the compiler rejects them while any borrow is live; only borrows between queries and resources are checked at run time.
- Tests have to reach a code path to catch a conflict on it; there is no static guarantee.
- Adding a parallel scheduler later would need a new ADR, since it would make declared access worth its cost.
