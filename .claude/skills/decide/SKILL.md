---
name: decide
description: Turn a significant, hard-to-reverse design choice into an ADR. Present options with trade-offs, the user picks, record the decision. Use when such a choice comes up during doc work.
argument-hint: <decision question>
---

# Decide: $ARGUMENTS

1. **Context**: use `docs/README.md` to find the docs and ADRs that constrain this choice. Read only those, plus the ADR section of `docs/conventions.md` and `docs/templates/adr.md`.
2. **Facts**: if the options hinge on external facts you're unsure of (library maturity, platform support, how existing engines do it), delegate to the `researcher` agent. Give it a precise question and say what the answer will be used for. Otherwise skip research.
3. **Present**: 2–4 options, each with pros, cons, and what it implies for other docs. Recommend one and give the deciding reason. Ask via AskUserQuestion with the recommendation first.
4. **Record**: write `docs/decisions/ADR-NNNN-<slug>.md` from the template, using the next free number from the index. Status is `accepted` if the user decided, `proposed` if they want to think it over. Put research sources in the ADR's context. Update the docs that were waiting on this decision (reference the ADR, delete resolved open questions).
