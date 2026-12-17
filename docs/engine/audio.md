---
id: ENG-AUD
title: Audio
status: review
summary: The audio crate: audio library, the sound asset kind, how content names sounds, playback and voice limits, spatial sound, the mixer and its buses, music, voice-over playback, sounds from animation and surfaces, application states, output devices, hot reload, failures, and the audio budget.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ENG-LOOP, ENG-ASSET, ENG-DATA, ENG-WORLD, ENG-SIM, ENG-DLG, ENG-PHYS, ENG-TER, ENG-ANIM, ENG-CMB, ENG-REN, ADR-0003, ADR-0018, ADR-0021, ADR-0025, ADR-0026, ADR-0027, ADR-0028]
---

# Audio

## Purpose

Mudwright plays sound effects, music, and voice-over (ENG-GOAL, Capability goals). This spec defines the audio crate, which sits in layer 2 and doesn't depend on the ECS (ENG-ARCH, Crate layering), the audio thread it feeds through message queues (ENG-ARCH, Threading), and the content and asset kinds that sounds come from.

## Scope

- In: the audio library, the sound asset kind, the `sound_event`, `music_track`, `ambience_bed`, and `surface_sound` content kinds, playback and voice limits, spatial sound with attenuation, panning, and occlusion, the mixer and its buses, music selection, voice-over playback, sounds from clip events and surfaces, audio in each application state, output devices, hot reload, failures, and the audio budget.
- Out: lip sync (kept possible, ENG-ARCH, Kept-possible checklist); the settings screens (UI spec); which language's clips exist and how language packages ship (localization spec); subtitles and their display (UI spec); HRTF and other headphone-specific 3D processing; adaptive music made of stems or synced to beats.

## Design

### Overview

The audio crate is a layer 2 subsystem: it knows sounds, voices, buses, and a listener, but not entities (ENG-ARCH, Crate layering). The world layer decides what plays and sends commands to it in step 6 of the frame sequence; the audio thread mixes and never reads the world (ENG-ARCH, Threading).

```mermaid
flowchart LR
    S[Systems, clip events, effects] -->|sound event + emitter| W[World layer: audio extract]
    M[Music selection] --> W
    W -->|commands, step 6| Q[(Command queue)]
    Q --> A[Audio thread: voices, buses, mix]
    A -->|positions, voice ended| R[(Status queue)]
    R --> W
```

Three things decide what plays:

- **Sound events**: code, clip events, and effects name a sound event, never a sound asset (see Naming sounds).
- **Music tracks**: the world layer picks the music track whose conditions hold (see Music).
- **Voice-over**: the dialogue runtime plays a line's clip, found by line tag and language (ENG-DLG, Line tags and voice).

Audio never feeds back into the simulation, except that a voice clip's length paces a dialogue line (ENG-DLG, Running a conversation), which the dialogue runtime reads from the clip's cooked length, not from playback. So muting audio, or a missing output device, never changes world state (ENG-ARCH-002).

Pacing reads the cooked clip length, so a line lasts the same with or without a working device. A line and its clip both start in the same frame and both run on real time, so a line ends within 50 ms of its clip's end. A clip that failed to cook, or whose cooked length can't be read, paces its line by reading time, as a missing clip does (ENG-DLG, Running a conversation), so a voiced line never flashes past.

### Output and mixer

The audio crate outputs through an SDL3 audio stream, reached through the platform crate's SDL wrapper, and mixes in its own code (ADR-0028). SDL's device thread calls the crate's mix function, which is the **audio thread** of ENG-ARCH (Threading). Each call:

1. Takes every command waiting in the command queue, without blocking.
2. Renders each playing voice: reads its sound data, resamples it to the device rate with its pitch, applies its gain and low-pass filter, and pans it into the device's channel layout.
3. Sums voices into their buses, applies ducking and bus volumes, adds the reverb, and sums the buses into the master bus.
4. Posts status, such as playback positions and ended voices, to the status queue.

The mixer pans to stereo, 5.1, and 7.1, matching the device's layout; stereo also covers headphones. A device with any other layout, such as mono or quad, gets the stereo mix, which SDL converts. Non-positional sounds go to the front left and right channels, a mono one equally to both, and never to the center or LFE channels.

The crate's own code on the audio thread never allocates, locks, or waits: sound data reaches it as shared, immutable buffers that the main thread keeps alive until the audio thread reports it has released them. SDL's internal locking around the stream it calls back from is outside the crate's control and outside this rule.

**Queue overflow**: the command queue holds 1024 commands. In step 6, the world layer ranks the frame's pending sound event plays by priority and enqueues only those that fit below three quarters of the queue, dropping the rest with one warning per frame. Only a play that would take a real voice needs the queue: one that starts virtual (see Playback and voices) sends no command and is never dropped. Plays of music, ambience beds, and voice-over, and stop, pause, volume, and move commands, are never dropped and may use the last quarter. A dropped play returns an invalid voice handle, and every operation on one does nothing. Filling the whole queue is a bug: a debug assertion in development builds, an error in the log in release builds.

The status queue holds 4096 reports. Position reports are dropped while it is three quarters full; reports that a voice ended or that a sound buffer was released use the last quarter and are never dropped, so the main thread always learns when it may free a buffer.

The command and status queues are fixed-capacity, lock-free, single-producer single-consumer queues. Mixing is in 32-bit float at the device's sample rate.

### Sound asset kind

