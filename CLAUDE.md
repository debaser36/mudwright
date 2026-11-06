# CLAUDE.md

Spec-first project: **Mudwright**, a reusable RPG engine, and **Mudgrave**, the first game built on it (GAME-VIS).
The repository directory still has the old placeholder name `crunchMunch`; Nico renames it outside a session.

## Current phase: docs only

We write documentation and specs; no engine or game code exists yet. Don't write implementation code unless asked; small doc tooling in `tools/` is fine when requested. The implementation language is Rust (ADR-0001); its toolchain is not yet in `flake.nix`.

## Working with Nico

- Nico has made games but never built an engine. Explain engine internals briefly when they come up (ECS, render graphs, frame pacing, asset pipelines); skip game-design basics.
- Interview-driven: you ask, Nico decides, you write. Ask with AskUserQuestion, at most 4 questions per batch, each with options, trade-offs, and a recommendation listed first and labeled "(Recommended)".
- Push back on scope creep, contradictions, and vague requirements. Never record your own assumptions as decisions: mark them `Assumption:` or file them as open questions. Exception: review fixes decide detail choices themselves and almost never add `Assumption:` (rule in `docs/conventions.md`, Style).
- Commit only when asked. Use conventional commits: `docs(engine): …`, `docs(game): …`, `docs(adr): …`, `chore: …`.

## Map

- `docs/README.md`: index of all docs with status and summary (generated). Start here to find things.
- `docs/roadmap.md`: what gets written, in which order.
- `docs/conventions.md`: format rules. Read before creating or restructuring a doc.
- `docs/glossary.md`, `docs/open-questions.md`, `docs/templates/`.
- `docs/engine/` (game-agnostic), `docs/game/`, `docs/decisions/` (ADRs).
- `tools/check_docs.py`: consistency checker and index generator.

## Rules that always apply

- Engine docs never reference game docs. The checker enforces this.
- Single source of truth: terms live in the glossary and decisions in ADRs. Elsewhere, reference them by ID; don't repeat them.
- Never renumber or reuse requirement IDs.
- Never hand-edit the index table in `docs/README.md`; it's generated from front matter.
- Delete resolved open questions once their answer lives in a doc or ADR.

## Token discipline

- Find docs through the index and each doc's `depends`. Read only what the task needs, never all of `docs/`.
- Save doc changes after every interview batch, so work survives `/clear`.
- Use subagents only through `/review` and `/review-batch` (spec-reviewer) and `/decide` (researcher, when external facts are needed). Don't spawn others.
- A hook lints and checks Markdown after every edit and is silent on success. If it reports errors, fix them before moving on.

## Commands

`just check | fix | index | links` in the dev shell (direnv or `nix develop`).
Workflow skills: `/status`, `/interview <topic>`, `/decide <question>`, `/review <doc ID>`, `/review-batch <doc IDs> | all` (parallel reviews, fixed autonomously).
