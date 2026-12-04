---
id: ENG-SIM
title: Time and simulation
status: review
summary: The in-game clock, daily routines, how NPCs are selected for full simulation, how all other NPCs stay plausible while live and while unloaded, routine suspension, time skips, and how routines yield to world state.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-LOOP, ENG-DATA, ENG-WORLD, ENG-SAVE, ENG-ENT, ADR-0003, ADR-0014]
---

# Time and simulation

## Purpose

A living world needs time that passes and NPCs whose days follow it, without simulating every NPC in the world on every tick. This spec defines the in-game clock, the daily routine as content, which NPCs get full simulation, and how every other NPC stays where its routine places it when the player meets it (ENG-GOAL-019).

## Scope

- In: the in-game clock, time skips, daily routines and their content form, selection for full simulation (ENG-GOAL-028, ENG-GOAL-035), plausible simulation of live and unloaded NPCs, the switch between them, how routines react to world state, what this spec needs from routes, and the query functions and effect types these need.
- Out: lighting and drawing the day-night cycle, which reads the clock's time of day (rendering spec); collision, character movement, and pathfinding (physics and movement spec); activity animation (animation and effects spec); combat AI (combat spec); conversations (dialogue and quests spec); calendars and the rules of any one game.

## Design

### Simulation levels

Every NPC is at one of three levels, unless it is inert, a state outside the levels:

| Level | Applies to | What it does |
| --- | --- | --- |
| Full simulation | Up to the NPC budget (see Selection for full simulation) | Every tick: complete behavior. |
| Reduced simulation | Other live NPCs | A coarse update along its route (see Reduced simulation). |
| Not simulated | Stored and pristine NPCs | Nothing runs (ADR-0014). See Unloaded NPCs. |
| Inert | NPCs a game has marked inert, live or not | Nothing runs, and nothing here applies to them. See Inert NPCs. |

Reduced and unloaded together are plausible simulation. An NPC with no routine has no plans and nothing here moves it, but selection counts it like any other.

An NPC is any entity spawned from a `character` entry, other than the player.

### In-game clock

The clock is a day counter and a time of day, held in a resource that belongs to world state. The game sets how many clock hours a day has, and the **clock rate**, a whole number of clock seconds per real second, at registration. The rate stays constant for the whole run. Only the test hook can change it, which is how ENG-GOAL-019's accelerated test runs. This doesn't speed up the simulation: ticks still run at real time (ENG-LOOP, Tick debugging), and only the clock moves faster.

It is one clock for the whole world, so a region crossing doesn't touch it (ENG-WORLD-002). Like everything that advances in ticks, it stands still in Paused and Hold, and at the load of a save it continues from the saved value.

The engine has no weeks, months, or seasons. A game adds its calendar as query functions over the day counter, and routines use those in conditions, so no game's calendar leaks into the engine. The cost is a few lines of Rust per game.

Rendering reads the time of day as a fraction of a day to draw the day-night cycle.

A day has 24 clock hours by default, of 60 minutes. The default rate is 30, so a day lasts 48 real minutes. The game sets the day and time a new game starts at, by default day 1 at 08:00. Because the clock must not drift across frame rates (ENG-ARCH-002), it counts in integers: each tick adds the clock rate times 1,000 clock milliseconds, divided by the tick rate; the whole quotient advances the clock, and the remainder is carried to the next tick and saved with the clock.

### Daily routines

A routine lives in the character entry that defines the NPC (ENG-ENT, Entity definitions). It is a list of **day plans**, sub-entries with an optional condition. Each plan is a list of **periods**, each with a start time, a role, and an activity. A **role** is a name for a place in the NPC's day, such as `post` or `bed`:

```toml
[[character]]
id = "guard"
name = "Guard"
body = "characters/human"

[[character.plans]]
id = "festival"
when = "vars.world.festival"
periods = [
  { at = "10:00", role = "square", activity = "watch" },
  { at = "23:00", role = "bed", activity = "sleep" },
]

[[character.plans]]
id = "normal"
periods = [
  { at = "06:00", role = "post", activity = "stand_guard" },
  { at = "22:00", role = "bed", activity = "sleep" },
]
```

Each placement binds the roles to markers in a new `roles` field of its entity, so ten guards share one routine and each has their own post and bed. A marker is named as a placed entity, `<place entry>#<name>`, or by its bare name when it is in the same place entry:

```toml
roles = { post = "gate_west", bed = "barracks#bunk_3", square = "market#stall_row" }
```

A role the routine names and the placement doesn't bind is invalid content. Two different character entries that want one routine must each hold a copy; a shared kind can be added later without changing existing content.

The character entry may set `pace`, the NPC's walking speed in meters per second, which must be positive; the default is 1.4 m/s. A fully simulated NPC's capsule walks at it too, unless the entry's `movement` table sets a walking speed (ENG-PHYS, Character movement).

A spawned NPC has no placement, so it has no roles. It ignores its entry's routine, and game code or AI drives it. Spawned reinforcements therefore keep no schedule, and a resident who arrives late is placed in a conditional area (ENG-ENT, Entity definitions).

The NPC's **current plan** is the first whose condition holds. The **current period** is the latest one that has started today, or before the first start time, the plan's last period, so a day wraps around. A routine's result therefore depends only on the clock and on world state, as ADR-0014 requires.

A live NPC's plan is rechecked at period changes, by the routine refresh effect, and when hot reload changes its entry (see Saves and hot reload), as with conditional areas (ENG-WORLD, Conditional areas). A quest step that changes a variable therefore doesn't turn an NPC around in front of the player mid-period unless it runs the refresh. An unloaded NPC has no plan between derivations: each one reads current world state, so a change reaches it at once, where nobody sees it. An NPC that spawns takes its plan from that derivation, and follows the live rule from then on.

An NPC on its way walks. At its marker it does its period's activity, and one that spawns there starts it at once, with no walk.

An NPC sets off at its period's start time and arrives when the walk is done. No travel-time estimate is needed, and an NPC on its way counts as following its routine, so the position ENG-GOAL-019 compares with includes the route. The cost is that a shop opens a little after its period starts, and more than a little at a high clock rate: at the default rate, a 300 m walk takes about two clock hours. Authors allow for that, and the cooker warns when a walk doesn't fit in its period.

A period's `at` time is a string `HH:MM` inside the game's day, and no two periods of a plan start at the same time. A plan without a condition must come last, so an NPC always has a plan, and a routine that doesn't end with one is invalid content. A plan holds at least one period. A role's marker lies in the region of the NPC's placement, so a routine never crosses regions. An NPC an effect moved to another region stays where it is, with one warning, until an effect moves it back or suspends its routine. An activity is an entry of an engine content kind, whose fields the animation and effects spec defines.

### When world state gets in the way

The engine doesn't guess. Routines react through authored day plans, which are the routine's world-state rules that ENG-GOAL-019 excepts:

| Case | What happens |
| --- | --- |
| The NPC is destroyed | It stays gone. Nothing spawns (ENG-WORLD, Spawning). |
| A game's rules say the NPC died | The engine has no death. The game marks it inert (see Inert NPCs). |
| A quest moved the NPC | A plan whose condition reads that quest's state says where it is now. |
| The way is blocked, for example by a locked door | If an author wrote a plan for it, that applies. If not, a fully simulated NPC waits at the point it can reach that lies closest to its marker in a straight line, and an unloaded NPC is placed as its route says. |

The last row is a visible inconsistency: an NPC can be found behind a door that was locked before it got there. Testing real paths would need route data at full detail for areas that aren't loaded, and ADR-0014 keeps that cost out. An author who cares writes a plan for it.

### Selection for full simulation

Selection follows ENG-GOAL-028 and ENG-GOAL-035. It reruns a few times per second, and fills the NPC budget in this order:

1. **Engaged NPCs**, wherever they are, take their places at once, from the farthest NPC that isn't engaged. If more are engaged than the budget allows, the nearest get places. Adding the first engagement reason to an NPC triggers a selection run at the next tick boundary that applies only this step, so an engaged NPC is fully simulated from the next tick.
2. **NPCs inside the radius** fill the remaining places in order of their **rank**: their distance, less the **selection margin** for an NPC already fully simulated. One that is fully simulated therefore keeps its place until a rival inside the radius is closer by the margin, so two NPCs at nearly equal distance don't swap.
3. **NPCs in the margin band**, further than the radius but within the radius plus the margin, rank after every NPC inside the radius, and only those already fully simulated keep their places, while places remain. So an NPC walking along the radius with room in the budget doesn't flip between levels. An NPC enters full simulation only from inside the radius, and beyond the band it leaves.