The **sound** asset kind holds audio the engine plays. The cooker reads WAV, FLAC, and Ogg Vorbis sources and writes one of two cooked forms, chosen by an import setting (ENG-ASSET, Import settings):

| Form | Codec | Loaded as | Used for |
| --- | --- | --- | --- |
| Resident | 16-bit PCM | Base part only, kept in memory | Short effects, footsteps, UI sounds |
| Streamed | Ogg Vorbis, decoded with symphonia | A small base part and detail parts of a few seconds each (ENG-ASSET, Asset parts) | Music, ambience beds, long voice clips |

The cooked asset also records its length, sample rate, and channel count, so the dialogue runtime can pace a line without loading the clip.

The `form` import setting is `resident`, `streamed`, or `auto`, the default, which cooks sources up to 10 s resident and longer ones streamed. Streamed detail parts are about 2 s each, requested at urgent priority, with at least 2 s read ahead of playback. Each decodes on its own: it carries the Vorbis headers and repeats the last packet of the part before it, which the decoder overlaps with. Vorbis is decoded on workers into PCM blocks, so the audio thread only reads PCM; the blocks a voice holds count against the sound kind's memory meter (ENG-ASSET, Lifetime and memory). A streamed voice starts once the part it starts in has loaded, and a part that arrives late plays as silence while playback keeps its time. The placeholder is silence of zero length (ENG-ASSET, Failure handling). Packages already compress resident sounds on disk with zstd (ENG-ASSET, Background loading); a compressed resident form, such as ADPCM, can be added later as an import setting if memory gets tight. A source may decode to at most 134,217,728 samples over its channels, about 23 minutes of stereo at 48 kHz, so that its cook stays within the cook budget (ENG-MOD, Budget); a longer one fails the cook. Sounds are mono or stereo, and the cooker reports a source with more channels as invalid content; a positional sound uses mono, and a stereo source played positionally is mixed down.

### Naming sounds

A **sound event** is an entry of the engine's `sound_event` content kind. It wraps one or more sound assets with the rules for playing them, so code and content say what happens ("footstep", "sword_swing") and the entry says how it sounds (ADR-0026).

A sound event has these fields:

| Field | Meaning |
| --- | --- |
| `sounds` | One or more sound assets, each with an optional weight (see the pick rule below). |
| `volume`, `pitch` | Base values, each with an optional random range. |
| `bus` | The bus it plays on (see Mixer and buses). |
| `spatial` | Whether it is positional, and its minimum and maximum distance (see Spatial sound). |
| `priority` | An integer from 0 to 255, higher wins, for ranking against the voice limit (see Playback and voices). Default 128. |
| `limit` | Optional: at most this many instances at once, and whether a new play replaces the oldest or is dropped. |
| `loop` | Whether it loops until stopped. A sound emitter's mode overrides it (see Ambience). |

In a TOML entry, `sounds` is a list of tables, each with `sound`, an asset path, and an optional `weight`, 1 by default. `volume` and `pitch` are linear and 1 by default; the random ranges are `volume_spread` and `pitch_spread`, and each play draws evenly from that far below the base to that far above it. `bus` names a bus in lowercase, `effects` by default. `spatial` is a table of `min` and `max` in meters; without it, the event isn't positional. `limit` is a table of `count` and `mode`, which is `replace_oldest`, the default, or `drop`. `loop` is false by default.

**Pick rule**: each play picks one sound at random, by the weights of the sounds other than the one played last, and from all of them on the first play or when there is only one. So an event of two sounds alternates whatever their weights, and weights matter from three sounds on. Sounds that failed to load are left out while another is available.

The cooker checks every sound event reference in content: in clip sets, effects, surface sounds, and sound emitters. Code names sound events by ID at run time, so an unknown ID there plays nothing and logs one error per ID.

Code plays a sound event by entry ID, either at a position, attached to an entity, or without a position (UI and other non-positional sounds). A mod retunes or replaces a sound event like any entry, without code.

The random pick and random variation use a random source separate from the simulation's, since audio never changes world state.

### Playback and voices

A **voice** is one playing instance of a sound. Playing a sound event returns a voice handle (ENG-CORE, Handles), which the caller can use to stop it, change its volume, or move it; a one-shot whose handle is dropped plays to its end. A voice attached to an entity follows the entity's interpolated transform, which the world layer sends each frame, and stops when the entity despawns.

The mixer renders at most 64 voices, called **real** voices. Eight of them are reserved, so they never compete with sound events: two for music, so a crossfade has both tracks; two for ambience beds; and four for voice-over. Music, ambience beds, and voice-over are never made virtual.

Sound events compete for the other 56. When more want to play, the audio crate's main-thread side, in step 6, keeps the highest-ranked ones real, by priority and then by audible volume, and makes the rest **virtual**: it advances a virtual voice's playback time by real time, it isn't mixed, and it becomes real again, at its current position, when it ranks high enough. A real voice comes free once the one it held has faded out, so a new play that ranks among the real voices while all of them are in use starts in the next frame, from its beginning. A virtual voice keeps its last occlusion value for ranking, since occlusion rays are cast only for real voices. A voice of a streamed sound isn't made virtual: it is stopped instead and counts as ended, so it holds no detail parts. Beyond 512 virtual voices, the lowest-ranked is dropped. A virtual one-shot that ends while virtual is simply gone. **Audible volume** is a voice's gain after its sound event's volume, attenuation, occlusion, and bus volumes; a voice beyond its maximum distance has none, and is virtual at once.

