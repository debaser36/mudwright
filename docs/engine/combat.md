---
id: ENG-CMB
title: Combat
status: review
summary: Engine support for combat: the engine/game split, attacks and hit windows, hit detection, hits, knockback, projectiles, area hits, player attacks, hostility, perception, combat AI and its Rust API, when combat engages an NPC, determinism and saves, hot reload, and the combat budget.
depends: [ENG-ARCH, ENG-CORE, ENG-DATA, ENG-ENT, ENG-SIM, ENG-DLG, ENG-PHYS, ENG-ANIM, ADR-0003, ADR-0012, ADR-0013, ADR-0021, ADR-0023, ADR-0024, ADR-0025]
---

# Combat

## Purpose

Specifies the engine's combat support (ENG-GOAL, Capability goals): how attacks find what they hit, how projectiles fly, how NPCs notice and fight opponents, and when combat engages an NPC. The engine knows no combat rules (ENG-ENT, Engine and game), so it reports what was hit and leaves damage, health, and death to each game.

## Scope

- In: the engine/game split for combat; attacks and their hit windows; hit detection; the hit event; knockback; projectiles; area hits; the player-attack system; perception by sight and noise; the hostility check; combat AI and the Rust API it uses; when combat engages an NPC; determinism and what saves hold; the combat content interface; hot reload and failures; the combat budget; debug drawing.
- Out: stats, damage, health, death, blocking rules, and other combat rules (each game); factions and reputation (each game, through the hostility check); animation playback, clip events, sockets, and trails (ENG-ANIM); the query API and character movement (ENG-PHYS); ragdolls (ENG-ANIM, Ragdolls); stealth-grade perception such as light level and detection meters (a game can add it, see Perception); sound (audio spec); combat screens and the HUD (UI spec).

## Design

### Overview

The engine provides combat **mechanisms**; each game provides the **rules**.

| Engine | Game |
| --- | --- |
| Attacks, their hit windows, and finding what they hit | Damage, health, death, and what a hit does |
| Projectiles: flight, collision, and their hits | Blocking, parrying, staggering, resistances |
| Perception: what an NPC sees and hears | Who is hostile to whom: factions, crimes, reputation |
| Combat AI: choosing an opponent, moving, attacking | Stats that feed any of these |
| Engaging NPCs in combat | When a fight ends a conversation (ENG-DLG, Ending a conversation) |

The line follows ENG-ENT (Engine and game): a new RPG brings its own combat rules without changing engine code, at the cost that each game writes its own hit resolution.

### Attacks

An **attack** is an entry of the engine's `attack` content kind. It is the one definition that player code, combat AI, and mods share:

| Field | Meaning |
| --- | --- |
| `cue` | The cue the attacker plays (ADR-0021). |
| `layer` | The layer the cue plays on: `base` or `upper_body`. Default `base`. |
| `hit_mode` | `volume`, `swept`, `projectile`, or `none` for an attack that only makes an area hit, such as a ground slam (see Hit windows, Projectiles, and Area hits). |
| `volume` | For `volume`: a table `{ shape, size, offset }`. `shape` is `box`, `capsule`, or `sphere`; `size` is `[x, y, z]` for a box, `[radius, height]` for a capsule, and `[radius]` for a sphere, in meters; `offset` is the shape's center in the attacker's space, `[0, 0, 0]` by default. |
| `projectile` | For `projectile`: the projectile entry it releases. |
| `socket` | For `projectile`: the attacker's socket the projectile is released from (ENG-ANIM, Worn items). Without one, or for an attacker without a skeleton, it is released from the attacker's capsule center. |
| `area`, `area_event` | An area hit's radius, and the clip event of the cue at which it is made. Optional, with any hit mode. |
| `hits_attacker` | Whether its area hit can hit the attacker. Default false. |
| `ammo` | An item the attacker must carry; one is removed per release. Optional. |
| `input` | `primary` or `alternate`: which input starts it for the player (see Player attacks). Optional; an attack without one is for NPCs only. |
| `cooldown` | How long after it starts the same attacker can't start it again. It binds every attacker, the player included. Default 0. |
| `range`, `weight` | AI hints: the distance range it is used at, and its weight among the attacks that fit (see Combat AI). |
| `components` | The game's own fields, such as damage, by registered name, as in a defining entry (ENG-ENT, Entity definitions). |

A weapon item's entry lists the attacks it allows, and so does a character entry, for attacks without a weapon such as a wolf's bite. A weapon item also holds its **weapon reach**, a factor that scales the volumes of its attacks horizontally: the offset's horizontal components and the shape's size, but for a box's or capsule's height. It also holds its **hit shape** in its wielded socket's space, which a swept attack casts. Attacks are not entities and hold no state; an attack in progress is a component on the attacker, saved with it (see Determinism and saves).

Combat requests an attack's cue at high priority in every tick of the attack, early in the tick, so a game system later in the tick that requests a cue on the same layer at high priority, such as a stagger, replaces it.

An attack whose `ammo` the attacker doesn't carry is **unavailable**, as an item use is (ENG-ENT, Item use): starting it changes nothing.

An attack **ends** when its cue ends, when another cue replaces it on its layer (ENG-ANIM, Requests), for example a game's stagger, or when its attacker despawns, is marked inert, or leaves full simulation. A replaced cue sends none of its remaining clip events (ENG-ANIM, Clip events), so the end, not `hit_end`, is what closes every attack.

An attack's distance range is measured horizontally between the attacker's and the target's capsule surfaces, so it doesn't depend on capsule size.

### Hit windows

A melee attack's **hit window** is the ticks from its cue's `hit_start` clip event to its `hit_end` clip event (ENG-ANIM, Clip events). The window's timing therefore lives in the clip set, is tuned in text, and hot-reloads. Clip events are sent only in full simulation, so only the player and fully simulated NPCs attack.

The attack's hit mode (ADR-0023) says what is tested in each tick of the window:

| Hit mode | What is tested, every tick of the window |
| --- | --- |
| Attack volume | A box, capsule, or sphere placed relative to the attacker's transform, scaled by the weapon reach, by an overlap test. |
| Swept weapon | The weapon's hit shape, cast from its socket's pose in the previous tick to its pose in this tick. In the window's first tick, when the attacker has no previous tick's pose, such as an attack started in that tick, the shape is only overlap-tested at its current pose, against characters and loose objects, and a hit there gets the point and direction of an attack volume centered on the shape. |

A `projectile` attack has no window; it releases its projectile at its cue's `release` clip event (see Projectiles). A `none` attack has no window and hits only through its area hit.

An attack hits each entity at most once, however many ticks of the window it overlaps. A swept-weapon attacker must have its pose evaluated every tick, so starting a swept attack engages the attacker until the attack ends, whatever its combat state (see Engagement). The player and engaged NPCs get procedural adjustments at any distance from the camera (ADR-0023), so a sweep's path never depends on the camera.

The window opens in the tick that sends `hit_start` and closes in the tick that sends `hit_end`, both included, or when the attack ends, whichever comes first. An attack has one window: a later `hit_start` in the same attack is ignored.

