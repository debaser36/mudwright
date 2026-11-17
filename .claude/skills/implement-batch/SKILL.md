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

1. Run `tools/auto.sh 1 <budget>` with the Bash tool, `run_in_background: true` and `timeout: 7200000`; the budget is the second argument, 10 when none is given. You are re-invoked when it exits: don't poll, and do nothing else meanwhile.
2. Read its output. The line `auto: run 1/1: $<cost>  <result line> (<commit subject>)` holds the unit's result.
3. Post one line: `Unit i/N: <result line>, <commit subject>, $<cost>`.
4. Stop the batch when any of these holds:
   - the output has a stop line: `impl/STOP exists`, `working tree not clean`, `exited with code`, `left uncommitted changes`, or `made no commit`;
   - the result line is `UNIT nothing left` or `UNIT blocked: …`, or there is no result line;
   - the background run hit its timeout.

   `UNIT parked` commits the parked question, so the batch goes on: the next unit picks other work.

Never fix, stash, commit, or revert what a unit left behind. Report it instead.

## Report

End with a table of the units (result line, commit subject, cost), the total cost, and, if the batch stopped early, the stop reason and the log in `impl/runs/` that shows it.
