---
id: ADR-0016
title: Use wgpu on its Vulkan backend, with shaders in WGSL
status: accepted
summary: The render crate uses wgpu, forced to the Vulkan backend on Linux and Windows, with shaders written in WGSL and compiled in-process; no ash, SDL_gpu, OpenGL, or DX12 backend.
depends: [ENG-GOAL, ENG-ARCH, ENG-PLAT, ADR-0001, ADR-0005, ADR-0007]
---

# ADR-0016: Use wgpu on its Vulkan backend, with shaders in WGSL

## Context

The render crate (ENG-REN) needs one graphics API and one shader language on Linux and Windows. The forces:

- Simplicity ranks first, and performance only has to meet the budgets on a GTX 1650 at 1080p (ENG-GOAL, Quality attributes and Performance budgets).
- Rendering needs about 256 local lights, cascaded shadows, GPU skinning, particle batches, and 2D draw lists (ENG-REN).
- Textures stream mip levels, with the renderer's own VRAM accounting (ADR-0007).
- The GPU budget is checked with GPU timer queries (ENG-ARCH-013).
- Shader caches are filled from an earlier run when cold start is measured (ENG-GOAL, Measurement definitions), and the platform crate provides a cache directory for them (ENG-PLAT).
- Native code is wrapped once (ENG-ARCH, Crate layering). SDL3 already exposes the window's native handles so that render needs no SDL dependency (ADR-0005).
- Linux release builds load the Vulkan or GL loader from the system (ENG-PLAT, Supported OS versions and the Windows build).
- Shaders should reload in development builds, as assets do (ENG-GOAL, Tooling goals).

Research findings, as of November 2026:

- wgpu 30.0.1 (August 2026) builds no native code by default; it loads the Vulkan loader at run time. It has timestamp queries at pass boundaries and inside passes on Vulkan and DX12, a pipeline cache on Vulkan only, texture binding arrays, per-mip-level uploads, and surfaces created from raw window handles without winit. It has no query for VRAM usage or budget (wgpu issue 2447, open since 2022). It makes a breaking major release about every three months. Its CPU overhead is about 5–10 % in real applications and up to twice raw Vulkan when state changes a lot (wgpu issue 6357). An open regression in versions 28 and later slows staging uploads on Vulkan (wgpu issue 10484).
- ash has had no release since 0.38 (April 2024). It gives exact budgets through `VK_EXT_memory_budget`, a pipeline cache, and timestamps, but leaves memory allocation and synchronization to the engine.
- SDL_gpu (SDL 3.4) has no timestamp queries (SDL issue 11696, targeted at 3.6), no pipeline cache, and no budget query.
- OpenGL has been frozen since 2017 and has no explicit synchronization or queues.
- Bevy uses wgpu. Fyrox still uses OpenGL and describes migrating as hard for a small team.

Sources: [wgpu releases](https://github.com/gfx-rs/wgpu/releases), [wgpu features](https://docs.rs/wgpu/latest/wgpu/struct.Features.html), [wgpu issue 2447](https://github.com/gfx-rs/wgpu/issues/2447), [wgpu issue 6357](https://github.com/gfx-rs/wgpu/issues/6357), [wgpu issue 10484](https://github.com/gfx-rs/wgpu/issues/10484), [wgpu-hal dependencies](https://docs.rs/crate/wgpu-hal/latest/source/Cargo.toml), [ash on crates.io](https://crates.io/crates/ash), [SDL issue 11696](https://github.com/libsdl-org/SDL/issues/11696), [SDL_gpu header](https://raw.githubusercontent.com/libsdl-org/SDL/main/include/SDL3/SDL_gpu.h), [Fyrox 1.0 RC 1](https://fyrox.rs/blog/post/fyrox-game-engine-1-0-0-rc-1/).

## Options

### wgpu on Vulkan, WGSL

- Pros: wgpu handles synchronization, memory allocation, and resource lifetime on the GPU, which removes the largest class of low-level bugs. Pure Rust, so no second native wrapper. WGSL compiles in-process through naga, so shader hot reload needs no external tool. One backend on both OSes, with the pipeline cache on both.
- Cons: no VRAM usage query, so the accounting ADR-0007 requires is the engine's own estimate. CPU overhead, especially with many state changes. A breaking release every three months. Vulkan drivers on older AMD cards under Windows are less tested than their DX12 drivers.
- Implies: the version is pinned and upgraded deliberately. Draws are batched and sorted to keep state changes low. Mip uploads go through a staging scheme owned by render.

### wgpu with DX12 on Windows

- Pros: Windows runs on its native API, whose drivers are often more robust on older AMD cards.
- Cons: two backends to test and debug. No pipeline cache on Windows, which then relies on the driver's own shader cache.
- Implies: every rendering test runs on both backends.

### ash (Vulkan directly)

- Pros: exact VRAM budgets, a pipeline cache, timestamps, and no abstraction overhead. Full control over memory, including sparse resources.
- Cons: thousands of lines of foundation code. Manual synchronization, where barrier bugs come from. A separate allocator crate and an offline shader compiler. ash itself has been without a release since April 2024.
- Implies: the rendering spec grows by a memory and synchronization design that one part-time developer must maintain.

### SDL_gpu

- Pros: already part of SDL3, which the platform crate uses.
- Cons: no timestamp queries, so ENG-ARCH-013 can't be checked. No pipeline cache and no budget query.

### OpenGL 4.6

- Pros: mature, and familiar from many tutorials.
- Cons: frozen since 2017, with driver-dependent behavior and no explicit synchronization. A dead end for an engine expected to outlive several games.

## Decision

The render crate uses wgpu, forced to its Vulkan backend on Linux and Windows. Shaders are written in WGSL.

The deciding reason: wgpu removes manual synchronization and memory management, which is the hardest part of a modern graphics API for one part-time developer, and it still provides everything the rendering spec needs except a VRAM usage query. ADR-0007 requires the engine's own VRAM accounting anyway. Vulkan on both OSes keeps one backend to test and gives the pipeline cache everywhere.

## Consequences

- Required: the wgpu version is pinned in the workspace. Upgrades are deliberate tasks, done one major version at a time, with the rendering image tests as the check.
- Required: render counts the memory of every GPU resource it creates, and the residency policy works against that count (ADR-0007). wgpu's allocator report, where available, is used to check the count in development builds.
- Required: render creates the surface from the native handles of the platform crate's window (ADR-0005), through raw-window-handle.
- Required: on Linux, the Vulkan loader `libvulkan` is loaded from the system; the GL and EGL loaders are not needed (ENG-PLAT, Supported OS versions and the Windows build). A machine without a Vulkan device that meets render's minimum features is a fatal environment error (ENG-ARCH, Error handling and panics).
- Required: the pipeline cache is stored in the cache directory (ENG-PLAT, File system paths).
- Easier: shader hot reload, since WGSL compiles in-process. No barrier or allocation bugs in engine code.
- Harder: CPU cost per draw is higher than raw Vulkan, so the 4.0 ms render extraction and submission budget (ENG-ARCH, Frame budget) depends on batching and few state changes. VRAM figures are estimates, not driver-reported.
- Kept possible: switching Windows to DX12 is a backend selection in wgpu, not a rewrite, if Vulkan drivers on Windows prove unreliable. Moving to ash later would be a rewrite of the render crate's lower half only, since the render API that the world layer extracts into doesn't expose wgpu types.
- Not decided here: Slang or other shader languages compiled to SPIR-V offline. WGSL is the only shader language until a need comes up.