Hit tests run after physics P6 and after the pose system, so they see this tick's positions and poses (ENG-ANIM, Poses and the tick update).

### Hit targets

Attacks and projectiles hit a character's capsule, not its bones, so a target's pose is never read. A character entry names **body parts** as height bands on its capsule, such as `head` for the top 15 %, and the hit event names the band the hit point falls in. Loose objects can be hit too, as a whole, and a hit on one names the band `body`.

A fully simulated character has its movement capsule in the physics world (ENG-PHYS, Character movement), and hit tests find it through queries. An NPC on the reduced update has none (ENG-PHYS, Triggers), yet can be in plain view (ENG-SIM, Reduced simulation). So every hit test also tests reduced NPCs, as capsules of their character entry's size at the positions of their last reduced update, which combat keeps in a coarse grid. Those positions are up to 250 ms old, about 0.35 m at walking pace, which is accepted. A reduced NPC that is hit is engaged (see Engagement), which moves it to full simulation by the next tick, unless engaged NPCs nearer the player already fill the NPC budget (ENG-SIM, Selection for full simulation). So no live NPC in view is unhittable, except an inert one (see below).

Combat adds the attacker as a known opponent of a hit NPC at once, whatever its simulation level, if the hostility check calls the attacker hostile to it, so a reduced NPC that is hit knows its attacker when it reaches full simulation. One still on the reduced update when its second of engagement ends returns to Calm and forgets its opponents, like one that leaves full simulation, since its reaction time never runs there. A knockback aimed at a reduced NPC is held and applied in the tick it enters full simulation, or dropped if it hasn't within 2 ticks.

Hit tests ignore hostility: anything in an attack's path is hit, ally or bystander, and the game decides what a hit on a friend means. Each test excludes:

- the attacker itself, so a swing never hits the attacker's own capsule;
- inert characters, which have no capsule (ENG-PHYS, Triggers) and aren't in the grid, so an arrow passes through a body.

A volume hit counts only if a ray from the attacker's capsule center to the target's isn't blocked by the world layer, so a volume never hits through a wall. A swept weapon that moves into the world layer sends one world hit (see Hits) and tests nothing more for the rest of its window, as the blade has stopped. A cast that starts already overlapping the world layer, such as a blade resting on the ground at `hit_start`, ignores that overlap; only contact the shape moves into counts. A projectile's flight ends at the first thing it touches.

The bands have game and engine defaults like the capsule size; the engine default is a single band, `body`. The grid's cells are 8 m, rebuilt from reduced NPCs' positions at their 4 Hz update. A reduced NPC is tested only against what a full one would be: it doesn't block the world-layer ray of a volume hit, and a projectile ends at it as at a capsule.

### Hits

When an attack or projectile connects, the engine sends one **hit event** (ENG-CORE, Events). The event names the attacker, the target, the attack or projectile, the weapon if any, the hit point, the direction, the body part that was hit, and, for an area hit, its distance from the area's center. The hit point and direction depend on what made the hit:

| Made by | Hit point | Direction |
| --- | --- | --- |
| Attack volume | The point of the target's capsule or collider nearest the volume's center. | Horizontal, from the attacker's capsule center toward the target's. |
| Swept weapon | The contact point of the cast. | The contact point's movement between the two ticks. |
| Projectile | The contact point of the cast. | The projectile's velocity at contact. |
| Area hit | See Area hits. | See Area hits. |

 The target is an entity, a scenery item, or the terrain, as in a query hit (ENG-PHYS, Collision layers and queries), so a game can spark on a wall; a world target has no body part. Game systems read the event and apply damage, blocking, staggering, and death in Rust, in the same tick or the next (ENG-CORE, Events).

The engine applies no consequence of a hit that is a game rule. Its own side effects are only these:

- The target perceives the attacker (see Perception).
- A reduced NPC that is hit is engaged (see Hit targets).
- A projectile may leave an item (see Projectiles).

The engine has no hit pipeline with stages and no health component. A game that wants stages writes them in its own systems.

An attack sends at most one hit event per target, entities and world targets alike: one per entity, one per scenery item, and one for the terrain. This covers its direct hits and its area hit together, so an entity its window hit gets no area event from the same attack.

### Knockback

The engine provides a **knockback** operation, as a Rust call and an effect type: it adds an external velocity to a character's movement intent (ENG-PHYS, Character movement) that decays to zero, so the controller moves the character through the world as usual and it can't be pushed through a wall. The engine never knocks back on its own; a game calls it from its hit handling, so a blocked hit can push back less or not at all.

The external velocity is added to whatever else moves the character in that tick: the intent's velocity, or a root-motion displacement (ENG-ANIM, Root motion), which otherwise replaces the intent's velocity. So a knockback during an attack lunge still pushes. Knockback on an NPC on the reduced update, which has no controller, is held as Hit targets says.

The velocity is horizontal and decays linearly over 0.3 s. A new knockback replaces one still running.

### Projectiles

A **projectile** is a transient entity that combat moves itself, every tick, by its velocity, a gravity scale, and optional linear drag. It is not a physics body. Each tick, gravity times the gravity scale is added to the velocity, the velocity is reduced by the fraction `drag` times the tick length, and the position moves by the result, in that order, as the character controller integrates gravity (ENG-PHYS, Character movement). Each tick it shape-casts the segment from its old position to its new one against characters, loose objects, and the world layer (ENG-PHYS, Collision layers and queries), so it can't pass through a thin wall at any speed. The first thing the cast hits ends its flight with a hit event.

A **projectile entry**, of the engine's `projectile` content kind, sets its speed, gravity scale, drag, radius (0 for a ray), its mesh and visual effects (ENG-ANIM, Visual effects), its longest flight time, what it leaves on impact, and optionally an area hit on impact (`impact_area`, with `hits_attacker`, see Area hits). An impact's area hit is centered on the contact point, moved out along the surface's normal by the projectile's radius. A spell missile has a gravity scale of 0. Homing is a game system that steers the velocity before the projectile moves.

A projectile attack releases its projectile at its cue's `release` clip event, from a socket the attack names, toward the attacker's aim. It never hits its attacker.

Projectiles are transient and not saved: a save made while one flies drops it. On impact, a projectile may leave an item stack (ADR-0012), such as a recoverable arrow, either placed at the hit point as a loose object (ENG-PHYS, Loose objects) or carried by the hit character.

The player's aim comes from the player-attack system (see Player attacks), and an NPC's from combat AI (see Combat AI). A projectile that reaches its longest flight time, or leaves the loaded areas, despawns without a hit event. A left item placed in the world falls like any dropped item; an arrow that stays stuck in a wall is not provided. Projectiles move after physics P6, in the same system as the hit tests.

### Area hits

An **area hit** hits everything within a sphere. A projectile entry can make one on impact, for a fireball, and an attack can make one at a clip event named in the attack entry, for a ground slam, centered on the bottom point of the attacker's capsule. Both are content, so a mod can add an area spell without code.

