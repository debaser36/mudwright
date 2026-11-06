# Doc conventions

Rules for writing and changing docs. `tools/check_docs.py` (`just check`) enforces everything marked *(checked)*.

## Doc kinds

| Directory | Contains | ID format | Statuses |
| --- | --- | --- | --- |
| `engine/` | Engine specs, game-agnostic | `ENG-` + 2–5 capital letters, e.g. `ENG-REN` | draft, review, accepted, superseded |
| `game/` | Game design and specs | `GAME-` + 2–5 capital letters, e.g. `GAME-VIS` | draft, review, accepted, superseded |
| `decisions/` | ADRs, file `ADR-NNNN-slug.md` | `ADR-` + 4 digits, e.g. `ADR-0001` | proposed, accepted, rejected, superseded |

Doc IDs are unique *(checked)* and short enough to read: `ENG-ARCH` for architecture, `ENG-REN` for rendering, `GAME-VIS` for the game vision. A spec's ID is also the prefix of its requirement IDs.

**Engine/game boundary** *(checked)*: engine docs never reference game IDs or link into `game/`. If the engine needs something because of the game, phrase it as a game-agnostic capability. Game docs may reference engine docs freely.

## Front matter

Every doc in `engine/`, `game/` and `decisions/` starts with this block *(checked)*. Use only `key: value` and inline lists `[A, B]`:

```yaml
---
id: ENG-REN
title: Rendering
status: draft
summary: One sentence, shown in the index.
depends: [ENG-ARCH, ADR-0002]
---
```

- `depends` lists the docs and ADRs this doc builds on: read them before working on the doc. Use `[]` when there are none. Entries must exist *(checked)*.
- A superseded doc adds `superseded_by: <ID>` *(checked)*.
- The index in `README.md` is generated from front matter. Never edit it by hand; run `just index` (the Claude hook does it automatically).

## Status lifecycle

- **Specs**: `draft` → `review` → `accepted` → `superseded`.
  - `review` means the content is complete and ready for `/review`.
  - `accepted` requires the user's explicit approval. An accepted doc may depend only on accepted docs, except that an accepted ADR may also depend on specs in `review` *(checked)*.
  - Typo and wording fixes to accepted docs are fine. Substantive changes move the doc back to `review`, or go through a new ADR.
- **ADRs**: `proposed` → `accepted` | `rejected`; later possibly `superseded`. Accepted ADRs are not rewritten. To change a decision, write a new ADR and mark the old one superseded.

## Requirements

Requirements live in the `## Requirements` section of a spec, in this exact form *(checked)*:

```markdown
- **ENG-REN-004** (MUST): With vsync enabled, the renderer presents at most one frame per display refresh.
  - Accept: At 60 Hz with vsync on, a 10 s capture shows 600 ± 1 presents.
  - Why: Avoids tearing and wasted GPU work.
  - Refs: ADR-0003
```

- **ID**: `<doc ID>-NNN`, numbered sequentially within the doc *(checked: prefix and uniqueness)*. Never renumber or reuse an ID. To remove a requirement, keep the line and change it to `(RETIRED): <reason>`.
- **Keyword**: MUST is mandatory; SHOULD means expected unless there's a documented reason; MAY is optional.
- **One behavior per requirement**, stated as *what* the system does. *How* it does it belongs in the design section, or in an ADR if it's a real choice.
- **Accept** is required once the doc is in `review` or `accepted` *(checked)*. It must be observable and measurable: numbers, not "fast" or "smooth".
- `Why` and `Refs` are optional.

## Doc structure

New docs start from `templates/spec.md` or `templates/adr.md`. Specs follow the template sections in order: Purpose, Scope, Design, Requirements, Open questions, References. Vision-style docs may have no requirements yet.

## ADRs

Write an ADR when the choice is between real alternatives and is costly to reverse or affects several docs (language, data model, threading model, rendering backend). Smaller choices go in the spec's design section.

During implementation, Claude may write and accept an ADR within the authority that `CLAUDE.md` grants. Such an ADR says in its Context that Claude decided it during implementation, and it gets a line in `impl/veto.md` for Nico to review.

## Open questions

Each entry in `open-questions.md` is a `## Q-NNN: <question>` heading followed by `Context:` and `Blocks:` bullets. Take the "Next free number" and increment it. Delete the entry once the answer lives in a doc or ADR; references to a deleted question are then flagged *(checked)*.

## Glossary

Define each project term once in `glossary.md`: alphabetical, one or two sentences. Specs use the term and do not redefine it.

## Cross-references

- Refer to docs, requirements, ADRs and questions by ID in plain text (`see ENG-REN-004`). Unknown IDs are flagged *(checked)*.
- Use relative Markdown links where navigation helps. Broken links are flagged *(checked)*.
- Never repeat a definition or rationale that already lives elsewhere; reference it.

## Style

- American English, present tense, concise. No filler, no marketing language.
- Prefer tables for comparisons and lists for enumerations.
- Diagrams: Mermaid in fenced `mermaid` code blocks. Keep them small, one idea per diagram.
- Mark unconfirmed details as `Assumption:` so they can be confirmed or rejected in review.
- Review fixes (`/review`, `/review-batch`) add almost no new `Assumption:` lines. A design choice a fix needs is made by the reviewer: pick the option that makes the most sense and write it as plain spec text. Add an `Assumption:` only for a claim that can't be settled without measuring the running engine (for example a frame-time budget or a memory estimate), and name the test that would confirm it.
