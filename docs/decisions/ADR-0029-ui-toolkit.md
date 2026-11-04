---
id: ADR-0029
title: Build an own UI toolkit on taffy and parley for screens, and use egui for tools
status: accepted
summary: Player-facing screens use an own toolkit, with its own widgets, focus navigation, themes, and draw list, built on taffy for layout and parley for text, both pinned and hidden behind its API; the editor and debug overlays use egui; no iced, Slint, or egui for player screens.
depends: [ENG-GOAL, ENG-ARCH, ENG-PLAT, ENG-REN, ADR-0001, ADR-0003]
---

# ADR-0029: Build an own UI toolkit on taffy and parley for screens, and use egui for tools

## Context

ENG-UI needs a toolkit for the player-facing screens: menus, settings, rebinding, save and load, dialogue, inventory, and subtitles. Earlier decisions constrain it:

- Screens are Rust code, and their look comes from a theme, a hot-reloadable data content entry that games and mods change without code (ENG-UI, Boundaries). The look has to suit a game's art direction, not a tools UI.
- Every screen works with a gamepad alone, and with the keyboard alone. Screens read actions from their action sets, not devices (ENG-PLAT, Action sets).
- The toolkit is in layer 2 and doesn't depend on the ECS. It emits its own plain draw list, which a higher layer converts into render's 2D draw list (ENG-ARCH, Crate layering; ENG-REN, Boundaries). Input comes from the platform crate on SDL3 (ADR-0005), not from winit.
- ENG-UI owns text layout. The text stack has to meet the Chinese, Japanese, and Korean check of ENG-ARCH's Kept-possible checklist: a shaping library, line breaking without spaces, fallback chains, a glyph cache of thousands of glyphs, and room for an IME.
- The UI update gets 1.0 ms of main-thread time per frame (ENG-ARCH, Frame budget), and the 2D pass gets 0.3 ms of GPU time (ENG-REN).
- Simplicity ranks first (ENG-GOAL, Quality attributes). Crate versions are pinned and upgraded deliberately (ADR-0001).
- ADR-0001 leaves the tools UI for the editor and debug tools to a follow-up ADR.

Research as of 2026-11-04 (crates.io versions and changelogs):

| Candidate | Version | License | Gamepad and keyboard focus | Text and rendering |
| --- | --- | --- | --- | --- |
| egui | 0.37.0 (2026-10-15) | MIT/Apache | Arrow-key spatial focus; a gamepad must be mapped onto arrow keys | Shapes with harfrust, falls back with fontique; emits tessellated meshes. No nine-slice support found. Its README states 1–2 ms per frame. |
| iced | 0.14.0 (2025-12-07) | MIT | Tab order only; a gamepad pull request is open | cosmic-text; a custom renderer means implementing its `Renderer` trait |
| Slint | 1.18.1 (2026-09-21) | GPLv3, royalty-free with attribution, or paid | None | parley; owns the window and renderer; its wgpu integration API is unstable; screens in `.slint` markup |
| taffy | 0.15.1 (2026-10-25) | MIT | n/a: layout only | Flexbox, grid, and block layout |
| parley | 0.12.0 (2026-10-09) | MIT/Apache | n/a: text only | Shaping, bidi, line breaking, fallback through fontique; a `complex-scripts` feature adds dictionary breaking for CJK. Used by bevy_ui and Slint. No rasterizing. |
| cosmic-text | 0.19.0 (2026-04-22) | MIT/Apache | n/a: text only | Shaping, layout, and an editor buffer; used by iced |

taffy and parley each broke their APIs in their last two minor versions. bevy_ui depends on bevy_ecs and can't be used alone. Other engines: Godot and Unity UI Toolkit use one UI system for editor and game. Unreal's editor uses Slate, and its game UI (UMG) wraps Slate and adds gamepad navigation through CommonUI. In Rust, egui is the common choice for editors and debug tools, for example bevy_editor_pls and Rerun. No shipped game with player-facing egui screens was found. Sources are listed under References.

## Options

### Own toolkit on taffy and parley, egui for tools

