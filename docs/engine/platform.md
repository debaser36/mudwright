---
id: ENG-PLAT
title: Platform
status: review
summary: The platform crate: windowing and OS events, input devices and bindings, timing sources, file system paths, supported OS versions, and how the Windows build is produced.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ADR-0001, ADR-0005]
---

# Platform

## Purpose

The platform crate is the engine's only contact with the operating system's windowing, input, and timing facilities. It hides the differences between Linux and Windows (ENG-GOAL-002) behind one API, so no other crate contains OS-specific code for these concerns. It also fixes where the engine reads and writes files, and how the Windows build is produced (ADR-0001).

## Scope

- In: the windowing and input library, the window and its modes, OS events, input devices (keyboard, mouse, gamepads, generic joysticks, text input), input bindings and rebinding, timing sources and frame pacing on the CPU side, file system paths and the user data directory, supported OS versions, and producing the Windows build.
- Out: the GPU surface and present modes (rendering spec); routing input between UI and simulation (ENG-ARCH, refined by the main loop and application states spec); focus among screens and the settings screens (UI spec); audio devices (audio spec); text shaping (localization spec).

## Design

### Windowing and input library

The platform crate builds on SDL3, called through the generated sdl3-sys bindings; the crate itself is the safe wrapper (ADR-0005). No other crate calls SDL. The crate's API is the engine's own: SDL types don't appear in it, so the rest of the engine depends on the platform crate, not on SDL.

The window exposes its native handles (Win32, X11, or Wayland) so the rendering spec can create a GPU surface without depending on SDL.

Assumption: SDL is linked dynamically and its shared library ships next to the executable on both OSes, as SDL recommends. On Linux it is built in the same glibc-floor environment as the release build. On Windows the build first tries building SDL from source with the cross toolchain, and otherwise uses SDL's official prebuilt Windows package.

### Window and display

The engine has one window. On Linux it runs natively on both display servers: Wayland where a Wayland session is available, X11 otherwise. It doesn't depend on XWayland, which blurs fractional scaling and has quirks with mouse capture.

Window modes:

| Mode | Behavior |
| --- | --- |
| Windowed | A framed, resizable window. |
| Borderless fullscreen | A frameless window covering one display at that display's current resolution. |

There is no exclusive fullscreen: Wayland has no equivalent, and borderless fullscreen avoids display mode changes and slow switching between applications. Rendering below the display's resolution is the renderer's job (render scaling), not a display mode change.

The engine is DPI-aware on both OSes: the window reports its size in physical pixels and the display's scale factor, including fractional factors on Wayland. Rendering uses physical pixels, so nothing is upscaled by the OS. The UI scales by the scale factor; the UI spec adds a player setting for UI scale.

Assumption: the window mode, the display used for borderless fullscreen, and the windowed size and position are part of the settings and restored on the next start. A saved position that lies on no connected display falls back to the primary display. On GNOME's Wayland session, window decorations in windowed mode come from the system's libdecor, which SDL loads at run time. Without libdecor, the windowed mode has no frame there.

### OS events

The platform crate reads all pending OS events in step 1 of the frame sequence (ENG-ARCH) and turns them into engine events. Besides input, these are window events: close requested, resized, moved to another display, scale factor changed, focus gained or lost, minimized, and restored.

**Close requests**, from the window's close button or the OS shortcut such as Alt+F4, emit a close-request event. A game may handle it, for example by asking whether to quit without saving. Without a handler, the engine requests the Exit transition (ENG-ARCH, Application states), which finishes a save in progress first. A second close request while the first is still being handled exits at once, so a broken confirmation never traps the player.

**Focus loss** is handled the same way in every application state:

- Held state is cleared: every key and button counts as released, and sticks and triggers as centered. No edge events are generated for this, so losing focus never triggers an action. When focus returns, held state is read fresh.
- Mouse capture is released, and the cursor is shown.
- A focus-lost event is emitted. Whether it pauses the game is each game's decision; a game typically opens a pausing screen. The test game pauses.

**Background throttling**:

- While the window is minimized, nothing is rendered, and the frame rate is capped at a low rate. The frame sequence keeps running, so OS events are handled, a save in progress finishes, and in states that run ticks the simulation keeps advancing unless the game paused on focus loss.
- While the window is visible but unfocused, it renders at the normal rate.

