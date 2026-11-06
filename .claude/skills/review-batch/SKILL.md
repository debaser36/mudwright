---
name: review-batch
description: Review several docs in parallel with spec-reviewer agents, unify the findings across docs, and apply the fixes autonomously.
argument-hint: <doc IDs, space-separated> | all
disable-model-invocation: true
---

# Review batch: $ARGUMENTS

Unlike `/review`, this skill triages on its own: it applies the fix it recommends, overrules findings it disagrees with, and reports at the end. It never asks during the run.

## 1. Pick the batches

- Doc IDs given: one batch of those docs. More than 5 are cut into consecutive batches of at most 5.
- `all`: every doc with status `review` in `docs/README.md`. Order them by ENG-ARCH's subsystem spec order table, with docs not in that table (ENG-GOAL and ENG-ARCH first, game docs last) placed by their `depends`. Cut that order into consecutive batches of at most 5, so docs that build on each other share a batch.

State the batches in one line each, then run them one after another. Every batch finishes, with fixes saved, before the next starts.

## 2. Per batch

1. **Check**: run `just check` and fix mechanical errors first.
2. **Review**: spawn one `spec-reviewer` agent per doc, all in a single message so they run in parallel, each given only the doc path, as in `/review`. Wait for every report before editing anything, so no reviewer reads a half-fixed doc.
3. **Unify**: read each reviewed doc in full; grep the glossary and read other docs and ADRs only where a finding needs them. Then merge findings across the batch:
   - Findings that describe the same fact from two docs get one fix, made in the doc that owns the fact: the ADR, or the doc whose Scope covers it, or else the doc the other depends on. The other doc references it by ID instead of restating it.
   - Conflicting suggestions: pick one and note why.
   - A finding that also touches a doc outside the batch: fix that doc too if the change is a reference or wording fix; otherwise list it for the user.
4. **Triage and fix**, per finding:
   - Agree: apply the fix you recommend among the suggested ones, or a better one.
   - Disagree: overrule it, with a one-line reason in the report.
   - A new design choice you had to make: make it. Pick the option that makes the most sense and write it as plain spec text, not as `Assumption:`, per the review-fix rule in `docs/conventions.md` (Style). The only exception is a claim that needs measurements on the running engine to settle; that one stays `Assumption:` and names the confirming test.
   - A change to an accepted ADR, or a choice significant enough to need its own ADR: don't make it. List it for the user as a candidate for `/decide`.
   - Deferred questions go to `docs/open-questions.md`. Delete open questions the fixes resolve.
   - Follow `docs/conventions.md`: never renumber requirement IDs; new requirements take the next free number; keep `Accept:` measurable. Statuses stay unchanged.
5. **Verify**: run `just check` until it passes.

## 3. Report

After the last batch, at most about 15 lines per doc:

- Per doc: each finding as fixed, partly fixed, or overruled, one line each, with the reason for anything not fully fixed.
- Cross-doc fixes: which findings were merged and where the fix landed.
- Decided by you: the design choices you made, one line each, so the user can veto them.
- Needs you: new `Assumption:` lines (engine-measurement claims only), `/decide` candidates, and fixes outside the batch you didn't make.
- The final `just check` result. Commit only if asked.
