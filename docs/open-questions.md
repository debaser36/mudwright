# Open questions

Parking lot for questions that are not decided yet. When a question is answered, record the answer in the relevant doc or ADR and delete the entry here; git keeps the history.

Next free number: 015

## Q-003: What does modding support cover?

- Context: GAME-VIS makes player modding a goal. The engine side is settled in ENG-GOAL: mods replace and add content in a load order, with no mod scripting. Still open on the game side: which content kinds Mudgrave lets mods add, whether players get the editor (edit mode), and whether content formats stay stable across game updates.
- Blocks: Phase 2 game design (modding); release build configuration.

## Q-005: Do the licenses of third-party asset packs allow redistribution in the free demo and in mods?

- Context: GAME-VIS starts from free or bought asset packs as placeholders. Bought packs often allow use in a shipped game but forbid redistributing the raw assets, which matters if the demo ships with them or if mod tools expose them.
- Blocks: choice of asset packs for the demo; Q-003 (modding extent).

## Q-006: What is the scope of Mudgrave beyond the demo?

- Context: GAME-VIS defines the demo as the opening part of Mudgrave, but not the full game: its world size and number of regions, whether it needs world streaming, which languages it ships and how much dialogue is voiced, whether it is free or sold, and whether demo saves carry over to it (which constrains save-format stability). A larger world would make streaming an eventual engine requirement, which shapes the world and asset architecture even if the demo does not use it.
- Blocks: Phase 2 game design (world size, number of regions); save-format stability. The engine side is settled: ENG-GOAL makes world streaming an engine goal.

## Q-007: What happens to running state when hot-reloaded content changes its definition?

- Context: ENG-GOAL makes data content hot-reloadable, including logic such as quest steps and routine rules. If a quest is active at step 3 and the reload removes step 3, or an NPC is mid-routine when its routine changes, the engine needs a rule: keep the old definition until the state ends, migrate the state, or reset it.
- Blocks: the content and hot-reload spec.

## Q-008: How fine-grained are mod conflicts, and what happens to invalid content?

- Context: ENG-GOAL requires conflict reports when two mods change the same entry, and clear errors for invalid content. Open: whether two mods changing different fields of one entry conflict (whole-entry override is simpler; per-field merging spares modders patch mods), and whether an invalid entry, its file, or its whole mod is dropped.
- Blocks: the mods spec; the content validation spec.

## Q-009: How do daily routines react when world state gets in the way?

- Context: ENG-GOAL-019 requires NPCs outside full simulation to be where their routine places them. A dead NPC, a door the player locked, or a quest that moved an NPC can make the routine impossible or wrong. The rule decides whether ENG-GOAL-019 needs exceptions.
- Blocks: the time and simulation spec.

## Q-010: How long may saving take, and may it hitch?

- Context: ENG-GOAL requires saving at almost any moment, including autosave. A synchronous save of the full world state can stall a frame noticeably; a background save is smoother but must capture a consistent state. Needs a time budget and a hitch rule.
- Blocks: the saves spec.

## Q-011: How does the engine pick NPCs for full simulation at the cap's edge?

- Context: ENG-GOAL caps full simulation at the NPC budget, engaged NPCs first, then the nearest. Undecided: the tie-break between NPCs at equal distance, and hysteresis, so that two NPCs at nearly the same distance do not swap between full and plausible simulation every frame.
- Blocks: the time and simulation spec.

## Q-012: Are the names Mudgrave and Mudwright free to use?

- Context: GAME-VIS releases the demo publicly under the name Mudgrave, with the engine named Mudwright. The 2026-10-31 check found no game, store listing, or .com registration under either name. Still open: searches of the trademark registers (TMview, USPTO, WIPO) for both names, which need a browser, and how close Mudgrave sits to MudGate, a fantasy RPG on Steam (2025).
- Blocks: public release of the demo.

## Q-013: What are the values in the demo's definition of done?

- Context: GAME-VIS fixes what the demo's definition of done consists of: the story end point, target playtime for a first playthrough, and which placeholder pack assets may remain at release. The values need Phase 2 game design first.
- Blocks: Phase 3 milestones; public release of the demo.

## Q-014: How does the player move between regions?

- Context: ADR-0004 bounds each region to ±4 km around its own origin, so a larger world consists of several regions. ENG-GOAL requires a seamless world without loading screens during play, but does not say whether that holds across region boundaries. Candidates: a loading screen (Loading state), a hold behind a fade (Hold state), or a seamless transition that switches coordinate frames. Also open: what happens to an entity that leaves the bound at run time, for example by falling.
- Blocks: the world and areas spec.
