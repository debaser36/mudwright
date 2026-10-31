---
id: ADR-0008
title: Write data content in TOML, with a dedicated syntax for dialogue
status: accepted
summary: Every content kind except dialogue is written in TOML; dialogue has a screenplay-like syntax with an engine-owned parser; no RON, YAML, KDL, or custom general format.
depends: [ENG-GOAL, ENG-ARCH, ENG-ASSET, ADR-0001, ADR-0003, ADR-0006]
---

# ADR-0008: Write data content in TOML, with a dedicated syntax for dialogue

## Context

ENG-ARCH assigns the data content text format to the data content spec, and ENG-ASSET's import rules files use it too. The format appears in all content and in every mod, so changing it later means converting everything. The forces:

- Data content is human-readable text that diffs cleanly in git and can be edited by hand or in the editor (ENG-GOAL, Tooling goals).
- Errors name the file and the line and column, for syntax errors and for later checks on a single value (ENG-GOAL-010, ENG-GOAL-031). The parser must therefore give a position for every value, not only on failure.
- Conditions are embedded in content, and their errors must map back to exact positions (ADR-0003).
- The editor rewrites files that were also edited by hand, so it must keep comments and order.
- Invalid content never crashes the engine (ENG-GOAL-032). Panics abort the process (ENG-ARCH), so a parser panic on a bad mod ends the game.
- Modders use the game and a text editor (ENG-GOAL, Mods). Simplicity ranks first (ENG-GOAL).
- Pure Rust is preferred: native code needs a wrapper crate (ADR-0001, ENG-ARCH-012).

Dialogue is the longest hand-written content and reads badly as nested data, which is why tools such as Yarn Spinner and Ink have their own syntax.

Facts below are as of 2026-10-31. Sources:

- TOML: [toml](https://crates.io/crates/toml) 1.1.8 and [toml_edit](https://crates.io/crates/toml_edit) 0.25.17 (2026-10-09), [toml-span](https://github.com/EmbarkStudios/toml-span) 0.7.2, [toml changelog](https://raw.githubusercontent.com/toml-rs/toml/main/crates/toml/CHANGELOG.md), [toml_edit changelog](https://raw.githubusercontent.com/toml-rs/toml/main/crates/toml_edit/CHANGELOG.md), [toml_edit limitations](https://docs.rs/toml_edit/latest/toml_edit/), [issue 535](https://github.com/toml-rs/toml/issues/535), [TOML 1.1](https://toml.io/en/v1.1.0).
- KDL: [kdl-rs changelog](https://raw.githubusercontent.com/kdl-org/kdl-rs/main/CHANGELOG.md), [kdl docs](https://docs.rs/kdl/latest/kdl/), [KDL spec](https://kdl.dev/spec/).
- RON: [ron](https://github.com/ron-rs/ron), [ron2](https://github.com/ron-rs/ron2).
- YAML: [saphyr changelog](https://raw.githubusercontent.com/saphyr-rs/saphyr/master/saphyr/CHANGELOG.md), [marked-yaml](https://docs.rs/marked-yaml/latest/marked_yaml/), [yaml-edit design](https://docs.rs/crate/yaml-edit/0.2.2/source/DESIGN.md), [RUSTSEC-2025-0068](https://rustsec.org/advisories/RUSTSEC-2025-0068).
- JSON variants: [jsonc-parser](https://docs.rs/jsonc-parser/latest/jsonc_parser/), [Cataclysm: DDA JSON](https://docs.cataclysmdda.org/JSON_INFO.html).
- Other engines: [Godot text formats](https://docs.godotengine.org/en/stable/engine_details/file_formats/tscn.html), [Veloren devblog 219](https://veloren.net/blog/devblog-219), [RimWorld troubleshooting](https://rimworldwiki.com/wiki/Modding_Tutorials/Troubleshooting), [Bevy 0.19](https://bevy.org/news/bevy-0-19/).

## Options

### TOML

- Pros: The one format with all three needs in maintained crates: positions for every value, edits that keep comments (`toml_edit`), and `'''` strings whose offsets map exactly to the file. The spec forbids duplicate keys. Widely known, and every text editor highlights it. Pure Rust.
- Cons: Deep nesting gets clumsy, as in `[[quest.step.effect]]`; TOML 1.1 multi-line inline tables help. `toml_edit` can reorder some layouts, such as scattered array-of-tables entries. Several panics on malformed input were fixed in 2026, along with a stack overflow, and no fuzz setup was seen in the repository.

### KDL

- Pros: Reads best for nested content and diffs cleanly. `kdl` keeps comments and order by design.
- Cons: A much smaller ecosystem (about 1.6 million recent downloads against 288 million for `toml`), and its spec has experimental status at the IETF. Multi-line strings dedent, so offsets inside conditions must be recomputed. Whether an entry's span covers the value alone is unverified, and spans go stale after edits. Few modders know it.

### Custom format

- Pros: Conditions become real syntax rather than strings. Exact positions everywhere, and a lexer shared with the dialogue and condition parsers.
- Cons: A third language to specify, fuzz, and teach, plus the lossless tree the editor needs, and no highlighting in text editors. Works against simplicity (rank 1).

RON was dropped because the `ron` crate gives positions only in errors and has no format-preserving editing; `ron2` adds both but is young and little used. YAML was dropped for implicit typing, the unsound or archived state of its older Rust crates, and only early format-preserving editors. JSON has no comments, and JSONC and JSON5 have no usable multi-line strings for conditions.

For dialogue, one format for all kinds, with a dialogue syntax possibly added later, would have avoided a second parser. No existing crate fits: Fountain crates target typesetting, and Yarn Spinner's compiler brings its own expression language, which ADR-0003 rules out.

## Decision

The general format of data content is TOML. Dialogue entries use a dedicated screenplay-like syntax whose parser the engine owns.

The deciding reason for TOML: it is the only option whose crates already provide per-value positions, comment-preserving edits, and exact offsets, so the engine writes no general parser and no lossless tree. Its clumsy deep nesting costs less than a third language or an unproven toolchain.

The deciding reason for the dialogue syntax: dialogue is the content written most by hand, so readability there outweighs the cost of a second parser (authoring productivity, rank 2). Taking that cost now also avoids converting all dialogue later.

## Consequences

- Required: ENG-DATA defines how TOML maps to entries, and how positions become line and column through a byte-offset index.
- Required: condition strings map back to exact positions. `'''` and `'` strings map directly; ENG-DATA defines how strings with escapes do.
- Required: a fuzz test covers the TOML parsing path and the dialogue parser with malformed input, including deep nesting, and runs in CI. A panic or stack overflow in either one ends the process, and mods reach both in release builds.
- Required: the dialogue and quests spec defines the dialogue syntax, in addition to the runtime that ENG-ARCH lists for it. Conditions and effects in it use the same parser as in TOML. Lines have stable IDs for localization.
- Required: the editor spec states what happens to `toml_edit`'s layout limits, and whether the editor rewrites dialogue files. If it does, the dialogue parser needs a lossless tree of its own.
- Easier: import rules files are `import-rules.toml` (ENG-ASSET, Import rules). Modders need only a text editor with common highlighting.
- Harder: the engine owns two parsers, the condition language and the dialogue syntax. Deeply nested kinds, such as quests, are verbose in TOML until an editor panel covers them.
- Harder: conditions are strings to a text editor, so they get no highlighting without a plugin.
