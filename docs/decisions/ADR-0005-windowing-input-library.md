---
id: ADR-0005
title: Use SDL3 for windowing and input, through an own wrapper over sdl3-sys
status: accepted
summary: The platform crate builds on SDL3 for windows, OS events, keyboard, mouse, gamepads, text input, and timing, calling it through the generated sdl3-sys bindings and its own safe wrapper; no winit, gilrs, or sdl3 safe crate.
depends: [ENG-GOAL, ENG-ARCH, ADR-0001]
---

# ADR-0005: Use SDL3 for windowing and input, through an own wrapper over sdl3-sys

## Context

The platform crate (ENG-ARCH, Crate layering) needs one library, or one pair of libraries, for windows, OS events, and input on Linux and Windows (ENG-GOAL-002). The forces:

- The engine runs its own frame sequence, in which step 1 polls OS events and input once per frame (ENG-ARCH, Frame sequence). A library that takes over the main thread and calls the engine back fights that structure.
- Input covers keyboard, mouse, and gamepads (ENG-GOAL). Text input must not rule out an input method editor (ENG-ARCH, Kept-possible checklist).
- On Linux, the engine runs natively on Wayland and X11, and release builds target a glibc floor with bundled native libraries (ENG-PLAT).
- Windows builds are cross-compiled from Linux to the MSVC target, and a Windows CI runner builds natively (ENG-PLAT).
- Native code is wrapped once, by exactly one workspace crate with a safe API (ENG-ARCH, Crate layering; ADR-0001).
- The graphics API is not chosen yet. The candidates (wgpu, or Vulkan through ash) take window handles through raw-window-handle or create a Vulkan surface directly.

Facts below are as of 2026-10-31.

