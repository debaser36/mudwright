---
id: ENG-ANIM
title: Animation and effects
status: review
summary: Skeletons and animation clips, poses and the tick update, animation logic and blending, root motion, clip events, worn items on a skeleton, activities, procedural adjustments, ragdolls, visual effects and particle simulation, hot reload, failures, and the animation budget.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-ASSET, ENG-DATA, ENG-SAVE, ENG-ENT, ENG-SIM, ENG-DLG, ENG-REN, ENG-PHYS, ADR-0021, ADR-0022, ADR-0023]
---

# Animation and effects

## Purpose

Specifies how characters and other skinned objects move their skeletons, and how visual effects such as sparks, smoke, and rain are defined and simulated. Animation produces the tick poses that render blends and skins (ENG-REN, Render API); effects produce the particle batches render draws. Combat builds on both (combat spec).

## Scope

- In: skeletons, which mesh assets hold, and the animation clip asset kind and its cooking; poses and the per-tick update; animation logic and blending; root motion; events in clips; how worn items attach to a skeleton (ENG-ENT, Equipment); the activity content kind (ENG-SIM, Daily routines); animation for NPCs outside full simulation; procedural adjustments; ragdolls (ENG-PHYS, Rigid bodies); effect definitions, emitters, and particle simulation; streaming, hot reload, failures; the animation budget.
- Out: skinning and drawing particles and ribbons (ENG-REN, ADR-0022); hit detection, projectiles, combat AI, and knockback (combat spec); sound played from clip events (audio spec); lip sync (kept possible, ENG-ARCH, Kept-possible checklist); stats, damage, and combat rules (each game).

## Design

### Skeletons and clips

A **skeleton** is the bone hierarchy and bind pose of a skinned mesh, which the mesh asset already holds (ENG-REN, Asset kinds). An **animation clip** is an asset kind this spec owns: a glTF animation, referred to as a sub-asset of its file (ENG-ASSET, Asset identity), with a track per bone it animates.

Clips match skeletons **by bone name**. A clip plays on any skeleton that has the bones it animates: rotations come from the clip, and bone lengths from the target skeleton's bind pose, so one humanoid clip set serves tall, short, and broad characters. The root bone's translation is scaled by the ratio of the two skeletons' root heights in their bind poses, so a short character's steps are short; if either root bone is at the ground, the ratio of the skeletons' heights, their highest bones, is used instead. Characters whose proportions differ a lot need their own clips, or hands and feet miss their contacts.

A clip set names the skeleton it is for by naming a mesh asset, whose skeleton is the reference. The cooker checks every clip in the set against that skeleton, and the set against the skeleton of every character entry that names it, by the same rule. Bones a clip animates that the skeleton lacks are skipped; a clip that shares no bones with the skeleton fails the check, and so does a skeleton that lacks the reference skeleton's root bone. At run time, a clip set applied to a skeleton the cooker never saw, such as one a game spawns from code, gets the same check when its clips bind; if it fails, the animator holds the bind pose and one error names the clip set and the mesh.

Each named animation of a glTF file cooks to a clip sub-asset of the file, with the rotations and translations of the nodes it animates; scale and morph-weight channels aren't played, and a node's unanimated rotation is its rest rotation. A clip's tracks bind to the skeleton's bones once per clip and skeleton pair, when both are loaded. The cooked clip is resampled to 30 Hz, with quantized rotations and with constant tracks stored once. An animation longer than 10 minutes is invalid, and so is one that takes the keys its file's animations are resampled to past 36 million, about 100 minutes of 100 bones that each turn and move, so that the file's cook stays within the cook budget (ENG-MOD, Budget).

### Poses and the tick update

Animation runs in the tick phase, in two engine systems placed around physics (ENG-PHYS, Physics crate and the world layer):

1. **Playback**, after the systems that set movement intent and request cues, before physics P1: resolves the tick's requests (see Requests), advances every animator's cues by one tick, sends clip events, and writes root motion into the movement intent (see Root motion).
2. **Pose**, after physics P6: evaluates the poses that are due (see Update rate), blends layers, applies look-at and foot placement to the moved characters (see Procedural adjustments), updates sockets, and produces the tick pose that render takes (ENG-REN, Render API).

Playback is cheap, because it only advances times and weights, scans for events, and samples the root track; evaluating every bone is the costly part. So playback runs for every animator whatever the camera does: every tick for the player and fully simulated NPCs, and at 4 Hz, with their update, for NPCs on the reduced update (ENG-SIM, Reduced simulation). Both include root motion and cue-finished events, so activities work the same at both levels; clip events are sent only in full simulation (see Clip events). Only pose evaluation depends on the camera (see Update rate).

Playback time advances by the tick length times the playback rate, never by frame time, and any random choice, such as an activity's variations, uses the simulation's random generator (ENG-ARCH, Reproducibility). Playback is therefore part of the deterministic simulation, which clip events that drive gameplay need (see Clip events). Poses, sockets, and adjustments are visual: they depend on the camera and are not world state. Gameplay that reads a bone or socket position, such as a weapon's hit detection, reads it only from an animator whose pose is evaluated every tick, which the player's and engaged NPCs' are; the combat spec engages any NPC whose bones it reads.

The animator is saved with its entity (ENG-SAVE): for each layer, the cues it holds, at most 4, each with its time, its weight, and the weights its crossfade runs between, and the layer's request and how far its crossfade has run; and the activity's phase and the time left to its next variation (see Activities). A load resumes every animation where it was, so a character halfway through sitting down keeps sitting down. Poses are not saved; the first tick after a load computes them, and render shows that pose without interpolating from an earlier one, as after a teleport (ENG-REN-059).

A saved cue that the clip set no longer has, after a content change or with a mod removed, is dropped from its layer, which waits for the next request, and one warning is logged. Look-at targets are transient: the systems that set them set them again after a load.

### Animation logic

Code decides what plays, and content decides which clips play it (ADR-0021). A skinned entity that animates has an **animator** component, which names its clip set and holds its playback state.

- A **cue** is a name, such as `walk`, `attack_heavy`, or `sit_down`, that a system requests on an animator. The system that requests a cue defines what it means and documents the names it uses.
- A **clip set** is an entry of the engine's `clip_set` content kind. It maps cues to clips for one skeleton, with per-clip settings such as looping and root motion (see Root motion). An entity entry names its clip set in the `clip_set` field this spec adds (see Worn items), and an entity whose entry names one gets its animator when it spawns.
- **Layers** stack on one animator: a base layer for the whole body, and layers above it that override some bones through a bone mask, such as an upper-body layer for an attack while the legs keep running.
- On each layer, a newly requested cue **crossfades** from what played before, linearly over a duration the request or the clip set gives.
- A request can name several cues with weights, which blend by weight, so locomotion blends walk and run by speed without a blend-space asset. Looping cues blended in one request are synced by normalized time, so the walk's and the run's foot cycles stay in step.

