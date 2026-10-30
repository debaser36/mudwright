# Open questions

Parking lot for questions that are not decided yet. When a question is answered, record the answer in the relevant doc or ADR and delete the entry here; git keeps the history.

Next free number: 007

## Q-003: What does modding support cover?

- Context: GAME-VIS makes player modding a goal; the demo supports at least replacing data and assets, and the extent beyond that is undecided. Options range from swapping data and assets, through new content (characters, items, dialogue, quests), to scripted behavior and shipping the editor to players. The extent shapes content packaging, load order, validation, and how stable the engine's content formats must be.
- Blocks: the engine goals (content pipeline and tooling scope).

## Q-004: What minimum hardware baseline and frame-rate target must the demo meet?

- Context: GAME-VIS releases the demo to the public and requires stable behavior on a defined minimum hardware baseline. Without a concrete CPU/GPU/RAM baseline and frame-rate target, performance budgets and settings menus have nothing to trace back to.
- Blocks: the engine goals (performance budgets, quality attributes).

## Q-005: Do the licenses of third-party asset packs allow redistribution in the free demo and in mods?

- Context: GAME-VIS starts from free or bought asset packs as placeholders. Bought packs often allow use in a shipped game but forbid redistributing the raw assets, which matters if the demo ships with them or if mod tools expose them.
- Blocks: choice of asset packs for the demo; Q-003 (modding extent).

## Q-006: What is the scope of Mudcrown beyond the demo?

- Context: GAME-VIS defines the demo as the opening part of Mudcrown, but not the full game: its world size and number of regions, whether it needs world streaming, whether it is free or sold, and whether demo saves carry over to it (which constrains save-format stability). A larger world would make streaming an eventual engine requirement, which shapes the world and asset architecture even if the demo does not use it.
- Blocks: the engine goals (whether world streaming is a goal or a non-goal).
