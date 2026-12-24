# Mudwright

A reusable RPG engine, and Mudgrave, the first game built on it. The project is spec-first: the engine specs are written, and the engine is now built from them in Rust, milestone by milestone.

Docs start at [docs/README.md](docs/README.md). Implementation progress lives in [impl/](impl/): the milestone [plan](impl/plan.md), the requirements that can't be fully tested yet ([deferred.toml](impl/deferred.toml)), and the choices Claude made that you may want to undo ([veto list](impl/veto.md)).

## Setup

Requires Nix with flakes enabled. With nix-direnv, run `direnv allow` once; otherwise enter the shell with `nix develop`. The shell provides the pinned Rust toolchain (`rust-toolchain.toml`) and every tool below.

| Command | What it does |
| --- | --- |
| `just check` | Markdown lint, spellcheck and doc consistency checks (offline) |
| `just fix` | Auto-fix lint issues and regenerate the doc index |
| `just index` | Regenerate the index in `docs/README.md` |
| `just links` | Check external links (needs network) |
| `just build`, `just test [package]`, `just clippy` | Build, test, lint; quiet on success |
| `just typecheck [package]` | Type-check without building, in seconds after an edit |
| `just test-devices` | Tests that need a display, GPU, or audio device, on a simulated GPU (Mesa's lavapipe) and virtual X11 and Wayland displays; `DEVICES=host` uses the real ones |
| `just devices <cmd>` | Run any command on the simulated GPU and displays, e.g. `just devices vkcube --c 30` |
| `just gate` | Everything that must pass before a commit |
| `just trace [next \| milestone M<n> \| <spec ID> \| deferred [reason]]` | Requirement coverage per milestone or spec, or what is deferred and why |
| `just ci-wait [commit]` | Wait for GitHub CI on a commit and show failed steps |
| `just auto [N] [budget] [mode] [jobs]` | Let Claude implement N work units on its own, `jobs` of them at once (see below) |

## Where things run

Day-to-day development runs on an aarch64 server, with no real GPU. The engine targets x86-64, so:

- **CI** (`.github/workflows/ci.yml`) checks x86-64: the gate and device tests on Linux, and a native build with the tests on Windows. Its jobs run side by side: the gate without its tests (`just static`), the tests and the device tests in two slices each (`TEST_SLICE=1/2 just test`), and on Windows the tests in two slices and the compile-fail tests. The Windows jobs decide how long a run takes; their log lists the slowest build units. Each run offers its Windows build of the test game for download, for laptop sessions: `gh run download -n testgame-windows`, or from the run's page on GitHub. CI runs when `main` is pushed. `/milestone-close` pushes once per milestone and waits for the result.
- **Fuzzing** (`.github/workflows/fuzz.yml`) runs the content parsers for an hour each every night, and the mod archive, message, and asset cook targets for 10 minutes each when a milestone tag is pushed. A failed run keeps the input as a download and names its seed; `just fuzz <seconds> <seed> <targets>` runs the same inputs here. GitHub turns the nightly run off after 60 days without activity in the repository.
- **Laptop sessions** cover real hardware. `just trace deferred hardware` lists the requirements waiting for one. On Linux, run `DEVICES=host just test-devices`.
- **The reference machine** (ENG-GOAL) covers the performance budgets, listed by `just trace deferred ref-machine`.

To turn CI on:

1. Create a GitHub repository and add it as `origin`. With an SSH URL (`git@github.com:…`), git pushes with the server's SSH key.
2. Create a fine-grained personal access token for that repository only, with Actions read and Metadata read. With an HTTPS remote instead, it also needs Contents read and write.
3. In the dev shell on the server, run `gh auth login --with-token` with that token. With an HTTPS remote, also run `gh auth setup-git`.

The repository is `git@github.com:debaser36/mudwright.git`, with an SSH remote.

Claude may push only `main` and milestone tags (`m<n>`); a hook blocks every other push.

## Working with Claude Code

| Command | Use it to |
| --- | --- |
| `/status` | See what's done, what's blocked, and what's next |
| `/implement next` | Have Claude implement one work unit: tests, code, gate, commit |
| `/implement-batch [N] [budget] [jobs]` | Run `/implement next` five times (or N), each unit in a fresh session, `jobs` of them at once, like `just auto` |
| `/milestone-close M<n>` | Review and tag a finished milestone (`/implement` runs it on its own) |
| `/interview <topic>` | Write or extend a doc through questions and answers |
| `/decide <question>` | Settle a design choice and record it as an ADR |
| `/review <doc ID>` | Get an independent review of a doc, then fix it together |
| `/review-batch <doc IDs> \| all` | Review several docs in parallel; Claude fixes the findings on its own |

**Unattended runs**: `just auto 5` runs `/implement next` five times, each in a fresh headless session (`claude -p`) with a spending cap per run, 10 USD by default. It stops early when a run commits nothing, fails, or leaves changes behind, or when `impl/STOP` exists; create that file to stop after the current run. Each run's result and cost go to `impl/runs/`. Permission mode `auto` needs auto mode on your account; otherwise pass `acceptEdits`, which allows only the commands in `.claude/settings.json`.

**Parallel runs**: `just auto 6 10 auto 3` (or `/implement-batch 6 10 3`) runs up to three units at once. Each runs in a slot: a git worktree in `../mudwright-slots/<k>` on branch `slot/<k>`, kept between batches with its own `target/` (the first use copies the main checkout's compiled dependencies, about 6 GB a slot). A unit claims its requirements with `just claim`, so the others pick different ones, and when it's done, `just land` puts its commits on top of `main`, runs the gate on the result, and moves `main` in this checkout, one unit at a time. A unit resolves its own conflicts; one that can't is left on its branch, and the batch stops. A milestone close waits until no unit runs. Leave this checkout alone while a parallel batch runs: a landing needs it clean.

Claude commits each finished work unit to `main` on its own and tags each closed milestone `m<n>`. Other changes are committed only when you ask. Hooks lint every doc and format every Rust file Claude edits, and a hook runs `just gate` before every commit Claude makes, blocking it if anything fails.

## License

Mudwright is source-available under the Business Source License 1.1, free for games up to US$1M lifetime gross revenue; see [LICENSING.md](LICENSING.md) and [LICENSE](LICENSE).