The toolkit implements widgets, focus and directional navigation, themes, the glyph atlas, and the draw list. taffy computes layout, parley shapes and breaks text, and glyphs are rasterized with swash or skrifa into an atlas packed with etagere. The editor and debug overlays use egui, whose meshes are converted into render's 2D draw list too.

- Pros: gamepad navigation, themes, nine-slice textures, and the draw list are shaped exactly to ENG-UI. Layout and text, the hardest parts, come from maintained libraries; parley covers the CJK checks. The toolkit holds only what the engine's screens need. The editor gets trees, property grids, and text editing from egui without growing the toolkit.
- Cons: the widgets and navigation are the engine's to write and maintain, an estimated few thousand lines. taffy and parley churn, so they must stay hidden behind the toolkit's own types. Development builds carry a second text stack, egui's, and the editor doesn't look like the game.

### egui for everything

- Pros: the fastest start, and one UI system for screens and tools.
- Cons: gamepad navigation is faked through arrow keys, and stylized looks need custom painting outside its style system. Its own estimate of 1–2 ms per frame exceeds the 1.0 ms budget. Immediate-mode layout makes some layouts, such as centering content of unknown size, take two frames.

### Own toolkit for screens and tools

- Pros: one UI system, as in Godot, and the editor exercises the toolkit every day.
- Cons: editor widgets such as trees, property grids, docking, and multi-line text editing multiply the toolkit's scope before any player screen needs them.

### Own toolkit with an own layout

- Pros: one fewer dependency, and no churn from taffy.
- Cons: the edge cases of flexbox and grid layout are the engine's to get right. Text, the harder half, still needs parley.

iced and Slint were dropped: both own their renderer, neither has gamepad navigation, and Slint describes screens in markup instead of Rust, with a license that doesn't mention games.

## Decision

Player-facing screens use an own toolkit built on taffy for layout and parley for text, with its own widgets, focus navigation, themes, glyph atlas, and draw list. The editor and debug overlays use egui. The deciding reasons are that gamepad navigation and theming have to fit the engine's action sets and theme content exactly, while layout and text shaping are too large to write; and that the editor's widgets are already in egui and the editor is excluded from release builds (ENG-GOAL-017).

## Consequences

- Easier: screens look and navigate as the theme and action sets say, with no third-party widget model in between. Editor panels are quick to build.
- Harder: the engine owns its widgets, focus navigation, and glyph atlas. Text and layout upgrades need care, because parley and taffy change their APIs.
- Required: taffy and parley are pinned and upgraded deliberately (ADR-0001), and none of their types appear in the toolkit's public API, so an upgrade or replacement changes only the toolkit.
- Required: egui is used only by the editor crate and by debug overlays. Its draw output is converted into render's 2D draw list on the same path as the toolkit's (ENG-REN, Boundaries).
- Assumption: egui is compiled only into development builds. A release build that shows a debug overlay draws it with the toolkit or with render's debug drawing.
- ENG-UI specifies the toolkit, text layout, and screens on this basis. The editor spec builds its panels on egui. This resolves ADR-0001's follow-up on the tools UI.

## References

- [egui on crates.io](https://crates.io/crates/egui), [changelog](https://github.com/emilk/egui/blob/main/CHANGELOG.md), [README](https://github.com/emilk/egui/blob/main/README.md), and [focus code](https://github.com/emilk/egui/blob/main/crates/egui/src/memory/mod.rs)
- [iced changelog](https://github.com/iced-rs/iced/blob/master/CHANGELOG.md) and [`Renderer` trait](https://docs.rs/iced_core/latest/iced_core/renderer/trait.Renderer.html)
- [Slint terms](https://slint.dev/terms-and-conditions) and [changelog](https://github.com/slint-ui/slint/blob/master/CHANGELOG.md)
- [parley changelog](https://github.com/linebender/parley/blob/main/CHANGELOG.md) and [taffy changelog](https://github.com/DioxusLabs/taffy/blob/main/CHANGELOG.md)
- [bevy_ui manifest](https://docs.rs/crate/bevy_ui/latest/source/Cargo.toml.orig): depends on bevy_ecs
- [Godot FAQ](https://docs.godotengine.org/en/stable/about/faq.html) and [Unity UI Toolkit](https://docs.unity.com/en-us/engine/6000.0/manual/uitoolkits/uielements)