- **Who is hit**: every character and loose object whose capsule or collider overlaps the sphere, and whose center has a line from the sphere's center unblocked by the world layer.
- **The event**: one per target, marked as an area hit. Its hit point is the point of the target's capsule or collider nearest the sphere's center, its direction runs from the center to that point, its body part is the band of that point, and its distance is from the center to that point.
- **A projectile's direct target** gets only the direct hit event, not an area event as well, so no target gets two events from one projectile.
- **The attacker** is never hit by its own area hit unless the entry's `hits_attacker` is set.

A target whose capsule or collider contains the center has a distance of 0, and its direction runs from the center to the target's center, or straight up where they coincide. A world surface the center lies on, such as the floor under a ground slam or the wall a ray projectile hit, blocks only the lines that pass into it.

### Player attacks

The engine's **player-attack system** turns bindings into the player's attacks (ENG-PLAT, Bindings): an attack and an alternate attack, aiming, and drawing or stowing the weapon. An attack entry says which of the two inputs starts it, and the system starts the matching attack of the wielded weapon, or of the player's character entry when nothing is wielded. While aiming, the aim point is where a ray from the camera through the screen center first hits (ENG-PHYS, Collision layers and queries), or the point 500 m along that ray if it hits nothing, such as the sky; projectile attacks fly toward it. Without aiming, they fly straight ahead of the player. When several attacks of the wielded weapon match an input, the first in the weapon's list that is available starts. Like the player-movement system, it is an ordinary engine system that a game can remove and replace, for example with directional swings or combos.

The player-attack actions are `attack`, `attack_alt`, `aim`, and `draw`. A press during an attack is buffered once: the buffer holds the last input pressed, and when the current cue ends it starts that input's matching attack if one is available and off cooldown, and is discarded otherwise. There are no engine combos. The aim ray ignores the player's own capsule. Pressing attack with a weapon stowed and nothing wielded draws the weapon, and that press starts no attack.

### Hostility

The engine has no factions. A game registers one **hostility check**, a function that says whether one entity is hostile to another, in the same way it registers an equip check (ENG-ENT, Equipment). Perception and combat AI ask it whenever they need an opponent; the game implements factions, crimes, and reputation behind it however it likes. The engine also registers a query function over it, so conditions can ask it (ADR-0003).

The check is asymmetric, so `hostile(a, b)` may differ from `hostile(b, a)`, for a guard hostile to a thief who is not hostile back. A game that registers none gets a default under which nothing is hostile, so no NPC starts a fight on its own.

### Perception

An NPC in full simulation (ENG-SIM, Simulation levels) perceives by two senses:

- **Sight**: an entity is seen if it is within the NPC's sight distance and view cone, and a ray cast from the NPC's eyes to its capsule center, or its collider's center for a loose object, is not blocked (ENG-PHYS, Collision layers and queries).
- **Noise**: a system sends a **noise event** with a point, a radius, and the entity that caused it, such as a clash of swords or a door forced open. Every perceiving NPC within the radius hears it, without a line of sight.

What an NPC perceives feeds its combat AI: an entity it sees that the hostility check calls hostile becomes a **known opponent**, with its last known position. Being hit counts as seeing the attacker. A noise whose cause is hostile alerts a Calm NPC, moves an Alerted or Searching NPC's search point to the noise and restarts its search time, and updates the cause's last known position if it is already a known opponent; it makes no new known opponent, since hearing doesn't locate exactly. The engine sends no noise events on its own; game systems and the `noise` effect do.

Known opponents are checked again at every sight check: one that is inert, destroyed, no longer live, or no longer hostile is dropped at once. So an NPC stops attacking a body as soon as a game marks it inert, and stops fighting someone the hostility check has forgiven. Light level, crouching, and gradual detection are not engine features; a game that wants stealth registers a **sight check** that replaces the engine's, and sends its own noise events.

Only characters with a capsule are perceived, so an NPC on the reduced update is neither seen nor heard as a cause, until something engages it (see Engagement).

Sight distance and view cone are character-entry fields with game and engine defaults, like the capsule size (ENG-PHYS, Character movement): the view cone is the full horizontal angle around the NPC's facing, and the engine's defaults are 40 m and 120°. The eyes are on the capsule's axis at 90 % of its height. NPCs outside full simulation perceive nothing. Each NPC checks sight every 4th tick, staggered across NPCs, and casts at most one ray per candidate it could see. Perception reads the noise events sent in the current and the previous tick, so a noise is heard within one tick of being sent, whichever system sends it.

### Combat AI

Combat AI is one engine behavior, written as Rust systems in the tick phase, tuned by content, and replaceable by a game (ADR-0024). It runs for fully simulated NPCs that aren't inert (ENG-SIM, Inert NPCs). Each NPC is in one of four **combat states**:

```mermaid
stateDiagram-v2
    Calm --> Alerted: hears a hostile noise
    Calm --> Fighting: knows an opponent, after reaction time
    Alerted --> Fighting: knows an opponent, after reaction time
    Alerted --> Calm: search time passes
    Fighting --> Searching: loses every opponent
    Searching --> Fighting: knows an opponent
    Searching --> Calm: search time passes
```

| State | What the NPC does |
| --- | --- |
| Calm | Follows its routine; combat AI only listens to perception. |
| Alerted | Walks to its search point and looks around. |
| Fighting | Chooses an opponent, wields a weapon, moves, and attacks (see below). |
| Searching | Walks to its search point and looks around. |

An NPC has one **search point**. A hostile noise sets it to the noise's point, and losing its last opponent sets it to that opponent's last known position. The search time starts when the NPC enters Alerted or Searching, and restarts at each hostile noise.

From Calm or Alerted, an NPC that gains a known opponent stops where it is and turns in place to face it, and enters Fighting once its reaction time has passed, if it still knows an opponent then; otherwise it carries on as before. It loses an opponent when it hasn't perceived it for its memory time, or when the opponent is dropped (see Perception).

While an NPC is not Calm, or has a known opponent, its routine doesn't move it, in the same way as detention (ENG-DLG, Detaining NPCs); back in Calm, it walks to its current period's position. Combat doesn't suspend the routine (ENG-SIM, Routine suspension).

An NPC that leaves full simulation, or unloads with its area, returns to Calm and forgets its opponents, so its routine moves it again. Only the farthest engaged NPCs lose full simulation when the engaged exceed the budget (ENG-SIM, Selection for full simulation), so a fight the player can see is rarely cut short, and a stored NPC never holds a fight.

Looking around, in Alerted and Searching, is turning in place through a full circle over 4 s, until the search time passes.

All combat timers, such as reaction, memory, search, weapon switch, and cooldowns, count simulation ticks, not the in-game clock, so a time skip (ENG-SIM, Time skip) doesn't advance them.

In Fighting, every tick:

1. **Opponent**: the nearest known opponent, kept until another is closer by a margin, so two at equal distance don't swap every tick. A game may register an **opponent score** that replaces distance: the lowest score wins, and the margin applies to it.
2. **Weapon**: on entering Fighting, the NPC wields its equipped weapon with an available attack that fits the distance, preferring the one it wields and then the first by persistent ID; if none fits, it keeps the one it wields, or wields its first equipped weapon. When no available attack of the wielded weapon has fit for the weapon switch time, or at once while it wields none, and another equipped weapon has one that fits, it stows the wielded weapon and wields that one (ENG-ANIM, Worn items). So an archer draws a sword when cornered. It stows its weapon on returning to Calm.
3. **Movement**: it sets a navigation target to come within range of an attack (ENG-PHYS, Character movement), or, while waiting for an attack slot, keeps its preferred distance and circles the opponent. An NPC with no attack at all, such as an unarmed commoner whose entry lists none, keeps its preferred distance and never attacks; a game that wants it to flee registers a flee check. It sets the opponent as its look-at target (ENG-ANIM, Procedural adjustments).
4. **Attack**: when it isn't attacking, it considers the available attacks of its wielded weapon and its character entry whose distance range fits and whose cooldown has passed. A melee attack, here any attack but a projectile attack, also needs an attack slot. In each tick in which one fits, it starts one with probability 1 − (1 − `aggression`)^(tick length in seconds), chosen by the attacks' weights. Both draws use the simulation's random generator (ENG-ARCH, Reproducibility). It aims projectile attacks at the opponent's capsule center.
5. **Flee**: a game may register a **flee check**; while it returns true, the NPC moves away from its opponent and starts no attack. Without one, NPCs never flee.

**Attack slots** keep a fight readable: at most a set number of NPCs make melee attacks on one target at a time, and the rest wait at their preferred distance. An NPC holds a slot from choosing a melee attack until the attack ends (see Attacks). A freed slot goes to the NPC that has waited longest for one on that target, so every attacker gets its turn. The limit is a setting the game sets at registration.

A **combat style**, an entry of the engine's `combat_style` content kind, tunes the behavior per kind of fighter, and a character entry names one:

| Field | Meaning |
| --- | --- |
| `preferred_distance` | Where it waits and circles while it has no slot, between capsule surfaces like an attack's range. |
| `aggression` | The chance per second of starting an attack while one fits. |
| `reaction_time` | How long after gaining a known opponent it starts Fighting. |
| `memory_time` | How long it keeps an opponent it no longer perceives. |
| `search_time` | How long it searches or stays Alerted before returning to Calm. |
| `weapon_switch_time` | How long no attack of the wielded weapon must fit before it switches. |

The default slot limit is 2; projectile attacks need no slot. The opponent margin is 2 m. A character without a combat style uses the game's default style, and the engine has one of its own: a preferred distance of 3 m, an aggression of 0.5, and reaction, memory, search, and weapon switch times of 0.5 s, 10 s, 20 s, and 2 s. A style entry's fields are optional; what it leaves out comes from the game's default style. Combat AI requests only attack cues and leaves movement cues to locomotion (ENG-ANIM, Engine cues). An NPC in a running conversation doesn't change combat state; a game that wants an ambush to interrupt a conversation ends it first (ENG-DLG, Ending a conversation).

### Rust API

Combat AI and the player-attack system use only the operations below, which the engine exposes to game code, so a game that removes them (ADR-0024) can write its own on the same footing:

| Operation | What it does |
| --- | --- |
| Start an attack | Starts an attack entry for an attacker, if available, with an aim point for a projectile attack. Requests its cue and takes care of the hit window, ammo, and cooldown. |
| Cancel an attack | Ends the attacker's attack in progress (see Attacks). |
| Read an attack | The attack in progress, its window state, and the entities it has hit. |
| Known opponents | Read, add, and remove an NPC's known opponents and their last known positions. |
| Combat state | Read and set an NPC's combat state; setting it maintains combat's engagement reason (see Engagement). |
| Attack slots | Acquire and release a slot on a target, and read who holds them. |
| Perception | Read what an NPC perceived in this tick, and send noise events. |

The engine's combat AI is three systems: **opponent tracking**, which applies perception to known opponents and combat states; **combat behavior**, which does steps 1, 3, 4, and 5 under Combat AI; and **weapon choice**, which does step 2. A game may remove any of them. Without opponent tracking, perception still fills each NPC's perceived list, but nothing turns it into known opponents unless the game does.

### Engagement

Combat engages an NPC (ENG-SIM, Selection for full simulation) by adding the `combat` engagement reason (ADR-0025) while any of these holds:

- it has a known opponent, from the moment it gains one, through its reaction time;
- it is Fighting or Searching, against anyone, the player or another NPC;
- it is making a swept attack, whoever started it, so a game's own AI gets the same camera-independent sweep (ADR-0023);
- it is an NPC from the reduced update that was hit in the last second.

So an NPC that fights gets full simulation first and keeps it while it searches, and a bystander hit in a crowd stays fully simulated long enough to react. Combat removes only its own reason once none of these holds, so a conversation or game code that also engages the NPC keeps it engaged. Marking an NPC inert removes every reason (ENG-SIM, Inert NPCs).

The cost is that a large fight between NPCs can claim NPC budget places ahead of nearer bystanders; ENG-SIM's selection gives the nearest engaged NPCs places first when engaged NPCs exceed the budget.

Alerted doesn't engage, so a noise doesn't move an NPC up the selection.

### Determinism and saves

Combat runs only in simulation ticks and reads nothing that depends on the frame rate or the camera (ADR-0023), so it is part of the reproducible simulation (ENG-ARCH-002). The one exception is the player's aim, which the game's camera sets for each tick as part of the tick's input, as it sets the camera the player moves relative to (ENG-PHYS, Physics crate and the world layer). Its systems process NPCs in order of persistent ID and projectiles in the order they were released, by a counter that combat keeps, and every random choice uses the simulation's random generator. Hit events of a tick are sent in a fixed order: melee attacks by attacker persistent ID, then projectiles by release counter; within one attack or projectile, direct hits on entities by target persistent ID, then world hits, then area hits by target persistent ID.

A save holds, as persistent components on each NPC: its combat state; its known opponents, with their last known positions and the ticks since it last perceived each; its search point; the ticks left of its reaction time, search time, and weapon switch time; its attack cooldowns; and any attack in progress, with its window state, its weapon socket's pose in the last tick, and the entities and world targets it has already hit. A fight therefore continues after a load as it was, where it was, since a routine NPC in a fight isn't derived onto its route (ENG-SIM, Saves and hot reload), and a save in the middle of a swing doesn't let the swing hit the same target twice. As each NPC spawns from the save, combat adds its engagement reason again wherever Engagement says it holds, since `Engaged` is transient, so selection gives it full simulation first.

Transient and rebuilt: attack slots, the chosen opponent, paths (ENG-PHYS, Determinism and saves), noise events, the reduced-NPC grid, and projectiles in flight, which a save drops (see Projectiles), so the release counter restarts after a load. Knockback in progress is transient too.

A known opponent that no longer exists after a load, for example because a mod was removed, is dropped with a warning, like a dropped cue (ENG-ANIM, Poses and the tick update).

### Content interface

The engine registers the content kinds `attack`, `projectile`, and `combat_style`; the character and item fields named above; and the query functions and effect types below, following ENG-ENT's parameter naming (ENG-ENT, Content interface).

