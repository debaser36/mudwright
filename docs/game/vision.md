---
id: GAME-VIS
title: Game vision
status: review
summary: Pitch, pillars, audience, platforms, scope, and non-goals of Mudgrave, the first game built on the engine.
depends: [ENG-GOAL, ENG-LOC, ENG-MOD]
---

# Game vision

## Purpose

States what the first game is and why it exists, so later game design docs have a fixed anchor. Every design decision for the game should trace back to a pillar or a goal stated here.

## Scope

- In: pitch and tone, the game's role relative to the engine, the demo and its definition of done, pillars, camera, controls, saves, combat scope, world size, audience, platforms, project size, modding, non-goals, name, what the game adds on top of the engine.
- Out: mechanics, content, progression, art and audio direction (Phase 2 game design docs); engine capabilities and budgets (ENG-GOAL). Phases are defined in the [roadmap](../roadmap.md).

Unless a section says it describes the demo, it applies to the whole game.

## Design

### Pitch

A 3D fantasy role-playing game in the style of Gothic (Piranha Bytes, 2001): an open world the player explores freely, NPCs the player talks to, quests, items, and an inventory. Dialogue is central, not decoration. The tone is gritty low fantasy: rough people and a world that does not care about the player. The large-scale story is serious and dark. Individual characters and conversations are humorous and down-to-earth rather than psychologically deep. Magic is rare but powerful: few can wield it, so it is feared and valuable.

Traits borrowed from Gothic:

- A hard start without level scaling: early enemies can kill the player, who gets stronger by learning, not because the world gets weaker.
- Faction choice: joining one faction closes others and changes how the world treats the player.
- Teachers: skills are learned from NPC teachers, not picked from a free skill tree.

Not borrowed: Gothic's control scheme.

Camera: the demo is third person only. First person may come in the full game.

Controls: keyboard and mouse, and gamepad. Assumption: everything, including menus, dialogue, and inventory, is playable with a gamepad alone; rebinding is Phase 2 design.

Saves: the player can save anywhere outside combat and dialogue, with quicksave and autosave. This is a game rule on top of the engine's ability to save at almost any moment. A refused save tells the player why. What counts as combat, and when autosave fires, are Phase 2 design.

Death: the player sees a death screen and then loads a save. There is no respawn.

### Role of the first game

Mudgrave is the engine testbed. Its job is to force real requirements onto the engine and to show that the engine can carry a game of this kind.

The first deliverable is the demo: the opening part of Mudgrave, released free to the public, not sold. The full game continues past the demo and is sold. Demo saves don't carry over into it, so the full game can rework the opening freely; saves still survive updates of the demo itself (ENG-SAVE). Its world and languages are under World size and Audience and platforms. World size, combat, and audience below describe the demo.

### Demo definition of done

The demo is done when each of these is settled and met. The end point and the art state are open (Q-013).

- End point: where in the story the demo stops.
- Target playtime for a first playthrough: 2 to 4 hours.
- Art state at release: which placeholder pack assets may remain, within the asset-license rule (see Project size).
- Name cleared for public release: done (see Name).
- GAME-VIS-001 and GAME-VIS-002 are met.

### Pillars

Ranked, highest first.

1. **Dialogue with consequences**: conversations, choices, and faction membership change how the world treats the player.
2. **Living world**: NPCs follow daily routines on an in-game clock with a day–night cycle, react to the player, and the world appears to run without the player. What "react to the player" covers is Phase 2 design.
3. **Handcrafted, dense world**: every place, character, and item is designed and placed by hand. No procedural generation, no level scaling. The density target belongs to the Phase 2 world design doc.

The living world is plausible on return rather than fully simulated, as the engine provides (ENG-GOAL-019). The full-simulation radius is a game setting, chosen in Phase 2 design.

Exception: dialogue wins over routines. If an NPC's routine says to leave while the player is talking to them, the NPC stays until the conversation ends, then resumes the routine.

Design principle, not a pillar: **earned progression**. The player starts weak and the world does not scale to them. Detailed in a Phase 2 game design doc.

### Combat

The demo has melee, ranged, and magic combat, so the world feels dangerous. All three are built together, trading a later first combat slice for exercising shared systems such as hit detection and combat AI early. All three are fixed for the demo: if scope must shrink, it shrinks elsewhere or the timeline grows. Weapon classes, enemy types, and spells are Phase 2 design.

In the demo, only NPCs use magic; the player fights against it. Whether and how the player learns magic in the full game is Phase 2 design.

### World size

