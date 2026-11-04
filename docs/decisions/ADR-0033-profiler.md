---
id: ADR-0033
title: Mark profiling spans with the profiling crate and use Tracy as the full profiler
status: accepted
summary: Engine and game code mark spans through the core crate, which wraps the profiling crate's macros; profiling builds enable its Tracy backend, restricted to localhost and with Tracy's crash handler off, and render's timestamp queries feed Tracy's GPU timeline; no puffin, Superluminal, or Optick.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-REN, ADR-0016, ADR-0032]
---

# ADR-0033: Mark profiling spans with the profiling crate and use Tracy as the full profiler

## Context

ENG-DIAG decides that the full profiler exists in development builds and in profiling builds, never in builds shipped to players. It records spans on every thread and GPU timings, and complements ENG-CORE's per-phase timers. ENG-CORE leaves the choice of profiler to ENG-DIAG. Render measures each pass's GPU time with timestamp queries (ENG-REN, ADR-0016). Native code is wrapped once (ENG-ARCH-012).

Research as of 2026-11-04:

| Candidate | Status | Captures | Idle cost and network | License |
| --- | --- | --- | --- | --- |
| Tracy (tracy-client, tracy-client-sys) | tracy-client 0.19.0 (2026-08); Tracy 0.14.1 | CPU spans, GPU spans through `GpuContext`, allocations through `ProfiledAllocator`, context switches, sampling | About 2 ns per span. Listens on TCP on all interfaces and broadcasts on UDP by default; `TRACY_ONLY_LOCALHOST` and `TRACY_NO_BROADCAST` restrict it; on-demand mode buffers nothing until a viewer connects. Files are saved by `tracy-capture` or the viewer. | BSD-3-Clause; Rust wrappers MIT/Apache |
| puffin | 0.20.0 (2026-03), previous release 2024-07 | CPU spans; GPU only through wgpu-profiler | About 1 ns per idle span; can write a file with no socket | MIT/Apache |
| Superluminal | superluminal-perf 0.4.0 (2025-05) | Sampling, thread waits; no GPU; its span crate is a no-op off Windows | Not verified | Proprietary, €59 to €289 per seat per year |
| Optick | Rust crate 1.3.4 (2020) | CPU, GPU in C++ only | Not verified | MIT |
| `profiling` facade | 1.0.18 (2026-05) | Span macros that forward to one backend: Tracy, puffin, Superluminal, Optick, or tracing | Compiles to nothing with no backend | MIT/Apache |

Bevy marks spans through `tracing` and profiles with Tracy. wgpu-profiler 0.28 pins tracy-client 0.18, a version behind the one `profiling` and tracing-tracy use, and Tracy's viewer must match its client's version. Tracy's default features install its own crash handler. Sources are listed under References.

## Options

### Tracy behind the profiling facade

- Pros: the only candidate with CPU spans, GPU timings, allocations, and context switches in one timeline, on both platforms, and the profiler Bevy users already know. Span macros compile to nothing in release builds. Behind the facade, the backend can change without touching span sites.
- Cons: a C++ client build, viewer and client versions to keep matched, a listening socket in profiling builds, and its crash handler to turn off.

### puffin

- Pros: pure Rust, file capture without any socket.
- Cons: no allocation or context-switch tracking, a simpler viewer, GPU only through wgpu-profiler, slow releases.

### Superluminal

- Pros: an excellent sampling profiler on Windows.
- Cons: proprietary and paid, spans only on Windows, no GPU timings.

### Optick

- Cons: its Rust crate has had no release since 2020.

## Decision

Tracy behind the profiling facade. It is the only option that shows CPU, GPU, allocations, and thread scheduling together, which is what finding a missed budget needs. Its costs fall only on development and profiling builds, which never reach players, so its socket doesn't touch the no-networking rule for shipped builds (ENG-GOAL, Non-goals).

## Consequences

- Required: only the core crate depends on the `profiling` crate and, with the profiler feature on, on Tracy. Every other crate marks spans through core's re-exported macros, so the native Tracy client is used by one workspace crate (ENG-ARCH-012) and release builds without the feature contain no profiler code.
- Required: Tracy is built in on-demand mode, listening on localhost only and without UDP broadcast, and its crash-handler feature is off, so it doesn't compete with the crash helper (ADR-0032).
- Required: GPU timings reach Tracy from render's existing timestamp queries, which core forwards to a Tracy GPU context. wgpu-profiler is not used, which avoids its pinned tracy-client version.
- Required: the Tracy viewer version that matches the pinned client is recorded with the toolchain, so a developer installs the one that connects.
- Assumption: allocation tracking is a second cargo feature, off by default even in profiling builds, because wrapping every allocation changes the timings being measured.
- If Tracy's socket or build becomes a problem, puffin can replace it behind the facade without changing span sites, at the cost of allocation and context-switch data.

## References

- [Tracy manual](https://raw.githubusercontent.com/wolfpld/tracy/master/manual/tracy.tex): overhead, on-demand mode, network, capture; [Tracy client source](https://raw.githubusercontent.com/wolfpld/tracy/master/public/client/TracyProfiler.cpp).
- [rust_tracy_client](https://github.com/nagisa/rust_tracy_client): version table; [tracy-client docs](https://docs.rs/tracy-client/latest/tracy_client/).
- [profiling crate](https://raw.githubusercontent.com/aclysma/profiling/master/README.md).
- [puffin](https://raw.githubusercontent.com/EmbarkStudios/puffin/main/README.md), [wgpu-profiler Cargo.toml](https://raw.githubusercontent.com/Wumpf/wgpu-profiler/main/Cargo.toml).
- [Superluminal pricing](https://superluminal.eu/pricing/), [Optick releases](https://github.com/bombomby/optick/releases).
- [Bevy profiling](https://raw.githubusercontent.com/bevyengine/bevy/main/docs/profiling.md).
