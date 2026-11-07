---
name: status
description: Report implementation and doc progress (done, in progress, waiting on Nico) and the recommended next step.
disable-model-invocation: true
---

# Status

Run `just trace`, `just trace next | head -n 3`, and `just trace deferred hardware | head -n 1`, grep `impl/deferred.toml` for `blocked:`, and count the entry lines in `impl/veto.md`. Read only `docs/README.md` and `docs/open-questions.md` besides. Report in at most 15 lines:

- **Implementation**: the current milestone and its counts, closed milestones, and what `just trace next` points at.
- **Waiting on Nico**: open questions that block requirements, the number of entries in `impl/veto.md` to review, and how many requirements wait for a laptop session (`hardware`).
- **Docs**: specs not yet accepted, and other open questions.
- One recommended next step as a ready-to-run command, such as `just auto 5`, `/implement next`, or a doc command.
