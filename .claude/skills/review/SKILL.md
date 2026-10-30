---
name: review
description: Independent review of one doc by the spec-reviewer agent, then triage of the findings with the user.
argument-hint: <doc ID or path>
disable-model-invocation: true
---

# Review: $ARGUMENTS

1. Resolve the doc's path from `docs/README.md`. Run `just check` and fix mechanical errors first, so the review isn't spent on them.
2. Spawn the `spec-reviewer` agent with only the doc path. Don't summarize the doc or explain your intent to it; the point is fresh eyes.
3. Present the findings compactly by severity. For each one, propose a fix, or ask the user when it's a judgment call (AskUserQuestion, at most 4 per batch). If you think a finding is wrong, say so and why.
4. Apply the agreed fixes. Set the status to `accepted` only on the user's explicit approval. Accepted docs may depend only on accepted docs, and the checker enforces this.