A sound event can also limit its own instances, real and virtual together, so that 20 arrows hitting at once don't play 20 impacts: beyond its limit, a new play replaces the oldest instance or is dropped, as the entry says.

There are 64 real voices and 8 reserved, and up to 512 virtual ones, at default settings. Starts, stops, and volume changes ramp over 5 ms so they never click.

### Spatial sound

Positional sounds have three effects, all computed per voice from the listener and the emitter:

- **Attenuation**: within the minimum distance, the voice plays at full level. Beyond it, the gain falls as minimum distance divided by distance, and over the last 20% of the range up to the maximum distance it also fades linearly to zero, so the voice is silent at the maximum without a jump.
- **Panning**: the voice is placed by direction in the output's channel layout, with constant total power, between the two speakers adjacent to its direction, at the ITU angles: ±30° in stereo; ±30° and ±110° in 5.1; ±30°, ±90°, and ±150° in 7.1. In stereo, a direction behind the listener is folded onto the front arc. The center and LFE channels get no positional sound.
- **Occlusion**: when geometry lies between the listener and the emitter, the voice is quieter and muffled by a low-pass filter. This matters because interiors are in place (ENG-WORLD, Interiors), so the next room or the street outside plays from where it is.

Occlusion uses physics ray queries (ENG-PHYS, Collision layers and queries), issued by the world layer and passed to the audio crate as a per-voice occlusion value, so the audio crate stays free of physics. The ray tests only the World layer: terrain, scenery, and static and kinematic entities such as doors. Characters, loose objects, and water don't occlude, and the emitter's own entity is excluded from the ray. A ray is blocked or clear, and the voice's occlusion value moves toward 1 or 0 over 0.2 s, so it doesn't click when a ray flips. Fully occluded means 9 dB quieter and a low-pass at 1 kHz.

The listener follows the active camera's position and orientation. Occlusion is one ray per real positional voice, re-tested at 10 Hz, spread across frames. A new voice's first ray is cast before it plays, and the voice starts at that ray's result instead of moving to it; a voice that turns real again after being virtual gets its ray at once. The 9 dB and 1 kHz are game settings. Several walls occlude no more than one; thickness isn't measured.

#### Reverb

Every positional voice sends part of its signal to one shared reverb, whose preset depends on where the listener is (ADR-0027). An interior volume can name a **reverb preset**, such as a small room, a hall, or a cave; outside every volume, the region entry's default applies. When the listener moves between them, the old preset fades into the new one.

Presets are a fixed set built into the engine, chosen by name, with a wet level that the volume can scale. The wet level is the energy of the reverb's tail relative to the voice's direct sound. An unknown preset name is invalid content.

| Preset | Decay time | Default wet level |
| --- | --- | --- |
| `none` | 0 s, no reverb | — |
| `small_room` | 0.4 s | −12 dB |
| `hall` | 1.8 s | −8 dB |
| `cave` | 3.5 s | −6 dB |

In a place entry, an interior volume's `volume` table (ENG-WORLD, Place content kind) names its preset in `reverb` and scales its wet level by `reverb_wet`, a linear factor of at least 0, 1 by default. A region entry names its default in `reverb`; without one, it uses `none`. The innermost volume containing the listener that names a preset wins where volumes overlap, matching the rule for lighting (ENG-REN, Lighting); a volume without a preset leaves reverb to the volumes it lies in, or to the region's default. Reverb follows the listener only: a sound inside a hall heard from the street outside gets the street's reverb, muffled by occlusion.

### Mixer and buses

Every voice plays on one of a fixed set of engine buses, all under a master bus:

| Bus | Carries |
| --- | --- |
| Music | Music tracks. |
| Ambience | Ambience beds and sound emitters. |
| Effects | Sound events from gameplay, animation, and the world. |
| Voice | Voice-over, from conversations and barks. |
| UI | Screen sounds. |

Each bus, and the master bus, has a player volume setting, which the settings screens show (UI spec). A sound event names its bus. Games can't add buses; a game that wants finer control tunes its sound events.

**Ducking**: while a voice-over voice is audible, the music and ambience buses are lowered, and they return when none is. A paused voice, or a bark beyond its maximum distance, is not audible and doesn't duck. Bus volumes don't count here, so a player volume setting changes only its own bus's level.

Ducking lowers music and ambience by 6 dB, with a 0.3 s attack and a 1 s release, each a linear ramp in decibels that is complete after its time; both times are game settings. Conversation lines and barks duck alike. Effects aren't ducked, so combat stays audible under a bark. Volume settings are stored in the player's settings, not in saves.

### Music

Music is chosen by the engine from content. A **music track** is an entry of the engine's `music_track` content kind: a sound asset, a condition (ADR-0003), and a priority. The world layer evaluates the conditions and plays the highest-priority track whose condition holds; when the winner changes, the old track fades out and the new one fades in.

**Linger**: a higher-priority track takes over as soon as its condition holds. A lower-priority one takes over only after the playing track's condition has been false for that track's linger time, so combat music starts at once but doesn't drop out between two fights. If the condition holds again during the linger, the track keeps playing.

Conditions cover the usual cases through existing query functions: the active region or area, whether the player is in an interior, whether any NPC is engaged in combat with the player (`player_in_combat`, ENG-CMB, Content interface), the in-game time (ENG-SIM), and world-state variables. A game adds query functions for anything else, and may replace the selection with its own Rust code.

Music tracks stream from detail parts at urgent priority (ENG-ASSET, Asset parts), so they keep playing during Hold. Each track has a fade time, default 2 s, and a linger time, default 5 s. Ties in priority are broken by entry ID order, so mod load order doesn't change which track wins. The conditions are evaluated at 4 Hz, not every tick.

