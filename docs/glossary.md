# Glossary

Every project term is defined here exactly once; other docs use the term without redefining it. Keep entries alphabetical and one or two sentences long; link to the doc that owns the concept where there is one.

- **Acceptance criterion**: An observable, measurable check that shows a requirement is met; written as `Accept:` under the requirement.
- **ADR**: Architecture decision record. A short doc in `decisions/` that records one decision, the options considered, and its consequences.
- **Asset**: A media file in a binary source format, such as a mesh, texture, animation, or sound; contrast with data content.
- **Baseline**: The minimum hardware class the engine targets; its budgets are verified on the reference machine. See [ENG-GOAL](engine/goals.md).
- **Benchmark scene**: The scripted scene in the engine's test game that performance budgets are measured on. See [ENG-GOAL](engine/goals.md).
- **Condition**: A read-only expression in the engine's condition language that content uses to test world state, such as whether a dialogue line is available. See [ADR-0003](decisions/ADR-0003-content-logic.md).
- **Content kind**: A category of data content with its own format, such as dialogue, quest, character, item, or place.
- **Cooking**: The build step that converts human-readable content sources into packages optimized for loading and streaming.
- **Daily routine**: The schedule an NPC follows over one in-game day: where it is and what it does at each time.
- **Data content**: Content authored as human-readable text, such as dialogue, quests, characters, items, and places; contrast with asset.
- **Demo**: The opening part of Mudcrown, released free to the public before the full game. See [GAME-VIS](game/vision.md).
- **ECS**: Entity–component–system, the engine's world data model. Entities are IDs, components are plain data attached to them, and systems are functions that run over all entities with a given set of components. See [ENG-ARCH](engine/architecture.md).
- **Edit mode**: The mode of the engine executable in which content is edited in place; the editor. Can be excluded from release builds.
- **Effect**: A change to world state triggered by content, such as giving an item or starting a quest, drawn from a set of registered effect types. See [ADR-0003](decisions/ADR-0003-content-logic.md).
- **Entry**: One identified definition within data content, such as a single item or quest; the unit that mods replace and conflicts are reported on.
- **Full simulation**: Updating an NPC every frame with its complete behavior: AI, movement, animation, and daily routine. The engine gives it to a capped number of NPCs near the player.
- **Hitch**: A single frame that takes noticeably longer than the frame budget; the threshold is set in [ENG-GOAL](engine/goals.md).
- **Hot reload**: Applying changed content to a running development build without restarting it.
- **Load order**: The order in which active mods are applied; when two mods change the same entry, the later one wins.
- **Mod**: A package of content that replaces or adds data and assets in a game, made by players rather than the game's author.
- **Mudcrown**: The first game built on Mudwright; a Gothic-style 3D fantasy RPG whose first part ships as the demo. See [GAME-VIS](game/vision.md).
- **Mudwright**: The project and its engine, a reusable engine for 3D RPGs.
- **Pillar**: One of the ranked core principles in a game vision; when two pillars conflict, the higher-ranked one wins.
- **Reference machine**: The one concrete computer on which performance budgets are verified. See [ENG-GOAL](engine/goals.md).
- **Region**: A contiguous, bounded part of a game world that forms one continuous play space.
- **Requirement**: One testable behavior a spec demands, with a stable ID (format in [conventions](conventions.md)) and a keyword: MUST, SHOULD, or MAY.
- **Simulation tick**: One fixed-length step of gameplay, physics, and AI. Rendering interpolates between ticks. See [ENG-ARCH](engine/architecture.md).
- **Spec**: A doc in `engine/` or `game/` that explains a subsystem or feature (design) and states its requirements.
- **Test game**: A small game, separate from any shipped game, that exercises every engine capability and contains the benchmark scene.
- **World streaming**: Loading and unloading parts of the world in the background while the player moves, so the whole world never needs to be in memory at once.
