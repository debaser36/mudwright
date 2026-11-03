---
id: ADR-0023
title: Find melee hits with attack volumes or swept weapon shapes, chosen per attack
status: accepted
summary: Each melee attack either overlap-tests a volume relative to the attacker or sweeps its weapon's hit shape along the socket's path, during the hit window its clip events mark; the player and engaged NPCs get pose adjustments at any distance, so neither mode depends on the camera.
depends: [ENG-GOAL, ENG-ARCH, ENG-PHYS, ENG-ANIM]
---

# ADR-0023: Find melee hits with attack volumes or swept weapon shapes, chosen per attack

## Context

The engine's combat support includes hit detection (ENG-GOAL, Capability goals), and the combat spec reports each hit as a hit event and leaves its consequences to the game (ENG-CMB, Hits). A melee attack must find what it hits during its hit window, which clip events mark (ENG-ANIM, Clip events).

The forces:

- Simplicity ranks first and authoring productivity second (ENG-GOAL, Quality attributes).
- The simulation is reproducible for the same input at any frame rate (ENG-ARCH-002). Hit results drive damage and death, so they are gameplay.
- Poses, sockets, and adjustments are visual (ENG-ANIM, Poses and the tick update). Only the player's and engaged NPCs' poses are evaluated every tick, and the combat spec engages any NPC whose bones it reads. Foot placement runs only within the adjustment distance of the camera and lowers the pelvis by up to 0.4 m (ENG-ANIM, Procedural adjustments), so a weapon socket's path depends on where the camera is.
- Physics offers overlap tests and shape casts with layer filters (ENG-PHYS, Collision layers and queries).

Two approaches are common in RPGs and action games. In an **attack volume** approach, an attack tests a shape placed relative to the attacker, as in Gothic's and Skyrim's melee. In a **swept weapon** approach, the weapon's own collision shape follows the animated bone and is tested along its path, as in most action games built around precise hits.

## Options

### Attack volumes only

Each attack in content defines a box, capsule, or sphere relative to the attacker, scaled by the weapon's reach, and overlap-tests it every tick of the hit window.

- Pros: never reads a pose, so hits are independent of the camera and of animation quality, and fights between NPCs need no bone reads. One query per attacker per tick. Tuned in hot-reloadable text.
- Cons: a hit can disagree with the drawn swing. Every attack needs an authored volume, and weapon length matters only through a reach field.

### Swept weapon shapes only

The weapon item has a hit shape in its socket's space. Every tick of the window, the shape is cast from the socket's previous pose to its current one.

- Pros: hits match what's drawn, weapon length and creature limbs work without extra fields, and hits on walls fall out of the same casts.
- Cons: every attacker's pose must be evaluated every tick, so it must be engaged. Results follow the clips, so a poorly animated swing hits poorly. With adjustments limited to the adjustment distance, results depend on the camera.

### Both, chosen per attack

Content picks one of the two modes for each attack.

- Pros: a game uses volumes where robustness and cheap authoring matter, such as a creature's bite or a wide sweep, and swept weapons where hits should match the drawn blade.
- Cons: two hit-detection paths to build, test, and keep consistent, which costs simplicity.

## Decision

Both, chosen per attack. Each melee attack names its **hit mode**: an **attack volume** relative to the attacker, or a **swept weapon** shape cast along the weapon socket's path. Both run during the same hit window and send the same hit event, so game systems don't care which mode found a hit.

The two modes serve different attacks, and a game shouldn't have to give up precise blade hits for robust creature attacks, or the other way round. Their shared parts, the hit window, the at-most-once-per-target rule, the layer filter, and the hit event, are one code path, which keeps the second mode's cost to the query itself.

So that a swept weapon never depends on the camera, the player and engaged NPCs get procedural adjustments at any distance from the camera, not only within the adjustment distance. Their pose, and so every sweep, is then the same wherever the camera is, and the sweep follows the drawn blade. The other options considered were sweeping the pose from before adjustments, which is camera-independent but can lie up to 0.4 m off the drawn blade on a slope, and accepting camera dependence, which keeps runs reproducible only because the camera follows input.

## Consequences

- ENG-ANIM's update-rate table gives the player and engaged NPCs adjustments at any distance from the camera. They are few, so the extra foot-placement rays fit the adjustment budget (ENG-ANIM, Budget).
- An NPC whose attack uses a swept weapon is engaged for the attack, which gives it full simulation first (ENG-SIM, Selection for full simulation). ENG-CMB, Engagement, says when.
- ENG-CMB defines the attack data, both modes, the hit window's clip events, and the weapon hit shape, and requires the two modes to produce identical hit events.
- Hit results stay reproducible under ENG-ARCH-002 in both modes, since neither reads anything that depends on the camera or the frame rate.
- A game that never uses swept weapons pays only for code it doesn't call.
