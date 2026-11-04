---
id: ADR-0028
title: Play audio through SDL3's audio output with an own mixer
status: accepted
summary: The audio crate outputs through SDL3's audio streams, reached via the existing sdl3-sys bindings, and mixes voices, buses, filters, reverb, and panning in its own Rust code; no kira, cpal, firewheel, or miniaudio.
depends: [ENG-GOAL, ENG-ARCH, ENG-PLAT, ADR-0001, ADR-0005, ADR-0026]
---

# ADR-0028: Play audio through SDL3's audio output with an own mixer

## Context

The audio crate needs an output layer that talks to the operating system's sound system, and a mixer that combines many voices into the output. The spec that uses it (ENG-AUD) asks for:

- About 64 audible voices, a fixed set of buses with player volume and ducking, a low-pass filter per voice for occlusion, one shared reverb with crossfaded presets, distance attenuation, and panning to stereo, 5.1, and 7.1.
- Streaming of long sounds from blocks the assets crate hands over (ENG-ASSET, Asset parts), not from file paths, and a playback position per voice for lip sync later.
- Following the default output device when it changes, without a restart, and running on a silent output when there is no device.
- A mixing thread that exchanges data with the main thread only through message queues (ENG-ARCH, Threading), and a panic on it that ends in a crash report (ENG-ARCH-004).
- Release builds on Linux load system libraries such as audio back ends at run time, not at link time (ENG-PLAT, Supported OS versions and the Windows build).
- Simplicity ranks first (ENG-GOAL, Quality attributes), and SDL3 is already a dependency through sdl3-sys and an own wrapper (ADR-0005).

Research as of 2026-11-04:

| Candidate | Status | Output and devices | Mixing features |
| --- | --- | --- | --- |
| SDL3 audio | SDL 3.4.20 (2026-11-03), sdl3-sys 0.7.2; Zlib | PipeWire (preferred), PulseAudio, ALSA, JACK; WASAPI. The PipeWire driver loads its library at run time. Streams on the default device move to a new default on their own; events for added, removed, and changed devices. | Gain, resampling, and channel conversion up to 7.1; no mixer or effects. |
| kira | 0.12.6 (2026-10-28); MIT/Apache; one maintainer | cpal, or a custom `Backend` | Mixer tracks, sends, filter, reverb, spatial tracks with distance and left–right panning, custom streaming through a `Decoder` trait, playback position. Its frame type is stereo only. |
| cpal | 0.18.2 (2026-08-16); Apache-2.0 | ALSA, native PipeWire and PulseAudio features; WASAPI. No hotplug API (issue #373 open). Links libasound. | None. |
| firewheel | 0.14.0 (2026-09-05); MIT/Apache | cpal or rtaudio | Audio graph with reverb, filters, basic spatial; up to 64 channels. Five breaking releases in eight months, aimed at Bevy. |
| miniaudio (maudio) | maudio 0.1.15, crate created 2026-02; MIT | ALSA, PulseAudio, JACK loaded at run time; WASAPI; no PipeWire back end | Spatialization without occlusion; no reverb. The C library's ABI isn't stable between versions. |

SDL's default buffer is 1024 frames at 48 kHz, about 21 ms, and a hint can lower it. SDL3's audio drives FAudio, the audio layer of FNA. Sources are listed under References.

## Options

### SDL3 output and an own mixer

The audio crate opens an SDL audio stream on the default or chosen device, and SDL's device thread calls the crate's mix function. The crate implements voices, resampling, gain smoothing, biquad low-pass filters, a reverb, ducking, and panning matrices per channel layout.

- Pros: no new dependency, and no third-party API between the engine and the output. SDL already handles run-time loading, default-device following, hotplug events, and channel layouts. Surround, per-voice filters, and block-fed streaming are shaped exactly to the spec.
- Cons: the engine owns the signal processing, an estimated 1,500 to 3,000 lines, and its bugs. Latency tuning is the engine's job. SDL3's audio is younger than SDL2's.

### kira on cpal

- Pros: nearly every feature exists today, and its `Decoder` trait fits engine-supplied blocks.
- Cons: stereo only, so surround needs a fork. A low-pass filter per voice means one mixer track per voice. cpal can't report device changes and links libasound at build time, against run-time loading. A single maintainer and monthly releases sit under the engine.

### kira on an own SDL3 back end

- Pros: kira's mixer and effects with SDL's device handling.
- Cons: the custom back-end path is undocumented and unproven, and stereo only and one track per voice remain.

### cpal and an own mixer

- Pros: the same control as the first option.
- Cons: the same mixer work, plus a new dependency with weaker device handling than SDL, which is already paid for.

Firewheel and miniaudio were dropped for API churn and a young, ABI-sensitive binding. FMOD and Wwise were already rejected by ADR-0026.

## Decision

SDL3 output and an own mixer. It adds no dependency, SDL already does the platform work that is hardest to get right (back ends, run-time loading, device changes), and an own mixer is the only option that gives surround and per-voice filters without a fork. The cost, owning the signal processing, is bounded: the spec needs a fixed bus set, one filter type, and one reverb, not a general audio graph.

## Consequences

- The platform crate's SDL wrapper gains the audio subsystem: opening a stream, its callback, and device events. ENG-PLAT's list of system libraries gains the audio back ends that SDL loads at run time.
- The audio crate owns the mixer and its signal processing, and documents its voice, filter, and reverb design in ENG-AUD.
- The mix callback is called by SDL on its own thread, through an `extern "C"` function, so a panic there aborts through the panic hook and writes a crash report (ENG-ARCH-004).
- Decoding is independent of this choice: the cooker picks the codecs (ENG-AUD, Sound asset kind).
- If the mixer proves too costly to maintain, kira or firewheel can replace it behind the audio crate's API, at the cost of surround.

## References

- [SDL3 audio category](https://wiki.libsdl.org/SDL3/CategoryAudio) and [SDL_audio.h](https://raw.githubusercontent.com/libsdl-org/SDL/main/include/SDL3/SDL_audio.h): logical devices, default-device migration, channel layouts.
- [SDL PipeWire driver](https://raw.githubusercontent.com/libsdl-org/SDL/main/src/audio/pipewire/SDL_pipewire.c): run-time loading, default-sink tracking.
- [SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES](https://wiki.libsdl.org/SDL3/SDL_HINT_AUDIO_DEVICE_SAMPLE_FRAMES): buffer size.
- [FAudio](https://github.com/FNA-XNA/FAudio): depends on SDL 3.2 or newer.
- [kira docs](https://docs.rs/kira/latest/kira/), [kira Frame](https://docs.rs/kira/latest/kira/struct.Frame.html), [kira Decoder](https://docs.rs/kira/latest/kira/sound/streaming/trait.Decoder.html), [kira Backend](https://docs.rs/kira/latest/kira/backend/trait.Backend.html).
- [cpal 0.18.0 release](https://github.com/RustAudio/cpal/releases/tag/v0.18.0), [cpal issue #373](https://github.com/RustAudio/cpal/issues/373).
- [Firewheel](https://github.com/BillyDM/Firewheel), [miniaudio manual](https://miniaud.io/docs/manual/index.html).