Distances for selection are 3D, from the player. An exact tie anywhere goes to the lower persistent ID. Inert NPCs never qualify.

An NPC is **engaged** while the transient `Engaged` component on it holds at least one **engagement reason**, such as `conversation` or `combat`. Whatever engages an NPC adds its own reason and removes only that reason, so one engager never ends another's engagement: the dialogue and quests spec and the combat spec define when, and game code can add reasons of its own (ADR-0025).

The margin is 5 m, and selection reruns every 15 ticks. The radius is a game setting, by default 40 m.

### Reduced simulation

An NPC can be loaded and visible yet outside full simulation, for example beyond the radius or past the budget in a crowded town. It must neither freeze nor jump, so it follows its route on a coarse update, with cheap animation and no AI, avoidance, or reactions. If something engages it, it moves up at once (see Selection for full simulation).

Its route comes from the route graph (see Routes), and it ignores collision. So a reduced NPC can pass through another NPC or a closed door. The nearest NPCs are fully simulated, so it happens no closer than the last of them, which in a crowd can still be in plain view.

An NPC updates at 4 Hz, staggered across ticks, with animation advanced from its speed. Reduced simulation shares the AI and NPCs budget (ENG-ARCH, Frame budget), with about 0.3 ms per tick for 200 NPCs. The walking pace is the character entry's `pace` (see Daily routines).

### Unloaded NPCs

Nothing runs for an unloaded NPC (ADR-0014). Its **derived position** follows from its routine:

1. Take the current plan and period.
2. Divide the clock time since the period started by the clock rate, which gives the real time the NPC has walked.
3. Multiply that by its pace, and go that far along the route from the previous period's marker to the current one. Past the route's end, it is at the marker.

The derived position decides the NPC's holder (ENG-WORLD, Area record): at rest, the area of its marker; on the way, the nearest area in the area table.

Derivation runs on the main thread, so it may read nothing that isn't in memory. Character entries are (ENG-ENT, Entity definitions), but a place entry that holds a role's binding or a marker may not be. A cooked **routine table** therefore holds, for each placed NPC with a routine, its role bindings and the position of each marker. It is built with the area tables and loads at Boot. The named-entity table stays as ENG-ENT defines it. Routines read marker positions only from this table, so moving a marker entity at run time doesn't change a routine.

A cooked **visitor list** on each area names the routine NPCs that can stand in it, or whose routes pass within its load distance. It is built with the routine table. Derivation runs on those NPCs, and on a stored NPC the area holds, except suspended and inert ones and one a save left in a fight (see Saves and hot reload):

- **At an area's spawn**: just before it spawns, the world layer derives each one, in the slices of spawning. An NPC that belongs elsewhere doesn't spawn, and its holder and state stay unchanged, even when it is held by the spawning area and belongs in an unloaded one; the holder rule applies only to an NPC moved into a loaded area. An NPC that belongs here is moved here with ENG-WORLD's operation for moving a stored entity, and spawns at its derived position.
- **While areas are loaded**: a rolling check derives the unloaded NPCs in loaded areas' visitor lists. An NPC whose derived position has come within the **arrival distance** of the focus, just past the region's view distance, spawns there and walks on under reduced simulation. Its holder follows ENG-WORLD's rules for a moving live entity. The player sees people walk into town at dawn.

The view distance bounds what the player can see (ENG-WORLD, Beyond the loaded areas), so an arrival needs no line-of-sight test. The exception is an NPC whose route starts inside the view distance, in a sealed area with a short load distance. It appears at its route's start, in that area's doorway, which is the cost of the short distance.

A route stretch beyond every area's load distance is on no list, so a traveler there stays unloaded until it nears an area, and a player on that road doesn't meet it. The NPC is still right wherever it is met. The cooker warns about such a stretch, and an author who wants travelers there gives the road a place entry, such as a few signposts.

The cooker adds the visitors' assets to the area's asset list, so an arrival doesn't wait for assets, at the cost of memory for NPCs who aren't there at the moment. The cooker's worst-case report includes them.

