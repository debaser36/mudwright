---
id: ADR-0003
title: Express content logic as declarative data with an engine-owned condition language
status: accepted
summary: Logic inside data content uses declarative data, a small typed condition language owned by the engine, and a closed but extensible set of effect types; no embedded scripting language.
depends: [ENG-GOAL, ADR-0001, ADR-0002]
---

# ADR-0003: Express content logic as declarative data with an engine-owned condition language

## Context

ENG-GOAL puts logic inside data content: dialogue conditions, quest steps, and the rules in daily routines. ADR-0001 leaves open whether that logic uses an embedded scripting language. The forces:

- Simplicity ranks first (ENG-GOAL): everything, content logic included, is debuggable by one part-time developer after weeks away.
- Content logic hot-reloads within 2 s (ENG-GOAL-008).
- Invalid content fails at cook time and load time with the file, line and column, entry, and mod (ENG-GOAL-010, ENG-GOAL-031), and never crashes or hangs the engine (ENG-GOAL-032).
- Saves capture the full world state (ENG-GOAL).
- Mod scripting is a non-goal, but content formats leave room to add it later (ENG-GOAL).
- Only the main thread changes the world, inside fixed simulation ticks (ENG-ARCH, draft).

Typical logic: "the player has item X and quest Y is at step 3", "give an item, set a variable, start a quest", "at 8:00 go to the smithy unless it is raining".

Facts below are as of 2026-10-30. Sources:

- Established condition and effect systems: [Creation Kit condition functions](https://ck.uesp.net/wiki/Condition_Functions), [Yarn Spinner logic and variables](https://docs.yarnspinner.dev/3.1/write-yarn-scripts/scripting-fundamentals/logic-and-variables), [articy scripting](https://www.articy.com/help/Scripting_in_articy.html), [Ink](https://github.com/inkle/ink/blob/master/Documentation/WritingWithInk.md).
- How small languages grow: [Adding languages to game engines](https://www.gamedeveloper.com/programming/adding-languages-to-game-engines) (1997), [Wesnoth WML to Lua proposal](https://wiki.wesnoth.org/SoC2011_Student_Page_Epyon) (2011), [The Configuration Complexity Clock](https://gwern.net/doc/www/mikehadlow.blogspot.com/9f8cf24f7d2f4a1723bb65c140e0e360adc35ae9.html) (2012), [The Rule of Least Power](https://www.w3.org/2001/tag/doc/leastPower-2006-2-13.html).
- Lua: [mlua](https://github.com/mlua-rs/mlua), [mlua `Lua` API](https://docs.rs/mlua/latest/mlua/struct.Lua.html), [Luau sandbox](https://luau.org/sandbox), [luau-analyze wrapper](https://docs.rs/crate/luau-analyze/latest/source/README.md), [mlua-eris](https://docs.rs/crate/mlua-eris/0.1.0/source/README.md).
- Rhai: [crates.io](https://crates.io/crates/rhai), [Engine limits](https://docs.rs/rhai/latest/rhai/struct.Engine.html), [strict variables](https://rhai.rs/book/engine/strict-var.html), [Position](https://docs.rs/rhai/latest/rhai/struct.Position.html), [benchmarks](https://rhai.rs/book/about/benchmarks.html).
- Others: [wasmtime](https://docs.rs/wasmtime/latest/wasmtime/struct.Config.html), [starlark-rust](https://github.com/facebook/starlark-rust), [Koto](https://github.com/koto-lang/koto/blob/main/CHANGELOG.md), [Roto](https://codeberg.org/NLnetLabs/roto), [evalexpr](https://github.com/ISibboI/evalexpr).
- Parser tooling: [chumsky](https://crates.io/crates/chumsky), [winnow](https://crates.io/crates/winnow), [logos](https://crates.io/crates/logos), [ariadne](https://crates.io/crates/ariadne).

## Options

### Declarative data with an engine-owned condition language

Content is data. Conditions are written in a small typed expression language whose parser and checker the engine owns. Effects come from a closed set of types.

- Pros: Every name and type can be checked at cook time, with exact positions. With no general loops and no user functions, termination and bounded memory hold by construction, with no run-time limits needed. Pure Rust. The same shape as established tools: Creation Kit conditions, Yarn Spinner, and articy's expression language, which also keeps read-only conditions apart from effects. Mod scripting can be added later as one more condition or effect variant on the same host functions.
- Cons: The parser and checker are engine code to write and maintain. Small expression languages tend to grow into accidental programming languages (Jedi Knight's INF format, Wesnoth's WML), so the language needs written limits. Errors inside conditions embedded in a data file need their positions mapped back to the file.

### Rhai for conditions, with the same effect set

- Pros: Pure Rust (1.27.0, October 2026). No parser to write. Can be locked down to expressions, has built-in operation and size limits, and reports line and column. The natural candidate for mod scripting later.
- Cons: Dynamically typed. Undefined variables are caught at compile time, but unknown functions and type errors appear only at run time, unless the engine walks Rhai's AST through an unstable feature. That falls short of catching errors at cook time. Another external dependency.

### Embedded Lua or Luau through mlua

- Pros: The most expressive option, and mod scripting would come almost free. Widely known.
- Cons: Needs a C compiler, or a C++ compiler for Luau. Errors carry line numbers but no columns. Luau's type checker is not reachable from Rust in a usable form, so there is no cook-time checking. Closures and coroutines can't be saved, so scripts would have to stay stateless by discipline. mlua's README warns of a large amount of `unsafe` code. Two languages to debug.

WebAssembly (wasmtime) has the strongest sandbox, but a guest toolchain puts hot reload outside the 2 s budget, so it fits mod code at most. Starlark, Koto, Rune, and Roto were dropped early: they are pre-1.0, have unverified or missing resource limits, or break often.

## Decision

Logic inside content is declarative data with an engine-owned, typed condition language and a closed set of effect types. No embedded scripting language is used.

The deciding reason: it is the only option that catches every content-logic error at cook time with exact positions and guarantees termination by construction. Those two properties serve authoring productivity (rank 2) and robustness (rank 3) directly, and the language stays small enough for simplicity (rank 1).

The language has these limits. They are non-goals, and widening one needs a new ADR:

- **Conditions never mutate.** Conditions only read state. Only effects change it.
- **No user-defined functions.** Conditions call only query functions registered by the engine or the game. Reuse happens through named conditions, defined as content entries.
- **Bounded iteration only.** No general loops. Built-in quantifiers (such as `any`, `all`, `count`) run over finite collections.
- **World state only.** Content logic holds no hidden state. Anything persistent is a world-state variable, including variables a content entry declares for itself, which live under that entry's namespace. Saves therefore capture all of it.

Game crates extend the language only by registering query functions and effect types, never by changing its syntax.

## Consequences

- Required: a condition-language spec defines the syntax, types, operators, quantifiers, the query-function and effect registries, and how error positions inside data files are reported. It sits with the content spec in the subsystem spec order of ENG-ARCH.
- Required: effects are commands applied on the main thread at a defined point in the tick (ENG-ARCH threading).
- Easier: cook-time validation of all content logic (ENG-GOAL-010) and hot reload of conditions without run-time state to migrate.
- Easier: mod scripting stays possible. A script language would bind to the same registered query functions and effect types, and appear as one more condition or effect variant.
- Harder: the engine owns a parser and type checker. Logic that doesn't fit conditions and effects has to become a new query function or effect type in game or engine code, which needs a rebuild.