A clip set may extend another, overriding some cues, so an orc's set changes a few cues of a shared humanoid set. Three layers per animator at most: base, upper body, and an additive layer for small reactions such as flinches. Bone masks are named in the clip set, each as bones that it covers with their descendants. The additive layer adds each bone's rotation relative to its clip's first frame.

A clip set's fields:

| Field | Holds |
| --- | --- |
| `mesh` | The mesh asset whose skeleton is the set's reference (see Skeletons and clips). Required unless the set extends another, whose mesh it then uses. |
| `extends` | The clip set it extends. Optional. |
| `cues` | Its cues: a table from each cue's name to a table with the fields below. Optional. |
| `masks` | The bone masks of the layers above the base: a table with `upper_body` and `additive`, each a list of bone names. Optional; a layer without a mask covers every bone. |
| `sockets` | Sockets it adds or overrides (see Worn items): a list of `{ name, bone, offset }`, with `offset` as `[x, y, z]` in meters, `[0, 0, 0]` by default. Optional. |
| `look_at` | Look-at's chain (see Procedural adjustments): a list of `{ bone, share }`, lowest first, with `share` 1 by default. Optional; without it, look-at doesn't run. |
| `feet` | Foot placement's bones (see Procedural adjustments): a table `{ pelvis, feet }`, with `feet` a list of bone names. Optional; without it, foot placement doesn't run. |
| `effects` | Clip events bound to visual effects (see Clip events): a list of `{ event, effect, socket }`, with `socket` optional. Optional. |
| `sounds` | Clip events bound to sound events (ENG-AUD, Sounds from animation, surfaces, and effects): a list of `{ event, sound, socket }`, with `socket` optional. Optional. |

A cue's fields are `clip`, the clip's asset path with its sub-asset; `loop`, whether it loops (on by default); `root_motion`, whether it moves the character (off by default; see Root motion); `speed`, the speed a locomotion clip was authored at, in meters per second (optional); `steer_rate`, in degrees per second (0 by default); `crossfade`, the crossfade into the cue when its request gives none, in seconds (0.2 by default); and `events`, its clip events, a list of `{ name, time }` with `time` in seconds into the clip (optional).

A set that extends another has the base set's cues, layer masks, sockets, effect and sound bindings, look-at chain, and foot bones, except those it gives itself: a cue by its name, a layer's mask, a socket by its name, an event's effect bindings or its sound bindings by the event's name, the chain, or the foot bones. The base set may extend another in turn, and the cooker rejects a set that extends itself through any chain of sets.

#### Requests

A system requests cues on a layer every tick it wants them, and playback resolves each layer's requests once per tick:

- Each request carries a **priority**. The highest priority wins the layer for that tick; on a tie, the system later in the tick order wins. Engine defaults are low for locomotion, medium for activities, and high for game and combat systems, so an attack overrides walking without coordinating with locomotion.
- Requesting the cue that is already playing, with the same weights, changes nothing: it doesn't restart the cue or its crossfade. A system restarts a cue only by asking for a restart.
- A layer with no request in a tick keeps playing what it played.
- An NPC on the reduced update resolves, at its update, the requests made since its previous one, by the same rule.
- A cue that doesn't loop holds its last frame when it ends and sends a **cue-finished** event with the entity, layer, and cue (ENG-CORE, Events). The requesting system decides what comes next, which is how activities move from `enter` to `loop`.
- A new cue requested during a crossfade starts a fresh crossfade from the weighted set of cues still playing, which keep advancing while they fade out. A layer holds at most 4 cues with a weight above zero; a request that would make a fifth drops the one with the lowest weight.
- A priority is an integer, and the engine names its defaults as constants: low, medium, and high. A system that wants a cue to keep a layer requests it in every tick, since a layer with a higher-priority request on the next tick changes to that cue.
- A requested cue that the clip set lacks keeps the layer's current cue playing, and logs one warning per clip set and cue in a development build.

#### Engine cues

The engine's systems request these cues, and every clip set of a character should have them. The cooker warns about a character entry whose clip set lacks one of the locomotion cues.

| System | Cues | Use |
| --- | --- | --- |
| Locomotion | `idle`, `walk`, `run` | Below the start speed, `idle`. Above it, `walk` and `run` blend by speed between their authored speeds, with `run`'s weight rising linearly from 0 at `walk`'s authored speed to 1 at `run`'s; `walk` alone below its authored speed, and `run` alone above. Both play at one rate: the speed divided by the authored speed interpolated with the same weights, within the clamp below. |
| Locomotion | `crouch_idle`, `crouch_walk` | While the movement intent crouches. |
| Locomotion | `swim_idle`, `swim` | While the character swims (ENG-PHYS, Water and swimming). |
| Locomotion | `fall` | While the character is airborne. |
| Activities | Those its entries name | See Activities. |

The start speed is 0.1 m/s, and playback rate scaling is clamped to 0.5–1.5 times a clip's rate, so a nearly stopped character doesn't play a stalled walk. A jump plays `fall`; a game wanting a jump take-off requests its own cue. Death is a game rule, so the game requests its own death cue.

Lip sync stays possible (ENG-ARCH, Kept-possible checklist): a layer can take its time from a source other than the tick, such as a voice-over clip's playback position. Such a layer sends no clip events and no root motion, so it can't change the simulation.

### Root motion

Locomotion clips play **in place**: the character controller moves the character from its movement intent (ENG-PHYS, Character movement), and the locomotion system scales each walk or run clip's playback rate to the character's actual horizontal speed in the previous tick, or for an NPC on the reduced update since its previous update, so feet don't slide. The clip set gives each locomotion clip the speed it was authored at.

A clip flagged as **root motion** in the clip set, such as an attack lunge, a dodge, or sitting down on a bench, moves the character instead. While it plays on the base layer, animation extracts the root bone's movement in each tick and writes it into the movement intent as a displacement and a turn, which ENG-PHYS keeps possible for this. The displacement is applied in full from the cue's first tick, whatever its weight in a crossfade, so a lunge covers its authored distance; once another cue replaces it, its remaining displacement is dropped. The controller still collides, so a lunge stops at a wall.

