---
name: interview
description: Write or extend a spec, design doc, or vision doc by interviewing the user. The core doc-writing loop.
argument-hint: <topic or doc ID>
disable-model-invocation: true
---

# Interview: $ARGUMENTS

Goal: turn the user's decisions into a doc that follows `docs/conventions.md`.

## 1. Load context (only this)

- `docs/README.md` (index), `docs/conventions.md`, and the matching template in `docs/templates/`.
- The doc itself if it exists. Otherwise choose its path and ID per the conventions; check the index for clashes.
- Docs in its `depends`, plus any doc whose index summary shows it constrains this topic.
- Entries in `docs/open-questions.md` that block this topic (grep for the doc ID).
- Nothing else unless an answer requires it. Grep the glossary instead of reading it whole.

## 2. Frame

In at most 5 lines: what this doc will settle, what it won't, which earlier decisions constrain it, and a proposed section outline. Get the user's confirmation or adjustments. For a new doc, create it from the template now (status `draft`) so the work is saved from the start.

## 3. Interview loop

- Ask questions in batches of at most 4 via AskUserQuestion, foundational questions first.
- Give each question 2–4 concrete options with trade-offs. Put the recommended option first, labeled "(Recommended)". Explain an unfamiliar engine concept in a sentence or two inside the question.
- Ask only what the user should decide: goals, priorities, taste, constraints. Fill in standard engineering detail yourself and mark it `Assumption:` for review.
- After every batch, update the doc right away (design prose and requirements). Put new terms in the glossary. Questions the user defers go to `open-questions.md`. A hard-to-reverse choice between real alternatives goes through the `decide` skill instead of getting buried in prose.
- Flag contradictions with accepted docs or ADRs, and scope creep against the goals, as soon as you see them.

## 4. Finish

When the outline is covered: summarize what was decided, list the remaining assumptions and open questions, and ask whether to set the status to `review`. Suggest `/review <ID>` as the next step. Commit only if asked.