| Kind | Field | Holds |
| --- | --- | --- |
| Item | `attacks` | The attacks the weapon allows, a list of attack entries, in order. Optional. |
| Item | `reach` | Its weapon reach. Optional; 1 by default. |
| Item | `hit_shape` | Its hit shape, a table like an attack's `volume`, in its wielded socket's space. Optional. |
| Character | `attacks` | Its attacks without a weapon. Optional. |
| Character | `combat_style` | Its combat style entry. Optional; without it, the game's default style. |
| Character | `sight_distance` | Its sight distance, in meters. Optional; without it, the game's default. |
| Character | `view_cone` | Its view cone, in degrees, above 0 and at most 360. Optional; without it, the game's default. |
| Character | `body_parts` | Its body parts: a list of `{ name, from }`, each the band of the capsule from the fraction `from` of its height up to the next band's, the first from 0. Optional; without it, the game's default. |

A projectile entry's fields are `speed`, in m/s, which is required; `gravity_scale`, 1 by default; `drag`, 0 by default; `radius`, 0 by default; `mesh`; `visual_effects`, as an entity entry's (ENG-ANIM, Worn items); `flight_time`, its longest flight time in seconds, 10 by default; `leaves`, the item entry it leaves; `impact_area`; and `hits_attacker`.

| Query function | Returns | If the entity is absent | Meaning |
| --- | --- | --- | --- |
| `hostile(from, to)` | Boolean | False | The hostility check: `from` is hostile to `to`. |
| `in_combat(entity)` | Boolean | False | It is Fighting or Searching. |
| `player_in_combat()` | Boolean | False, with no player | Combat engages some NPC that knows the player as an opponent (see Engagement). |

| Effect type | Meaning |
| --- | --- |
| `provoke(entity, to)` | Makes `to` a known opponent of `entity` at once, without perceiving it, if the hostility check calls it hostile. |
| `calm(entity)` | Forgets all its opponents and returns it to Calm, for example after a surrender in dialogue. |
| `noise(entity, radius)` | Sends a noise event at the entity's position, caused by it. |
| `knockback(entity, from, speed)` | Knocks `entity` back, away from `from`, at that starting speed (see Knockback). |

The game registers the hostility check, and may register the opponent score, the flee check, and a sight check. Each has an engine default: nothing is hostile, distance, never, and the engine's sight test.

### Hot reload and failures

Attacks, projectiles, and combat styles are data content and hot-reload (ENG-DATA, Hot reload):

| Change | Running state |
| --- | --- |
| An attack changes | An attack in progress keeps its cue and the entities it has hit, and uses the new hit mode, volume, and hints from the next tick. |
| A projectile entry changes | Projectiles in flight keep their position and velocity and use the new entry from the next tick. |
| A combat style changes | NPCs using it use the new values from the next tick. |
| An attack is removed | An attack of it in progress ends without further hits, with a warning. |

The cooker rejects a weapon that allows a `swept` attack but has no hit shape, a character entry that lists a `swept` attack, since it has no weapon to sweep, a `projectile` attack without a projectile entry, and a `volume` attack without a volume, naming the entry. An attack whose cue sends no `hit_start`, `release`, or `area_event` that its hit mode or area hit needs at run time, for example in a clip set that lacks the event, never makes that hit, and development builds log one warning per clip set and cue. An invalid attack, projectile, or combat style entry follows ENG-DATA's rule for invalid entries.

### Budget

Combat runs in the AI and NPCs row of the per-tick budget (ENG-ARCH, Frame budget), which it shares with the rest of full simulation and with reduced simulation's 0.3 ms (ENG-SIM, Reduced simulation). Assumption: the split below holds in the benchmark scene with 50 fully simulated NPCs perceiving, 10 of them fighting the player, and up to 20 projectiles in flight; ENG-CMB-036's benchmark capture confirms it.

| Work per tick | Budget |
| --- | --- |
| Perception: sight checks and noise | 0.4 ms |
| Combat AI for the NPCs that fight | 0.3 ms |
| Hit tests, projectiles, area hits, and the player-attack system | 0.2 ms |
| **Total for combat** | **0.9 ms** |

This leaves 0.3 ms of the 1.5 ms for other full-simulation NPC work. Combat's ray casts and shape casts count here, not against physics, as foot placement's do against animation (ENG-ANIM, Budget).

### Debug drawing

Development builds can draw, through render's debug drawing (ENG-REN, Render API): each NPC's view cone, sight rays, and combat state; noise radii; attack volumes and swept shapes during their hit windows; projectile paths; area hits; and which NPCs hold attack slots on each target.

## Requirements

Accepts that count ticks run at the default 60 ticks per second.

- **ENG-CMB-001** (MUST): When an attack or projectile hits, the engine sends one hit event and applies no consequence beyond its own side effects listed in Hits.
  - Accept: A test volume attack hits a test NPC that already knows the attacker as an opponent; exactly one hit event is sent, and the NPC's components after the tick equal those before, except the attacker's last known position and the tick it was last perceived.
  - Why: Consequences of a hit are the game's (ENG-ENT, Engine and game).
- **ENG-CMB-002** (MUST): A direct hit's event gives the hit point and direction that Hits defines for its hit mode, and names the attacker, the target, the attack or projectile, the weapon if any, and the body part.
  - Accept: Test hits by a volume attack, a swept attack, and a projectile on a still test NPC each produce an event with these fields set; each hit point is within 1 cm, and each direction within 1°, of the values the test computes by the rule in Hits.
- **ENG-CMB-003** (MUST): An attack hits each entity at most once.
  - Accept: A test target stays inside a volume attack's volume for all 12 ticks of its hit window; exactly one hit event names it.
- **ENG-CMB-004** (MUST): A melee attack hits only in its hit window, from the tick of `hit_start` through the tick of `hit_end`.
  - Accept: Test targets enter a volume only in the tick before `hit_start`, only in the tick of `hit_start`, only in the tick of `hit_end`, and only in the tick after `hit_end`; only the second and third are hit.
- **ENG-CMB-005** (MUST): A volume attack doesn't hit through the world layer.
  - Accept: A test target inside a volume but behind a 0.2 m wall is not hit; the same target with the wall removed is.
- **ENG-CMB-006** (MUST): A swept weapon hits a target that its hit shape passes through between two ticks.
  - Accept: A test swing moves the blade tip 0.5 m per tick; a 0.3 m-radius capsule placed so that the blade lies on either side of it in two consecutive ticks, and touches it in neither, is hit in 100 of 100 placements.
- **ENG-CMB-007** (MUST): Hit results don't depend on the camera.
  - Accept: A scripted fight between two NPCs with swept attacks on a 25° slope is run twice, with the camera 5 m and 60 m from it; both runs send the same hit events in the same ticks, with hit points within 1 mm.
  - Refs: ADR-0023
- **ENG-CMB-008** (MUST): A hit event names the body part whose height band contains the hit point.
  - Accept: On a 1.8 m capsule whose `head` band is the top 15 %, a hit at 1.65 m names `head`, and hits at 1.0 m and 1.5 m name the band below.
- **ENG-CMB-009** (MUST): A projectile does not pass through thin geometry at any speed.
  - Accept: 1,000 test projectiles at 100 m/s, at random angles up to 80° from the normal, toward a 5 cm wall all hit the wall.
