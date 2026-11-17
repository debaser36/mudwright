---
name: implement-batch
description: Run /implement next five times in a row (or N times), each work unit in its own fresh headless session, and report each unit's result. Stops early like `just auto`.
argument-hint: "[N, default 5] [budget in USD per unit, default 10]"
disable-model-invocation: true
---

# Implement batch: $ARGUMENTS

Run N work units of `/implement next` one after another; N is the first argument, 5 when none is given. Each unit runs in its own fresh headless Claude session through `tools/auto.sh 1`, so CLAUDE.md's one-unit-per-session rule holds and this session never loads a spec or code. Never ask the user anything: nobody may be watching.

## Loop

For each unit i from 1 to N:

1. Start the unit detached, in the dev shell, since `just` and `python3` exist only there. A milestone close can outlast the Bash tool's 2-hour background limit, so the unit must not run under that tool. The budget is the second argument, 10 when none is given:

   ```bash
   rm -f impl/runs/batch.out
   setsid nohup nix develop -c sh -c 'tools/auto.sh 1 <budget>; echo "auto: exit $?"' \
     >impl/runs/batch.out 2>&1 </dev/null &
   ```

2. Wait with the Bash tool, `run_in_background: true` and `timeout: 7200000`: `until grep -q '^auto: exit' impl/runs/batch.out; do sleep 60; done; grep '^auto:' impl/runs/batch.out`. You are re-invoked when it exits: don't poll, and do nothing else meanwhile. If the wait hits its time limit, start the same wait again; the unit keeps running.
3. Read the `auto:` lines. The line `auto: run 1/1: $<cost>  <result line> (<commit subject>)` holds the unit's result.
4. Post one line: `Unit i/N: <result line>, <commit subject>, $<cost>`.
5. Stop the batch when either holds:
   - the output has a stop line: `impl/STOP exists`, `working tree not clean`, `exited with code`, `left uncommitted changes`, or `made no commit`;
   - the result line is `UNIT nothing left` or `UNIT blocked: …`, or there is no result line. Then show the rest of `impl/runs/batch.out` in the report.

   `UNIT parked` commits the parked question, so the batch goes on: the next unit picks other work.

Never fix, stash, commit, or revert what a unit left behind. Report it instead.

## Report

End with a table of the units (result line, commit subject, cost), the total cost, and, if the batch stopped early, the stop reason and the log in `impl/runs/` that shows it.
