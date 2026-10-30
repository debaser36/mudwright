---
id: GAME-VIS
title: Game vision
status: review
summary: Pitch, pillars, audience, platforms, scope, and non-goals of Mudcrown, the first game built on the engine.
depends: []
---

# Game vision

## Purpose

States what the first game is and why it exists, so later game design docs and the engine goals have a fixed anchor. Every design decision for the game should trace back to a pillar here.

## Scope

- In: pitch and tone, the game's role relative to the engine, pillars, camera, combat scope, world size, audience, platforms, project size, modding, non-goals, name.
- Out: mechanics, content, progression, art and audio direction (Phase 2 game design docs); engine capabilities and budgets (engine goals).

## Design

### Pitch

A 3D fantasy role-playing game in the style of Gothic (Piranha Bytes, 2001): an open world the player explores freely, NPCs the player talks to, quests, items, and an inventory. Dialogue is central, not decoration. The tone is gritty low fantasy: rough people and a world that does not care about the player. The large-scale story is serious and dark. Individual characters and conversations are humorous and down-to-earth rather than psychologically deep. Magic is rare but powerful: few can wield it, so it is feared and valuable. All text is in English.

Camera: third person is the focus. A first-person option is not ruled out.

### Role of the first game

The game is an engine testbed: a playable demo that exercises the engine's features. It is released as a free public demo, not sold. Its job is to force real requirements onto the engine and to show that the engine can carry a game of this kind.

### Pillars

Ranked; when pillars conflict, the higher one wins.

1. **Living world**: NPCs follow daily routines, react to the player, and the world runs without the player.
2. **Handcrafted, dense world**: every place, character, and item is authored by hand. No procedural generation, no level scaling.
3. **Dialogue with consequences**: conversations, choices, and faction membership change how the world treats the player.

Design principle, not a pillar: **earned progression**. The player starts weak and the world does not scale to them. Detailed in the Phase 2 progression doc.

### Combat

The demo has melee, ranged, and magic combat, so the world feels dangerous. Weapon classes, enemy types, and spells are Phase 2 design.

### World size

One small region, a village and its surroundings, roughly 0.5–1 km². The whole region is loaded at once, and the player moves anywhere without loading screens. The game does not need world streaming.

### Audience and platforms

- Audience: the public, as a free demo (e.g. on itch.io). The demo therefore needs settings menus, stable behavior on common hardware, and enough onboarding for a stranger to play it.
- Platforms: Linux and Windows. No macOS, consoles, or mobile.

### Project size

- Team: Nico alone, part-time, no deadline.
- Art: starts from free or bought asset packs (e.g. CC0 packs), replaced piece by piece with custom assets over time.
- Scope: large for a solo, part-time project (3D engine, editor, three combat types, public demo). Accepted, since there are no hard deadlines. Phase 3 milestones still deliver a playable slice early and add features in increments.

### Modding

Players can mod the game. This is an explicit goal. What modding covers is open (Q-003).

### Non-goals

- Multiplayer of any kind. This is a single-player game, not only a single-player demo.
- Voice acting. Dialogue is text only.
- More than one language. The demo ships in English, with no translation workflow.
- Procedural generation and level scaling (see the pillars).
- Platforms other than Linux and Windows.

### Name

The game is called **Mudcrown**. The name is dark with a wry edge and may hint at the story. The engine and project have their own name, **Mudwright**, so the engine's identity is not tied to its first game.

Assumption: neither name has been checked against trademarks or existing games yet.

### Implications for the engine

Capabilities the engine goals must cover, phrased so they can be restated game-agnostically:

- Full 3D rendering with a free-moving camera; third person first, first person possible later.
- A seamless region of about 1 km² held fully in memory. Streaming is not required by this game.
- Data-driven content: dialogue trees, quests, and item definitions, authored outside engine code.
- Entities with inventories and per-entity state that persists across play.
- Scheduled NPC behavior (daily routines) and persistent world state that reacts to player choices.
- Content authoring tools. Nico pictures an editor with dedicated views, for example one to create characters (backstory, daily routine, clothing) and one to create clothing and armor (stats, descriptions).
- Nico's direction for the engine goals: the engine generalizes to RPGs, not to every genre. Its focus is narrative and content authoring: writing dialogue, connecting story threads, and defining specific content such as characters and armor. To be specified in the engine goals.
- Mod support (extent in Q-003).
- Builds for Linux and Windows.
- Character animation, hit detection, projectiles, spell effects, and combat AI.
- Import of standard 3D asset formats, so third-party asset packs work. glTF 2.0 is the primary format; others may be added if a need comes up.

## Requirements

None yet. Testable game requirements come from the Phase 2 design docs.

## Open questions

- Q-003: extent of modding support.

## References

None.
