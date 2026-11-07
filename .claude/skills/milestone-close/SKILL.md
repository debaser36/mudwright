---
name: milestone-close
description: Close a finished implementation milestone. Runs the full gate and device tests, has the conformance-reviewer check its tests against their requirements, fixes the findings, waits for x86-64 Linux and Windows CI, records a summary, and tags it. /implement calls it when `just trace next` prints CLOSE.
argument-hint: M<n>
---

# Milestone close: $ARGUMENTS

Runs without asking the user, under the authority in CLAUDE.md. `<tag>` below is the milestone ID in lowercase, for example `m1`.

1. **Check**: `just trace milestone $ARGUMENTS` lists no open requirement; otherwise stop with `UNIT blocked: $ARGUMENTS has open requirements`. `just gate` and `just test-devices` pass.
2. **Range**: the commits since the last milestone, `git describe --tags --abbrev=0 --match 'm*' --match impl-start` up to `HEAD`.
3. **Review**: spawn the `conformance-reviewer` agent with only the milestone ID and the commit range. Don't summarize the work for it.
4. **Triage**, finding by finding, as `/review-batch` does: agree, and apply the fix you recommend; or disagree, and overrule it with a one-line reason. Fixes follow the authority table. `just gate` passes; commit as `test(<scope>): conformance fixes for $ARGUMENTS`.
5. **CI**, only if `git remote get-url origin` succeeds; otherwise note "CI not run: no remote" in step 6.
   1. `git push origin main`, then run `just ci-wait` in the background and wait for its result. Local runs are aarch64; CI is the only x86-64 and Windows check.
   2. On a failure, fix it as `/implement` would, commit as `fix(<scope>): <what> on <x86-64 Linux | Windows>`, push, and wait again.
   3. If the same failure survives three fixes, park it as `/implement`'s "When stuck" does, push the parking commit, and go on with step 6; the failure goes into the milestone line.
   4. `ci-wait` exiting with code 2 (no result in time) counts as "CI not finished", noted in step 6, not as a failure.
6. **Record**: add a `milestone` line to `impl/veto.md` with the counts from `just trace milestone $ARGUMENTS`, the CI result, the overruled findings, and the questions parked during the milestone. Commit as `chore: close $ARGUMENTS [skip ci]`; that commit changes only `impl/veto.md`.
7. **Tag**: `git tag -a <tag> -m "<milestone title>: <one-line summary>"`. With a remote, `git push origin main`, then `git push origin <tag>`. End with `UNIT done: closed $ARGUMENTS`.