Query functions must answer alike for a loaded and an unloaded NPC (ENG-ENT, Entities that aren't loaded). So entity access returns the derived position when it reads the `Transform` of an unloaded NPC with a routine. Inside a plan's condition, a position query reads the stored position instead, and `on_plan` is invalid content, so two NPCs' routines can't depend on each other in a cycle.

A move makes a pristine NPC stored, with an entry in the area record, like any other move. An NPC near no area the player has been to stays pristine, so world state keeps growing with what the player changed (ENG-SAVE, Area and destroyed records).

One derivation takes at most 20 µs on the reference machine. The rolling check runs at most 5 per tick, which is 0.1 ms of the content logic budget and reaches 300 listed NPCs about once per second; a longer list takes longer. The arrival distance is the view distance plus 10 m. The route is the one for the previous period in the current plan, even if the NPC actually came from elsewhere, and a plan with one period has no route. A live NPC that a period change sends into an unloaded area walks on until it is stored, by ENG-WORLD's rules. A stored NPC's `Transform` is stale until it next spawns, and nothing reads it but entity access.

### Switching levels

| Change | What happens |
| --- | --- |
| Reduced to full | Keeps its position and goal. Full behavior takes over at the next tick, with no teleported mark. |
| Full to reduced | Keeps its position and goal. Its route starts from the nearest point on the route graph. |
| Live to unloaded | Ordinary unloading (ENG-WORLD, Spawning). |
| Unloaded to live | Spawns as Unloaded NPCs says. It starts at reduced simulation, and selection may raise it at its next run. |

An NPC doesn't change position at a switch, so no switch shows.

### Routine suspension

Some NPCs must leave their routine for a while: during a conversation, or as a companion following the player. A plan can't express this, because a plan names places.

An effect or game code **suspends** an NPC's routine, and another **releases** it. While suspended, the routine moves it no longer. Derivation skips it, so an unloaded suspended NPC stays where it was stored, and a game system or AI decides what it does. On release, a live NPC walks from where it is to its current period's marker, with full pathfinding if it is fully simulated and along the route graph if it is reduced. A stored NPC takes its derived position at its next derivation, with no walk.

The engine never suspends a routine on its own. So whether a conversation holds an NPC against its routine stays each game's rule, and the dialogue and quests spec gives a game the means.

The cost is that a forgotten release leaves an NPC stuck, so development builds warn about an NPC suspended longer than a set time.

A suspended NPC stays eligible for full simulation, so a companion keeps its AI. At reduced simulation it stands still, since it has no route to follow.

Suspension is a persistent component, registered as `suspended`, so it is saved. Suspending twice is the same as once, and releasing an NPC that isn't suspended does nothing. The warning comes after one in-game day.

### Inert NPCs

The engine has no health or death (ENG-ENT, Engine and game), and a dead character's entity stays until game logic removes it (ENG-ENT, Transfers). An effect or game code therefore marks such an NPC **inert**: its routine stops, derivation skips it, it never qualifies for selection, and no reduced update runs for it. Corpses after a battle therefore don't take places in the NPC budget or walk away. It stays where it is, and can be marked active again, for games with resurrection.

Inertness is a separate state from suspension because a suspended NPC still needs simulation, and an inert one needs none.

Inertness is a persistent component, registered as `inert`, so it is saved. It wins over suspension, and marking an NPC inert also removes `Engaged` with all its reasons.

### Time skip

The time skip effect jumps the clock forward, for sleeping, waiting, or travel that costs time. It moves the clock in one step, and goes only forward:

1. It runs as a deferred effect, at a tick boundary, like other effects (ENG-ARCH, Logic in content).
2. Live NPCs that are not suspended, inert, or engaged are moved to their derived positions, as teleports. Those whose position lies in an unloaded area are stored there.
3. The rolling check runs for every listed NPC at once.
4. It sends one `time_skipped` event with the time skipped, in the tick the clock moves, before the slices of steps 2 and 3 begin, so a game system reads the new clock and the old NPC positions and can catch up.

A skip of no time does nothing. A skip that runs while another is settling waits until that one ends.

Unloaded NPCs elsewhere need nothing, because the next derivation uses the new time.

A skip changes what the player sees all at once, and the engine adds no fade of its own. As with the refresh effect that only removes an area (ENG-WORLD, Conditional areas), a game covers it with its own fade.

Steps 2 and 3 are time-sliced: after each tick's systems, one slice moves or derives up to 25 NPCs, live ones first, so a skip stays deterministic. The game keeps its fade up until the event's slices are done, which a query function reports.

### Routes

The physics and movement spec owns pathfinding. This spec needs the following from it, as a contract:

- A **route graph** for each region, in memory whenever the region is active, whichever areas are loaded. It lets a route be found between any two markers of the region, and it ignores locks and doors.
- The cooker can get the route for each pair of markers a routine uses, to build the visitor lists and to warn about walks that don't fit. The same two markers always give the same route.
- Those routes are cooked ahead, because the pairs are known, and reading the point at a given distance along one takes at most 5 µs on the reference machine.

Fully simulated NPCs walk with that spec's full pathfinding, and their real path differs from the route graph's by a few meters at most.

### Content interface

Query functions:

| Function | Returns | For an absent entity | Meaning |
| --- | --- | --- | --- |
| `day()` | Integer | Not applicable | The day counter. |
| `hour()` | Integer | Not applicable | The hour of the day. |
| `minute()` | Integer | Not applicable | The minute of the hour. |
| `routine_suspended(entity)` | Boolean | False | Its routine is suspended. |
| `is_inert(entity)` | Boolean | False | It is marked inert. |
| `on_plan(entity, plan)` | Boolean | False | That day plan is its current plan. |
| `time_skip_settling()` | Boolean | Not applicable | A time skip's slices are still running. |

Effect types:

| Effect type | Meaning |
| --- | --- |
| `advance_clock(hours, minutes)` | The time skip. Minutes may exceed 59, so `advance_clock(0, 90)` skips 90 clock minutes. |
| `suspend_routine(entity)` | Suspends its routine. |
| `release_routine(entity)` | Releases it. |
| `set_inert(entity)` | Marks it inert. |
| `clear_inert(entity)` | Marks it active again. |
| `refresh_routine(entity)` | Rechecks its plan now. An unloaded NPC needs none: its next derivation reads current world state. |

The `on_plan` query takes a reference to a character entry's plan as `guard#festival`. A plan is the only part of a routine that content names, because periods change with content.

### Saves and hot reload

A routine has no running state: the current plan and period are derived, so nothing about them is saved and no save refers to a plan or period. Saves hold the clock under its registered name (ENG-SAVE, World state in memory), and suspension and inertness as components. Levels, selection, and route progress are transient. After loading a save, selection starts empty and fills at its first run.

Hot reload therefore keeps no running state, but it must rebuild what is cooked from routines. When a batch changes a routine, a `roles` field, or a marker, the reload job rebuilds the affected routine table entries, visitor lists, and asset lists, and step 2 applies them with the entries (ENG-DATA, Hot reload). The mod cooker rebuilds them with the area tables. A changed routine then takes effect at once: the character kind's reload function rechecks the plan of each live NPC of that entry, and unloaded NPCs follow it at their next derivation.

Reduced simulation, the rolling check, and selection are deterministic from world state, so they keep to reproducibility (ENG-ARCH-002). Arrivals depend on what is loaded, which is excluded from it.

Loading a save spawns areas as usual, so a routine NPC that was live at the save is derived too, and can shift a few meters from its saved position to its route. An NPC that was at rest on its marker doesn't move. The exception is an NPC whose saved combat state holds its routine, because it isn't Calm or knows an opponent (ENG-CMB, Combat AI): it isn't derived, like a suspended one, and spawns where it was saved, so its fight goes on there. This takes place behind the load.

## Requirements

- **ENG-SIM-001** (MUST): The clock advances once per tick, by the amount the clock rate gives, and at no other time except a time skip.
  - Accept: At the default rate and 60 ticks per second, 3600 ticks advance the clock by exactly 30 clock minutes. 600 frames in Paused and in Hold leave it unchanged.
- **ENG-SIM-002** (RETIRED): ENG-ARCH-002's Accept already compares the in-game clock across frame rates.
- **ENG-SIM-003** (MUST): The game sets the day length and the clock rate at registration, as whole numbers; zero panics, naming the value.
  - Accept: A test game with a 30-hour day has `hour()` reach 29. Registering a rate of 0 panics with a message naming the rate.
- **ENG-SIM-004** (MUST): The clock rate stays constant during a run unless the test hook changes it.
  - Accept: With the rate set to 2880 by the test hook, a day of default length passes in 30 s of real time, and ticks stay at their fixed rate. No effect type or query function changes the rate.
- **ENG-SIM-005** (MUST): The clock is saved and loaded exactly.
  - Accept: A save and load at any time gives equal `day()`, `hour()`, and `minute()`, and equal internal clock values.
- **ENG-SIM-006** (MUST): An NPC's current plan is the first of its plans whose condition holds.
  - Accept: A test NPC with two conditional plans and a last unconditional one takes each of them as the variables change, each after a routine refresh.
- **ENG-SIM-007** (MUST): An NPC's current period is the latest that has started, wrapping around midnight.
  - Accept: A plan with periods at 06:00 and 22:00 gives the second period at 23:00 and at 05:00, and the first at 06:00.
- **ENG-SIM-008** (MUST): A role with no binding in the placement is invalid content.
  - Accept: The cook fails with an error naming the placement and the role.
- **ENG-SIM-009** (MUST): A routine whose last plan has a condition is invalid content.
  - Accept: The cook fails with an error naming the entry.
- **ENG-SIM-010** (MUST): A live NPC's plan is rechecked at period changes, by the routine refresh, and on hot reload of its entry, and at no other time, and every derivation reads current world state.
  - Accept: Changing a variable a plan reads mid-period changes nothing for a live test NPC until the next period or a `refresh_routine`. For an unloaded test NPC, `on_plan` shows the new plan at once.
- **ENG-SIM-011** (MUST): An NPC following its routine sets off at its period's start time.
  - Accept: A fully simulated test NPC starts walking within 1 s of the period's start, in real time.
- **ENG-SIM-012** (SHOULD): The cooker warns when a route doesn't fit in the period that walks it.
  - Accept: A test routine with a 10-clock-minute period and a walk that takes longer gives a warning naming the NPC and period.
- **ENG-SIM-013** (MUST): A fully simulated NPC inside the radius keeps its place until a rival inside the radius is closer by the selection margin, unless an engaged NPC takes it.
  - Accept: With 51 NPCs in the radius, two of them oscillating ±1 m around 50th place at 1 Hz, no NPC changes level over 60 s.
- **ENG-SIM-014** (MUST): An exact tie in selection goes to the lower persistent ID.
  - Accept: With 51 NPCs starting unselected and two at equal distance for 50th place, the lower ID is fully simulated, in each of 10 runs.
- **ENG-SIM-015** (MUST): An engaged NPC gets full simulation by the next tick after it is engaged.
  - Accept: With 50 NPCs fully simulated, engaging a reduced NPC in the tick right after a periodic selection run gives it full simulation in the next tick, and exactly 50 remain.
- **ENG-SIM-016** (MUST): With room in the budget, a fully simulated NPC leaves full simulation only once it is further than the radius plus the selection margin.
  - Accept: A test NPC oscillating ±1 m around the radius, with room in the budget, stays at full simulation over 60 s, and drops to reduced once it is 6 m past the radius.
- **ENG-SIM-017** (MUST): A live NPC outside full simulation follows its routine along its route.
  - Accept: A test NPC walking its route beyond the radius moves at its pace, with no step over 1 m and no teleported mark.
- **ENG-SIM-018** (MUST): Reduced simulation runs no AI, avoidance, or reactions.
  - Accept: A timer shows no AI system running for a reduced test NPC, and a second reduced NPC on its route doesn't change its path.
- **ENG-SIM-019** (MUST): Reduced simulation of 200 NPCs takes at most 0.3 ms per tick, inside the AI and NPCs budget.
  - Accept: The benchmark scene with 200 more reduced NPCs shows at most 0.3 ms per tick on a timer for reduced simulation, and at most 1.5 ms per tick on the AI and NPCs timer.
- **ENG-SIM-020** (MUST): A switch between full and reduced simulation doesn't move the NPC.
  - Accept: A test NPC crossing the radius in both directions, 10 times, shows no step over 1 m and no teleported mark.
- **ENG-SIM-021** (MUST): Nothing runs for an unloaded NPC that isn't in a loaded area's visitor list.
  - Accept: Adding 1,000 such NPCs to a test region leaves per-tick AI and content logic timers within 0.05 ms of the run without them.
- **ENG-SIM-022** (MUST): An area that spawns holds exactly the routine NPCs whose derived positions place them there.
  - Accept: A test NPC with its home in area A and its work in area B, with the player arriving at each by teleport at different times, is found at the area its routine gives, and never at the other.
- **ENG-SIM-023** (MUST): An unloaded NPC on its way spawns at the point on its route that its pace gives.
  - Accept: A test NPC with a pace of 1.4 m/s, 60 s of real time into a walk, spawns within 2 m of the route point 84 m along it.
- **ENG-SIM-024** (MUST): A listed unloaded NPC whose derived position comes within the arrival distance of the focus spawns there and walks on.
  - Accept: With the player standing still in a test market, an NPC from an unloaded cottage, with 300 NPCs listed, spawns within 2 s of its route reaching the arrival distance, at or beyond the view distance from the player, and walks to its marker. It doesn't appear at its marker.
- **ENG-SIM-025** (MUST): Reading the position of an unloaded NPC with a routine gives its derived position, except inside a plan's condition.
  - Accept: With no variable changed since the period started, a condition reading a test NPC's distance to a marker gives the same result, within 2 m, while the NPC is live and while unloaded at the same clock time. A plan's condition reading the position of an NPC whose plan reads its own terminates, and reads the stored position.
- **ENG-SIM-026** (MUST): Derivation changes no world state for an NPC it hasn't moved into a loaded area.
  - Accept: Saving after a full in-game day, with 100 test NPCs in areas the player never came near, adds no entry for them to the area record and no stored state. A stored test NPC held by area A whose derived position lies in unloaded area B leaves the area record unchanged when A spawns, and doesn't spawn.
- **ENG-SIM-027** (MUST): The time skip moves the clock forward by the given time and sends one event with that time.
  - Accept: `advance_clock(8, 0)` at 22:00 of day 3 gives 06:00 of day 4, and one event of 8 clock hours. `advance_clock(0, 90)` skips 90 clock minutes. `advance_clock(0, 0)` changes nothing and sends no event. A negative literal is invalid content, reported with its position. Two skips queued in one tick both apply, the second after the first has settled. A test system reading the event sees the new clock and the NPCs' positions from before the skip.
- **ENG-SIM-028** (MUST): When a time skip has settled, live NPCs that are not suspended, inert, or engaged stand at their derived positions.
  - Accept: With four test NPCs in view, one plain, one suspended, one inert, and one engaged, 8 clock hours are skipped. When `time_skip_settling()` turns false, the first stands at its derived position and is marked as teleported, and the others haven't moved.
- **ENG-SIM-029** (MUST): A suspended routine moves its NPC no longer, whether it is live or unloaded.
  - Accept: A suspended test NPC, left unloaded over a full in-game day, is where it was stored when its area next spawns. A suspended live test NPC at reduced simulation, beyond the radius, doesn't move over a full in-game day.
- **ENG-SIM-030** (MUST): A released NPC walks from where it is to its current period's position.
  - Accept: A test NPC released 30 m off its route walks to its marker, with no teleported mark. A stored test NPC released while unloaded is at its derived position when its area next spawns.
- **ENG-SIM-031** (MUST): Suspension survives a save and load.
  - Accept: `routine_suspended` gives the same result before and after a save and load.
- **ENG-SIM-032** (SHOULD): Development builds warn about an NPC suspended for longer than one in-game day.
  - Accept: Such a test NPC logs one warning naming it.
- **ENG-SIM-033** (MUST): A fully simulated NPC with no reachable way to its marker waits at the point it can reach that lies closest to its marker in a straight line.
  - Accept: With the only way to a test marker closed by a locked test door, a test NPC stops within 2 m of the door and doesn't pass through it.
- **ENG-SIM-034** (MUST): A changed routine takes effect within ENG-GOAL-008's budget, including for an NPC the change newly brings to a loaded area.
  - Accept: Editing a live test NPC's current period sends it to the new marker within 2 s of the save, and an unloaded one is found at the new position when its area next spawns. Binding a role of an NPC in an unloaded area to a marker in a loaded area puts it on that area's visitor list, and it arrives under ENG-SIM-024.
- **ENG-SIM-035** (MUST): A route's result is deterministic for a pair of markers, and reading a point along it takes at most 5 µs on the reference machine.
  - Accept: The same two markers in two runs give equal routes, and equal points for equal distances along them. A benchmark of 10,000 reads averages at most 5 µs.
- **ENG-SIM-036** (MUST): The cooker rejects invalid routines: an `at` that isn't `HH:MM` inside the day, two periods of a plan with one start time, a plan with no periods, a role's marker in another region than the placement, an activity that doesn't exist, `on_plan` in a plan's condition, a role bound to no placed entity, and a `pace` that isn't positive.
  - Accept: Each case fails the cook with an error naming the entry and its position.
- **ENG-SIM-037** (MUST): An NPC in another region than its markers stays where it is, with one warning.
  - Accept: A test NPC moved to another region by an effect isn't moved by its routine, and logs one warning naming it.
- **ENG-SIM-038** (MUST): Derivation reads no file.
  - Accept: With a marker's place entry not loaded, derivations of the NPC it belongs to give the marker's position, and an I/O counter shows no read on the main thread.
- **ENG-SIM-039** (MUST): A spawned NPC ignores its entry's routine.
  - Accept: A test character entry with a routine, placed once and spawned once by `spawn_at`, gives one NPC that follows the routine and one that doesn't move on its own, with no error or warning.
- **ENG-SIM-040** (MUST): A routine NPC walks while on its way and does its period's activity at its marker, from the moment it spawns.
  - Accept: A test NPC spawned at its marker has its period's activity in its first tick, and one spawned on its route is walking.
- **ENG-SIM-041** (MUST): Unobserved NPCs meet ENG-GOAL-019 through these mechanisms.
  - Accept: ENG-GOAL-019's Accept passes in the test game, with the rate set by the test hook, for 20 NPCs left unloaded over a full in-game day.
- **ENG-SIM-042** (MUST): The engine registers the query functions and effect types of Content interface.
  - Accept: The test game has a test for each one, with an NPC that is live, one that is stored, and one that is absent. Query functions return the table's value for the absent one, and effects do nothing and log a warning (ENG-ENT, Entities that aren't loaded).
