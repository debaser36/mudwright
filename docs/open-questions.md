# Open questions

Parking lot for questions that are not decided yet. When a question is answered, record the answer in the relevant doc or ADR and delete the entry here; git keeps the history.

Next free number: 021

## Q-003: What does modding support cover?

- Context: GAME-VIS makes player modding a goal. The engine side is settled in ENG-GOAL: mods replace and add content in a load order, with no mod scripting. Still open on the game side: which content kinds Mudgrave lets mods add, whether players get the editor (edit mode), and whether content formats stay stable across game updates.
- Blocks: Phase 2 game design (modding); release build configuration.

## Q-005: Do the licenses of third-party asset packs allow redistribution in the free demo and in mods?

- Context: GAME-VIS starts from free or bought asset packs as placeholders. Bought packs often allow use in a shipped game but forbid redistributing the raw assets, which matters if the demo ships with them or if mod tools expose them.
- Blocks: choice of asset packs for the demo; Q-003 (modding extent).

## Q-006: What is the scope of Mudgrave beyond the demo?

- Context: GAME-VIS defines the demo as the opening part of Mudgrave, but not the full game: its world size and number of regions, whether it needs world streaming, which languages it ships and how much dialogue is voiced, whether it is free or sold, and whether demo saves carry over to it (which constrains save-format stability). A larger world would make streaming an eventual engine requirement, which shapes the world and asset architecture even if the demo does not use it.
- Blocks: Phase 2 game design (world size, number of regions); save-format stability. The engine side is settled: ENG-GOAL makes world streaming an engine goal.

## Q-012: Are the names Mudgrave and Mudwright free to use?

- Context: GAME-VIS releases the demo publicly under the name Mudgrave, with the engine named Mudwright. The 2026-10-31 check found no game, store listing, or .com registration under either name. Still open: searches of the trademark registers (TMview, USPTO, WIPO) for both names, which need a browser, and how close Mudgrave sits to MudGate, a fantasy RPG on Steam (2025).
- Blocks: public release of the demo.

## Q-013: What are the values in the demo's definition of done?

- Context: GAME-VIS fixes what the demo's definition of done consists of: the story end point, target playtime for a first playthrough, and which placeholder pack assets may remain at release. The values need Phase 2 game design first.
- Blocks: Phase 3 milestones; public release of the demo.

## Q-016: How do the assets of an entity that isn't in an area's cooked asset list get loaded?

- Context: ENG-WORLD's load group requests an area's cooked asset list, but an area can also hold entities the list doesn't know: an NPC stored after following the player, a dropped item, or anything from `spawn_at` (ENG-ENT). ENG-SIM covers routine visitors by adding them to the list, but no spec covers the general case. Either the spawn waits for a per-entity request, or the entity spawns on placeholders.
- Blocks: implementation of area spawning; touches ENG-WORLD and ENG-ASSET.

## Q-017: Can render bound its wait for a surface image under wgpu?

- Context: ENG-REN waits for a surface image only until 50 ms after the frame started, so a Wayland compositor that withholds presentation without reporting the window as hidden (ENG-PLAT, OS events) can't stall the frame sequence. wgpu's surface acquire may use a fixed internal timeout that the caller can't set (ADR-0016). If so, render needs another mechanism, such as acquiring before the frame's CPU work or presenting with a mode that never blocks, or ENG-REN-025 changes.
- Blocks: implementation of presentation in the render crate; ENG-REN-025.

## Q-018: Can rapier's height field for a maximum-size grid be built within ENG-ASSET's job length?

- Context: ENG-TER builds the physics height field on workers, and ENG-ASSET limits a load job to 5 ms. An 8,001 × 8,001 grid has 64 million samples. Parry's height field constructor takes the whole matrix at once and scans it to compute its bounds, which may take tens of milliseconds and can't be split from outside the library (ADR-0019). If it can't be split, the construction is either exempt from the job length, like cook jobs, or physics builds the field from prepared parts some other way.
- Blocks: implementation of terrain loading in the physics crate; ENG-TER (Cooked form and memory).

## Q-019: Who captures a save's thumbnail, and from what image?

- Context: ENG-SAVE gives a save's listing a thumbnail, and ENG-UI's save and load screens show it, but no spec says who produces it. Render's API has no capture of the main view, and the image at the save point may show an open screen, such as the pause menu, instead of the world. Candidates: render captures the 3D image before the 2D pass in the frame a save is requested, downscaled on the GPU and read back asynchronously; or the game supplies the image.
- Blocks: ENG-UI (Save and load); a render API addition in ENG-REN.

## Q-020: Should the editor write a patch instead of a replacing copy when it edits another root's entry?

- Context: ENG-EDIT copies an entry from another content root into the target root with the replace marker. ADR-0031 adds patch entries, which survive game updates and stack with other mods. Writing a patch of only the changed fields would suit mods better, but the inspector would then show a merged entry whose fields come from two roots.
- Blocks: ENG-EDIT (Content roots); mod tooling in edit mode.