A music track, and an ambience bed (see Ambience), has these fields. It plays looped, without a position, from the start of its sound.

| Field | Meaning |
| --- | --- |
| `sound` | The sound asset. Required. |
| `condition` | When it may play. Without one, it always may. |
| `priority` | An integer, higher wins. Default 0. |
| `fade` | Seconds it takes to fade in or out, at least 0. Default 2. |
| `linger` | Seconds its condition must have been false before a lower-priority entry takes over, at least 0. Default 5. |

### Ambience

Ambient sound comes from two sources (ADR-0027):

- A **sound emitter** is a scenery item in a place entry. It costs no entity and nothing in saves, and it plays only while its area is loaded and the listener is within its sound event's maximum distance.
- An **ambience bed** is an entry of the engine's `ambience_bed` content kind: a looping, non-positional sound asset with a condition and a priority. Beds are chosen and crossfaded exactly like music tracks, with fade and linger times, on the ambience bus. Wind in the hills, room tone in a cellar, and night insects are beds.

A sound emitter, and the emitter component below, has these fields:

| Field | Meaning |
| --- | --- |
| Sound event | The sound event it plays. |
| Mode | `loop`, which plays the sound event looped, or `interval`, which plays it as one-shots. The mode overrides the sound event's `loop` field. |
| Interval | For `interval`: the minimum and maximum seconds between one-shots, picked at random each time. |

In a place entry, a sound emitter is a scenery item with a `sound` table of `event`, `mode`, `loop` by default, and `interval = [min, max]`. The emitter component is registered as `sound_emitter`, with the same fields.

A looping emitter that comes into range starts at a random point in its sound, so neighboring emitters of one sound event don't play in step, and stops when the listener leaves the range. An interval emitter waits a random interval first, and each interval runs from the end of one one-shot to the start of the next; waits don't run while world sounds are held (see Application states). An emitter whose sound event isn't positional has no maximum distance, so it plays while its area is loaded.

An ambient sound that must change at run time, such as a fountain a quest turns off, is an entity with an **emitter component**. It plays like a sound emitter, at its entity's position, which its voice follows. Despawning the entity or removing the component stops the sound; changing a field restarts it with the new fields.

One bed plays at a time, as with music. Several layers at once, such as wind plus birds, are one bed asset or local emitters. Random intervals and start points use the audio random source, not the simulation's.

### Application states

What plays follows the application state (ENG-LOOP, State model):

| State | World sounds and voice-over | Music and ambience beds | UI |
| --- | --- | --- | --- |
| Play, and game states that run ticks | Play | Play | Play |
| Paused | Pause, and resume where they stopped | Keep playing | Play |
| Hold | Pause, and resume where they stopped | Keep playing (ENG-ASSET, Asset parts) | Play |
| Edit | None: no ticks run, so nothing starts them | Ambience beds, sound emitters, and reverb play; music is off unless the editor's music toggle is on | Play |
| Boot, Loading, Main menu | None: no world is loaded | Main-menu or loading music, if a game sets one | Play |
| Exit | Every bus fades out over 0.2 s before the device closes | | |

World sounds here are every sound event off the UI bus, positional or not, so a `play_sound` effect without a position pauses too. A game's own state that runs no ticks plays like Hold.

Pausing freezes a voice in place, so a bark resumes mid-sentence. The current line of a running conversation is the exception: its clip follows the line's time, which keeps running in Paused while the dialogue screen is the top screen, and the dialogue runtime pauses and resumes the clip with it (ENG-DLG, Running a conversation), so the line and its clip stay in sync. A paused voice-over voice isn't audible, so ducking releases while it is paused.

Edit plays ambience so that authors hear where emitters are and how beds and reverb are tuned without a play test (ENG-ARCH, Edit mode). The editor spec defines the toggle.

**Focus**: when the window loses focus, all audio is muted by default, and returns when focus does. A player setting keeps it playing instead. Muting changes nothing else: if the simulation keeps running while unfocused (ENG-PLAT, OS events), a voiced line plays on and advances unheard.

Music is lowered by a game setting while Paused, default 0 dB.

### Voice-over

The dialogue runtime plays a line's voice clip, found by line tag and current language (ENG-DLG, Line tags and voice), on the voice bus. A line without a clip for the current language plays nothing (ENG-GOAL-026). The skip command stops the clip (ENG-DLG-046).

- **Conversation lines** play from the speaker's position, with a short attenuation range and reduced panning, so speakers in a multi-person conversation sound placed but every line stays clear. They get no occlusion and no reverb send, so a camera swinging behind a pillar never muffles a line.
- **Barks** are positional like any world sound, with occlusion and reverb, on the voice bus, with their own minimum and maximum distance. A bark beyond its maximum distance keeps its playback time but is silent, so it neither ducks nor needs a slot to stay in sync.

Voice clips aren't sound events, so the game settings below give them what a sound event would: the voice bus, their distances, and the four reserved voice-over slots instead of a priority. A conversation line always takes a slot, cutting off a bark if all four are in use: the bark farthest from the listener, or the oldest line if all four hold lines. Its clip then starts in the next frame, once the cut-off voice has faded out, as a sound event's does. A new bark with all four slots in use replaces the farthest bark if that one is farther than the new one, and is otherwise dropped. A bark that is cut off or dropped still paces by its clip's length (ENG-DLG, Barks), so its subtitle doesn't change.

