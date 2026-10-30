# Glossary

Every project term is defined here exactly once; other docs use the term without redefining it. Keep entries alphabetical and one or two sentences long; link to the doc that owns the concept where there is one.

- **Acceptance criterion**: An observable, measurable check that shows a requirement is met; written as `Accept:` under the requirement.
- **ADR**: Architecture decision record. A short doc in `decisions/` that records one decision, the options considered, and its consequences.
- **Daily routine**: The schedule an NPC follows over one in-game day: where it is and what it does at each time.
- **Demo**: The opening part of Mudcrown, released free to the public before the full game. See [GAME-VIS](game/vision.md).
- **Mudcrown**: The first game built on Mudwright; a Gothic-style 3D fantasy RPG whose first part ships as the demo. See [GAME-VIS](game/vision.md).
- **Mudwright**: The project and its engine, a reusable engine for 3D RPGs.
- **Pillar**: One of the ranked core principles in a game vision; when two pillars conflict, the higher-ranked one wins.
- **Region**: A contiguous, bounded part of a game world that forms one continuous play space.
- **Requirement**: One testable behavior a spec demands, with a stable ID (format in [conventions](conventions.md)) and a keyword: MUST, SHOULD, or MAY.
- **Spec**: A doc in `engine/` or `game/` that explains a subsystem or feature (design) and states its requirements.
- **World streaming**: Loading and unloading parts of the world in the background while the player moves, so the whole world never needs to be in memory at once.