Assumption: the minimized frame cap is 10 frames per second.

### Input devices

Keyboard, mouse, every connected gamepad, and every connected generic joystick all drive the one player at the same time. There is no device selection and no "press start" step.

**Keyboard**: each key event carries both the scancode (the physical key position) and the keycode (the label the current layout gives that key). Whether a binding matches by scancode or keycode is decided per binding (see Bindings). OS key repeat reaches the UI, for text fields and menu navigation, but never the simulation.

**Text input** is a separate stream from key events. It is on only while a text field has focus, and delivers composed text, so an IME can be added later without changing the API (ENG-ARCH, Kept-possible checklist). While it is on, the UI receives the composed text and the key events it needs for editing.

**Mouse**: buttons, wheel, and cursor position. During mouse capture, used for mouse-look, the cursor is hidden and locked to the window, and the crate reports relative motion. Focus loss releases capture (see OS events).

Assumption: captured motion is raw, without the OS's pointer acceleration, and fractional wheel steps from high-resolution wheels and touchpads are kept.

**Gamepads** use SDL's standard gamepad layout: four face buttons named by position (south, east, west, north), shoulders, triggers, two sticks with click, the d-pad, start, back, and guide buttons, and any extra paddles. Gamepads can be connected and disconnected at any time, and each change emits an event. The crate reports for each gamepad:

- Its type (Xbox, PlayStation, Nintendo, Steam Deck, or generic) and the label the device prints on each face button, so screens can show the right glyphs. A Nintendo pad's south button is labeled B, an Xbox pad's A. The glyph images are content of each game, not part of the engine.
- Rumble on the two main motors.
- Gyroscope readings, on pads that have one.

Touchpads, light bars, and trigger rumble are not supported. SDL offers them, so adding one later changes no existing API.

Assumption: SDL's built-in gamepad mapping database is used, extended by a mapping file the game ships and by an optional file in the user data directory, so players can add mappings for unknown pads without an engine update.

**Generic joysticks** (ENG-GOAL, Input) are devices SDL doesn't recognize as gamepads, such as flight sticks and steering wheels. The crate reports their axes, buttons, and hats by index, identified by the device's GUID, so bindings to them survive reconnecting and restarting.

**Last-used device type**: the crate tracks whether the player last used keyboard and mouse, a gamepad, or a joystick, and emits an event when it changes, so screens can switch their prompts. Stick movement inside the dead zone and gyroscope readings don't count as use, so a drifting stick or a moved pad doesn't switch the prompts.

### Bindings

The simulation never reads devices. It reads **actions**: named game inputs, such as jump or move, to which bindings map device inputs. The per-tick input snapshot (ENG-ARCH, Input routing) holds the value of every action. Raw device state reaches only the UI and debug views. Rebinding, several devices at once, and scripted test input therefore all work on one level: ENG-ARCH's test hook scripts actions per tick, not keys.

Device input is turned into actions in step 1 of the frame sequence, after the UI has consumed its edge events. Held state gives held action values, and edge events give press and release edges, so ENG-ARCH's routing rules apply to actions unchanged.

**Actions** are registered by the game in code, with a name and a value type, because systems refer to them. Engine-defined actions, such as opening the debug console, are registered the same way.

Assumption: the value types are button (pressed, held, released), 1D axis (−1 to 1, or 0 to 1 for triggers), 2D axis (a stick, or four keys combined), and 2D delta (mouse motion accumulated over the tick). A look action binds the mouse as a delta and a stick as an axis; the game turns both into camera motion.

**Default bindings** are data content, so they can be tuned and hot-reloaded without rebuilding. Each keyboard binding states whether it matches the key's position (scancode) or its label (keycode): movement keys typically match by position, so they work on any layout, and mnemonic keys, such as I for inventory, by label. A binding to a generic joystick names the device's GUID and the axis, button, or hat index.

**Player overrides** are stored in the user data directory and replace the default binding of an action without changing the content. A rebound key keeps the match kind of the binding it replaces.

Each action can have up to two bindings, a primary and a secondary, per device type: keyboard and mouse, gamepad, and joystick. Key combinations such as Ctrl+S are not supported, so a modifier key, such as Shift for sprinting, is never ambiguous.