- **ENG-CMB-010** (MUST): A projectile moves by its velocity, gravity scale, and drag, integrated once per tick in the order Projectiles gives.
  - Accept: Test projectiles launched horizontally at 50 m/s, one with gravity scale 1 and no drag and one with gravity scale 1 and drag 0.5, each hit flat ground within 1 cm of the point that integration predicts.
- **ENG-CMB-011** (MUST): A projectile never hits its attacker.
  - Accept: A test NPC shoots 100 projectiles at random directions from a socket inside its own capsule; no hit event names it as the target.
- **ENG-CMB-012** (MUST): A projectile whose entry leaves an item, and that hits a character, leaves one stack carried by that character.
  - Accept: A test arrow that hits an NPC leaves exactly one arrow carried by the NPC.
- **ENG-CMB-013** (MUST): A projectile that reaches its longest flight time despawns without a hit event.
  - Accept: A test projectile with a 2 s longest flight time fired into open sky despawns in tick 120 after its release, and no hit event names it.
- **ENG-CMB-014** (MUST): An area hit sends one hit event per character and loose object that overlaps its sphere and whose center has a clear line from the sphere's center, and none for others.
  - Accept: A 4 m area hit with test NPCs of 0.3 m radius whose centers are at 2 m, at 4.2 m, at 4.4 m, and at 2 m behind a wall sends hit events for the first two only.
- **ENG-CMB-015** (MUST): An NPC never takes as an opponent an entity that the hostility check doesn't call hostile.
  - Accept: With the default hostility check, a test NPC that sees the player for 60 s and is hit by them 10 times stays Calm.
- **ENG-CMB-016** (MUST): An NPC sees an entity only within its sight distance and view cone, with a clear line of sight.
  - Accept: A hostile test target placed inside the cone and distance in the open, outside the cone, beyond the distance, and inside both but behind a wall is perceived only in the first case, within 4 ticks.
- **ENG-CMB-017** (MUST): A perceiving NPC within a noise's radius hears it without a line of sight; one outside doesn't.
  - Accept: A noise of radius 10 m caused by a hostile entity, behind a wall from two test NPCs at 9 m and 11 m, makes the first Alerted within one tick of the tick it is sent, and leaves the second Calm.
- **ENG-CMB-018** (MUST): Being hit counts as seeing the attacker.
  - Accept: A test NPC facing away from a hostile attacker it can't see enters Fighting against it after its reaction time, once hit.
- **ENG-CMB-019** (MUST): No more NPCs make melee attacks on one target at a time than the attack slot limit.
  - Accept: 10 test NPCs fight the player with a limit of 2 for 60 s; in no tick do more than 2 hold a melee attack on the player, and every one of the 10 attacks at least once, since freed slots go to the longest waiting.
- **ENG-CMB-020** (MUST): An NPC's routine doesn't move it while it isn't Calm or has a known opponent, and it walks to its current period's position on returning to Calm.
  - Accept: A test NPC whose period changes during a fight stays in the fight; within 60 s of returning to Calm it is within 2 m of the new period's position.
- **ENG-CMB-021** (MUST): Combat's engagement reason is on an NPC exactly while one of Engagement's four conditions holds.
  - Accept: Each condition alone holds the `combat` reason, tested separately, and the reason is gone in the tick after it ends: a known opponent during the reaction time, Fighting or Searching, a swept attack, and a reduced NPC hit within the last 60 ticks. An Alerted test NPC with no known opponent doesn't hold it.
- **ENG-CMB-022** (MUST): An NPC keeps its opponent until another is closer by the opponent margin.
  - Accept: Two hostile test targets whose distances to the NPC oscillate within 1 m of each other for 30 s never cause a change of opponent; moving one 3 m closer causes exactly one.
- **ENG-CMB-023** (MUST): Combat AI starts only attacks whose distance range fits and whose cooldown has passed.
  - Accept: A test NPC wielding a spear with a thrust for 1–3 m and a 5 s cooldown, and a lunge for 3–5 m, at 4 m from a still opponent, never starts the thrust; at 2 m, it starts no two thrusts less than 5 s apart.
- **ENG-CMB-024** (MUST): While a registered flee check returns true, the NPC moves away from its opponent and starts no attack.
  - Accept: A test game's flee check returns true for a test NPC; over 10 s its distance from its opponent grows in every second, and it starts no attack.
- **ENG-CMB-025** (MUST): A game can replace the engine's combat AI systems and the player-attack system with its own, which use only the Rust API.
  - Accept: A test game removes the engine's systems and registers its own minimal AI that uses only the operations in Rust API; in the benchmark scene, its NPCs fight the player for 60 s with hits, slots, and engagement working, with no errors, and no engine system starts an attack.
  - Refs: ADR-0024
- **ENG-CMB-026** (MUST): A load restores each NPC's combat state and known opponents with their last known positions.
  - Accept: A test save is made while an NPC is Searching for an opponent that went around a corner; after a load, the NPC is Searching toward the same last known position, within 1 cm.
- **ENG-CMB-027** (MUST): Projectiles in flight are not saved.
  - Accept: A test save with 5 projectiles in flight is loaded; no projectile entity exists, and none of them sends a hit event.
- **ENG-CMB-028** (MUST): Knockback moves a character through the controller and decays to zero.
  - Accept: Knockback of 8 m/s on open flat ground moves a test character the distance a tick-by-tick integration of the decay predicts, within 1 cm, and its knockback velocity is 0 after 0.3 s; the same knockback toward a wall 0.5 m away stops the character at the wall.
- **ENG-CMB-029** (MUST): The engine never knocks a character back on its own.
  - Accept: In a 60 s test fight of the test game with its knockback calls removed, no character's movement intent has an external velocity in any tick.
- **ENG-CMB-030** (MUST): The player-attack system starts the wielded weapon's attack that matches the input, or the character entry's when nothing is wielded.
  - Accept: With a sword wielded whose attacks are `slash` (primary) and `thrust` (alternate), pressing attack starts `slash` and alternate attack starts `thrust`; with nothing wielded and an unarmed `punch` (primary), attack starts `punch`.
- **ENG-CMB-031** (MUST): `provoke` makes the target a known opponent at once if the hostility check calls it hostile, and does nothing otherwise.
  - Accept: `provoke` on a Calm test NPC with a hostile target makes it Fighting against that target after its reaction time; with a target that isn't hostile, it stays Calm.
- **ENG-CMB-032** (MUST): `calm` returns an NPC to Calm and makes it forget all opponents.
  - Accept: `calm` on a Fighting test NPC whose opponent is out of sight makes it Calm in that tick, with no known opponents, and it stays Calm for 10 s.
- **ENG-CMB-033** (MUST): The cooker rejects an attack that lacks the data its hit mode needs.
  - Accept: A test content set with a weapon that allows a swept attack but has no hit shape, a character entry that lists a swept attack, a projectile attack without a projectile entry, and a volume attack without a volume fails to cook with four errors, each naming the entry.
