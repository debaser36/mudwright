# crunchMunch (working title)

A reusable game engine, and a first game built on it. The project is spec-first: docs and specs come before code. Right now the repository contains docs only.

Docs start at [docs/README.md](docs/README.md).

## Setup

Requires Nix with flakes enabled. With nix-direnv, run `direnv allow` once; otherwise enter the shell with `nix develop`.

| Command | What it does |
| --- | --- |
| `just check` | Markdown lint, spellcheck and doc consistency checks (offline) |
| `just fix` | Auto-fix lint issues and regenerate the doc index |
| `just index` | Regenerate the index in `docs/README.md` |
| `just links` | Check external links (needs network) |

## Working with Claude Code

| Command | Use it to |
| --- | --- |
| `/status` | See what's done, what's blocked, and what's next |
| `/interview <topic>` | Write or extend a doc through questions and answers |
| `/decide <question>` | Settle a design choice and record it as an ADR |
| `/review <doc ID>` | Get an independent review of a doc, then fix it together |

Docs are saved after every interview round, so it's safe to `/clear` between topics. A hook lints every doc Claude edits and reports only errors. Claude commits only when asked.