Root motion replaces the intent's velocity, so movement input doesn't move the character during it. A clip set may give a root-motion clip a **steer rate**, in degrees per second, default 0, at which the character still turns toward its intended direction, so a dodge can steer more than a heavy swing. The player's input and NPC AI steer through the same field.

A system that plays a root-motion cue on an NPC sets the NPC's intent itself, so it clears the navigation target first (ENG-PHYS, Physics crate and the world layer), and the crowd can't overwrite the displacement. Activities do this before `enter` (see Activities).

Only the base layer's root motion moves the character; root motion on other layers is discarded. Root motion is horizontal translation and rotation about the vertical axis; vertical root movement, as in a jump, is shown in the pose but doesn't move the capsule. The pose holds a root-motion clip's root at its first frame's horizontal position and heading, so its movement shows once, through the character's transform.

An NPC on the reduced update has no character controller and ignores collision (ENG-SIM, Reduced simulation). Its playback applies a cue's root displacement directly to its transform, at its 4 Hz step, and an activity's alignment moves it straight onto its marker's position and facing at its 4 Hz step, at the speed and turn rate that align a fully simulated NPC, within the 1 s alignment timeout. A switch between full and reduced simulation keeps each layer's cues, times, and the activity's phase, so a switch in the middle of `enter` continues it; the switch shows no teleported mark (ENG-SIM, Switching levels).

### Clip events

A **clip event** is a named moment in a cue, such as `foot_left`, `hit_start`, or `release`. The clip set lists them per cue, each as a name and a time in seconds into the clip, so a hit's timing is tuned in text and hot-reloads. Event times are clip time: a cue played faster sends its events sooner.

When playback passes an event's time in a tick, playback sends an ECS event with the entity, the cue, and the event name (ENG-CORE, Events), in that tick. Playback runs every tick for every animator in full simulation (see Poses and the tick update), so when an event is sent never depends on the camera. Systems give events their meaning: the combat spec reads hit windows from them, and the audio spec plays footsteps. A looping cue sends its events on every pass.

A clip set can also bind an event to an effect at a socket, such as `foot_left` to a dust puff at the left foot (see Visual effects). Such a binding is purely visual and needs no code.

On each layer, one cue sends events: the one with the highest weight, chosen again only when a pass of it begins, so blended walk and run don't send two footsteps, and a weight hovering near 0.5 doesn't drop or double a step. A crossfade doesn't send the outgoing cue's remaining events. NPCs on the reduced update send no clip events, which nothing in gameplay reads.

Events at time 0 are sent when the cue starts.

### Worn items

An equipped item's worn form (ENG-ENT, Equipment) takes one of two shapes:

- **Skinned**: clothes and armor are skinned to the carrier's skeleton, matching bones by name as clips do, and render combines them with the carrier's own meshes (ENG-REN, Boundaries).
- **Attached**: rigid items, such as weapons, shields, and hats, attach to a **socket**, a named point on a bone with an offset, and follow that bone's pose.

A socket is a glTF node named `socket_<name>` under a bone of the carrier's mesh, and a clip set can add or override sockets as a bone name and an offset.

This spec adds fields to ENG-ENT's kinds (ENG-ENT, Equipment):

| Kind | Field | Holds |
| --- | --- | --- |
| Slot | `stowed_socket` | Where an equipped item in this slot sits, such as the hip for a sword. Optional. |
| Slot | `wielded_socket` | Where it sits while wielded, such as the right hand. Optional. |
| Item | `worn_mesh` | The mesh shown while the item is equipped. Optional; an item without one shows its own mesh. Whether it is skinned comes from the mesh asset. |
| Item | `hides` | The carrier's mesh parts the item covers, such as the forearms under gauntlets, which become the carrier's hidden parts while the item is equipped (ENG-REN, Render API). Optional. |
| Any entity entry | `clip_set` | The clip set of an entity with a skinned mesh, which gives it an animator. Optional. |
| Any entity entry | `visual_effects` | Looping visual effects the entity plays while it is spawned, a list of tables, each with `effect`, a visual effect entry, and an optional `socket` (see Visual effects). Optional. |

An equipped item sits at its stowed socket until code marks it **wielded**, for example when the character draws a weapon, and returns there when the mark is cleared. The **wield mark** is a persistent component on the item entity, so a drawn sword is still drawn after a load. Equipping and unequipping clear it. Wielding an item into a wielded socket that another item of the carrier occupies stows that other item. A rigid item in a slot without the socket it needs isn't shown; skinned items need no socket.

The engine registers the query function `is_wielded(stack)` and the effect types `wield(stack)` and `stow(stack)`, following ENG-ENT's parameter naming (ENG-ENT, Content interface). `wield` on a stack that isn't equipped, or whose slot has no wielded socket, changes nothing and logs a warning naming the stack and the entry its effect comes from, such as a dialogue, since a running effect carries its entry but no position in a file.

The cooker checks that every socket a slot names exists on the skeleton of every character entry whose starting items put an item in that slot, where the character's clip set's socket of that name, if it has one, must sit on a bone of that skeleton, and that every `hides` name of an item a character entry's starting items equip is a part of that character's mesh. These checks, and those of clip sets against skeletons, read the cooked meshes and clips; one the cook doesn't have skips the checks that need it. A socket that is still missing at run time, for example on a skeleton a game spawns from code, draws the item at the skeleton's root, with one warning per skeleton and socket.

An attached item's worn form is world presence (ENG-ENT, Inventories and carrying), so it is transient and visual. Its transform is set from the socket's pose every tick and interpolated in render-extract like any other transform (ENG-ARCH-021), while skinning blends the carrier's bones on the GPU (ENG-REN-059). The two can differ by the sagitta of the hand's arc in one tick. Assumption: about 3 mm at a sword swing's speed, which a capture of the test game's fastest swing confirms.

A wield mark on an item without an equipped mark, as when ENG-ENT removes a stale equipped mark on load, is removed with one warning naming the item.

### Activities

An **activity** is an entry of the engine's `activity` content kind, named by the periods of daily routines (ENG-SIM, Daily routines). It holds cues, not clips, so one `sit` activity serves every character whose clip set has its cues.