- **ENG-SIM-043** (MUST): Suspending a routine twice is the same as once, and releasing one that isn't suspended does nothing.
  - Accept: Suspending a test NPC twice and releasing it once leaves it not suspended. Releasing it again changes no world state.
- **ENG-SIM-044** (MUST): An area's visitor list holds the routine NPCs that can stand in it or whose routes pass within its load distance, and the mod cooker rebuilds it.
  - Accept: In a test region, an NPC with a marker in area A and a route passing within area B's load distance is on both lists and on no other. A test mod that rebinds a role changes the lists it rebuilds.
- **ENG-SIM-045** (MUST): An area's asset list includes its visitors' assets, and the cooker's worst-case report counts them.
  - Accept: An arriving test NPC spawns with no placeholder and no read of its assets after the area has loaded, as an I/O counter shows. Adding a visitor with a unique mesh raises the area's reported size by that mesh.
- **ENG-SIM-046** (SHOULD): The cooker warns about a route stretch beyond every area's load distance.
  - Accept: A test route across open ground gives a warning naming the NPC and the stretch. Adding a place entry along it removes the warning.
- **ENG-SIM-047** (MUST): Derivation at an area's spawn runs in the slices of spawning.
  - Accept: A test area with 300 listed visitors spawns during Play on the benchmark scene, and the ENG-GOAL-003 measurements still pass.
