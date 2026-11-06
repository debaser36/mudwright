# Roadmap

The order in which docs get written. This file only plans; the status of written docs lives in the [index](README.md#index). Draft: confirm or reorder it in the first session.

## Phase 0: Foundations

1. **Game vision** (`game/vision.md`): pitch, pillars, audience, scope, non-goals, name ideas. Even a reusable engine needs a first game to anchor its requirements.
2. **Engine goals** (`engine/goals.md`): what "reusable" means here, target platforms, performance budgets, quality attributes, non-goals.

## Phase 1: Engine architecture

1. **ADR: implementation language**, decided against the engine goals.
2. **Engine architecture** (`engine/architecture.md`): module layering, main loop, data model (ECS or alternatives), threading, dependency rules. Expect several ADRs to come out of it.
3. **Subsystem specs**, in an order set by the architecture doc. Candidates: platform (window, input, timing), rendering, assets and resources, audio, world and entities, physics and collision, UI, gameplay/scripting API, serialization and saves, tooling/editor, diagnostics (logging, profiling).

## Phase 2: Game design

1. **Game design docs** derived from the vision: core mechanics, content, UI/UX, progression, art and audio direction.

## Phase 3: Handoff to implementation

1. **Milestones** and a first playable vertical slice, with the specs each milestone implements. After this, the project switches from docs to code.

The engine's implementation started ahead of Phase 2, from the engine specs alone. Its milestones live in [impl/plan.md](../impl/plan.md), outside `docs/` because they track progress rather than specify. Game milestones and the vertical slice still follow Phase 2.
