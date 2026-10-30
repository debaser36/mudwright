---
id: GAME-VIS
title: Game vision
status: review
summary: Pitch, pillars, audience, platforms, scope, and non-goals of Mudcrown, the first game built on the engine.
depends: []
---

# Game vision

## Purpose

States what the first game is and why it exists, so later game design docs and the engine goals have a fixed anchor. Every design decision for the game should trace back to a pillar or a goal stated here.

## Scope

- In: pitch and tone, the game's role relative to the engine, the demo, pillars, camera, controls, saves, combat scope, world size, audience, platforms, project size, modding, non-goals, name, implications for the engine.
- Out: mechanics, content, progression, art and audio direction (Phase 2 game design docs); detailed engine capabilities and budgets (engine goals). Phases are defined in the [roadmap](../roadmap.md).

## Design

### Pitch

A 3D fantasy role-playing game in the style of Gothic (Piranha Bytes, 2001): an open world the player explores freely, NPCs the player talks to, quests, items, and an inventory. Dialogue is central, not decoration. The tone is gritty low fantasy: rough people and a world that does not care about the player. The large-scale story is serious and dark. Individual characters and conversations are humorous and down-to-earth rather than psychologically deep. Magic is rare but powerful: few can wield it, so it is feared and valuable.

Camera: the demo is third person only. First person may come in the full game.

Controls: keyboard and mouse, and gamepad.

Saves: the player can save anywhere outside combat and dialogue, with quicksave and autosave. Saves are files.

### Role of the first game

Mudcrown is the engine testbed. Its job is to force real requirements onto the engine and to show that the engine can carry a game of this kind.

The first deliverable is the demo: the opening part of Mudcrown, released free to the public, not sold. The full game continues past the demo; its scope and release model are open (Q-006). Pillars, tone, and non-goals apply to the whole game. World size, combat, and audience below describe the demo.

### Pillars

Ranked, highest first.

1. **Dialogue with consequences**: conversations, choices, and faction membership change how the world treats the player.
2. **Living world**: NPCs follow daily routines on an in-game clock with a day–night cycle, react to the player, and the world appears to run without the player.
3. **Handcrafted, dense world**: every place, character, and item is designed and placed by hand. No procedural generation, no level scaling. Density targets are Phase 2 design.

The living world is plausible on return rather than fully simulated. NPCs near the player get full simulation; the radius is a game setting, and the number of NPCs that get it is capped by the engine's NPC budget (ENG-GOAL). The observable rule: an NPC the player meets at in-game time T is at the place and doing the activity its routine specifies for T.

Example conflict: an NPC's routine says to leave while the player is talking to them. Dialogue wins: the NPC stays until the conversation ends, then resumes the routine.

Design principle, not a pillar: **earned progression**. The player starts weak and the world does not scale to them. Detailed in a Phase 2 game design doc.

### Combat

The demo has melee, ranged, and magic combat, so the world feels dangerous. All three are built together, trading a later first combat slice for exercising shared systems such as hit detection and combat AI early. All three are fixed for the demo: if scope must shrink, it shrinks elsewhere or the timeline grows. Weapon classes, enemy types, and spells are Phase 2 design.

### World size

The demo takes place in one region, a village and its surroundings, of 0.5–1 km². Loading screens appear only at startup, when starting a new game, and when loading a save. Interiors and dungeons are part of the region and are entered without a loading screen. Natural barriers such as mountains and water bound the region. The demo does not need world streaming; whether the full game does depends on Q-006.

### Audience and platforms

- Audience: the public, through the free demo (e.g. on itch.io). The demo therefore needs settings menus, stable behavior on a defined minimum hardware baseline, and enough onboarding for a stranger to play it. The baseline and frame-rate target are set in the engine goals (ENG-GOAL); what onboarding covers is Phase 2 design.
- Platforms: Linux and Windows only. No macOS, consoles, or mobile.
- Languages and voice: the demo is English only and text only. The full game adds voice-over and further languages; which languages, and how much dialogue is voiced, are open along with its scope (Q-006).

### Project size

- Team: Nico alone, part-time, no deadline.
- Art: starts from free or bought asset packs (e.g. CC0 packs), so behavior can be tested early. The final game replaces all of them with custom assets. This intent may be revisited. Whether pack licenses allow redistribution in the demo and in mods is open (Q-005).
- Scope: large for a solo, part-time project (3D engine, editor, three combat types, a public demo, and a full game beyond it). Accepted, since there are no hard deadlines. The Phase 3 milestones add features in increments, starting from a playable vertical slice.

### Modding

Players can mod the game. This is an explicit goal. The demo already supports at least replacing data and assets; what modding covers beyond that is open (Q-003).

### Non-goals

- Multiplayer of any kind. This is a single-player game, not only a single-player demo.
- Procedural generation and level scaling (see the pillars).
- Platforms other than those listed under Audience and platforms.

### Name

The game is called **Mudcrown**. The name is dark with a wry edge and may hint at the story. The engine and project have their own name, **Mudwright**, so the engine's identity is not tied to its first game.

Assumption: neither name has been checked against trademarks or existing games yet.

### Implications for the engine

Direction for the engine goals: the engine generalizes to RPGs, not to every genre. Its focus is narrative and content authoring: writing dialogue, connecting story threads, and defining specific content such as characters and armor.

Capabilities the engine goals must cover, phrased so they can be restated game-agnostically. Details live in the sections referenced.

- Full 3D rendering with a free-moving camera. Third person is required; first person MAY be added later, so the engine should not rule it out (Pitch).
- A seamless region of up to 1 km², including interiors, without loading screens during play (World size). Streaming is not required for the demo.
- Collision and character movement.
- Data-driven content: dialogue trees, quests, and item definitions, authored outside engine code.
- Entities with inventories and per-entity state.
- Saving and loading the full world state at almost any moment, including quicksave and autosave (Pitch).
- Input from keyboard and mouse, and from gamepads.
- An in-game clock with a day–night cycle, scheduled NPC behavior, and a plausible-on-return simulation model (Pillars).
- Persistent world state that reacts to player choices.
- In-game UI: menus, a settings mechanism, and dialogue and inventory screens.
- Audio: sound effects and music.
- Localization and voice-over: needed by the full game, not by the demo (Audience and platforms).
- Character animation, hit detection, projectiles, spell effects, and combat AI.
- Content authoring tools, envisioned as an editor with dedicated views, for example one to create characters (backstory, daily routine, clothing) and one to create clothing and armor (stats, descriptions).
- Mod support, at least data and asset replacement (Modding).
- Builds for Linux and Windows.
- Import of standard 3D asset formats, so third-party asset packs work. glTF 2.0 is the primary format; others may be added if a need comes up.

## Requirements

None yet. Testable game requirements come from the Phase 2 design docs.

## Open questions

- Q-003: extent of modding support.
- Q-005: asset-pack licenses and redistribution.
- Q-006: scope of Mudcrown beyond the demo.

## References

None.