- SDL 3.4.18 was released 2026-10-02, on a roughly bimonthly bugfix cadence. It fixed an X11 IME shutdown crash and added the Steam Controller type; 3.4.10 fixed a Korean IME issue ([SDL releases](https://github.com/libsdl-org/SDL/releases)).
- On Linux, SDL links only glibc and loads X11, Wayland, and the other system libraries at run time ([README-linux](https://raw.githubusercontent.com/libsdl-org/SDL/main/docs/README-linux.md)). On Wayland under GNOME it needs libdecor for window decorations ([README-wayland](https://raw.githubusercontent.com/libsdl-org/SDL/main/docs/README-wayland.md)).
- SDL's gamepad API provides a mapping database, hotplug, rumble including trigger rumble, gyro, touchpad, and LED ([SDL3 gamepad API](https://wiki.libsdl.org/SDL3/CategoryGamepad)). It also offers text input with an IME candidate area (`SDL_StartTextInput`, `SDL_SetTextInputArea`), relative mouse mode, nanosecond ticks, and `SDL_DelayPrecise` ([SDL_DelayPrecise](https://wiki.libsdl.org/SDL3/SDL_DelayPrecise)).
- sdl3-sys 0.7.2+SDL-3.4.18 (2026-10-03) is generated from the SDL headers and covers SDL 3.2.0 to 3.4.18. It links dynamically by default, can build SDL from source with CMake, and has a feature for ash 0.38 types ([sdl3-sys docs](https://docs.rs/sdl3-sys/latest/sdl3_sys/), [crates.io](https://crates.io/api/v1/crates/sdl3-sys)).
- The safe sdl3 crate (0.20.0, 2026-09-07) is a fork of rust-sdl2. It had four breaking releases in nine months, has a pending rename of its controller events, and has open soundness issues (#464, #481, #485). Its raw-window-handle support covers Win32, Xlib, and Wayland and panics on other video drivers ([sdl3 issues](https://github.com/vhspace/sdl3-rs/issues), [sdl3 changelog](https://docs.rs/crate/sdl3/0.20.0/source/CHANGELOG.md)).
- winit 0.30.13 (2026-03-02) is the latest stable release; 0.31.0-beta.4 (2026-10-24) makes `Window` and `ActiveEventLoop` traits, removes `DeviceEvent::Motion`, and replaces the IME API ([crates.io](https://crates.io/api/v1/crates/winit), [0.31 changelog](https://github.com/rust-windowing/winit/blob/master/winit/src/changelog/v0.31.md)). Its `run_app` takes over the thread; `pump_app_events` exists, but its docs say "you almost certainly shouldn't use this" ([pump_events](https://docs.rs/winit/0.30.13/winit/platform/pump_events/trait.EventLoopExtPumpEvents.html)). `CursorGrabMode::Locked` is not implemented on X11 ([CursorGrabMode](https://docs.rs/winit/0.30.13/winit/window/enum.CursorGrabMode.html)).
- Bevy 0.20.1 (2026-10-28) and Fyrox 1.0.1 use winit 0.30; Bevy uses gilrs 0.11 for gamepads ([bevy_winit](https://docs.rs/crate/bevy_winit/0.20.1/source/Cargo.toml), [fyrox-impl](https://docs.rs/crate/fyrox-impl/latest/source/Cargo.toml)).
- gilrs 0.11.2 (2026-05-30) reads evdev on Linux, so it needs access to `/dev/input/event*` and links libudev. On Windows it defaults to Windows.Gaming.Input, which delivers input only to a focused window. It has no gyro, touchpad, or LED support ([gilrs README](https://docs.rs/crate/gilrs/latest/source/README.md)).
- SDL can run its gamepad subsystem alone, without SDL windows, and be pumped manually ([SDL_UpdateGamepads](https://wiki.libsdl.org/SDL3/SDL_UpdateGamepads)).
- cargo-xwin generates a CMake toolchain file for the MSVC target ([cargo-xwin](https://github.com/rust-cross/cargo-xwin)). No documented, tested build of SDL from source with it was found. SDL publishes prebuilt Windows development packages with the DLL and import library.

## Options

### SDL3

- Pros: One library covers windows, events, keyboard, mouse, gamepads, IME text input, and timing. Polling fits the frame sequence; the engine keeps its main loop. The most complete gamepad support of the options. Mature C library with frequent bugfix releases. On Linux it loads display-server libraries at run time, so a bundled build depends only on glibc.
- Cons: A C library to build and bundle on both OSes. Building it from source for MSVC from Linux is untested; the fallback is SDL's prebuilt Windows package. Needs libdecor for decorated windows under GNOME Wayland. No notable Rust engine uses SDL3 yet.

### winit and gilrs

- Pros: Pure Rust; no native library to build. The windowing and input stack of Bevy and Fyrox, so widely exercised.
- Cons: Inverted control: the engine runs inside winit's callback, or uses a pump mode the docs discourage. Stable 0.30 is aging and 0.31 brings large breaking changes. No locked cursor on X11, which mouse-look needs. gilrs needs evdev access and libudev on Linux, and lacks gyro, touchpad, and LED support.

### winit for windows, SDL3 for gamepads

- Pros: SDL's gamepad support with a pure Rust window layer.
- Cons: Bundles SDL anyway and keeps winit's inverted control, so it carries the costs of both options. Two libraries see the same OS input, and whether SDL gates gamepad events on a window it doesn't own is unverified.

## Decision

SDL3. Polling keeps the frame sequence as ENG-ARCH defines it, and one library covers every input the engine needs, including the gamepad features and IME support that the alternatives lack or have to piece together.

The platform crate calls SDL through the generated sdl3-sys bindings and is itself the safe wrapper (ENG-ARCH, Crate layering): it exposes only what the engine uses. The sdl3 safe crate is not used, because of its release churn and open soundness issues. sdl3-sys tracks each SDL release directly.

## Consequences

- Easier: one dependency for all platform input; gamepad mapping, hotplug, and IME come from SDL instead of engine code.
- Harder: the platform crate contains the engine's SDL `unsafe` code and has to be reviewed as such. SDL is built and shipped with both release builds.
- Required: only the platform crate depends on sdl3-sys. No other crate calls SDL, and no other windowing or input library is added.
- Required: ENG-PLAT defines how SDL is linked and shipped on each OS, including how libdecor is handled on Wayland and how the Windows build gets SDL.
- Required: the platform crate exposes the window's native handles (Win32, X11, Wayland), so the rendering spec can choose its graphics API without depending on SDL.