**Line start**: the dialogue runtime requests a line's clip when it reaches the element before the line, so a streamed clip's base part and first detail part are usually loaded when the line starts. If the clip isn't ready then, the line and its clip start together once it is, waiting up to 200 ms; after that, the line is paced by its reading time, and the clip doesn't play. While a line waits, the screen keeps showing the element before it, and UI commands for that element are ignored. The 50 ms between a line's end and its clip's end (ENG-AUD-047) is measured at the output buffer.

Each playing clip's position, in seconds, is reported back through the status queue every frame, so animation can read it for lip sync later (ENG-ARCH, Kept-possible checklist). Nothing in the simulation reads it.

The speaker's position is its `head` socket if the skeleton has one, else 1.6 m above its origin. Conversation lines use a 2 m minimum and 20 m maximum distance and half the normal panning, which halves the source's angle from straight ahead before panning, and barks a 3 m minimum and 30 m maximum; these are game settings. The player character's lines play the same way, from the player. Voice clips are streamed from detail parts like music when longer than a few seconds, at urgent priority.

### Sounds from animation, surfaces, and effects

Three paths turn events into sound events without game code:

- **Clip-event bindings**: a clip set can bind a clip event to a sound event at a socket, in its `sounds` field, as it binds one to a visual effect (ENG-ANIM, Animation logic; Clip events): `swing` plays `sword_swing` at the right hand, and the voice follows the socket.
- **Footsteps**: an engine footstep system handles the `foot_left` and `foot_right` clip events. It casts a short ray down from the skeleton's `foot_l` or `foot_r` socket, or from the character's position on a skeleton without it, and plays at the ray's hit point, reads the surface of the hit, and plays the matching sound event from the `footstep` surface sound entry (see below). Ground under water counts as a hit on water, played at the water's surface. Landings use the same path on the `land` clip event, from the character's position, with the `landing` entry.
- **Effects**: two effect types let dialogue, quests, and other content trigger sounds (ADR-0003): `play_sound(sound_event)` plays a sound event without a position, and `play_sound_at(sound_event, entity)` at an entity, such as a placed entity used as a marker, whose voice follows it. An entity that isn't spawned plays nothing, with a warning.

A **surface tag** names what a surface is made of, such as `grass`, `wood`, or `stone`. Collision assets get one through the collision kind's `surface` import setting (ENG-ASSET, Import settings), empty by default for none, so one import rule can tag a whole asset pack; a terrain layer table gets an optional `surface` field (ENG-TER, Source files). A query hit already carries the collision asset or the terrain layer (ENG-PHYS, Collision layers and queries; ENG-TER, Collision), so finding the tag is a lookup:

| Hit | Surface tag |
| --- | --- |
| Scenery | Its collision asset's tag. |
| Terrain | The hit layer's `surface` field. |
| An entity, such as a door or a loose object | Its collision asset's tag. |
| Water (ENG-PHYS, Water and swimming) | `water`, always. |
| Anything without a tag | None, so the entry's default applies. |

A **surface sound** is an entry of the engine's `surface_sound` content kind: a table from surface tag to sound event, plus a default for untagged or unknown surfaces. In a TOML entry, `surfaces` is a table from surface tag to sound event ID, and `default`, required, names the default's sound event. The engine reserves two entry IDs, `footstep` and `landing`; if a game defines neither, its characters play no footsteps, and a warning is logged once at Boot. A game names its own entries, such as `body_fall` or `arrow_impact`, and plays them at a hit. A mod adds a surface by tagging its assets and adding rows.

A collision asset has one surface tag; per-triangle tags from glTF materials are left for later. Footsteps are played only for characters in full simulation within the largest maximum distance of the `footstep` entry's sound events, so NPCs far away cost no rays. Footstep rays go through the world layer's physics queries, like occlusion rays.

### Output devices

By default the game plays on the operating system's default output device and follows it when it changes, such as when a headset is plugged in, without a restart. A player setting can pin a specific device, by name; if that device disappears, playback moves to the default and moves back when it returns. The main loop checks for device changes once a frame, and SDL reports them as they happen.

When no output device exists, or the device fails, the audio thread keeps running on a silent output, so voices start, play, and end on time, and the game keeps running. A device that fails while open is SDL's to handle: it keeps calling the mix function at the device's pace, and moves a default device's stream to the new default. When no device opens at startup, the log gets one warning, and a thread of the platform crate takes the device thread's place: it calls the mix function at real-time pace, in 48 kHz stereo, until a device appears. Since nothing in the simulation reads playback, world state is the same with or without sound (see Overview).

The device's own sample rate and channel layout are used, and the mixer adapts when they change. The default buffer aims at about 20 ms of latency.

### Saves and edit mode

Audio playback is transient (ENG-ARCH, Edit mode): saves hold no voices, positions, or music state. An emitter component is plain component data and is saved like any other, but not its playback. After loading a save or restoring an edit-mode snapshot, every voice is stopped; music and ambience beds are selected again, and emitters start again from their beginning. Starting a new game and returning to the main menu replace the world too, and stop every voice the same way.

After a load, music and beds fade in rather than cut in.

### Hot reload and failures

In development builds:

- A swapped resident sound: playing voices finish with the old data, and the next play uses the new (ENG-ASSET, Asset hot reload).
- A swapped streamed sound: a playing voice continues at the same time in the new data, once its first detail part has loaded again.
- A changed sound event, surface sound, music track, or ambience bed: new plays and the next selection use the new entry; playing voices keep their settings.
- A changed sound emitter in a place entry is handled like other scenery (ENG-WORLD, Hot reload): its voice stops and the new emitter starts.