- **ENG-CMB-034** (MUST): An attack whose cue lacks the `hit_start`, `release`, or `area_event` it needs never makes that hit, and development builds log one warning per clip set and cue.
  - Accept: A test NPC repeats such an attack 20 times against a target inside its volume; no hit event is sent, and the log holds exactly one warning naming the clip set and cue. A projectile attack whose cue lacks `release` releases nothing, with one warning.
- **ENG-CMB-035** (MUST): A changed attack entry applies to an attack in progress from the next tick, within the hot-reload budget.
  - Accept: Enlarging a test attack's volume during a hit window, with a target just outside the old volume and inside the new one, hits the target within ENG-GOAL-008's budget, and doesn't hit targets already hit again.
- **ENG-CMB-036** (SHOULD): Combat stays within its share of the AI and NPCs budget.
  - Accept: In a capture of the benchmark scene, the mean of the combat timers is at most 0.9 ms per tick, and the AI and NPCs timer at most 1.5 ms.
- **ENG-CMB-037** (MUST): An area hit's event gives the hit point nearest the area's center, the direction from the center, the body part of that point, and its distance from the center.
  - Accept: A 4 m area hit centered 2 m in front of a standing test NPC, at chest height, sends an event whose hit point lies on the capsule within 1 cm of the nearest point, whose direction is within 1° of the line from the center, and whose distance is within 1 cm of the expected 1.7 m.
- **ENG-CMB-038** (MUST): A projectile's direct target gets no area hit event from the same projectile.
  - Accept: A test fireball with a 3 m impact area hits an NPC directly beside a second NPC; the first gets exactly one event, a direct hit, and the second gets one area hit event.
- **ENG-CMB-039** (MUST): An area hit never hits its attacker unless the entry sets `hits_attacker`.
  - Accept: A test ground slam with a 3 m area around its attacker sends no event naming the attacker; the same entry with `hits_attacker` set sends one.
- **ENG-CMB-040** (MUST): An attack whose `ammo` the attacker doesn't carry is unavailable, and starting it changes nothing.
  - Accept: A test NPC with no arrows never starts its bow attack in 60 s; the player pressing attack with a bow and no arrows starts no cue and removes nothing.
- **ENG-CMB-041** (MUST): A projectile attack removes one `ammo` item and releases its projectile at its cue's `release` event, from the attack's socket.
  - Accept: A test bow attack with 10 arrows carried leaves 9 after one attack, and the projectile's first position is within 1 cm of the socket in the tick that sends `release`, not earlier.
- **ENG-CMB-042** (MUST): An attack whose cue is replaced ends at once: its window closes and its attack slot is released.
  - Accept: A test game requests a stagger cue on an NPC in the middle of a melee hit window; the window sends no hit after that tick, and another NPC waiting for the slot takes it within 1 s.
- **ENG-CMB-043** (MUST): Hit tests and projectiles hit NPCs on the reduced update, and a hit moves such an NPC to full simulation by the next tick, unless engaged NPCs nearer the player fill the NPC budget.
  - Accept: In a crowd of 80 test NPCs with the NPC budget full, a projectile aimed at a visible reduced NPC 15 m away hits it, and that NPC is fully simulated in the next tick.
- **ENG-CMB-044** (MUST): An attack sends at most one world hit event per world target, and a swept weapon tests nothing more after touching the world layer.
  - Accept: A test swept attack whose blade enters the terrain for 8 ticks of its window sends exactly one terrain hit event and no hit on a target placed in the blade's later path.
- **ENG-CMB-045** (MUST): An NPC drops a known opponent that is inert, destroyed, no longer live, or no longer hostile, at its next sight check.
  - Accept: A test NPC fighting an NPC that a test effect marks inert drops it within 4 ticks and, with no other opponent, enters Searching; one whose opponent the hostility check stops calling hostile does the same.
- **ENG-CMB-046** (MUST): An NPC that leaves full simulation or unloads returns to Calm and forgets its opponents.
  - Accept: With the NPC budget full of engaged NPCs, the farthest Fighting test NPC that loses its place is Calm with no known opponents in the same tick, and its routine moves it within 1 s.
- **ENG-CMB-047** (MUST): Combat timers count simulation ticks, so a time skip doesn't advance them.
  - Accept: A test NPC Searching with 20 s of search time left is still Searching, with 20 s left, after a time skip of 2 in-game hours.
- **ENG-CMB-048** (MUST): An NPC enters Fighting only once its reaction time has passed after it gains a known opponent.
  - Accept: A test NPC with a reaction time of 0.5 s that sees a hostile target enters Fighting between tick 30 and tick 34 after the target enters its view, not earlier; if the target leaves its sight and is dropped before then, it doesn't enter Fighting.
- **ENG-CMB-049** (MUST): While an attack fits, an NPC starts one with the per-tick probability that gives its `aggression` per second.
  - Accept: Over 1,000 test runs of an NPC with `aggression` 0.5 whose attack fits from tick 0, 50 % ± 5 % have started an attack by tick 60.
- **ENG-CMB-050** (MUST): An NPC switches to another equipped weapon once no available attack of its wielded weapon has fit for its weapon switch time and the other weapon has one that fits.
  - Accept: A test NPC wielding a bow (5–30 m) with a sword (0–2 m) equipped and a weapon switch time of 1 s, whose opponent closes to 1 m and stays there, wields the sword between 1 s and 1.5 s later.
- **ENG-CMB-051** (MUST): Ending combat removes only combat's engagement reason.
  - Accept: A test NPC in a conversation that also fights returns to Calm after `calm`; its `Engaged` still holds the conversation reason and it stays fully simulated until the conversation ends.
  - Refs: ENG-SIM
- **ENG-CMB-052** (MUST): An Alerted or Searching NPC walks to its search point, which the latest hostile noise or the last opponent's last known position sets.
  - Accept: A test NPC that hears a hostile noise 15 m away comes within 2 m of its point within 10 s; a test NPC whose opponent disappears around a corner comes within 2 m of the opponent's last known position within 10 s, and a hostile noise during that search sends it to the noise instead and restarts its search time.
- **ENG-CMB-053** (MUST): While aiming, the player's projectile attacks fly toward the aim point, or toward a point 500 m along the camera ray if it hits nothing.
  - Accept: Aiming at a wall 30 m away, a test arrow with gravity scale 0 hits within 5 cm of the aim point; aiming at the sky, its direction is within 0.1° of the camera ray toward the 500 m point.
- **ENG-CMB-054** (MUST): A player attack pressed during an attack is buffered once and starts when the current attack ends.
  - Accept: Pressing attack 3 times during one test slash starts exactly one more slash, in the tick after the first ends. Pressing attack and then alternate attack starts the alternate attack; a buffered attack still on cooldown when the slash ends is discarded.
- **ENG-CMB-055** (MUST): The `noise` effect sends a noise event at the entity's position, caused by it.
  - Accept: A `noise(entity, 8)` effect on a hostile test entity alerts a test NPC at 7 m within one tick, and not one at 9 m.
- **ENG-CMB-056** (MUST): A changed projectile entry applies to projectiles in flight from the next tick.
  - Accept: Changing a test projectile entry's gravity scale from 1 to 0 makes the vertical speed of a projectile already in flight constant from the next tick.