Button actions report, besides pressed, held, and released, for how many ticks they have been held. Patterns such as tap versus hold or double taps are game code built on that count, which keeps bindings simple and makes the patterns depend on ticks, not frame timing.

**Analog tuning** applies to every axis binding:

| Setting | Source | Effect |
| --- | --- | --- |
| Dead zone | Default bindings | Radial for sticks, so diagonals are not cut off; inputs inside it read as zero, and the rest is rescaled to start at zero. |
| Response curve | Default bindings | Maps the magnitude after the dead zone, for example linear or squared for finer aim. |
| Sensitivity | Player setting | Scales the result. |
| Invert | Player setting | Per axis, for example inverted vertical look. |

Player settings for tuning are stored with the binding overrides.

**Action sets** group actions by situation, such as on foot, dialogue, or menu. Each application state and each screen declares which sets it enables. An input may be bound in several sets, but only once within a set; the rebinding screen reports a conflict within a set.

Assumption: enabled sets are ordered, with sets enabled by screens above those enabled by the application state. An input bound in two enabled sets drives only the action in the higher set.

Assumption: the platform crate defines the binding types and the mapping from device input to actions; the content crate (ENG-ARCH, Crate layering) parses the default bindings into those types, since the platform crate is in a lower layer.

### Timing

The platform crate provides the engine's monotonic clock with nanosecond resolution, which the accumulator (ENG-ARCH, Main loop and timing) and the per-phase timers (ENG-CORE) read.

**Frame cap**: the player can cap the frame rate in settings, with presets of 30, 60, 120, and 144 frames per second, unlimited, and a custom value. The cap is independent of vsync, which belongs to rendering. At the end of a frame, the engine waits until the frame's target end time, using a precise sleep that sleeps coarsely and then spins for the last part. Each target is the previous target plus the frame period, not the end of the previous frame plus the period, so wake-up delays don't add up. If a frame ends after its target, the next target is computed from that frame's end instead. The time spent waiting counts as waiting, not as main-thread time (ENG-ARCH, Frame budget).

Assumption: the default is unlimited, with vsync on; the minimized frame cap (see OS events) overrides the player's cap. Tests set the cap through a command-line option as well.

### File system paths

The engine distinguishes four locations:

| Location | Contains | Default on Windows | Default on Linux |
| --- | --- | --- | --- |
| Install directory | Executable, SDL, shipped content packages | Where the game was installed | Where the game was installed |
| User data directory | Saves, settings, binding overrides, logs, crash reports | `%APPDATA%\<Game>` | `$XDG_DATA_HOME/<game>`, usually `~/.local/share/<game>` |
| Cache directory | Files that can be regenerated, such as shader caches and cooked mods | `%LOCALAPPDATA%\<Game>` | `$XDG_CACHE_HOME/<game>`, usually `~/.cache/<game>` |
| Temporary directory | Fallback for crash reports (ENG-ARCH, Error handling and panics) | The system's temporary directory | The system's temporary directory |

`<Game>` is a directory name each game registers. Deleting the cache directory is always safe: the engine regenerates its content, at the cost of a slower next start.

**Chosen locations**: the player can move the user data directory and the cache directory elsewhere, for example to another drive.

- The choice is stored in a pointer file in the default user data folder, which in portable mode is the one next to the executable. The engine reads it first at startup. Deleting it resets both locations to their defaults.
- Changing the user data location copies all user data to the new location and verifies the copy. If that succeeds, the pointer file is updated and the engine uses the new location from the next start on. The old folder is left in place, and the player is told it can be deleted. If the copy fails, nothing changes and an error names the problem.
- Changing the cache location copies nothing: the new cache fills up from the next start on.
- If a chosen location is missing or not writable at startup, for example on an unplugged drive, the engine asks the player before doing anything else. The player can retry, use the default location for this run, or reset to the defaults. The engine never writes user data to another location without asking. Log lines from before the user data directory is known are kept in memory and written to the log file once it is.

Assumption: the pointer file is a small text file named `locations`. The startup question uses SDL's native message box, since it appears before rendering and the UI exist. Its text, like the already-running message and fatal environment errors, is player-visible text shown before content is loaded, so its translations are compiled into the executable. A command-line option sets the user data directory for one run, for tests and for several builds side by side; it overrides the pointer file and portable mode.