The demo takes place in one region, a village and its surroundings, of 0.5–1 km². Interiors and dungeons are part of the region and are entered without a loading screen. Natural barriers such as mountains and water bound the region. The demo runs on the engine's world streaming and stays within its budgets (GAME-VIS-002).

The full game grows the demo's region instead of adding regions: one seamless region of a few km², within the engine's 8 × 8 km bound (ADR-0004), so the whole game has no loading screens during play. Region travel stays an engine capability that Mudgrave doesn't use.

Loading screens appear only at startup, when starting a new game, and when loading a save, which includes loading after death and after quitting to the main menu. The engine's brief hold after a teleport (ENG-GOAL-030) is not a loading screen.

### Audience and platforms

- Audience: the public, through the free demo (e.g. on itch.io). The demo therefore needs settings menus, the engine's performance and stability budgets (ENG-GOAL-003 to ENG-GOAL-006, ENG-GOAL-036), and enough onboarding for a stranger to play it. What the settings and onboarding cover is Phase 2 design.
- Platforms: Linux and Windows only. No macOS, consoles, or mobile.
- Languages and voice: German is the default language (ENG-LOC): content is written in German first, and English is its translation. The demo ships German and English text and no voice-over. The full game ships the same two text languages, with German fully voiced; whether English is voiced is left to production, decided once German voice-over shows what it costs. Players can hear German voices with English text (ENG-LOC, Voice clips and language packages).

### Project size

- Team: Nico alone, part-time, no deadline.
- Art: starts from free or bought asset packs (e.g. CC0 packs), so behavior can be tested early. The final game replaces all of them with custom assets. This intent may be revisited.
- Asset licenses: a pack may be used only if its license allows shipping it inside a free game in compiled or cooked form; CC0 is preferred. Release builds ship only cooked packages and the demo ships no content sources (see Modding), so raw pack assets are never redistributed. Each pack's license is recorded in a licenses file that ships with the demo. A sold full game needs licenses that allow commercial use.
- Scope: large for a solo, part-time project (3D engine, editor, three combat types, a public demo, and a full game beyond it). Accepted, since there are no hard deadlines. The Phase 3 milestones add features in increments, starting from a playable vertical slice.

### Modding

Players can mod the game. This is an explicit goal.

- **Reach**: mods may add, replace, and patch every content kind and asset the game ships, as the engine allows (ENG-GOAL, ENG-MOD). The game adds no allowlist.
- **Editor**: the demo ships no editor. Modders write data content and dialogue by hand and replace assets, which needs no tools beyond the game (ENG-GOAL, Mods). Whether the full game publishes a modding build with the editor is open (Q-003); it depends on the game's assets being its own, since a modding build ships content sources, raw assets included.
- **Stability**: content formats and IDs carry no stability promise during the demo and before the full game's release; patch notes list changes that can break mods. From the full game's release on, entry IDs and fields are renamed or removed only in major versions.

### Non-goals

- Multiplayer of any kind. This is a single-player game, not only a single-player demo.
- Procedural generation and level scaling (see the pillars).
- Platforms other than those listed under Audience and platforms.

### Name

The game is called **Mudgrave**, from mud, grave, and the noble title margrave. The name is dark with a wry edge and may hint at the story. An earlier name, Mudcrown, was dropped because another game already uses it. The engine and project have their own name, **Mudwright**, so the engine's identity is not tied to its first game. Nico searched the trademark registers (TMview, USPTO, WIPO) for both names on 2026-11-04 and found no conflicting mark.

### What the game adds on top of the engine

ENG-GOAL covers every engine capability this game needs. The game adds only rules on top of them:

- Saves are refused during combat and dialogue (Pitch).
- Dialogue holds an NPC against its routine (Pillars).
- The demo has no player spellcasting (Combat).

## Requirements

- **GAME-VIS-001** (MUST): Inside the demo region, including interiors and dungeons, the player never sees a loading screen during play.
  - Accept: A 30-minute walk through the region at running speed that enters every interior and dungeon shows no loading screen and no teleport hold.
- **GAME-VIS-002** (MUST): The demo meets the engine's frame-rate and memory budgets in its densest location.
  - Accept: The ENG-GOAL-003 and ENG-GOAL-004 measurements, taken in the demo's densest location at its busiest in-game time, pass on the reference machine.
  - Why: Assumption: the densest location is picked in Phase 2 world design.

## Open questions

- Q-003: whether the full game publishes a modding build with the editor.
- Q-013: the demo's end point and art state at release.

## References

None.