Failures never stop play (ENG-GOAL-032). A sound asset that fails to cook, read, or decode plays as silence and is reported once (ENG-ASSET, Failure handling). A streamed sound whose detail part fails stops at the last good block. A failed output device is handled as under Output devices.

### Budget

| Where | Budget |
| --- | --- |
| Main thread, step 6: audio extract, voice ranking, occlusion rays, music and bed selection, sending commands | 0.3 ms per frame (ENG-ARCH, Frame budget) |
| Tick: footstep system, including its rays | Within Other gameplay (ENG-ARCH, Frame budget) |
| Audio thread: mixing 64 real voices with filters and reverb into 7.1 | 20% of one core of the reference machine |
| Workers: decoding streamed sound | Jobs of at most 5 ms (ENG-ASSET, Background loading) |
| Memory: loaded sound data | 256 MB in the benchmark scene |

The audio thread and memory figures are targets that ENG-AUD-040 and ENG-AUD-041 check. The memory figure is part of the RAM budget (ENG-GOAL-004), not added to it.

## Requirements

- **ENG-AUD-001** (MUST): World state never depends on audio output or playback.
  - Accept: The ENG-ARCH-002 test scene, extended with a voiced conversation and footsteps, is run once with an output device, once with no device, and once with the master volume at 0. After 3600 ticks, the serialized world state is identical in all three runs.
  - Refs: ENG-ARCH-002
- **ENG-AUD-002** (MUST): A voiced line lasts its clip's cooked length, whether or not an output device works.
  - Accept: With no output device, a test line with a 4 s clip and the advance setting advances 4 s ± one tick after it starts.
- **ENG-AUD-003** (MUST): The audio crate's own code on the audio thread never allocates memory, takes a lock, or waits; SDL's internal stream locking is excluded.
  - Accept: In a test build that counts allocations, and lock acquisitions through the crate's own primitives, per thread, the benchmark run records none on the audio thread.
- **ENG-AUD-004** (MUST): The mixer plays without underruns.
  - Accept: The benchmark run on the reference machine, with 64 real voices and 7.1 output, reports no mix callback that misses its deadline.
- **ENG-AUD-005** (MUST): A sound event with several sounds picks one at random per play, by weight.
  - Accept: 3000 plays of a test sound event with three equally weighted sounds pick each between 900 and 1100 times. With weights 2, 1, and 1, the first sound is picked between 1,100 and 1,300 times, around the 1,200 that the no-repeat rule gives for those weights.
- **ENG-AUD-006** (MUST): Playing an unknown sound event ID from code plays nothing and logs one error per ID.
  - Accept: 10 plays of a missing ID start no voice and log exactly one error naming the ID.
- **ENG-AUD-007** (MUST): The cooker rejects a content reference to a sound event that doesn't exist, as invalid content.
  - Accept: A clip set, an effect, a surface sound, and a sound emitter, each naming a missing sound event, are each reported as invalid content naming the entry and the missing ID.
- **ENG-AUD-008** (MUST): At default settings, sound events get at most 56 real voices, ranked by priority and then by audible volume.
  - Accept: During a music crossfade, an ambience bed, and a voiced line, 100 one-shots of distinct priorities started in one frame at equal distance produce exactly 56 real voices for sound events, the 56 with the highest priority, and the other voices keep playing.
- **ENG-AUD-009** (MUST): A virtual voice keeps its playback time, and resumes from it when it becomes real again.
  - Accept: A 10 s looping test tone made virtual at 2 s and real again at 5 s resumes within 20 ms of its 5 s point.
- **ENG-AUD-010** (MUST): Music tracks, ambience beds, and voice-over are never made virtual.
  - Accept: 200 one-shots of the highest priority started during a music track and a voiced line leave no gap in the music or the line in an output capture.
- **ENG-AUD-011** (MUST): A sound event's instance limit caps how many of its voices play at once.
  - Accept: A test sound event with a limit of 3 that drops new plays, played 20 times in one frame, has 3 voices. With replace instead, 20 plays one frame apart leave the 3 newest playing.
- **ENG-AUD-012** (MUST): A positional voice plays at full level within its minimum distance, falls off continuously, and is silent from its maximum distance on.
  - Accept: With reverb send and occlusion off, a full-scale test tone with a minimum distance of 1 m and a maximum distance of 40 m, directly in front of the listener at half its minimum distance, measures within 0.5 dB of the same tone played without a position; at its maximum distance it measures below −90 dBFS; and moving it from minimum to maximum distance in 1 cm steps changes its level by at most 0.5 dB per step wherever the level is above −60 dBFS.
- **ENG-AUD-013** (MUST): The mixer pans positional voices into the device's channel layout: stereo, 5.1, or 7.1.
  - Accept: For each layout, on a virtual device, a test tone 90° to the listener's left puts at least 90% of its energy into the left channels (front left, side left, and rear left, as the layout has them), and none into center or LFE.
- **ENG-AUD-014** (MUST): A positional voice with geometry between it and the listener is quieter and muffled, and the change is gradual.
  - Accept: At default settings, a test tone behind a 0.3 m scenery wall measures at least 6 dB lower overall and at least 12 dB lower above 4 kHz than at the same distance in the open, and no step between two frames exceeds 1 dB as the listener moves behind the wall. A character between them changes the level by at most 0.5 dB.
