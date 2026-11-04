---
id: ADR-0026
title: Name sounds through sound-event content entries, not asset paths or middleware
status: accepted
summary: Code, clip events, and effects play a sound by naming an entry of a sound_event content kind, which picks the sound assets and sets variation, bus, spatial settings, and priority; no sound assets named in code and no FMOD or Wwise.
depends: [ENG-GOAL, ENG-ARCH, ENG-DATA, ENG-ASSET, ADR-0003, ADR-0021]
---

# ADR-0026: Name sounds through sound-event content entries, not asset paths or middleware

## Context

Sounds are triggered from many places: Rust systems such as footsteps and combat, clip events in clip sets (ENG-ANIM, Clip events), effects in content (ADR-0003), and UI screens. Most of them need more than one recording and some variation, so that the tenth footstep doesn't sound like the first, and each sound has a bus, a falloff, and a priority. Where those settings live decides who can tune them and how fast.

The forces:

- Simplicity ranks first and authoring productivity second (ENG-GOAL, Quality attributes). Tuning a sound should hot-reload in seconds; changes to engine or game code need a restart (ENG-GOAL, Tooling goals).
- Mods can add and replace content but not code (ENG-GOAL, Non-goals: mod scripting).
- Every asset goes through the engine's pipeline: logical paths (ADR-0006), cooking, packages, placeholders, and hot reload (ENG-ASSET).
- Animation already splits "what happens", named in code, from "how it looks", mapped in content (ADR-0021).

## Options

### Sound-event content kind

An engine content kind, `sound_event`, whose entries list one or more sound assets with weights, base volume and pitch with random ranges, a bus, spatial settings, and a priority. Code, clip events, and effects name an entry by ID.

- Pros: tuning and variation are content edits that hot-reload and that mods can replace. One place implements random picks and variation, so call sites stay one line. Matches ADR-0021, so clip sets name sound events the same way they name cues. The cooker checks every reference.
- Cons: one more content kind to define, validate, and document. A sound used once still needs an entry.

### Assets named directly

Code plays a sound asset by logical path and passes volume, pitch, and bus itself.

- Pros: the smallest engine side; no content kind.
- Cons: tuning lives in Rust code and needs a restart. Mods can replace the recording but not its tuning. Every call site re-implements random picks and variation.

### External middleware

FMOD Studio or Wwise: sounds are authored in the vendor's tool and played through its runtime.

- Pros: mature adaptive music, mixing, and profiling tools.
- Cons: proprietary licenses and fees, a C/C++ runtime behind bindings, and banks built by a separate tool outside the asset pipeline, so logical paths, cooking, placeholders, and hot reload don't apply. Mods would need the vendor's tool. Far more than the engine's goals need.

## Decision

Sound-event content kind. It keeps the tuning that changes most during authoring in hot-reloadable content that mods can replace, implements variation once, and reuses the cue-and-mapping split that ADR-0021 already set for animation. The cost, one more content kind, is small next to the alternatives.

## Consequences

- ENG-AUD defines the `sound_event` content kind, its fields and validation, and the playback API that takes an entry ID.
- Clip sets can bind a clip event to a sound event, as they bind one to a visual effect (ENG-ANIM, Clip events); ENG-AUD defines the binding.
- An effect type that plays a sound event lets content trigger sounds without code.
- Music and voice-over don't go through sound events: music tracks have their own content kind, and voice clips are found by line tag and language (ENG-DLG, Line tags and voice).
- Engine and game code never names a sound asset by path, except where ENG-AUD says otherwise.
