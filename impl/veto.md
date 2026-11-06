# Veto list

Choices Claude made during implementation that Nico may want to undo. One line per choice, newest last, added in the commit that made the choice. Milestone summaries go here too.

Nico: delete a line once you accept it. To veto one, find its commit with `git blame impl/veto.md` and revert it, or say what to change.

Kinds: `spec` (a spec edit that fills a gap or fixes a requirement), `adr` (an ADR Claude accepted), `dep` (a new third-party dependency), `defer` (a MUST requirement deferred for a reason other than `later:`), `plan` (a change to impl/plan.md), `milestone` (a milestone summary).

## Entries

<!-- Format: - `kind` <ID or file>: <what was chosen, and why, in one sentence> -->