| Field | Holds |
| --- | --- |
| `enter` | The cue that starts the activity, such as sitting down. Optional. |
| `loop` | The cue that plays while the activity lasts. |
| `variations` | Cues that replace one pass of the loop now and then, such as scratching or stretching, each with a weight: a list of `{ cue, weight }`, with `weight` 1 by default. Optional. |
| `variation_interval` | The range of time between variations, `[shortest, longest]` in seconds. |
| `exit` | The cue that ends the activity, such as standing up. Optional. |
| `align` | Whether the NPC aligns to its marker's position and facing before `enter`. On by default. |
| `props` | Meshes attached to the NPC's sockets for the activity's duration, such as a broom or a mug: a list of `{ mesh, socket }`. Optional. |

An NPC that comes within 0.5 m of its marker leaves navigation: the activity system clears its navigation target and sets its movement intent itself, steering it onto the marker's position and turning it to the marker's facing, so the controller still moves and collides it. It then plays `enter`, and when that cue finishes, `loop`; an activity without `enter` goes straight to `loop`. In the loop, it picks a variation with the simulation's random generator whenever an interval drawn from `variation_interval` runs out. When its period ends, it plays `exit` and walks on; if the period ends during `enter`, `enter` finishes first. An NPC that spawns at its marker starts in `loop`, with no `enter` (ENG-SIM-040). Props are attached whenever the NPC's phase is `enter`, `loop`, or `exit`, so an NPC that spawns or loads in the loop has them too. They are visuals of the activity, not items: they have no entity of their own and can't be picked up. A prop sits at its socket in the NPC's tick pose, found as a worn item's is, so a socket the NPC lacks at run time puts it at the skeleton's root with one warning (Worn items); an NPC without a skeleton shows no props.

The cooker checks, for every routine, that each activity it names has its cues in the clip set of the character entry that holds the routine.

An activity's `enter` and `exit` may be root-motion clips, which is how an NPC moves onto a bench. Alignment ends within 2 cm and 3° of the marker, or after 1 s, whichever comes first; after a timeout, `enter` plays where the NPC stands. An NPC that can't reach its marker is ENG-SIM's case (ENG-SIM, When world state gets in the way). Engaging an NPC doesn't end its activity; whatever engages it requests the exit when it needs to, so a seated innkeeper can talk without standing up. A detained NPC keeps its activity too (ENG-DLG, Detaining NPCs), while a suspended one ends it as at the end of its period, and starts it again if it is released at its marker. `variation_interval` defaults to 8–20 s.

### Update rate

Evaluating every pose in view every tick would cost too much, so pose evaluation falls with distance from the camera. Playback is not affected (see Poses and the tick update). The first row that matches an animator applies.

| Animator | Pose evaluated | Layers | Adjustments |
| --- | --- | --- | --- |
| Player, and engaged NPCs | Every tick, in view or not | All | At any distance (ADR-0023) |
| Other fully simulated NPCs, near | Every tick, in view or not | All | Within the adjustment distance |
| Out of view | Not at all | — | No |
| Other fully simulated NPCs, far | Every 2nd or 4th tick, by distance | All | No |
| NPCs on the reduced update (ENG-SIM, Reduced simulation) | At 4 Hz, with that update, which also advances their playback | Base only | No |

Render blends only an instance's last two tick poses (ENG-REN-059), so an animator must send a pose every tick to move smoothly. On the ticks between its evaluations, a far or reduced animator **interpolates** between its last two evaluated poses, per bone, and sends the result as its tick pose; its sockets follow the interpolated pose. Its pose therefore lags its playback by up to one evaluation interval, at most 4 ticks for far NPCs, and 250 ms on the reduced update, which isn't visible at their distance. Evaluations every 2nd or 4th tick are staggered across ticks, so the cost per tick stays even.

An animator that comes into view, or moves to a faster rate, is evaluated in its next tick and sends that pose as a teleported pose, which render shows without interpolating from a stale one (ENG-REN-059).

The **adjustment distance**, inside which look-at and foot placement run, is the near distance.

An animator is **in view** if render's report for the previous frame lists its instance as drawn in any view: the main view, a shadow map, or a preview view (ENG-REN, Render API). So a character outside the frustum whose shadow falls into it still animates, and so does a character shown on an inventory screen. Near animators are evaluated in view or not, so a stale pose can show only beyond the near distance, for at most one tick and one frame after the animator enters view.

The near distance is 20 m, every 2nd tick to 40 m, and every 4th tick beyond. Assumption: interpolating a pose costs about a fifth of evaluating one; the ENG-ANIM-021 capture confirms it, with the split of the Budget table.

### Procedural adjustments

Two adjustments correct the pose after the clips are blended, for the player and engaged NPCs at any distance, so that their pose doesn't depend on the camera (ADR-0023), and for other fully simulated NPCs within the adjustment distance (see Update rate):

- **Look-at** turns the head, neck, and eyes toward a target entity or point, within angle limits per bone, and eases toward a new target instead of snapping. The engine's **conversation look-at** system sets each participant of a running conversation (ENG-DLG) as the other's target, and clears it when the conversation ends: each NPC taking part looks at the player, and the player at the NPC speaking the shown line, or else at the conversation's owner; the combat spec's AI and game code set others, and a target set by them takes precedence.
- **Foot placement** casts one ray per foot against the ground through the physics query API (ENG-PHYS, Collision layers and queries), bends each leg with two-bone IK so the foot rests on the hit point and tilts with the surface normal, and lowers the pelvis so the lower foot reaches its ground. Sloped terrain and stairs are the cases it exists for.

Hand IK is not provided; a game can add an adjustment of its own.

Look-at turns the chain at most 360° per second, easing in and out within that cap, so a new target within the limits and up to 120° from the head's current direction is faced within 0.5 s.

Look-at limits are 70° of yaw and 40° of pitch in total, spread across the chain; beyond them, the head returns to rest, at the same speed. Foot placement corrects up to 0.4 m and fades out while the character runs or is airborne. The bones each adjustment uses are named in the clip set: look-at's chain as bones, each with its share of the turn, the last one facing the target; and foot placement's pelvis and feet, each foot's parent and grandparent being the lower and upper bones its leg bends.

### Ragdolls

Ragdolls are not part of the first version. A dying character plays a death cue, and its last frame holds; the body lies in that pose.

Ragdolls stay possible later (ENG-PHYS, Rigid bodies): a pose can come from a source other than clip playback, and a skeleton keeps its bone hierarchy and bind pose at run time, which a ragdoll needs to build its bodies.

### Visual effects

A **visual effect** is an entry of the engine's `visual_effect` content kind, written in TOML (ADR-0008), so it hot-reloads. It combines up to four kinds of part:

| Part | Holds |
| --- | --- |
| Emitter | A burst count or a spawn rate, particle lifetime, initial velocity in a cone, gravity and drag, size and color over the particle's life, a material, and whether particles stay in the effect's space or are left behind in world space. An effect may have several. |
| Light | A short-lived local light, such as a muzzle flash or a fire's glow: color, intensity, range, and how it fades over its duration. |
| Decal | A run-time decal, such as a scorch mark or blood, placed by a ray cast from the effect along a direction, with a fade-out time (ENG-REN, Decals). |
| Trail | A ribbon that follows a socket or the effect's origin, such as a sword swing or an arrow's streak, with its length in time, width, and color over its length. |

Its fields:

| Field | Holds |
| --- | --- |
| `looping` | Whether the effect plays until it is stopped. Off by default, which makes it a one-shot. |
| `duration` | How long a one-shot's emitters spawn at their rate and its trail records, in seconds. 0 by default, so only bursts spawn. |
| `draw_distance` | Its draw distance in meters, 60 by default. |
| `emitters` | Its emitters, a list of tables with the fields below. Optional. |
| `trail` | Its trail, a table with the fields below. Optional. |

An emitter's fields are `burst`, the particles spawned when the instance starts (0 by default); `rate`, per second (0 by default); `lifetime`, in seconds; `speed`, in meters per second (0 by default); `direction`, the cone's axis in the effect's space as `[x, y, z]` (up by default); `spread`, the cone's half-angle in degrees (0 by default); `gravity`, a multiple of standard gravity (0 by default); `drag`, per second, so a particle's speed falls by a factor of e every 1/`drag` seconds (0 by default); `size`, in meters, and `color`, linear `[r, g, b, a]`, each a list of values spread evenly over the particle's life (`[0.1]` and white by default); `material`, an asset path (optional); `world_space`, whether particles are left behind in world space (on by default); and `box`, the full size of a box around the effect's origin, in its space, that particles spawn in at random (a point by default). A trail's fields are `length`, in seconds; `width`, in meters (0.1 by default); `color`, a list of values spread evenly from its head to its tail (white by default); and `material`.

An **effect instance** is one playing effect, at a point or attached to an entity, optionally at one of its sockets, which it follows. A one-shot effect ends when all its parts have finished; if its entity despawns first, it detaches and finishes where it is. A looping effect, such as a campfire, plays until it is stopped or its entity despawns. Instances start from code, from clip events bound in a clip set (see Clip events), and from content through the effect type `play_visual_effect(visual_effect, entity)`; `stop_visual_effect(visual_effect, entity)` stops an entity's looping instances of it.

Effects are visual only. They never change world state and aren't saved, and their randomness uses the visual generator outside world state (ENG-ARCH, Reproducibility). A looping effect that belongs to an entity, such as the fire of a torch, is named by its entity entry, so it starts again when the entity spawns or a save loads. An instance on an item that is carried without a worn form (ENG-ENT, Inventories and carrying) doesn't simulate or draw until the item is dropped or worn, so a torch in a pack doesn't burn.

Rain and snow are looping effects attached to the camera, emitting in a box around it. A weather system, which belongs to the game (ENG-REN, Sky and weather), sets their rate.

Particles don't collide. A particle below the terrain height at its position is removed, unless its instance's origin is below the terrain height at the origin's position, and a particle inside an interior volume (ADR-0018) is removed, unless its instance's origin is inside that volume. So it doesn't rain indoors, while a fire in a hearth or a cellar keeps its particles. An effect attached to the camera counts as above the terrain and outside every interior volume. Effects farther than their draw distance, 60 m unless the entry says otherwise, don't simulate; looping ones resume when nearer, and a one-shot beyond it, at its start or later, is discarded. An effect's lights count against render's lights in view like any other local light. A decal part's ray cast reads the physics state of the last tick. Emitter spawn rates halve beyond 30 m. Within render's limit of 65,536 particles (ENG-REN, Render API), each instance takes at most 4,096; an emitter at that cap spawns no more until some expire. Effects submit their particle batches nearest to the camera first, and effects attached to the camera, such as rain, last; once a frame's live particles reach 60,000, emitters spawn no more that frame, so render's limit drops nothing near the player. An entity's looping visual effects come from its entry's `visual_effects` field (see Worn items).

A trail part records the position of its socket or origin every frame and builds a strip from the points of its last `length` seconds, which it extracts as a ribbon batch (ADR-0022). A trail can be switched on and off while its instance plays, so a sword's trail shows only during a swing, for example between two clip events.

Effects simulate **once per frame**, in render-extract (ENG-ARCH, Frame sequence), advancing by the frame's time step, so they move smoothly at any frame rate and keep moving in states that run no ticks. Instances requested during ticks start in the frame's render-extract step. Attached instances follow their entity's or socket's transform, interpolated for the frame like any other transform. A frame's time step is capped at 0.1 s, so a long stall doesn't fling particles.

### Streaming, hot reload, and failures

The clips of an entity's clip set, the meshes of its props and worn items, and the materials of its effects load as dependencies of the entity's assets (ENG-ASSET, Lifetime and memory), so an entity is ready to animate when it appears.

Clip sets, activities, and visual effects are data content and hot-reload (ENG-DATA, Hot reload). Clips are assets and hot-reload as assets do (ENG-ASSET, Asset hot reload), binding to their skeletons again.

| Change | Running state |
| --- | --- |
| A clip set or a clip changes | Animators keep their cues by name; a cue's time is clamped to its new clip's length. A cue the set no longer has is dropped from its layer, as after a load. The changed set plays from the first tick after its new clips have loaded, and the set as it was until then. |
| An activity changes | NPCs doing it keep their phase (`enter`, `loop`, or `exit`) and continue with the new cues. |
| A visual effect changes | Running instances of it restart with the new definition. |

A clip that fails to load, or is invalid, is replaced by the clip placeholder, which holds the skeleton's bind pose, and the error names the clip's file and sub-asset (ENG-ASSET, Failure handling). An invalid animation doesn't fail its file's cook: the cooker warns, naming the file and the sub-asset, and the clip fails when it loads, so the file's mesh and other clips are unaffected. A character whose clips all failed therefore stands in its bind pose instead of vanishing. An invalid clip set, activity, or visual effect follows ENG-DATA's rule for invalid entries.

The clip placeholder holds the bind pose and is 1 s long. The cue's settings still come from the clip set: a looping cue loops it, and a non-looping one sends cue-finished after 1 s, with no root displacement and no clip events, so an activity's `enter` backed by a failed clip still reaches `loop`.

### Budget