**Single instance**: at startup, the engine locks its user data directory. If another instance holds the lock, the engine shows a message saying the game is already running and exits. Two instances can run side by side only with different user data directories, for example through the command-line option. The OS releases the lock when a process ends, so a crash never leaves a stale lock.

**Portable mode**: if a file named `portable` lies next to the executable, the user data and cache directories default to folders next to the executable instead of the OS folders. This suits a game unzipped to a USB stick or several test builds side by side.

The install directory is treated as read-only: the engine never writes there, except in portable mode.

### Supported OS versions and the Windows build

Supported operating systems:

| OS | Supported | Verified on |
| --- | --- | --- |
| Windows | Windows 10 22H2 and Windows 11 | Windows 11 on the reference machine; Windows 10 is supported but not regularly tested. |
| Linux | Distributions whose glibc is at least the glibc floor, on Wayland or X11 | The reference machine's distribution, plus the release checks in ENG-PLAT-002. |

Assumption: the reference machine runs Windows 11. Windows 10 bugs are fixed when reported, but no budget is verified on it.

Development happens on Linux in the Nix dev shell. Builds made there link against the Nix store's glibc and dynamic loader, so they run only where those Nix store paths exist. Release builds therefore have their own build path on both OSes.

**Linux release builds** target a glibc floor: they link against an old glibc version and bundle every other native library they need, so one binary runs on nearly every current distribution. Libraries that belong to the system and must match it, such as the GPU driver's Vulkan or GL loader and the display-server client libraries, are loaded from the system, not bundled.

Assumption: the floor is glibc 2.31 (the Ubuntu 20.04 generation). The release build is made in a pinned container image with that glibc, or with a cross linker that targets that glibc version; which of the two is an implementation choice.

**Windows builds** target the MSVC ABI (`x86_64-pc-windows-msvc`), which gives standard PDB debug information:

- Day to day, the Windows build is cross-compiled from the Linux dev shell (for example with cargo-xwin, which fetches the MSVC runtime and Windows SDK) and tested by booting Windows on the reference machine.
- A Windows CI runner builds natively and runs the test suite. Its build is the authoritative one: a cross-compiled build that works while the CI build fails counts as broken.

## Requirements

- **ENG-PLAT-001** (MUST): On Linux, the engine runs natively on Wayland and on X11.
  - Accept: The test game reaches the main menu and accepts input in a Wayland session with `DISPLAY` unset, and in an X11 session. The log names the display server in use each time.
- **ENG-PLAT-002** (MUST): The Linux release build runs on distributions whose glibc is at least the glibc floor, without installing extra packages.
  - Accept: The release binary's highest required `GLIBC_` symbol version is at most the floor. Its `DT_NEEDED` entries list only libraries on the system-library allowlist. It reaches the main menu on fresh installs of a distribution release whose glibc equals the floor and of the current Fedora release.
- **ENG-PLAT-003** (MUST): The Windows build can be produced from the Linux dev shell.
  - Accept: One `just` command in the Nix dev shell produces a Windows executable with a PDB, which reaches the main menu on the reference machine under Windows.
- **ENG-PLAT-004** (MUST): A Windows CI runner builds the engine and the test game natively and runs the test suite.
  - Accept: A change that breaks compilation or a test only on Windows fails CI.
  - Why: Cross-compiled builds can hide toolchain differences; the native build is authoritative.
- **ENG-PLAT-005** (MUST): The engine offers a windowed mode and a borderless fullscreen mode, switchable at run time without restarting.
  - Accept: In the test game, switching between the two modes in settings takes effect within 1 s, with no restart and no change to the display's resolution, on Windows, Wayland, and X11.
- **ENG-PLAT-006** (MUST): When the window loses focus, all held input is released without generating edge events, mouse capture is released, and a focus-lost event is emitted.
  - Accept: In the test game, holding W and the right mouse button, then switching to another application, stops the movement and the aiming within one frame, no release action fires, the cursor is free, and the test game's pause screen opens.
- **ENG-PLAT-007** (MUST): While the window is minimized, the engine renders nothing and runs at most at the minimized frame cap.
  - Accept: Minimizing the test game in Play for 30 s yields at most 10 frames per second in a per-phase timer capture, no presented frames, and GPU utilization under 5 %; a save started before minimizing completes.
