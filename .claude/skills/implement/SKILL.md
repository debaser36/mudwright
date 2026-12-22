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
  - `CLOSE M<n>`: run `/milestone-close M<n>` with the Skill tool instead, then stop. In a slot, stop with `UNIT nothing free` instead: the batch runs the close alone.
  - `WAIT M<n>`: stop with `UNIT nothing free`.
- A first line `slot <k> of a parallel batch` means this unit runs in a worktree of its own while units in other slots run beside it (`just auto` with jobs above 1). Steps 2 and 5 then add a claim and a landing.

## 2. Pick the unit

- From the open list, take 5–15 requirements that belong together: one design subsection of one spec, one crate, buildable on the code that exists. Start where the list starts, unless those requirements need something not built yet.
- A requirement that needs a crate or capability from a later milestone: defer it now as `later:M<n>`, naming that milestone, and pick others.
- A requirement whose Accept also needs another open requirement of this milestone: test what runs and defer the rest as `after:<ID>`, naming that requirement; it stays open, so the milestone can't close without it. Pick a requirement listed with `[after:<ID>: …]` together with `<ID>`, or once `<ID>` is covered.
- Keep the diff to about 1,000 lines. Split a bigger unit and do the first part.
- In a slot, `just claim <IDs>` before loading context. If units in other slots hold some of them, pick again without those. `just trace next`'s `Claimed` line lists what other slots are building, which isn't on main yet: pick work that doesn't need it.

## 3. Load context, and only this

- `just req <IDs>` for the unit's requirements.
- `just outline <spec>`, then read only the design subsections the unit implements, with Read's offset and limit. For a doc in the spec's `depends`, do the same, and only for sections that a requirement, its Refs, or the design text points to. Grep `docs/glossary.md` for a term; don't read it whole.
- `just api <crate>` for each crate the unit calls. Read source only in the crate you change, and only the files you touch.
- Never read a whole spec, `impl/veto.md`, `target/`, or `Cargo.lock`.

## 4. Build

1. Write the tests first: at least one per requirement, tagged and written as `.claude/rules/rust.md` says. For a part of an Accept that can't run yet, add an entry to `impl/deferred.toml`; a tag plus an entry makes the requirement partial.
2. Write the code until the tests pass. Inner loop: `just typecheck` after each edit (seconds, all crates), then `just test <package>`.
3. When a spec has a gap, an ambiguity, or a contradiction, or an Accept can't work as written, act as the authority table says. Spec edits go in the same commit.
4. Leave unrelated problems alone; mention them in one line of the commit body.

## 5. Commit

- `just static` must pass, and `just test <package>` for each crate you changed. Don't run `just gate` or the full `just test` yourself: the commit hook runs the gate (5 minutes or more) and blocks a commit that fails it.
- Add one line to `impl/veto.md` for each spec edit, accepted ADR, new third-party dependency, change to `impl/plan.md`, and MUST requirement deferred for any reason but `later:` or `after:`.
- `git add` the unit's files and commit with this message format. Include only the trailer lines that apply:

```text
feat(<crate>): <what the unit adds>

Implements: ENG-CORE-001, ENG-CORE-003
Partial: ENG-CORE-004 (windows)
Deferred: ENG-CORE-005 (later:M22)
Spec changes: ENG-CORE-012's Accept names the frame it is measured in
```

- In a slot, `just land` after the commit: it puts the commit on top of main, runs the gate, and moves main. On a conflict, edit the files to keep both main's work and yours (a question number that main took meanwhile becomes the next free one), `git add` them, and `just land` again. When the gate fails on the combined code, fix it, commit, and `just land` again. If landing still fails after three tries, `just land --abort` and end with `UNIT blocked: can't land: <reason>`.

## 6. Result

Whatever the result, run `just disk-clean` first: when the disk is more than 80% used, it deletes the build caches in `target/`, and runs `cargo clean` if that isn't enough. Name what it did, if anything, in the final message.

End the final message with at most 5 lines on what was built, decided, and deferred, then exactly one result line:

- `UNIT done: <IDs>`
- `UNIT parked: <IDs> (Q-NNN)`
- `UNIT nothing left`
- `UNIT nothing free` (in a slot: other units claimed all open work, or a milestone close is next)
- `UNIT blocked: <reason>`

## When stuck

You are stuck when the same failure survives three different fixes, or when the unit needs a decision the authority table parks.

1. `git stash push -u -m "impl: <unit summary>"`.
2. Add a question to `docs/open-questions.md`. Context: what failed or what must be decided, and the stash name. Blocks: the requirement IDs. Defer those IDs as `blocked:Q-NNN`, and add `defer` lines to `impl/veto.md` for MUST requirements among them.
3. Commit only those files: `docs: park <IDs> on Q-NNN`, and in a slot `just land` it. End with `UNIT parked: …`.