- **ENG-CMB-057** (MUST): Hostility is checked in each direction separately.
  - Accept: With a test hostility check under which a guard is hostile to a thief but not the reverse, the guard fights the thief, and the thief, seeing the guard and being hit by it, stays Calm.
- **ENG-CMB-058** (MUST): A projectile whose entry leaves an item, and that hits something other than a character, leaves one stack as a loose object at the hit point.
  - Accept: A test arrow that hits a wall leaves exactly one arrow loose object whose first position is within 0.5 m of the hit point.
- **ENG-CMB-059** (MUST): An attack ends at once when its attacker despawns, is marked inert, or leaves full simulation, and releases its attack slot.
  - Accept: A test NPC marked inert in the middle of a melee hit window sends no hit after that tick, and another NPC waiting for the slot takes it within 1 s.
- **ENG-CMB-060** (MUST): `in_combat` is true exactly while an NPC is Fighting or Searching.
  - Accept: A condition `in_combat(npc)` evaluated every tick of a scripted fight is true in every tick the test NPC is Fighting or Searching and false in every other.
- **ENG-CMB-061** (MUST): A changed combat style applies to the NPCs using it from the next tick.
  - Accept: Doubling a test combat style's `preferred_distance` moves an NPC waiting for an attack slot to within 0.5 m of the new distance within 5 s.
- **ENG-CMB-062** (MUST): Removing an attack entry ends its attacks in progress, with one warning.
  - Accept: Removing a test attack during its hit window sends no further hit from it, and the log holds exactly one warning naming the entry.
- **ENG-CMB-063** (MUST): Starting a swept attack engages its attacker until the attack ends, whatever its combat state.
  - Accept: A test game's own system starts a swept attack, through the Rust API, for a Calm NPC 60 m from the camera; the NPC's `Engaged` holds the `combat` reason in every tick of the attack and not after it ends.
  - Refs: ADR-0023
- **ENG-CMB-064** (MUST): An NPC from the reduced update that is hit stays fully simulated, with the NPC budget full, long enough to fight back.
  - Accept: In a crowd of 80 test NPCs with the budget full, a hostile NPC on the reduced update 15 m from the player is hit by the player's arrow; 2 s later it is still fully simulated and Fighting the player.
- **ENG-CMB-065** (MUST): From the tick an NPC gains a known opponent, its routine stops moving it and it turns to face the opponent.
  - Accept: A walking test NPC with a 1 s reaction time that sees a hostile target moves less than 0.1 m during its reaction time, and faces within 10° of the target by its end.
- **ENG-CMB-066** (MUST): A load restores an attack in progress, so the attack doesn't hit a target it hit before the save.
  - Accept: A test save is made in the hit window of a swing that has hit one target that stays in the swing's path; after a load, the remaining ticks of the window send no hit event for that target.
- **ENG-CMB-067** (MUST): A load restores combat timers and cooldowns.
  - Accept: A test NPC saved with 3 s of an attack's cooldown left and 10 s of search time left, after a load, doesn't start that attack for 3 s ± 1 tick and returns to Calm after 10 s ± 1 tick.
- **ENG-CMB-068** (MUST): A load adds combat's engagement reason again wherever it held when saved.
  - Accept: After loading a test save taken with 3 NPCs Fighting and 1 Searching, all 4 have `Engaged` with the `combat` reason in the first tick.
- **ENG-CMB-069** (MUST): The same starting state and scripted input give the same hit events at any frame rate.
  - Accept: The benchmark scene's fight, without streaming, run with frame caps of 30 fps, 60 fps, and none, sends the same hit events in the same ticks with identical fields in all three runs over 3,600 ticks.
  - Refs: ENG-ARCH-002
- **ENG-CMB-070** (MUST): An Alerted or Searching NPC returns to Calm once its search time passes without a known opponent.
  - Accept: A test NPC with a search time of 10 s that loses its opponent is Searching for 10 s ± 1 tick and then Calm.
- **ENG-CMB-071** (MUST): A noise makes no new known opponent.
  - Accept: A test NPC that hears a hostile noise from an entity it has never seen becomes Alerted, with no known opponent, until it sees the entity.
- **ENG-CMB-072** (MUST): A weapon's reach scales the volumes of its attacks.
  - Accept: A test volume attack whose box reaches 2 m in front hits a target 2.9 m away when the weapon reach is 1.5, and misses it when the reach is 1.
- **ENG-CMB-073** (MUST): An attack with `area` and `area_event` makes its area hit at that clip event of its cue.
  - Accept: A test ground slam whose `area_event` is `impact` sends its area hit events in the tick its cue sends `impact`, and in no other tick.
- **ENG-CMB-074** (MUST): An NPC wields a weapon on entering Fighting and stows it on returning to Calm.
  - Accept: A test NPC with a sword equipped has the wield mark on the sword in the tick after entering Fighting, and has none in the tick after returning to Calm.
- **ENG-CMB-075** (MUST): Hit tests ignore hostility.
  - Accept: With the default hostility check, under which nothing is hostile, a test player's swing hits an NPC standing in it, and a test fireball's area hits two bystanders.
- **ENG-CMB-076** (MUST): An attack never hits its own attacker directly.
  - Accept: 100 test swept and volume attacks whose shapes start inside the attacker's capsule send no hit event naming the attacker.
- **ENG-CMB-077** (MUST): A swept cast ignores a world overlap it starts in, and counts only world contact it moves into.
  - Accept: A test swing whose blade rests 2 cm in the ground at `hit_start` and then rises sends no terrain hit, and hits a target later in its path.
- **ENG-CMB-078** (MUST): Inert characters are not hit.
  - Accept: 100 test projectiles fired at an inert NPC's body pass through it and hit the wall behind it.
- **ENG-CMB-079** (MUST): An attack sends at most one hit event per entity across its direct hits and its area hit.
  - Accept: A test swept attack with an `area` at `hit_end` hits an NPC directly; that NPC gets no area event, and a second NPC in the area gets one.
- **ENG-CMB-080** (MUST): An attack's cooldown binds every attacker, the player included.
  - Accept: The player starting a test attack with a 2 s cooldown, pressing its input every tick, starts it again 2 s ± 1 tick after the first start, not sooner.
- **ENG-CMB-081** (MUST): A Fighting NPC with no attack keeps its preferred distance and never attacks.
  - Accept: A test NPC whose entry lists no attack and carries no weapon, Fighting the player for 30 s, stays within 1 m of its preferred distance once there and starts no attack.
- **ENG-CMB-082** (MUST): Knockback adds to a root-motion displacement instead of being replaced by it.
  - Accept: A test character knocked back by 5 m/s sideways during a root-motion lunge moves sideways by the knockback's distance within 1 cm while covering the lunge's distance forward.
- **ENG-CMB-083** (MUST): Hit tests find NPCs on the reduced update at the positions of their last reduced update.
  - Accept: A test projectile aimed at a reduced NPC's position from its last update hits it, and one aimed 1 m beside it misses.

## Open questions

None.

## References

None yet.