- **ENG-AUD-015** (MUST): The reverb preset follows the listener: the innermost interior volume's preset, else the region's default, crossfaded on change.
  - Accept: The measured decay time of a test impulse changes from the region default's to the hall preset's within 1 s of the listener entering a hall's interior volume, and back within 1 s of leaving.
- **ENG-AUD-016** (MUST): Each bus has a player volume setting that affects only the sounds on that bus.
  - Accept: In a test scene with one sound on each bus, setting one bus's volume to 0 silences that sound and leaves the others within 0.5 dB, for each bus in turn.
- **ENG-AUD-017** (MUST): While a voice-over voice is audible, the music and ambience buses are ducked.
  - Accept: At default settings, during a voiced test line, the music bus measures 6 ± 0.5 dB below its level before the line, and returns to within 0.5 dB of it within 1.1 s after the line ends. Pausing during the line, and a bark beyond its maximum distance, leave the music within 0.5 dB of its level without ducking.
- **ENG-AUD-018** (MUST): The music track that plays is the highest-priority one whose condition holds, crossfaded when it changes.
  - Accept: With an exploration track at priority 0 and no condition, and a combat track at priority 10 whose condition is combat engagement with the player, engaging an NPC in combat crossfades to the combat track within its fade time plus 0.5 s, and ending combat crossfades back.
- **ENG-AUD-019** (MUST): Ties in music track or ambience bed priority are broken by entry ID, independent of mod load order.
  - Accept: Two tracks of equal priority from two mods play the same track with either load order.
- **ENG-AUD-020** (MUST): Music and ambience beds keep playing during Hold and Paused.
  - Accept: A teleport into an unloaded area during music, held for at least 5 s, and a 5 s pause, each leave no gap in the music in an output capture.
- **ENG-AUD-021** (MUST): Paused and Hold pause world sounds and voice-over, which resume from where they stopped.
  - Accept: Opening a pause menu over the dialogue screen 2 s into a 4 s voiced line for 10 s, then closing it, plays the line's remaining 2 s, and the line advances 2 s ± one tick after resuming with the advance setting.
- **ENG-AUD-022** (MUST): Losing window focus mutes all audio by default; a player setting keeps it playing.
  - Accept: At default settings, unfocusing the window brings the output below −90 dBFS within 100 ms, and refocusing restores it. With the setting changed, the output stays within 0.5 dB.
- **ENG-AUD-023** (MUST): A sound emitter plays while its area is loaded and the listener is within its sound event's maximum distance, without an entity.
  - Accept: A test area with 100 sound emitters spawns no entities for them; moving the listener inside one emitter's maximum distance starts its loop within 0.1 s.
- **ENG-AUD-024** (MUST): An entity with an emitter component plays its sound event, stops when the entity despawns or the component is removed, and restarts when a field changes.
  - Accept: A test fountain entity stops its loop within 0.1 s of a despawn effect, and within 0.1 s of an effect that removes its emitter component; an effect that changes its sound event plays the new one within 0.1 s.
- **ENG-AUD-025** (MUST): The ambience bed that plays is chosen like a music track, on the ambience bus.
  - Accept: With an outdoor bed at priority 0 and a cellar bed at priority 10 whose condition is being in the cellar's interior, walking into the cellar crossfades to the cellar bed within its fade time plus 0.5 s.
- **ENG-AUD-026** (MUST): A clip set can bind a clip event to a sound event played at a socket.
  - Accept: A clip set binding `swing` to a test sound event at the right hand plays it once per swing, positioned within 0.1 m of the socket.
- **ENG-AUD-027** (MUST): Footsteps play the surface sound entry's sound event for the surface under the foot, or its default for an untagged or unknown surface.
  - Accept: A character walking over a collision asset tagged `wood`, a terrain layer tagged `grass`, and an untagged asset plays the `footstep` entry's wood, grass, and default sound events in turn.
- **ENG-AUD-028** (MUST): The `play_sound` and `play_sound_at` effects play a sound event without a position, at an entity, or at a placed marker.
  - Accept: A test dialogue whose `do` runs `play_sound` once, and `play_sound_at` at its speaker and at a placed marker, starts three voices, two positioned within 0.1 m of their targets.
- **ENG-AUD-029** (MUST): A conversation line's voice clip plays from the speaker without occlusion or reverb.
  - Accept: A voiced test line measures within 0.5 dB with and without a wall between the camera and the speaker.
- **ENG-AUD-030** (MUST): Each playing voice clip's playback position is reported to the world layer every frame.
  - Accept: For a 4 s test clip, every frame's reported position is within 25 ms of the true position.
  - Refs: ENG-ARCH (Kept-possible checklist)
- **ENG-AUD-031** (MUST): Playback follows the operating system's default output device when it changes, without a restart.
  - Accept: Switching the OS default from speakers to a headset during play moves the output to the headset within 2 s, and the process keeps running.
- **ENG-AUD-032** (MUST): A pinned device that disappears falls back to the default device, and playback returns to it when it reappears.
  - Accept: Unplugging a pinned USB headset moves the output to the default device within 2 s; plugging it back in moves it back within 2 s.
- **ENG-AUD-033** (MUST): Without a working output device, the game runs with a silent output.
  - Accept: Started with no output device, the benchmark run completes, voices start and end on time in the debug view, and the log holds one warning about the device.
- **ENG-AUD-034** (MUST): A sound longer than the resident threshold cooks as streamed by default, and an import setting overrides the choice.
  - Accept: At default settings, a 5 s source cooks resident and a 60 s source cooks streamed; an import rule marking the 60 s source resident cooks it resident.