Animation designs against ENG-ARCH's 1.3 ms per tick on the main thread (ENG-ARCH, Frame budget), and effects against the 0.5 ms per frame that ENG-ARCH gives visual effects simulation.

| Work per tick | Budget |
| --- | --- |
| Playback: requests, cue times and weights, clip events, root motion | 0.2 ms |
| Pose evaluation and interpolation, layer blending | 0.7 ms |
| Adjustments: look-at, foot placement, and its ray casts | 0.3 ms |
| Sockets and tick poses for render | 0.1 ms |
| **Total** | **1.3 ms** |

The pose evaluation rates (see Update rate) are what keep this budget in a crowded town; parallel playback on workers is added only if profiling shows it missed (ENG-ARCH, Threading).

Foot placement's ray casts count here, not against physics.

## Requirements

- **ENG-ANIM-001** (MUST): A root-motion cue on the base layer moves the character by its full authored root movement, through the character controller, whatever its crossfade.
  - Accept: A test character plays a root-motion lunge authored to cover 2.0 m on open ground, once with no crossfade and once with a 0.2 s crossfade from `idle`, and ends within 2 cm of 2.0 m from its start both times. Facing a wall 1.0 m away, it stops at the wall without passing into it.
  - Refs: ADR-0021
- **ENG-ANIM-002** (MUST): The locomotion system scales an in-place walk or run clip's playback rate to the character's actual horizontal speed in the previous tick, within the clamp on rate scaling.
  - Accept: A test character walking at 0.7, 1.4, and 2.1 m/s on a clip authored at 1.4 m/s plays it at 0.5, 1.0, and 1.5 times its rate, within 2 %, and a planted foot moves less than 2 cm over the ground while it is planted. With `run` authored at 4.0 m/s, at 2.7 m/s the two blend at equal weight, play at 1.0 times their rates within 2 %, and a planted foot moves less than 2 cm.
- **ENG-ANIM-003** (MUST): A cue requested on a layer crossfades linearly from the layer's previous cue over the requested duration.
  - Accept: Requesting `run` with a 0.2 s crossfade while `walk` plays gives `run` a weight of k/12, within 0.01, in the k-th tick of the 12 ticks at 60 ticks per second.
  - Refs: ADR-0021
- **ENG-ANIM-004** (MUST): A requested cue that the animator's clip set lacks keeps the layer's current cue playing and logs one warning per clip set and cue in a development build.
  - Accept: A test system requests the cue `missing` every tick for 10 s on a character whose clip set lacks it; the character keeps its idle cue, and the log holds exactly one warning naming the clip set and `missing`.
- **ENG-ANIM-005** (MUST): Foot placement puts the feet of a character within the adjustment distance, standing on a slope or stair, onto the ground below each foot.
  - Accept: A test character standing still on a 25° slope and on 0.18 m stairs has each foot sole within 2 cm of the ground below it, and neither foot passes into the ground.
- **ENG-ANIM-006** (MUST): Look-at turns the head chain at most 360° per second, easing included.
  - Accept: With a target moved instantly from 60° left to 60° right at 60 ticks per second, the chain's total yaw changes by at most 6° in every tick.
- **ENG-ANIM-007** (MUST): A clip plays on any skeleton that has the bones it animates, by bone name, keeping the target skeleton's bone lengths.
  - Accept: One walk clip plays on two test skeletons with the same bone names, one 1.6 m and one 2.0 m tall. On each, every bone's distance to its parent stays within 1 mm of that skeleton's bind pose in every tick, and the taller character's stride is longer by 25 % ± 2 %.
- **ENG-ANIM-008** (MUST): A save holds every saved entity's animator, and a load resumes each layer's cues at their saved times and weights.
  - Accept: A test NPC is saved 0.4 s into a 1.0 s `sit_down` cue, 50 % through a crossfade. After loading, its pose in the first tick matches the pose of an unsaved run at the same tick within 1 mm per bone, and it reaches the loop at the same tick as the unsaved run. The same holds for a save taken just after a third cue interrupted that crossfade at 50 %.
  - Refs: ENG-SAVE
- **ENG-ANIM-009** (MUST): An equipped item sits at its slot's stowed socket, and at its wielded socket while it has the wield mark.
  - Accept: A test character equips a sword and plays a walk; the sword stays within 1 mm of the hip socket in every tick. After `wield`, it stays within 1 mm of the hand socket; after `stow`, it is back at the hip.
- **ENG-ANIM-010** (MUST): The cooker rejects a routine that names an activity whose cues are missing from the clip set of the character entry holding the routine.
  - Accept: A test character's routine names an activity whose `loop` cue its clip set lacks; the cook fails with an error naming the character entry, the activity, and the cue.
- **ENG-ANIM-011** (MUST): An NPC arriving at its marker plays its activity's `enter` cue and then its loop, and one spawned at its marker starts in the loop.
  - Accept: Of two test NPCs with a `sit` activity, the one that walks to its bench plays `sit_down` before the seated loop, and the one spawned on the bench has the seated loop in its first tick.
  - Refs: ENG-SIM-040
- **ENG-ANIM-012** (MUST): Playback state (cues, times, weights, clip events, and root motion) depends only on ticks and the simulation's random state, never on frame time; ENG-ANIM-014 covers the camera.
  - Accept: The test scene of ENG-ARCH's frame-cap test, with 20 NPCs doing activities with variations, is run at 30 fps, 60 fps, and uncapped; after 3600 ticks, every animator's cues, times, and weights are identical in all three runs.
- **ENG-ANIM-013** (MUST): Each pass of a cue over a clip event's time sends that event once, in the tick in which playback passes it.
  - Accept: A test cue of 1.0 s with an event at 0.5 s loops for 10 s at 60 ticks per second; exactly 10 events are sent, each in the tick whose cue time first reaches 0.5 s.
- **ENG-ANIM-014** (MUST): Clip events, cue times, and root motion don't depend on the camera.
  - Accept: The same 600-tick scripted fight between the player and a test NPC is run twice, once with the camera 3 m from the NPC and once 60 m away and turned away from it. Both runs send the same clip events at the same tick numbers, and the NPC's position differs by under 0.1 mm at every tick.
- **ENG-ANIM-015** (MUST): A clip event bound to a visual effect in a clip set starts that effect at the bound socket.
  - Accept: A test character's clip set binds `foot_left` to a dust effect at `socket_foot_l`; each `foot_left` event starts one instance, whose origin lies within 1 cm of the socket in its first frame.
- **ENG-ANIM-016** (MUST): A save holds no visual effect state.
  - Accept: A save made with a test torch burning and 30 one-shot sparks in flight holds no effect state, and after loading, no sparks exist.
