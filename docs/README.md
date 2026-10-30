# Documentation

Start here. The specs for the engine and the game live in this directory; the engine and game are implemented from them later.

| File | Purpose |
| --- | --- |
| [roadmap.md](roadmap.md) | Which docs get written, in which order |
| [conventions.md](conventions.md) | Format rules: front matter, IDs, requirements, ADRs |
| [glossary.md](glossary.md) | Every project term, defined once |
| [open-questions.md](open-questions.md) | Unresolved questions, parked until decided |
| [templates/](templates/) | Starting points for specs and ADRs |

## Index

Generated from front matter by `just index`; do not edit by hand.

<!-- index:start -->

### Engine

| ID | Doc | Status | Summary |
| --- | --- | --- | --- |
| ENG-GOAL | [Engine goals](engine/goals.md) | accepted | What reusable means for Mudwright, target platforms and hardware baseline, performance budgets, ranked quality attributes, capability goals, and non-goals. |

### Game

| ID | Doc | Status | Summary |
| --- | --- | --- | --- |
| GAME-VIS | [Game vision](game/vision.md) | accepted | Pitch, pillars, audience, platforms, scope, and non-goals of Mudcrown, the first game built on the engine. |

### Decisions

| ID | Doc | Status | Summary |
| --- | --- | --- | --- |
| ADR-0001 | [Use Rust as the engine implementation language](decisions/ADR-0001-implementation-language.md) | accepted | Mudwright, and the game code built on it, are written in Rust on the stable toolchain. |

<!-- index:end -->
