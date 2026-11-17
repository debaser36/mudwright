---
name: implement-batch
description: Run /implement next five times (or N times), each work unit in its own fresh headless session, one after another or several at once in parallel worktrees, and report each unit's result. Stops early like `just auto`.
argument-hint: "[N, default 5] [budget in USD per unit, default 10] [jobs at once, default 1]"
disable-model-invocation: true
---

# Implement batch: $ARGUMENTS

Run N work units of `/implement next` through `tools/auto.sh`; N is the first argument, 5 when none is given. Each unit runs in its own fresh headless Claude session, so CLAUDE.md's one-unit-per-session rule holds and this session never loads a spec or code. The third argument, jobs (1 when none is given), is how many units run at once: above 1, each runs in a slot, a worktree of its own, claims its requirements so the others pick different ones, and lands its commits on main itself (`tools/auto.sh` and `tools/land.sh` explain how). Never ask the user anything: nobody may be watching.

## Run

1. Start the batch detached, in the dev shell, since `just` and `python3` exist only there. A batch outlasts the Bash tool's 2-hour background limit, so it must not run under that tool. The budget is the second argument, 10 when none is given:

   ```bash
   rm -f impl/runs/batch.out
   setsid nohup nix develop -c sh -c 'tools/auto.sh <N> <budget> auto <jobs>; echo "auto: exit $?"' \
     >impl/runs/batch.out 2>&1 </dev/null &
   ```

2. Wait for the next finished unit with the Bash tool, `run_in_background: true` and `timeout: 7200000`, where `<seen>` is how many `auto: run` lines you have reported, 0 at first: `until [ "$(grep -c '^auto: run' impl/runs/batch.out)" -gt <seen> ] || grep -q '^auto: exit' impl/runs/batch.out; do sleep 60; done; grep '^auto:' impl/runs/batch.out`. You are re-invoked when it exits: don't poll, and do nothing else meanwhile. If the wait hits its time limit, start the same wait again; the batch keeps running.
3. For each new line `auto: run <i>/<N>: $<cost>  <result line> (<commit subject>)`, where a unit in a slot has `(slot <k>)` after `<i>/<N>`, post one line: `Unit i/N: <result line>, <commit subject>, $<cost>`. Units in slots finish out of order.
4. Repeat from step 2 until the output has `auto: exit`.

`tools/auto.sh` stops the batch on its own, with an `auto:` line that says why: `impl/STOP exists`, `working tree not clean`, `nothing left`, `exited with code`, `left uncommitted changes`, `aren't on main`, `made no commit`, or `failed`. With jobs above 1, it then starts no new unit and lets the running ones finish. A batch goes on after `UNIT parked`, which commits the parked question, and after `UNIT nothing free`, where every open requirement was claimed by a unit in another slot.

Never fix, stash, commit, land, or revert what a unit left behind, in this checkout or in a slot. Report it instead.

## Report

End with a table of the units (result line, commit subject, cost), the total cost, and, if the batch stopped early, the stop reason, the log in `impl/runs/` that shows it, and the rest of `impl/runs/batch.out`.