- **ENG-ANIM-017** (MUST): Particles below the terrain height at their position are removed, unless their instance's origin is below it too.
  - Accept: With a rain effect around the camera on open terrain, no particle is drawn below the terrain in 600 frames, while a test fire below the terrain draws its particles there.
- **ENG-ANIM-018** (MUST): A trail is extracted as a ribbon batch that covers the points of its socket over its last `length` seconds.
  - Accept: A test sword tip moving at 20 m/s with a 0.2 s trail produces a ribbon whose points span the tip's positions of the last 0.2 s within one frame's movement, with no gap between consecutive points, at 30 fps and at 144 fps.
  - Refs: ADR-0022
- **ENG-ANIM-019** (MUST): A clip that fails to load or is invalid plays as the bind pose, with an error naming its file and sub-asset.
  - Accept: A test character whose `walk` clip is a corrupt glTF animation stands in its bind pose while walking, and the log holds one error naming the file and `walk`'s sub-asset. A test NPC whose activity's non-looping `enter` clip is corrupt reaches `loop` within 1 s plus one tick.
- **ENG-ANIM-020** (MUST): A hot-reloaded clip set keeps every animator's cues by name and plays the new clips from the next tick.
  - Accept: With a test NPC in its seated loop, the clip set's seated clip is swapped in the source. Within the hot-reload budget of 2 s (ENG-GOAL), the NPC plays the new clip at the same cue time, without leaving the activity.
- **ENG-ANIM-021** (SHOULD): Animation stays within its 1.3 ms per tick on the benchmark scene.
  - Accept: In a capture of the benchmark scene with the per-phase timers, the animation systems' mean time per tick is at most 1.3 ms.
  - Refs: ENG-ARCH-008
- **ENG-ANIM-022** (MUST): The wield mark survives a save and load.
  - Accept: A test character's wielded sword is saved and loaded; it is in the hand in the first tick after the load.
- **ENG-ANIM-023** (MUST): On each layer, only one cue sends clip events: the one with the highest weight when a pass of it begins.
  - Accept: A test character blends walk and run for 10 s, each with `foot_left` and `foot_right`, with run's weight oscillating between 0.45 and 0.55 at 3 Hz; exactly one footstep event is sent per foot contact of the synced cycle, with none dropped or doubled.
- **ENG-ANIM-024** (MUST): An entity's looping visual effects start when it spawns and when a save that holds it loads.
  - Accept: A test torch whose entry lists a fire effect shows the fire in the first frame after its area spawns, and again in the first frame after a save is loaded.
- **ENG-ANIM-025** (MUST): Particles inside an interior volume are removed, unless their instance's origin is inside it too.
  - Accept: With a rain effect around the camera standing in a test house's interior volume, no particle is drawn inside the volume in 600 frames, while a test fire inside the volume draws its particles there.
- **ENG-ANIM-026** (SHOULD): Visual effects simulation stays within its 0.5 ms per frame on the benchmark scene.
  - Accept: In a capture of the benchmark scene with the per-phase timers, effect simulation's mean time per frame is at most 0.5 ms.
  - Refs: ENG-ARCH-008
- **ENG-ANIM-027** (MUST): Requesting the cue that is already playing on a layer, with the same weights, neither restarts it nor its crossfade.
  - Accept: Locomotion requests `walk` every tick for 10 s on a test character; the cue's time rises steadily through every loop, and its weight stays 1 after the first crossfade.
  - Refs: ADR-0021
- **ENG-ANIM-028** (MUST): Of several requests on one layer in one tick, the highest priority wins, and on a tie, the system later in the tick order.
  - Accept: A test character walks while a high-priority system requests `attack` on the base layer in every tick for 1 s; `attack` plays throughout, whichever system runs first, and `walk` returns in the tick after the requests stop. Two equal-priority requests in one tick play the later system's cue.
  - Refs: ADR-0021
- **ENG-ANIM-029** (MUST): A cue that doesn't loop holds its last frame when it ends and sends one cue-finished event.
  - Accept: A test 1.0 s `wave` cue played at 60 ticks per second sends one cue-finished event in tick 60, and the pose in ticks 61–120 equals its last frame within 1 mm per bone.
- **ENG-ANIM-030** (MUST): An animator whose pose is evaluated every 2nd or 4th tick, or on the reduced update, sends an interpolated tick pose on every tick between evaluations.
  - Accept: A test NPC walking 50 m from the camera at every 4th tick, and one on the reduced update, each send a tick pose in every tick, and their hand bones move by equal steps within 10 % between consecutive ticks of one interval.
- **ENG-ANIM-031** (MUST): An animator that comes into view sends its next pose as a teleported pose.
  - Accept: A test NPC 30 m away that walks for 10 s out of view and then enters it shows its old pose for at most one tick and one frame, then its current pose as a teleported pose, with no frame blending from the pose it had when it left view. A test NPC 10 m away shows its current pose in the first frame it is in view.
- **ENG-ANIM-032** (MUST): An NPC whose activity's `enter` is a root-motion cue moves by that cue, and navigation doesn't move it while the cue plays.
  - Accept: A test NPC with a navigation target walks to its bench, whose `sit_down` cue moves it 0.4 m; it ends within 2 cm of the clip's end position relative to the marker, and the crowd sets no intent for it during the cue.
- **ENG-ANIM-033** (MUST): The cooker rejects a clip set whose clips fail the bone check against the skeleton of a character entry that names it.
  - Accept: A test character entry names a humanoid clip set while its mesh has a quadruped skeleton with no shared root bone; the cook fails with an error naming the character entry, the clip set, and the clip.
- **ENG-ANIM-034** (MUST): The cooker rejects a slot socket missing from the skeleton of a character whose starting items fill that slot, and a `hides` name missing from the carrier's mesh.
  - Accept: A test character starts with a sword in a slot whose `wielded_socket` its skeleton lacks, and with gauntlets that hide `forearms_x`, which its mesh lacks; the cook fails with two errors, naming the slot and socket, and the item and part.
- **ENG-ANIM-035** (MUST): `wield` on a stack that isn't equipped, or whose slot has no wielded socket, changes nothing and logs a warning naming the stack and the entry its effect comes from.
  - Accept: A test dialogue effect runs `wield` on a carried, unequipped sword; the sword has no wield mark afterward, and one warning names the sword and the dialogue entry.
