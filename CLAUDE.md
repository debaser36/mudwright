# CLAUDE.md

Spec-first project: **Mudwright**, a reusable RPG engine, and **Mudgrave**, the first game built on it (GAME-VIS).
The repository directory still has the old placeholder name `crunchMunch`; Nico renames it outside a session.

## Current phase: engine implementation

The engine is built in Rust (ADR-0001) from its specs, milestone by milestone (`impl/plan.md`). Development runs on an aarch64 server; x86-64 Linux and Windows are checked by GitHub CI at each milestone close, and real hardware (GPU, gamepad, audio) in Nico's occasional laptop sessions. The specs stay in `review` and remain the source of truth: code follows them, and when code exposes a gap, the spec is fixed in the same commit. Mudgrave's code waits until Nico starts it; the test game (`games/testgame`, ENG-GOAL-001) is part of the engine work.

## Working with Nico

- Nico has made games but never built an engine. Explain engine internals briefly when they come up (ECS, render graphs, frame pacing, asset pipelines); skip game-design basics.
- Implementation is autonomous: decide within the authority table below and never wait for Nico. He reviews through `impl/veto.md` and the git history.
- Doc work stays interview-driven: you ask, Nico decides, you write. Ask with AskUserQuestion, at most 4 questions per batch, each with options, trade-offs, and a recommendation listed first and labeled "(Recommended)".
- Push back on scope creep, contradictions, and vague requirements. Never record your own assumptions as decisions: mark them `Assumption:` or file them as open questions. Exceptions: review fixes and implementation decide detail choices themselves and almost never add `Assumption:` (rule in `docs/conventions.md`, Style).
- `/implement` and `/milestone-close` commit to `main` on their own. Commit anything else only when asked. Use conventional commits: `feat(<crate>): …`, `fix(<crate>): …`, `test(<crate>): …`, `docs(engine): …`, `docs(game): …`, `docs(adr): …`, `chore: …`.

## Implementation authority

| Claude… | When | Recorded in |
| --- | --- | --- |
| decides | Anything the specs and ADRs leave open: module layout, internal types and APIs, algorithms, test design, a pure-Rust dependency under a license the Rust rules allow | Code, commit message |
| decides and records | A spec gap, ambiguity, or contradiction, or an Accept that can't work as written: make the smallest fix, written as plain spec text | The spec, in the same commit; a `spec` line in `impl/veto.md` |
| writes and accepts an ADR | A costly-to-reverse choice between real alternatives that stays within the accepted ADRs and ENG-GOAL. Its context says it was decided by Claude during implementation | The ADR; an `adr` line in `impl/veto.md` |
| parks the work and moves on | Changing an accepted ADR, ENG-GOAL's goals, budgets, platforms, or non-goals, or the engine/game boundary. A native-code dependency no ADR covers. Anything that spends money, creates accounts, accepts a license in Nico's name, or publishes, such as a CI runner or cargo-xwin's Microsoft SDK. The one exception: `/milestone-close` pushes `main` and milestone tags to `origin` (a hook allows nothing else) | An open question, plus `blocked:Q-NNN` in `impl/deferred.toml` |

When Nico answers a parked question, record the answer in its doc or ADR, delete the question, and remove its `blocked:` deferrals.

## Map

- `docs/README.md`: index of all docs with status and summary (generated). Start here to find docs.
- `docs/conventions.md`: format rules. Read before creating or restructuring a doc.
- `docs/roadmap.md`, `docs/glossary.md`, `docs/open-questions.md`, `docs/templates/`.
- `docs/engine/` (game-agnostic), `docs/game/`, `docs/decisions/` (ADRs).
- `impl/plan.md` (milestones), `impl/deferred.toml` (requirements not yet fully testable), `impl/veto.md` (choices for Nico to review).
- `crates/` (engine crates), `games/testgame`. Rust rules: `.claude/rules/rust.md`, loaded with Rust files.
- `tools/`: `check_docs.py` (doc checker, index), `spec.py` (spec slices), `trace.py` (coverage), `api.py` (public items of a crate), `quiet.sh`, `auto.sh` (the `just auto` loop, one unit after another or several in parallel worktrees), `land.sh` (lands a parallel unit on main), `devices.sh` (simulated GPU and displays), `ci-wait.sh` (waits for CI), `ci-patches.sh` (keeps the patched crates' builds in CI's cache), `disk-clean.sh` (frees build caches when the disk is over 80% used; `/implement` runs it at the end), `notices.sh` (THIRD-PARTY-NOTICES.txt, checked by the gate; dependency licenses are checked against `deny.toml`), `archcheck/` (the workspace checks of ENG-ARCH and ENG-GOAL, run as tests), `compile-fail/` (the engine crates' compile-fail tests). CI: `.github/workflows/ci.yml` (x86-64 Linux and Windows) and `fuzz.yml` (nightly and per milestone tag).

## Rules that always apply

- Engine docs never reference game docs, and engine crates never depend on game crates. The checkers enforce both.
- Single source of truth: terms live in the glossary and decisions in ADRs. Elsewhere, reference them by ID; don't repeat them.
- Never renumber or reuse requirement IDs.
- Never hand-edit the index table in `docs/README.md`; it's generated from front matter.
- Delete resolved open questions once their answer lives in a doc or ADR.

## Token discipline

- Read specs in slices: `just outline <doc>`, `just section <doc> <heading>`, `just req <IDs>`. Find docs through the index and each doc's `depends`. Never read a whole spec to implement part of it, and never all of `docs/`.
- Get progress from `just trace`, not from reading specs or code. Learn a lower crate through `just api <crate>`, not its source. Never read `target/` or `Cargo.lock`.
- While editing Rust, check with `just typecheck [package]` (seconds), then `just test <package>`; the commit hook's gate runs the full tests (5 minutes or more), so don't run them all before it.
- `just build | typecheck | test | clippy | gate` print nothing on success and at most 60 lines on failure. Rerun with more output only when a failure needs it.
- One work unit per session: `/clear` after `/implement` in interactive use; `just auto` starts a fresh session per unit.
- Use subagents only through `/review` and `/review-batch` (spec-reviewer), `/decide` (researcher, when external facts are needed), and `/milestone-close` (conformance-reviewer). Don't spawn others.
- Hooks lint and check Markdown and rustfmt Rust after every edit, silently on success; a hook runs `just gate` before every `git commit`. If one reports errors, fix them before moving on.
- Save doc changes after every interview batch, so work survives `/clear`.

## Commands

Dev shell (direnv or `nix develop`): docs `just check | fix | index | links`; Rust `just build | typecheck [package] | test [package] | test-devices | devices <cmd> | clippy | fmt | gate | fuzz [seconds] [seed] [targets] | disk-clean`; specs `just outline | section | req | api`; progress `just trace [next | milestone M<n> | <spec ID> | deferred [reason] | check]`; CI `just ci-wait [commit]`; `just auto [N] [budget] [mode] [jobs]`; in a parallel slot `just claim <IDs> | land`.
Skills: `/status`, `/implement [next | <spec ID> | <IDs>]`, `/implement-batch [N] [budget] [jobs]`, `/milestone-close M<n>`, `/interview <topic>`, `/decide <question>`, `/review <doc ID>`, `/review-batch <doc IDs> | all`.