- **ENG-PLAT-008** (MUST): Keyboard and mouse, all connected gamepads, and all connected generic joysticks drive the player at the same time, without a device selection step.
  - Accept: In the test game with two gamepads connected, moving with W, then with either gamepad's left stick, then with both sticks at once, moves the character each time, without touching any menu.
- **ENG-PLAT-009** (MUST): Gamepads and joysticks can be connected and disconnected while the engine runs, and each change emits an event.
  - Accept: Connecting a gamepad during Play makes it control the character within 1 s; disconnecting it emits a disconnect event that the test game shows as a message. Repeated 10 times per OS.
- **ENG-PLAT-010** (MUST): For each gamepad, the platform crate reports its type and the label printed on each face button.
  - Accept: With an Xbox, a PlayStation, and a Nintendo Switch Pro controller connected one at a time, the test game's prompt for the south face button shows A, Cross, and B respectively.
- **ENG-PLAT-011** (MUST): The engine can drive a gamepad's two rumble motors with a given strength for a given duration.
  - Accept: A 0.5 s rumble at full strength on the low-frequency motor, requested from the test game, is felt on an Xbox and a PlayStation controller on both OSes, and stops after 0.5 s ± 50 ms.
- **ENG-PLAT-012** (MUST): The platform crate reports gyroscope readings for gamepads that have a gyroscope.
  - Accept: Rotating a PlayStation controller 90° about its vertical axis and back, the integrated readings shown in the test game's input debug view reach 90° ± 10° and return to 0° ± 10°.
- **ENG-PLAT-013** (MUST): A binding to a generic joystick still works after the joystick is disconnected and reconnected, and after a restart.
  - Accept: A flight stick axis bound to camera yaw in the test game turns the camera after unplugging and replugging the stick into a different USB port, and after restarting the game.
- **ENG-PLAT-014** (MUST): The platform crate emits an event when the device type the player last used changes; stick movement inside the dead zone and gyroscope readings don't count as use.
  - Accept: In the test game, pressing a key after a gamepad button switches the prompts to key glyphs within one frame. A gamepad lying on a table with its stick pushed to 50 % of the dead zone, and its gyroscope moving, leaves keyboard prompts in place for 60 s.
- **ENG-PLAT-015** (MUST): OS key repeat never reaches the simulation.
  - Accept: Holding a key bound to a press action for 3 s in Play triggers the action once, while holding Backspace in a text field deletes repeatedly.
- **ENG-PLAT-016** (MUST): The per-tick input snapshot contains action values only; no simulation system can read device state.
  - Accept: The simulation's input API exposes no device, key, or button type, which a compile-fail test checks. A test run driven only by scripted actions through ENG-ARCH's test hook moves, attacks, and talks in the test game.
- **ENG-PLAT-017** (MUST): Default bindings are data content and can be hot-reloaded in a development build.
  - Accept: Changing the default binding of jump from Space to J in the test game's bindings file while it runs makes J jump within 2 s, without restarting.
- **ENG-PLAT-018** (MUST): Each keyboard binding matches the key either by position or by label, as the binding states.
  - Accept: With the OS layout switched from QWERTY to AZERTY, the test game's position-matched forward binding is triggered by the key labeled Z, and its label-matched inventory binding by the key labeled I.
- **ENG-PLAT-019** (MUST): Player overrides of bindings persist across restarts and leave the default bindings content unchanged.
  - Accept: Rebinding jump to J in the test game, restarting, and pressing J jumps; the bindings content files are byte-identical before and after.
- **ENG-PLAT-020** (MUST): Actions belong to action sets that application states and screens enable, and the same input may drive different actions in different sets.
  - Accept: In the test game, E bound to interact in the on-foot set and to the first reply in the dialogue set starts a conversation while walking and picks the first reply while the dialogue screen is open, never both on one press.
- **ENG-PLAT-021** (MUST): Binding one input to two actions in the same action set is reported as a conflict.
  - Accept: Rebinding attack to E in the on-foot set of the test game, where E is bound to interact, shows a conflict naming both actions; a default bindings file with the same duplicate fails validation with the file and line.