- **ENG-SIM-048** (MUST): The rolling check runs at most 5 derivations per tick, and each takes at most 20 µs on the reference machine.
  - Accept: With 300 NPCs listed, a timer shows at most 0.1 ms per tick, and each is reached within 2 s.
- **ENG-SIM-049** (MUST): Engaged NPCs beyond the budget are chosen nearest first.
  - Accept: With 52 test NPCs engaged at different distances, the nearest 50 are fully simulated.
- **ENG-SIM-050** (MUST): An NPC in the margin band gives its place to any NPC inside the radius that needs one, and an NPC enters full simulation only from inside the radius.
  - Accept: With the budget full, and one fully simulated test NPC 3 m past the radius, an unselected NPC inside the radius takes its place at the next selection. An NPC approaching from outside gets no place until it is inside the radius.
- **ENG-SIM-051** (MUST): Nothing runs for an inert NPC, and it never qualifies for selection.
  - Accept: 10 inert test NPCs at the player's feet and 50 others in the radius leave those 50 fully simulated. An inert NPC with a routine, live or unloaded, hasn't moved after a full in-game day. `clear_inert` restores its routine.
- **ENG-SIM-052** (MUST): Inertness survives a save and load.
  - Accept: `is_inert` gives the same result before and after a save and load.
- **ENG-SIM-053** (MUST): A suspended NPC stays eligible for full simulation.
  - Accept: A suspended test NPC inside the radius with room in the budget is fully simulated.

## Open questions

None.

## References
