---
name: implement
description: Implement one work unit of the engine from its specs without asking the user. Picks open requirements, writes tagged tests and code, passes the gate, commits.
argument-hint: next | <spec ID> | <requirement IDs>
disable-model-invocation: true
---

# Implement: $ARGUMENTS

Do one work unit from start to finish, and never ask the user anything: nobody may be watching (`just auto`). What you may decide on your own is in CLAUDE.md, under Implementation authority. End with a result line (step 6).

## 1. Start

- `git status --porcelain` must print nothing. Otherwise stop with `UNIT blocked: working tree not clean`. Never stash, restore, or commit changes that this session didn't make.
- Find the work: `just trace next` for `next`; `just trace <spec ID>` for a spec; given requirement IDs are the unit.
  - `nothing left`: stop with `UNIT nothing left`.
  - `CLOSE M<n>`: run `/milestone-close M<n>` with the Skill tool instead, then stop.

## 2. Pick the unit

- From the open list, take 5–15 requirements that belong together: one design subsection of one spec, one crate, buildable on the code that exists. Start where the list starts, unless those requirements need something not built yet.
- A requirement that needs a crate or capability from a later milestone: defer it now as `later:M<n>`, naming that milestone, and pick others.
- Keep the diff to about 1,000 lines. Split a bigger unit and do the first part.

## 3. Load context, and only this

- `just req <IDs>` for the unit's requirements.
- `just outline <spec>`, then read only the design subsections the unit implements, with Read's offset and limit. For a doc in the spec's `depends`, do the same, and only for sections that a requirement, its Refs, or the design text points to. Grep `docs/glossary.md` for a term; don't read it whole.
- `just api <crate>` for each crate the unit calls. Read source only in the crate you change, and only the files you touch.
- Never read a whole spec, `impl/veto.md`, `target/`, or `Cargo.lock`.

## 4. Build

1. Write the tests first: at least one per requirement, tagged and written as `.claude/rules/rust.md` says. For a part of an Accept that can't run yet, add an entry to `impl/deferred.toml`; a tag plus an entry makes the requirement partial.
2. Write the code until the tests pass. Inner loop: `just test <package>` and `just clippy`; `just build` when the change crosses crates.
3. When a spec has a gap, an ambiguity, or a contradiction, or an Accept can't work as written, act as the authority table says. Spec edits go in the same commit.
4. Leave unrelated problems alone; mention them in one line of the commit body.

## 5. Commit

- `just gate` must pass. The commit hook runs it again and blocks a commit that fails it.
- Add one line to `impl/veto.md` for each spec edit, accepted ADR, new third-party dependency, change to `impl/plan.md`, and MUST requirement deferred for any reason but `later:`.
- `git add` the unit's files and commit with this message format. Include only the trailer lines that apply:

```text
feat(<crate>): <what the unit adds>

Implements: ENG-CORE-001, ENG-CORE-003
Partial: ENG-CORE-004 (windows)
Deferred: ENG-CORE-005 (later:M22)
Spec changes: ENG-CORE-012's Accept names the frame it is measured in
```

## 6. Result

End the final message with at most 5 lines on what was built, decided, and deferred, then exactly one result line:

- `UNIT done: <IDs>`
- `UNIT parked: <IDs> (Q-NNN)`
- `UNIT nothing left`
- `UNIT blocked: <reason>`

## When stuck

You are stuck when the same failure survives three different fixes, or when the unit needs a decision the authority table parks.

1. `git stash push -u -m "impl: <unit summary>"`.
2. Add a question to `docs/open-questions.md`. Context: what failed or what must be decided, and the stash name. Blocks: the requirement IDs. Defer those IDs as `blocked:Q-NNN`, and add `defer` lines to `impl/veto.md` for MUST requirements among them.
3. Commit only those files: `docs: park <IDs> on Q-NNN`. End with `UNIT parked: …`.
