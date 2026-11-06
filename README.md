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
| `just test-devices` | Tests that need a display, GPU, or audio device |
| `just gate` | Everything that must pass before a commit |
| `just trace [next \| milestone M<n> \| <spec ID>]` | Requirement coverage per milestone or spec |
| `just auto [N] [budget] [mode]` | Let Claude implement N work units on its own (see below) |

## Working with Claude Code

| Command | Use it to |
| --- | --- |
| `/status` | See what's done, what's blocked, and what's next |
| `/implement next` | Have Claude implement one work unit: tests, code, gate, commit |
| `/milestone-close M<n>` | Review and tag a finished milestone (`/implement` runs it on its own) |
| `/interview <topic>` | Write or extend a doc through questions and answers |
| `/decide <question>` | Settle a design choice and record it as an ADR |
| `/review <doc ID>` | Get an independent review of a doc, then fix it together |
| `/review-batch <doc IDs> \| all` | Review several docs in parallel; Claude fixes the findings on its own |

**Unattended runs**: `just auto 5` runs `/implement next` five times, each in a fresh headless session (`claude -p`) with a spending cap per run, 10 USD by default. It stops early when a run commits nothing, fails, or leaves changes behind, or when `impl/STOP` exists; create that file to stop after the current run. Each run's result and cost go to `impl/runs/`. Permission mode `auto` needs auto mode on your account; otherwise pass `acceptEdits`, which allows only the commands in `.claude/settings.json`.

Claude commits each finished work unit to `main` on its own and tags each closed milestone `m<n>`. Other changes are committed only when you ask. Hooks lint every doc and format every Rust file Claude edits, and a hook runs `just gate` before every commit Claude makes, blocking it if anything fails.