- **ENG-PLAT-022** (MUST): Each action accepts up to two bindings per device type, and no binding is a key combination.
  - Accept: In the test game, jump bound to Space and J, and to the gamepad's south and west buttons, fires from each of the four inputs. The rebinding screen offers no way to bind a combination, and a default bindings file containing one fails validation with the file and line.
- **ENG-PLAT-023** (MUST): A button action reports for how many ticks it has been held.
  - Accept: Holding a bound key for exactly 30 ticks in a scripted test run reports held counts 1 to 30 on consecutive ticks, at frame caps of 30 fps and 144 fps.
- **ENG-PLAT-024** (MUST): Axis bindings apply a radial dead zone and a response curve from the default bindings, and sensitivity and invert from the player settings.
  - Accept: With a dead zone of 0.15 and a linear curve, stick input at magnitude 0.10 reads 0, at 0.575 reads 0.50 ± 0.01, and at 45° reads equal x and y within 0.01. Setting invert on vertical look and sensitivity 2.0 flips the sign and doubles the value.
- **ENG-PLAT-025** (MUST): The player can cap the frame rate in settings, independently of vsync.
  - Accept: With vsync off on a 144 Hz display, a cap of 60 in the test game gives a mean frame time of 16.67 ms ± 0.1 ms over 600 frames of the benchmark scene, with a 99th-percentile deviation from 16.67 ms of at most 1 ms, on both OSes.
- **ENG-PLAT-026** (MUST): By default, the user data directory and the cache directory are the OS folders defined in this spec.
  - Accept: On a fresh install of the test game, a save, the settings, and the log appear under `%APPDATA%\<Game>` on Windows and `~/.local/share/<game>` on Linux, and the shader cache under `%LOCALAPPDATA%\<Game>` and `~/.cache/<game>`.
- **ENG-PLAT-027** (MUST): The engine runs correctly after its cache directory is deleted.
  - Accept: Deleting the test game's cache directory between two runs leaves saves and settings intact; the second run reaches the main menu and loads a save without errors.
- **ENG-PLAT-028** (MUST): With a file named `portable` next to the executable and no chosen locations, the engine writes nothing outside the folder of the executable.
  - Accept: Starting the test game in portable mode, saving, changing settings, and quitting leaves the default OS folders absent, as checked on a fresh user account on both OSes.
- **ENG-PLAT-029** (MUST): Outside portable mode, the engine never writes into the install directory.
  - Accept: With the install directory made read-only, the test game starts, saves, and changes settings without errors.
- **ENG-PLAT-030** (MUST): The player can choose the locations of the user data directory and the cache directory; a change takes effect at the next start.
  - Accept: Choosing a folder on a second drive for user data in the test game's settings, then restarting, writes the next save and the log there, and the save list shows all saves made before the change.
- **ENG-PLAT-031** (MUST): Moving the user data directory copies and verifies all user data before switching, and a failed copy changes nothing.
  - Accept: Moving user data to a drive with too little free space shows an error naming the problem; after a restart, the game still uses the old location, and all saves load. A successful move leaves the old folder in place with identical files.
- **ENG-PLAT-032** (MUST): If a chosen location is missing or not writable at startup, the engine asks the player before writing any user data.
  - Accept: Starting the test game with its chosen user data drive unplugged shows a dialog naming the folder, with retry, use default for this run, and reset; no file is written anywhere until one is chosen.
- **ENG-PLAT-033** (MUST): A close request emits an event that a game may handle; without a handler, or on a second close request while the first is handled, the engine exits, finishing a save in progress first.
  - Accept: In a build of the test game without a close handler, Alt+F4 during a save exits after the save completes, and the save loads. With the test game's confirmation handler, Alt+F4 shows the confirmation, and a second Alt+F4 exits.
- **ENG-PLAT-034** (MUST): A second instance using the same user data directory shows a message and exits without writing user data.
  - Accept: Starting the test game twice shows the already-running message in the second instance, which exits with no change to any file in the user data directory. After killing the first instance, the next start succeeds.
- **ENG-PLAT-035** (MUST): The engine renders at the display's physical resolution and reports the display's scale factor.
  - Accept: In borderless fullscreen on a 3840×2160 display at 150 % scaling, on Windows and on Wayland, the render target is 3840×2160 and the reported scale factor is 1.5.

## Open questions

None.

## References