- **ENG-AUD-035** (MUST): A streamed sound holds at most 3 MB in memory, whatever its length.
  - Accept: During a 10-minute stereo 48 kHz test track, the memory the assets crate tracks for it never exceeds 3 MB.
- **ENG-AUD-036** (MUST): Loading a save or restoring a snapshot stops every voice, and music and ambience beds are selected again.
  - Accept: Loading a save during combat music and a looping emitter, into a scene with exploration music, plays the exploration track, and no voice from before the load is heard after its first frame.
- **ENG-AUD-037** (MUST): A hot-reloaded resident sound lets playing voices finish with the old data, and the next play uses the new data.
  - Accept: Changing a 3 s test sound's source 1 s into playback lets that voice play its old data to the end; the next play's output matches the new source.
- **ENG-AUD-038** (MUST): A sound asset that fails plays as silence, is reported once, and doesn't stop play.
  - Accept: A truncated audio file (ENG-GOAL-032) referenced by a sound event, played 10 times, starts no audible output, logs one error naming the file, and the process keeps running.
- **ENG-AUD-039** (MUST): Step 6 of the frame sequence holds the audio commands budget.
  - Accept: In the benchmark run, step 6 takes at most 0.3 ms at the 99th percentile of frames.
  - Refs: ENG-ARCH (Frame budget)
- **ENG-AUD-040** (SHOULD): The audio thread uses at most 20% of one core of the reference machine.
  - Accept: In the benchmark run, the audio thread's CPU time divided by wall time is at most 0.20.
- **ENG-AUD-041** (SHOULD): Loaded sound data stays within 256 MB in the benchmark scene.
  - Accept: The diagnostics view's peak memory for the sound asset kind during the benchmark run is at most 256 MB.
- **ENG-AUD-042** (MUST): A sound event with several sounds never plays the same sound twice in a row.
  - Accept: 3000 plays of a test sound event with three sounds, and of one with two sounds weighted 90 and 10, never pick the same sound twice in a row.
- **ENG-AUD-043** (MUST): Music, ambience beds, and voice-over use reserved real voices that sound events can't take.
  - Accept: With 56 real sound-event voices of priority 255 playing, a music crossfade, a bed, and four simultaneous voiced lines all play without a gap in an output capture.
- **ENG-AUD-044** (MUST): A lower-priority music track or ambience bed takes over only after the playing one's condition has been false for its linger time.
  - Accept: At default settings, with the ENG-AUD-018 tracks, combat that ends and starts again 3 s later keeps the combat track playing throughout; combat that ends for good crossfades to exploration 5 s ± 0.25 s after it ends.
- **ENG-AUD-045** (MUST): A line whose voice clip failed to cook is paced by reading time.
  - Accept: With a test line's clip replaced by a corrupt file, the line with the advance setting lasts its reading time ± one tick, and one error names the file.
- **ENG-AUD-046** (MUST): A command queue near full drops new plays but never stop, pause, volume, or move commands.
  - Accept: With the audio thread stalled by a test hook until the queue is three quarters full, 200 further plays and 50 stops are sent; after the stall ends, all 50 stops take effect, and one warning reports the dropped plays. Stopping and changing the volume of a dropped play's handle do nothing and log nothing. With the main thread stalled for 1 s by a test hook, every sound buffer the audio thread releases is freed once the stall ends.
- **ENG-AUD-047** (MUST): A line and its voice clip end within 50 ms of each other.
  - Accept: Across 100 voiced test lines of 1 to 10 s with the advance setting, including runs with an injected 1 s stall (ENG-ARCH-003), each line's end is within 50 ms of its clip's end in an output capture. With the clip's first read delayed by 150 ms through a test hook, line and clip start together; delayed by 300 ms, the line runs on its reading time and no clip plays.
- **ENG-AUD-048** (MUST): In Edit, ambience beds, sound emitters, and reverb play, and music plays only with the editor's music toggle on.
  - Accept: Entering Edit in a test area with an emitter and a bed plays both; music is silent until the toggle is switched on.
- **ENG-AUD-049** (MUST): A hit on an entity uses its collision asset's surface tag, and a hit on water uses `water`.
  - Accept: A character stepping on a door tagged `wood` and into shallow water plays the `footstep` entry's wood and water sound events.
- **ENG-AUD-050** (MUST): A conversation line always gets a voice-over slot, and a bark beyond the four slots replaces the farthest bark only if that one is farther.
  - Accept: With four test barks playing at 5, 10, 15, and 20 m, a conversation line plays and cuts off the 20 m bark; a fifth bark at 8 m then replaces the 15 m bark, and one at 25 m is dropped. Each cut-off or dropped bark's subtitle still lasts its clip's length.
- **ENG-AUD-051** (MUST): Beyond 512 virtual voices, the lowest-ranked virtual voice is dropped, and a streamed sound's voice is stopped instead of made virtual.
  - Accept: 600 looping test sound events started out of range, three at each priority from 0 to 199, leave 512 virtual voices, and no dropped one has a higher priority than a kept one. A streamed test sound event outranked by 56 others stops and reports as ended.

## Open questions

None.

## References

- ADR-0028 lists the library research and its sources.
- [symphonia](https://github.com/pdeljanov/symphonia): pure-Rust decoder, Vorbis support.
- [SDL3 audio category](https://wiki.libsdl.org/SDL3/CategoryAudio): devices, streams, channel layouts.
