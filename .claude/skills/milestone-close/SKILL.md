---
name: milestone-close
description: Close a finished implementation milestone. Runs the full gate and device tests, has the conformance-reviewer check its tests against their requirements, fixes the findings, records a summary, and tags it. /implement calls it when `just trace next` prints CLOSE.
argument-hint: M<n>
---

# Milestone close: $ARGUMENTS

Runs without asking the user, under the authority in CLAUDE.md.

1. **Check**: `just trace milestone $ARGUMENTS` lists no open requirement; otherwise stop with `UNIT blocked: $ARGUMENTS has open requirements`. `just gate` and `just test-devices` pass.
2. **Range**: the commits since the last milestone, `git describe --tags --abbrev=0 --match 'm*' --match impl-start` up to `HEAD`.
3. **Review**: spawn the `conformance-reviewer` agent with only the milestone ID and the commit range. Don't summarize the work for it.
4. **Triage**, finding by finding, as `/review-batch` does: agree, and apply the fix you recommend; or disagree, and overrule it with a one-line reason. Fixes follow the authority table. `just gate` passes; commit as `test(<scope>): conformance fixes for $ARGUMENTS`.
5. **Record**: add a `milestone` line to `impl/veto.md` with the counts from `just trace milestone $ARGUMENTS`, the overruled findings, and the questions parked during the milestone. Commit as `chore: close $ARGUMENTS`.
6. **Tag**: `git tag -a <lowercase milestone ID> -m "<milestone title>: <one-line summary>"`, for example `m1`. End with `UNIT done: closed $ARGUMENTS`.