- **ENG-ANIM-036** (MUST): Wielding an item into a wielded socket that another item of the carrier occupies stows that other item.
  - Accept: A test character wielding a torch in the right hand wields a sword whose slot uses the same socket; the torch loses its wield mark and is at its stowed socket in the same tick.
- **ENG-ANIM-037** (MUST): An activity's props are attached while the NPC's phase is `enter`, `loop`, or `exit`, and at no other time.
  - Accept: A test NPC sweeping with a broom prop has the broom at its hand socket from the first tick of `enter` to the last tick of `exit`, and not before or after; another spawned at its marker, and a third loaded from a save in the loop, have the broom in their first tick. No broom entity exists at any time.
- **ENG-ANIM-038** (MUST): A hot-reloaded activity keeps each NPC doing it in its phase, with the new cues.
  - Accept: With a test NPC in the loop of `sit`, the activity's `loop` cue is changed in the source; within the hot-reload budget of 2 s (ENG-GOAL), the NPC plays the new loop cue without replaying `enter`.
- **ENG-ANIM-039** (MUST): A hot-reloaded visual effect restarts its running instances with the new definition.
  - Accept: With a test campfire effect playing, its emitter's color is changed in the source; within the hot-reload budget of 2 s (ENG-GOAL), the instance has no particles of the old color left and its particle count has restarted from zero.
- **ENG-ANIM-040** (MUST): A visual effect farther from the camera than its draw distance doesn't simulate.
  - Accept: 50 test fire effects placed 100 m from the camera, with the default draw distance, take under 10 µs per frame in effect simulation, by the per-phase timers, and submit zero particles; moved to 20 m, they play.
- **ENG-ANIM-041** (MUST): The cooker warns about a character entry whose clip set lacks a locomotion cue.
  - Accept: A test character's clip set lacks `swim`; the cook succeeds with one warning naming the character entry, the clip set, and `swim`.
- **ENG-ANIM-042** (MUST): An attached item stays within 5 mm of its socket on the skinned carrier in every frame, not only at ticks.
  - Accept: At 144 fps with 60 ticks per second, a test sword wielded during a swing whose hand moves at 6 m/s stays within 5 mm of the skinned hand's socket position in every frame.
- **ENG-ANIM-043** (MUST): Look-at faces a new target within its limits and up to 120° from the head's direction within 0.5 s, and returns the head to rest for a target outside its limits.
  - Accept: With a target moved instantly from 60° left to 60° right, the head points within 2° of the target 0.5 s later; with the target moved behind the character, the head is back at rest within 0.5 s. A target 100° to the side leaves the chain's total yaw at no more than 70°.
- **ENG-ANIM-044** (MUST): The player's root-motion cue turns the character toward the input direction at no more than the clip's steer rate.
  - Accept: During a test dodge with a steer rate of 90° per second, input held 90° to the side turns the player by 45° ± 2° over 0.5 s; with a steer rate of 0, it doesn't turn.
- **ENG-ANIM-045** (MUST): A layer with a bone mask changes only the bones in its mask.
  - Accept: A test character runs on the base layer while an upper-body layer plays `attack`; every leg bone matches a run without the attack within 0.1 mm, and every arm bone differs.
- **ENG-ANIM-046** (MUST): Cues requested together with weights blend by weight, and looping ones stay synced by normalized time.
  - Accept: `walk` and `run`, with cycles of 1.0 s and 0.7 s, requested at weights 0.5 and 0.5 for 10 s, have equal normalized times within 0.001 in every tick, and the pose equals the 50 % blend of the two clips sampled at that normalized time within 1 mm per bone.
- **ENG-ANIM-047** (MUST): An activity's variations replace one pass of the loop at intervals drawn from `variation_interval`, using the simulation's random generator.
  - Accept: A test NPC in a loop with two variations at equal weight and an interval of 8–20 s plays for 1 hour; every gap between variations lies within 8–20 s, each variation plays 40–60 % of the time, and a second run with the same seed gives the same sequence.
- **ENG-ANIM-048** (MUST): A clip set that extends another uses its own clips for the cues it overrides and the base set's clips for all others.
  - Accept: A test orc set extending a humanoid set overrides `walk`; an orc plays the orc `walk` and the humanoid `idle`, and a change to the humanoid `idle` reaches the orc on hot reload.
- **ENG-ANIM-049** (MUST): An effect instance spawns no particle beyond 4,096 live particles.
  - Accept: A test emitter with a rate of 10,000 particles per second and a 2 s lifetime never has more than 4,096 live particles in 600 frames. With 20 such instances at different distances, live particles stay at or below 60,000, and the instance nearest the camera keeps 4,096.
- **ENG-ANIM-050** (MUST): NPCs on the reduced update advance their playback with that update, including root motion applied to their transform and cue-finished events, and send no clip events.
  - Accept: A test NPC on the reduced update reaches its bench and goes from `sit_down` to the seated loop at the same clock time, within 250 ms, as one in full simulation, ends within 2 cm of the same position, and sends no `foot_left` events on its way. A test NPC switched from full to reduced simulation halfway through `sit_down`, and one switched the other way, each finish the cue and reach the loop within 2 cm of that position.
- **ENG-ANIM-051** (MUST): An animator whose instance render drew in a shadow cascade or a preview view in the previous frame counts as in view.
  - Accept: A test NPC outside the main frustum whose shadow falls into view, and a test character shown in a preview view, each send a new tick pose every tick it is due.
- **ENG-ANIM-052** (MUST): A clip set whose clips fail the bone check against a skeleton at run time leaves the animator in its bind pose, with one error.
  - Accept: A test game system that spawns an entity with a mesh whose bones share none with its clip set's skeleton shows the bind pose and logs one error naming the clip set and the mesh.
- **ENG-ANIM-053** (MUST): Effects advance by at most 0.1 s per frame, and emitters beyond 30 m spawn at half their rate.
  - Accept: A frame stalled for 1 s by a test hook moves a test emitter's particles by at most their motion over 0.1 s. A test emitter of 100 particles per second at 40 m spawns 50 ± 5 per second.
- **ENG-ANIM-054** (MUST): `stop_visual_effect` stops only the named entity's looping instances of the named effect.
  - Accept: With a test entity playing two looping effects and a second entity playing one of them, stopping that effect on the first entity ends only its instance of it.
- **ENG-ANIM-055** (MUST): A wield mark on an item without an equipped mark is removed on load with one warning.
  - Accept: Loading a test save whose wielded sword's slot comes from a disabled mod leaves the sword unequipped and not wielded, and logs one warning naming it.

## Open questions

None.

## References
