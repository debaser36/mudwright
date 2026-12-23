---
id: ENG-PLAT
title: Platform
status: review
summary: The platform crate: windowing and OS events, input devices and bindings, timing and frame pacing, file system paths, supported OS versions, and how release builds are produced on both OSes.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ADR-0001, ADR-0005]
---

# Platform

## Purpose

The platform crate is the engine's only contact with the operating system's windowing and input facilities, and it provides the precise sleep that paces frames. It hides the differences between Linux and Windows (ENG-GOAL-002) behind one API, so no other crate contains OS-specific code for these concerns. It also fixes where the engine reads and writes files, and how the Windows build is produced (ADR-0001).

## Scope

- In: the windowing and input library, the window and its modes, OS events, input devices (keyboard, mouse, gamepads, generic joysticks, text input), input bindings and rebinding, timing sources and frame pacing on the CPU side, file system paths and the user data directory, supported OS versions, and producing release builds on both OSes: the glibc floor, bundled and system libraries, and the Windows runtime.
- Out: the GPU surface and present modes (rendering spec); routing input between UI and simulation (ENG-ARCH, refined by the main loop and application states spec); focus among screens and the settings screens (UI spec); audio devices and mixing (audio spec; the platform crate only wraps SDL's audio subsystem for it, ADR-0028); text shaping (UI spec).

## Design

### Windowing and input library

The platform crate builds on SDL3, called through the generated sdl3-sys bindings; the crate itself is the safe wrapper (ADR-0005). No other crate calls SDL. The crate's API is the engine's own: SDL types don't appear in it, so the rest of the engine depends on the platform crate, not on SDL.

The window exposes its native handles (Win32, X11, or Wayland) so the rendering spec can create a GPU surface without depending on SDL. Only the main thread calls SDL's window, event, and input functions. Audio is the one exception: the platform crate also wraps SDL's audio subsystem for the audio crate, and SDL's device thread calls the audio crate's mix function (ADR-0028). SDL's audio subsystem starts when the audio output opens, after the window, and shuts down when the output closes, before the window is destroyed. The handles stay valid until the window is destroyed at shutdown, which happens after render has stopped its present thread.

SDL is linked dynamically and its shared library ships next to the executable on both OSes, as SDL recommends. On Linux it is built in the same glibc-floor environment as the release build. On Windows the SDL binary comes either from a source build with the cross toolchain or from SDL's official prebuilt Windows package (ADR-0005). CI and release builds use the same SDL binary, so the build that is tested is the one that ships (ENG-PLAT-063).

The SDL version is pinned, and the Windows SDL binary is chosen once, when the Windows build is first set up: the source build if it works with the cross toolchain, otherwise the prebuilt package. The choice is recorded in the repository.

Each SDL binary, the Windows DLL and the Linux shared library, is built or downloaded once per pinned SDL version and stored as a versioned build artifact, with its SHA-256 recorded in the repository. CI and release builds fetch that artifact and verify its hash; none of them rebuilds SDL. Changing the SDL pin is the only event that changes a recorded hash.

### Window and display

The engine has one window. The game registers its title, the game's name in every language, and its icon, next to `<Game>` (see File system paths). On the first start, with no saved window settings, it opens in windowed mode at 1280×720, centered on the primary display and shrunk to fit as below. A windowed window can't be resized below 640×360. On Linux it runs natively on both display servers: Wayland where a Wayland session is available, X11 otherwise. If the Wayland connection fails, the engine tries X11 before reporting that no display server is reachable. It doesn't depend on XWayland, which blurs fractional scaling and has quirks with mouse capture.

Window modes:

| Mode | Behavior |
| --- | --- |
| Windowed | A framed, resizable window. |
| Borderless fullscreen | A frameless window covering one display at that display's current resolution: the display the window is on when the player switches. |

There is no exclusive fullscreen: Wayland has no equivalent, and borderless fullscreen avoids display mode changes and slow switching between applications. Rendering below the display's resolution is the renderer's job (render scaling), not a display mode change.

The engine is DPI-aware on both OSes: the window reports its size in physical pixels and the display's scale factor, including fractional factors on Wayland; on X11 the factor is the one SDL derives from `Xft.dpi`, divided by 96. The rendering spec renders at that physical size, so the OS upscales nothing. The UI scales with the window's height and a player setting for UI scale (ENG-UI, Scaling).

The window mode, the display used for borderless fullscreen, and the windowed size and position are part of the settings and restored on the next start. Wayland lets applications neither read nor set a window's position, nor reliably choose the display, so there only the size and mode are restored, and the compositor places the window. A saved position or display that is no longer connected falls back to the primary display. A restored window that would lie partly off-screen, or be larger than its display, is moved and shrunk to fit it.

A minimized window that reports a size of 0×0 counts as hidden (see OS events), and no resize to 0×0 reaches render. Switching back from borderless fullscreen to windowed restores the last windowed size, and the position where the display server allows it. On Windows, dragging or resizing the window stalls the frame sequence; the long frame that follows is handled like any stall (ENG-ARCH-003).

On Windows and X11, if the display used for borderless fullscreen is disconnected, the window moves to the primary display and stays in borderless fullscreen at that display's resolution. On Wayland the compositor places the window. A window that moves to a display with another scale factor gets a scale-factor event, and the rendering spec renders at the new physical size.

On GNOME's Wayland session, the frame of a window in windowed mode comes from libdecor, which SDL loads from the system at run time and which is not bundled (see the system-library allowlist). Without libdecor, a windowed-mode window there has no frame. This is a known limitation, not a failure: libdecor's plugins depend on the desktop's own toolkit libraries, so bundling it wouldn't help. Borderless fullscreen and other compositors are unaffected.

### OS events

The platform crate reads all pending OS events in step 1 of the frame sequence (ENG-ARCH) and turns them into engine events. Besides input, these are window events: close requested, resized, moved to another display, scale factor changed, focus gained or lost, minimized, and restored.

**Close requests**, from the window's close button or the OS shortcut such as Alt+F4, emit a close-request event. A game may handle it, for example by asking whether to quit without saving. Without a handler, the engine requests the Exit transition (ENG-ARCH, Application states), which finishes a save in progress first. The handler answers each close request by requesting Exit or by dismissing it; until it does, the request counts as being handled. A second close request while a game's handler is still handling the first, that is, read in a later or the same frame's events before the handler answered, requests Exit regardless of the handler, so a broken confirmation never traps the player. The handler is called in every state except Boot and Exit. In Boot, a close request requests Exit at once, since no game screen can confirm yet; a close request received in Exit is handled as ENG-LOOP defines: ignored in Exit's first 2 s, so a double-click never abandons a save, and ending the process at once after that (ENG-LOOP, Exit). The OS's own quit requests, SIGTERM and SIGINT on Linux and logoff or shutdown on Windows, are not close requests: they skip the game's handler and request Exit at once, so a confirmation never stalls an OS shutdown. One received in Exit is handled like a close request received in Exit (ENG-LOOP, Exit). Exit then waits for a save in progress without a time limit (ENG-LOOP, Exit); an OS that kills the process during that wait leaves the previous save intact (ENG-GOAL-013).

**Focus loss** is handled the same way in every application state:

- Held state is cleared: every key and button counts as released, and sticks and triggers as centered. No edge events are generated for this, so losing focus never triggers an action. When focus returns, held state is read fresh: an input still held reads as held, without a press edge, and its later release gives no release edge.
- Mouse capture is released, and the cursor is shown. It isn't taken again by itself when focus returns; the game requests capture again, for example when its pause screen closes.
- A focus-lost event is emitted. Whether it pauses the game is each game's decision; a game typically opens a pausing screen. The test game pauses.
- Gamepads and joysticks don't drive actions while the window is unfocused, consistent with held state being cleared; SDL's background input hint stays off.

**Background throttling**: the window counts as hidden while SDL reports it minimized or occluded.

- While the window is hidden, nothing is rendered, and the frame rate is capped at the hidden frame cap of 20 frames per second. The frame sequence keeps running, so OS events are handled, a save in progress finishes, and in states that run ticks the simulation keeps advancing unless the game paused on focus loss. ENG-LOOP's timing settings guarantee that a 50 ms frame stays within the maximum ticks per frame (ENG-LOOP, Tick timing), so game time keeps pace with real time even with some timing jitter.
- While the window is visible but unfocused, it renders at the normal rate.
- Wayland doesn't tell applications that they were minimized. A compositor that sends the xdg-shell suspended state, such as GNOME 45 or later, reports occlusion instead. On a compositor that reports neither minimizing nor occlusion, the window never counts as hidden, and the engine relies on the compositor withholding presentation; the rendering spec handles that case.

### Input devices

Keyboard, mouse, every connected gamepad, and every connected generic joystick all drive the one player at the same time. There is no device selection and no "press start" step.

**Keyboard**: each key event carries both the scancode (the physical key position) and the keycode (the label the current layout gives that key). Whether a binding matches by scancode or keycode is decided per binding (see Bindings). OS key repeat reaches the UI, for text fields and menu navigation, but never the simulation.

**Text input** is a separate stream from key events. It is on only while a text field has focus, and delivers composed text, so an IME can be added later without changing the API (ENG-ARCH, Kept-possible checklist). While it is on, the UI receives the composed text and the key events it needs for editing.

While text input is on, keys that produce text drive no action; only keys that produce none still reach the actions of enabled sets. Because the text event can arrive after the key event, the set of keys that produce none and still reach actions is fixed: Esc, Enter and keypad Enter, Tab, Page Up and Page Down, Insert, F1 to F12, Print Screen, Pause, and the modifier keys. Backspace, Delete, the arrow keys, Home, and End are editing keys, which only the field receives, so an edge never reaches both the field and an action (ENG-ARCH-018). A key pressed with Ctrl or Alt held, such as Ctrl+V, goes only to the field, for its editing shortcuts, and drives no action. Gamepad and joystick actions are unaffected by text input.

The platform crate also wraps SDL's clipboard for text fields, reading and writing plain UTF-8 text.

**Mouse**: buttons, wheel, and cursor position. The wheel reports motion on two axes, with vertical steps also usable as two buttons, wheel up and wheel down. Fractional steps add up, and each whole step gives one press and one release. During mouse capture, used for mouse-look, the cursor is hidden and locked to the window, and the crate reports relative motion. Focus loss releases capture (see OS events).

Captured motion is raw, without the OS's pointer acceleration, and fractional wheel steps from high-resolution wheels and touchpads are kept.

**Gamepads** use SDL's standard gamepad layout: four face buttons named by position (south, east, west, north), shoulders, triggers, two sticks with click, the d-pad, start, back, and guide buttons, and any extra paddles. Gamepads can be connected and disconnected at any time, and each change emits an event. A device that disconnects while one of its inputs is held releases those inputs without edge events, as on focus loss, so a held button never stays down. The crate reports for each gamepad:

- Its type (Xbox, PlayStation, Nintendo, Steam Deck, or generic) and the label the device prints on each face button, so screens can show the right glyphs. A Nintendo pad's south button is labeled B, an Xbox pad's A. The glyph images are content of each game, not part of the engine.
- Rumble on the two main motors, low-frequency and high-frequency, each with a strength from 0 to 1 and a duration.
- Gyroscope readings, on pads that have one, as angular velocity in degrees per second, calibrated by SDL, on SDL's sensor axes.

Devices connected before start emit a connect event each in the first frame, like devices connected later. A new rumble request replaces the pad's active rumble, a request at strength 0 on both motors stops it, and rumble stops on focus loss, on disconnect, and when Exit is entered. A rumble request made while the window is unfocused or hidden is ignored.

Gyroscope readings can be bound to a 2D delta action, as the rotation about the pad's yaw and pitch axes since the last tick, in degrees, tuned by sensitivity and invert like mouse motion. Like every input, they reach the simulation only as action values (ENG-PLAT-016).

Touchpads, light bars, and trigger rumble are not supported. SDL offers them, so adding one later changes no existing API.

SDL's built-in gamepad mapping database is used, extended by a mapping file the game ships (`input/gamecontrollerdb.txt` in its content root, in SDL's mapping format, not a content kind; the release build copies it unchanged next to its packages, and mod content roots can't supply one) and by an optional file of the same name and format in the user data directory, so players can add mappings for unknown pads without an engine update. A later source's mapping for a device GUID replaces an earlier one, in the order built-in database, game's file, player's file.

**Generic joysticks** (ENG-GOAL, Input) are devices SDL doesn't recognize as gamepads, such as flight sticks and steering wheels. The crate reports their axes, buttons, and hats by index, identified by the device's GUID, so bindings to them survive reconnecting and restarting. The GUID identifies a model, not a unit: a binding drives the action from every connected joystick with that GUID, combined like several gamepads. Joystick axes read −1 to 1 as SDL reports them, and each hat counts as four buttons, one per direction.

**Last-used device type**: the crate tracks whether the player last used keyboard and mouse, a gamepad, or a joystick, and emits an event when it changes, so screens can switch their prompts. Gyroscope readings don't count as use, and neither does stick or joystick axis movement inside the dead zone: the binding's dead zone, or 0.15 for an axis no binding tunes. A drifting stick or a moved pad therefore doesn't switch the prompts. Mouse motion and clicks count as keyboard and mouse use. At start, the last-used type is keyboard and mouse.

### Bindings

Neither the simulation nor the screens read devices for their controls. They read **actions**: named game inputs, such as jump, move, or confirm, to which bindings map device inputs. The per-tick input snapshot (ENG-ARCH, Input routing) holds the value of every simulation action. Screens read the actions of their own sets, so menu and dialogue controls are rebindable and work on gamepads like everything else. Rebinding, several devices at once, and scripted test input therefore all work on one level: ENG-ARCH's test hook scripts actions per tick, not keys. A screen reads its actions once per frame, in step 1: button edges since its previous read, with repeats counted as presses without releases, and no held count, which counts ticks.

Raw device input reaches only these readers: the UI toolkit's pointer input, text fields, which read the text stream and the editing keys they need, the rebinding screen, which listens for the next pressed input, the editor, and debug views.

**Pointer input** is the stream of engine events the UI toolkit reads for the mouse: cursor position in physical pixels, button presses and releases, and wheel motion (ENG-UI, Pointer and focus). It is routed like other edge events in step 1: a click or wheel motion the UI consumes doesn't reach the simulation's actions.

**Actions** are registered by the game in code, with a name, a value type, and whether the action repeats (see Key repeat), because systems and screens refer to them. Engine-defined actions, such as opening the debug console, are registered the same way, in an engine action set that every state enables, ranked before all other sets, so a game's binding never shadows them. The value types are:

| Type | Value | Typical binding |
| --- | --- | --- |
| Button | Down or not, the number of presses and of releases since the previous tick, and the held count | A key, mouse button, or gamepad button |
| 1D axis | −1 to 1, or 0 to 1, as the action declares at registration | A trigger, one stick axis, or two opposing keys |
| 2D axis | A vector of length at most 1 | A stick, the d-pad, or four keys |
| 2D delta | The sum of motion since the previous tick, zero on a tick without motion | Mouse motion, the wheel, or a gamepad's gyroscope |

**Input range**: a 1D axis action declares −1 to 1 or 0 to 1, and analog inputs map to it before analog tuning:

| Input | Action of −1 to 1 | Action of 0 to 1 |
| --- | --- | --- |
| Stick or joystick axis, −1 to 1 | As read | The positive half; the negative half reads 0. A binding can map the full range onto 0 to 1 instead, as for a throttle that rests at −1. |
| Trigger, 0 to 1 | As read, so only the positive half is reached | As read |
| Keys | Two opposing keys: −1, 0, or 1 | One key, which reads 1 while held; a binding of two keys to a 0-to-1 action is invalid content |

Mouse motion is in raw device counts, independent of the display's scale factor and of OS pointer acceleration, and wheel motion in steps. Outside mouse capture, mouse 2D deltas read zero, since the cursor then belongs to the UI. Wheel deltas are exempt, since the UI consumes the wheel events it handles. Each action has exactly one value type. Looking with the mouse and with a stick are therefore two actions, a 2D delta and a 2D axis, which the game combines into camera motion.

#### Action sets

**Action sets** group actions by situation, such as on foot, dialogue, or menu. Sets are registered in code with their name and their actions, as actions are, and each action belongs to exactly one set; content only binds them. Each application state and each screen declares which sets it enables. An input may be bound in several sets, but only once within a set; the rebinding screen reports a conflict within a set.

Enabled sets are ordered: sets enabled by screens come before sets enabled by the application state, and among screens the one on top comes first. A set that both a screen and the application state enable takes the highest place among its enablers. The screen handles its edges in step 1 like any other: an edge the screen consumes reaches no tick, and one it doesn't consume goes to the next tick, since the state enables the set too. Held state reaches ticks either way, so an input whose press the screen consumed reads as held without a press edge. A state or screen that enables several sets lists them in priority order, and that order decides among them. An input bound in several enabled sets drives only the action in the first of them. This is ENG-ARCH's rule that the UI handles input first, applied to actions: in step 1, screens handle the edges of their actions, and an edge consumed by a screen never reaches the simulation (ENG-ARCH-018).

When a set is disabled while one of its inputs is held, its actions read as released, without a release edge, just as on focus loss. When a set is enabled while one of its inputs is held, the action reads as held without a press edge, and when that input goes up, it reads released without a release edge. Opening or closing a screen therefore never fires an action by itself, and a press consumed by a screen never sends its release elsewhere.

#### From device input to action values

Device input is turned into action values in step 1 of the frame sequence:

- **Combining inputs**: an action can be driven by several inputs at once, through its primary and secondary bindings, keyboard and gamepad together, or several gamepads.
  - A button is down while any of its inputs is down. It is pressed when the first input goes down, and released when the last one goes up. Its edges are those of this combined state: one input pressed 5 times while another is held gives no edge, two inputs going down in one frame give one press, and a single input pressed and released 5 times gives 5 presses and 5 releases.
  - Four keys bound to a 2D axis form a vector: opposing keys cancel, and a diagonal is normalized to length 1. The d-pad bound to a 2D axis forms one the same way from its four directions. Two opposing keys bound to a 1D axis cancel the same way.
  - For 1D and 2D axes, the input with the largest magnitude after analog tuning wins; values from different inputs are not added.
  - 2D deltas from several inputs are added.
- **Ticks**: following ENG-ARCH's routing rules, held values come from the held state read once per frame, and press and release edges and deltas go to the first tick that runs after them.
  - A button action is **down on a tick** if any of its inputs is held in the frame's held state, or was pressed since the previous tick. The **held count** is the number of consecutive ticks, up to and including the current one, in which the action was down. Every tick of a frame increments it; a frame without ticks leaves it unchanged.
  - A press and release within one frame give the next tick both the press and the release edge, and a held count of 1. Several presses of one input within a frame give the next tick that many presses and releases, so 5 wheel steps in one frame are 5 presses.
  - A trigger, stick direction, or other analog input bound to a button action is down from when its value, for a stick direction the component along that direction after the radial dead zone and curve, reaches the binding's press threshold until it falls below its release threshold. Both are per-binding settings of the default bindings. The thresholds are checked on every axis event SDL delivers, not only on the frame's held state, so a tap shorter than a frame still gives a press and a release, and code that tests for a held count of at least 1 sees it.
- **Key repeat**: keys bound to actions in sets enabled by screens pass on the OS's key repeat. A key's repeats count only after its press was seen while the set was enabled; a key held when the set is enabled gives no repeats until it is released and pressed again, so opening a screen never fires an action by itself. A button action receives each repeat as a press edge, and an axis bound to keys as a repeat of that key's direction, so holding a direction scrolls a menu (ENG-UI, Menu actions). An axis action that repeats reports, besides its value, a step count: the presses and repeats of its directions since its previous read, so a screen tells a repeat from a direction that is merely held. Sticks and gamepad buttons, the d-pad included, have no OS repeat; the UI toolkit repeats their navigation itself (ENG-UI, Menu actions). Simulation actions never receive repeat.

An action receives repeats only if it is registered as repeating, as navigation and scrolling are; confirm and cancel aren't, so holding Enter never confirms a screen that the first press opened. One rule decides: a repeat reaches a repeating action only through a set that a screen enables, and only on the screen's reads of it, never in a tick's input snapshot, even when an application state enables the same set.

The default press threshold is 0.5 and the release threshold 0.4, so a stick resting near the threshold doesn't chatter. The thresholds compare the value after the dead zone and response curve, before sensitivity.

Patterns such as tap versus hold or double taps are game code built on the held count, which keeps bindings simple and makes the patterns depend on ticks, not frame timing. A button that became down without a press edge, after its set was enabled or focus returned, has a held count like any other, so these patterns start only from a down period that began with a press edge.

#### Default bindings and overrides

**Default bindings** are data content, so they can be tuned and hot-reloaded without rebuilding. Each keyboard binding states whether it matches the key's position (scancode) or its label (keycode): movement keys typically match by position, so they work on any layout, and mnemonic keys, such as I for inventory, by label. A label binding also names a position; when the active layout has no key with that label, as with a Latin letter on a Russian or Greek layout, the binding falls back to that position. Label bindings are resolved again within one frame of a keyboard-layout change, and the crate reports the current label of the key any keyboard binding resolves to, so prompts show the key the player has to press. A binding to a generic joystick names the device's GUID and the axis, button, or hat index. Default bindings are an engine content kind, `bindings`, defined in ENG-DATA (Default bindings); an entry binds the actions of one action set, and mods change it like any other content.

**Player overrides** are stored with the settings in the user data directory, and an invalid one is dropped with a warning (ENG-UI, Storage). They replace the default binding of an action without changing the content. A rebound key keeps the match kind of the binding it replaces, and a label binding takes the rebound key's position as its fallback. An override replaces one slot, the primary or the secondary binding of one device type, and can set it to unbound, which differs from having no override. On load, an override that names an action no longer registered is dropped with a warning. An override that conflicts within a set with a default binding added later, by a game update or a mod, keeps the player's binding and unbinds the conflicting default, with a warning.

A **binding** is one source: a single input, or a group of keys that drives an axis, one or two for a 1D axis (see Input range) and four for a 2D axis. A stick and the d-pad each count as one input; the d-pad drives a 2D axis whole, and each of its directions a button action, and binding both within one set is a conflict. Each action can have up to two bindings, a primary and a secondary, per device type: keyboard and mouse, gamepad, and joystick. Binding one input to both slots of one action is reported as a conflict, like a duplicate within a set. Key combinations such as Ctrl+S are not supported, so a modifier key, such as Shift for sprinting, is never ambiguous. A **combination** is a binding whose source is more than one input, other than the key groups of a 1D or 2D axis. Code that needs a modifier, such as the editor's camera, reads two actions and combines them itself.

**Analog tuning** applies, in the order of the table, to 1D and 2D axis bindings of analog inputs; 2D deltas get only sensitivity and invert, and keys bound to an axis only invert:

| Setting | Source | Effect |
| --- | --- | --- |
| Dead zone | Default bindings | Radial for sticks, so diagonals are not cut off, and on the magnitude for 1D axes and triggers; inputs inside it read as zero, and the rest is rescaled to start at zero. |
| Response curve | Default bindings | Maps the magnitude after the dead zone, for example linear or squared for finer aim. |
| Sensitivity | Player setting | Scales the result, by one factor per axis or delta action, from 0.1 to 10, default 1. A 1D axis is then clamped to its range, and a 2D axis's length to 1, keeping its direction. |
| Invert | Player setting | Per action and per component, x or y, for example inverted vertical look. Off by default. |

A binding of an analog input that sets no tuning in the default bindings has a dead zone of 0.15 and a linear curve, besides the thresholds above. Player settings for tuning are stored with the binding overrides.

When inputs combined by largest magnitude tie, the one that sorts first wins. The sort key is the slot first, primary before secondary, then the device type, keyboard and mouse before gamepads before joysticks, then the order of connection.

The platform crate defines the binding types and the mapping from device input to actions; the content crate (ENG-ARCH, Crate layering) parses the default bindings into those types, since the platform crate is in a lower layer.

### Timing

The engine measures time with the standard library's monotonic clock (`std::time::Instant`), which the core crate's per-phase timers (ENG-CORE) and the accumulator (ENG-ARCH, Main loop and timing) read. The platform crate adds no clock of its own, so the core crate needs nothing from a higher layer. ADR-0005 counts timing among what SDL covers; the engine doesn't use SDL's clock, because the core crate in layer 0 can't reach the platform crate. The platform crate provides the precise sleep used by the frame cap.

The precise sleep is `SDL_DelayPrecise`, which sleeps coarsely and then spins.

**Frame cap**: the player can cap the frame rate in settings, with presets of 30, 60, 120, and 144 frames per second, unlimited, and a custom value from 20 to 500. The cap is independent of vsync, which belongs to rendering. At the end of a frame, the engine waits until the frame's target end time, using the precise sleep. Each target is the previous target plus the frame period, not the end of the previous frame plus the period, so wake-up delays don't add up. If a frame ends after its target, the next target is computed from that frame's end instead. The time spent waiting counts as waiting, not as main-thread time (ENG-ARCH, Frame budget).

The default is unlimited, with vsync on; the hidden frame cap (see OS events) overrides the player's cap. The `--frame-cap <fps>` command-line option sets the cap for one run, with 0 for unlimited, without changing the setting; tests and budget runs use it. It works in every build and isn't a test hook, since it does nothing a setting can't. It takes 0 or a value from 20 to 500, like the setting, so it never undercuts the hidden frame cap. Rendering defines the matching option for vsync (ENG-REN, Presentation).

### File system paths

The engine distinguishes four locations:

| Location | Contains | Default on Windows | Default on Linux |
| --- | --- | --- | --- |
| Install directory | Executable, SDL, shipped content packages | Where the game was installed | Where the game was installed |
| User data directory | Saves, settings, binding overrides, `mods/` (ENG-MOD), editor state (ENG-EDIT), logs, crash reports | `%LOCALAPPDATA%\<Game>\data` | `$XDG_DATA_HOME/<Game>`, usually `~/.local/share/<Game>` |
| Cache directory | Files that can be regenerated, such as shader caches and cooked mods | `%LOCALAPPDATA%\<Game>\cache` | `$XDG_CACHE_HOME/<Game>`, usually `~/.cache/<Game>` |
| Temporary directory | Fallback for crash reports (ENG-ARCH, Error handling and panics) | The system's temporary directory | The system's temporary directory |

`<Game>` stands for the one directory name each game registers, used verbatim on both OSes. The name consists of ASCII letters, digits, hyphens, and underscores, so it is valid on both file systems; registering another name is a bug and panics. A relative or empty `XDG_DATA_HOME` or `XDG_CACHE_HOME` is ignored, as the XDG Base Directory specification requires. Deleting the cache directory is always safe: the engine regenerates its content, at the cost of a slower next start.

**Startup order**: before Boot does anything else, a game start resolves the directories in this order (cook mode skips the lock, and ENG-DIAG defines the crash helper's start), and nothing but the directories themselves is written to the user data directory before step 3:

1. Find the user data directory: the `--user-data` option if given, otherwise the portable folder or the OS default. Find the cache directory: a `cache` folder inside the user data directory if the option is given, otherwise the portable folder or the OS default.
2. Create either directory if it is absent; this is the only write before the lock. Whether the user data directory can be written is tested by taking the lock in step 3, so a second instance writes nothing. A directory that can't be created is a fatal environment error naming the folder (ENG-ARCH, Error handling and panics).
3. Lock the user data directory (see Single instance). A lock file that can't be created is a fatal environment error naming the folder.
4. Pass the resolved user data and cache directories to the core crate's logging and crash reporting (ENG-CORE), which then opens the log file. Log lines from earlier steps are kept in memory and written to the file at this point. A start that fails in step 2 or 3 opens no log file, and its lines reach standard error only.

The `--user-data <path>` command-line option sets the user data directory for one run, in every build, since it is not a test hook, for tests and for several builds side by side; it overrides portable mode, and the cache directory then defaults to a `cache` folder inside it, so side-by-side instances never share cooked mods. Players can't move the directories from the game; portable mode covers a game kept on another drive. A relative `--user-data` path is resolved against the working directory. An option without its value, or with a value outside its range, is a fatal environment error naming the option.

Messages during startup, such as the already-running message and fatal environment errors, use SDL's native message box, since they appear before rendering and the UI exist. Each message is also written to standard error and to the log, which keeps it in memory until the log file opens, and is written to the file if it can be opened. When no display server is reachable or SDL fails to initialize, no box can be shown, and these are the only outputs. They are player-visible text shown before content is loaded, so their translations are compiled into the executable, and they use the language saved in the settings if those can be read, otherwise the OS's UI language, otherwise the game's default language. The facade owns these messages, as keys of the `engine` root (ENG-LOC, Text keys). The game compiles their translations into its executable from its own `engine` PO files (ENG-LOC, Translation files) through a facade macro that names its languages, and the OS's UI language is matched against those languages and the default language. At startup the facade reads only the language from the settings file.

**Single instance**: the engine locks its user data directory at startup, before writing anything else there, with an exclusive lock on a lock file in it (`flock` on Linux, `LockFileEx` on Windows). If another instance holds the lock, the engine shows a message saying the game is already running and exits without writing any file. Two instances can run side by side only with different user data directories, for example through the command-line option. The OS releases the lock when a process ends, so a crash never leaves a stale lock. On a file system that doesn't support the lock, the engine runs without the check and logs a warning.

**Portable mode**: if a file named `portable` lies next to the executable, the user data and cache directories default to folders next to the executable instead of the OS folders. They are named `data` and `cache`. This suits a game unzipped to a USB stick or several test builds side by side.

The install directory is treated as read-only: the engine never writes there, except in portable mode.

### Supported OS versions and the Windows build

Supported operating systems:

| OS | Support | Verified on |
| --- | --- | --- |
| Windows | Windows 11 supported; Windows 10 22H2 best effort only | Windows 11 on the reference machine; nothing verifies Windows 10. |
| Linux | Distributions whose glibc is at least the glibc floor, on Wayland or X11 | The reference machine's distribution, plus the release checks in ENG-PLAT-002. |

On Windows, both directories are in the local `%LOCALAPPDATA%`, not the roaming `%APPDATA%`, so a roaming profile never syncs mods, logs, or crash reports with minidumps; saves and settings don't follow a roaming profile either.

The reference machine runs Windows 11. Windows 10, past its end of support, is best effort: its bugs are fixed when reported, but no requirement or budget is verified on it.

Development happens on Linux in the Nix dev shell. Builds made there link against the Nix store's glibc and dynamic loader, so they run only where those Nix store paths exist. Release builds therefore have their own build path on both OSes.

**Linux release builds** target a glibc floor: they link against an old glibc version and bundle every other native library they need, so one binary runs on nearly every current distribution. Libraries that belong to the system and must match it, such as the GPU driver's Vulkan loader and the display-server client libraries, are loaded from the system, not bundled.

The **system-library allowlist** lists every library a Linux release build may take from the system instead of bundling. Anything else that the executable or a bundled library needs is bundled. The bundled SDL is found next to the executable, not on the system. Libraries that an allowlisted library loads in turn, such as the GPU driver behind the Vulkan loader, belong to the system and are outside the allowlist's scope. Before the first release, each row is replaced by its exact sonames, taken from `LD_DEBUG=libs` runs on the test installs; from then on, ENG-PLAT-002's check fails on any soname not listed.

| Library | Loaded | Required | Why from the system |
| --- | --- | --- | --- |
| glibc (`libc`, `libm`, `libpthread`, `libdl`, `librt`) and its dynamic loader (`ld-linux-x86-64.so.2`) | Linked | Yes | The glibc floor defines its version. |
| `libgcc_s` | Linked | Yes | Rust's unwinding runtime; present on every distribution. |
| Vulkan loader (`libvulkan`) | At run time | Yes; without it, starting is a fatal environment error (ADR-0016) | Must match the installed GPU driver. |
| Wayland client libraries and `libxkbcommon` | At run time | On Wayland | Must match the compositor's protocol versions. |
| X11 client libraries (`libX11`, `libXext`, `libXcursor`, `libXi`, `libXrandr`, and others SDL loads) | At run time | On X11 | Must match the X server. |
| `libdecor` | At run time | No | Frames windowed-mode windows on GNOME's Wayland session; its plugins come from the system anyway. |
| `libudev`, `libdbus` | At run time | No | SDL uses them for device hotplug and desktop integration when present, with fallbacks otherwise. |
| Audio back ends (`libpipewire-0.3`, `libpulse`, `libasound`, `libjack`) | At run time | No | SDL uses the first that works (ADR-0028); with none, the game plays silently (ENG-AUD, Output devices). Each must match the system's sound server. |

The C++ libraries the engine builds, such as Recast and Detour (ADR-0020), link the C++ standard library statically, with its symbols hidden, and no `libstdc++` is bundled or taken from the system by the executable. A bundled `libstdc++` older than the system's would break Mesa's Vulkan drivers, which load the system's own.

SDL is built so that it loads every audio back end at run time, not only PipeWire; ADR-0028 confirmed this for the PipeWire driver. Its sndio audio back end and its libusb-based HIDAPI back end are disabled at build time, so SDL loads no library outside the allowlist's rows.

The floor is glibc 2.31 (the Ubuntu 20.04 generation), the oldest glibc still common: it covers Ubuntu 20.04 and newer, Debian 11 and newer, and SteamOS, while an older floor costs support from current Rust toolchains and dependencies. RHEL 8 and its derivatives, at glibc 2.28, are knowingly excluded. The release build is made in a pinned container image with that glibc, or with a cross linker that targets that glibc version; which of the two is an implementation choice.

**Windows builds** target the MSVC ABI (`x86_64-pc-windows-msvc`), which gives standard PDB debug information. The C runtime is linked statically. The executable imports only DLLs that are part of Windows or ship next to it, such as SDL, and every shipped DLL imports only DLLs that are part of Windows, so the game needs no Visual C++ redistributable. The Vulkan loader comes with the GPU driver; without it, starting is a fatal environment error (ENG-ARCH-027).

How the Windows build is produced:

- A Windows CI runner builds natively and runs the test suite. The Windows release ships the CI runner's build.
- Every CI run offers its development build of the test game for download, which is tested by booting Windows on the reference machine. It holds the executable, its PDB, SDL's DLL, and the content sources, which the test game takes from the folder next to its executable if they are there, and otherwise from the checkout it was built in.
- The Linux dev shell doesn't cross-compile to Windows. The tools for it, such as cargo-xwin, download Microsoft's C runtime and Windows SDK, whose license grants use only together with Visual Studio and doesn't mention Linux, and their build would use another compiler for C++ code than the build that ships.

### Failures

| Failure | Outcome |
| --- | --- |
| SDL fails to initialize, or no display server is reachable | A fatal environment error naming the cause (ENG-ARCH-027). |
| The window can't be created | A fatal environment error naming the cause. |
| A user data or cache directory, or the lock file, can't be created | A fatal environment error naming the folder (see File system paths). |
| A gamepad mapping file is malformed | Its errors are logged with the file and line; its valid lines and SDL's database stay in use. |
| A gamepad mapping file can't be read | Logged with the file, and handled as a missing file. |
| SDL's gamepad or joystick subsystem fails to initialize | Logged; the game runs with keyboard and mouse only. |
| The compositor refuses borderless fullscreen | The window stays in its previous mode, and a warning is logged. |

### Testing

The platform crate has a test double below the mapping layer, a test hook like the others (ENG-ARCH, Reproducibility). It injects device events (key presses, axis values, button presses, connects and disconnects, sensor readings) and records the rumble and sensor calls that would reach SDL. Tests of the mapping from device input to actions, and the Accept lines of this spec that name a test double, use it.

Accepts that inject input at the device level use uinput on Linux and `SendInput` on Windows.

CI runs tests that need a real window under a virtual display: Xvfb for X11 and a headless Wayland compositor on Linux, the runner's desktop session on Windows.

The Ubuntu 20.04 install is a current point release, whose Mesa includes a software Vulkan driver.

Accepts that name devices or setups need this test hardware: an Xbox, a PlayStation, and a Nintendo Switch Pro controller, a flight stick, a second display, and a 3840×2160 display, and installs of GNOME 45 or later, the current Fedora release, Ubuntu 20.04, and Windows 11. The Linux installs have a working Vulkan driver, Mesa's software driver in a virtual machine.

## Requirements

- **ENG-PLAT-001** (MUST): On Linux, the engine runs natively on Wayland and on X11.
  - Accept: The test game reaches the main menu and accepts input in a Wayland session with `DISPLAY` unset, and in an X11 session. The log names the display server in use each time.
- **ENG-PLAT-002** (MUST): The Linux release build runs on distributions whose glibc is at least the glibc floor, without installing extra packages.
  - Accept: The highest required `GLIBC_` symbol version of the release binary and of every bundled library is at most the floor. The `DT_NEEDED` entries of the executable and of every bundled library list only bundled libraries and linked libraries on the system-library allowlist. A run to the main menu with `LD_DEBUG=libs` shows that the executable and the bundled libraries load no system library directly that isn't on the allowlist; libraries that an allowlisted library loads in turn are exempt. The test game reaches the main menu in windowed mode on fresh default desktop installs of Ubuntu 20.04, whose glibc equals the floor, and of the current Fedora release.
- **ENG-PLAT-003** (MUST): Every CI run offers its Windows build of the test game for download, ready to run.
  - Accept: The download of a CI run on `main` holds the executable, its PDB, and everything else it needs. Unpacked into any folder on the reference machine under Windows, without the repository or a toolchain there, it reaches the main menu with the content next to it and no error in the log.
- **ENG-PLAT-004** (MUST): A Windows CI runner builds the engine and the test game natively and runs the test suite.
  - Accept: A change that breaks compilation or a test only on Windows fails CI.
  - Why: Development happens on Linux, so only the runner sees what breaks on Windows, and its build is the one that ships.
- **ENG-PLAT-005** (MUST): The engine offers a windowed mode and a borderless fullscreen mode, switchable at run time without restarting.
  - Accept: In the test game, switching between the two modes in settings takes effect within 1 s, with no restart and no change to the display's resolution, on Windows, Wayland, and X11. Switching back to windowed restores the last windowed size on all three, and the position on Windows and X11.
- **ENG-PLAT-006** (MUST): When the window loses focus, all held input is released without generating edge events, mouse capture is released, a focus-lost event is emitted, and gamepads and joysticks drive no action until focus returns.
  - Accept: In the test game, holding W and the right mouse button, then switching to another application, stops the movement and the aiming within one frame, no release action fires, the cursor is free, and the test game's pause screen opens. A gamepad button pressed while the window is unfocused drives no action. Holding W through losing and regaining focus, then releasing it, gives no tick a press or release edge for it.
- **ENG-PLAT-007** (MUST): While the window is hidden, the engine renders nothing and runs at most at the hidden frame cap; in a game that doesn't pause on focus loss, the simulation keeps real-time speed.
  - Accept: With a build of the test game that doesn't pause on focus loss, minimizing it in Play for 60 s, on Windows, X11, and GNOME 45 or later on Wayland, where the window counts as hidden through occlusion, gives a mean of at most 20.2 frames per second over the 60 s and no frame interval under 45 ms in a timing capture, no presented frames, and no GPU work submitted by render. The in-game clock advances 60 s ± 0.5 s, and a save started before minimizing completes.
- **ENG-PLAT-008** (MUST): Keyboard and mouse, all connected gamepads, and all connected generic joysticks drive the player at the same time, without a device selection step.
  - Accept: In the test game with two gamepads connected, moving with W, then with either gamepad's left stick, moves the character each time, without touching any menu.
- **ENG-PLAT-009** (MUST): Gamepads and joysticks can be connected and disconnected while the engine runs, and each change emits an event.
  - Accept: Connecting a gamepad during Play makes it control the character within 1 s; disconnecting it emits a disconnect event that the test game shows as a message. Repeated 10 times per OS. Disconnecting a gamepad while its attack button is held stops the attack with no release edge, and the action reads released on the next tick.
- **ENG-PLAT-010** (MUST): For each gamepad, the platform crate reports its type and the label printed on each face button.
  - Accept: With an Xbox, a PlayStation, and a Nintendo Switch Pro controller connected one at a time, the test game's prompt for the south face button shows A, Cross, and B respectively.
- **ENG-PLAT-011** (MUST): The engine can drive a gamepad's two rumble motors with a given strength for a given duration.
  - Accept: A 0.5 s rumble at full strength on the low-frequency motor, requested from the test game, reaches SDL as a rumble call with full strength on that motor and a 500 ms duration, as a test double records. On an Xbox and a PlayStation controller on both OSes, the rumble is felt. A second request during it replaces it, as the test double records, and a request at strength 0 on both motors stops it.
- **ENG-PLAT-012** (MAY): The platform crate reports gyroscope readings for gamepads that have a gyroscope.
  - Accept: Readings fed through a test double at 90 °/s for 1 s reach the test game as 90 °/s ± 0.1 °/s. Rotating a PlayStation controller 90° about its vertical axis and back, the integrated readings shown in the test game's input debug view reach 90° ± 10° and return to 0° ± 10°.
- **ENG-PLAT-013** (MUST): A binding to a generic joystick still works after the joystick is disconnected and reconnected, and after a restart.
  - Accept: A flight stick axis bound to camera yaw in the test game turns the camera after unplugging and replugging the stick into a different USB port, and after restarting the game.
- **ENG-PLAT-014** (MUST): The platform crate emits an event when the device type the player last used changes; stick movement inside the dead zone and gyroscope readings don't count as use.
  - Accept: In the test game, pressing a key after a gamepad button switches the prompts to key glyphs within one frame. A gamepad lying on a table with its stick pushed to 50 % of the dead zone, and its gyroscope moving, leaves keyboard prompts in place for 60 s.
- **ENG-PLAT-015** (MUST): OS key repeat never reaches the simulation.
  - Accept: Holding a key bound to a press action for 3 s in Play triggers the action once, while holding Backspace in a text field deletes repeatedly. A repeating action in a set that both Play and an open non-pausing screen enable gets repeats on the screen's reads and none in any tick.
- **ENG-PLAT-016** (MUST): The per-tick input snapshot contains action values only and exposes no device state.
  - Accept: The simulation's input API exposes no device, key, or button type, which a compile-fail test checks. A test run driven only by scripted actions through ENG-ARCH's test hook moves, attacks, and talks in the test game.
- **ENG-PLAT-017** (MUST): Default bindings are data content and can be hot-reloaded in a development build.
  - Accept: Changing the default binding of jump from Space to J in the test game's bindings file while it runs makes J jump within 2 s, without restarting.
- **ENG-PLAT-018** (MUST): Each keyboard binding matches the key either by position or by label, as the binding states, and a label binding falls back to its position when the active layout lacks the label.
  - Accept: With the OS layout switched from QWERTY to AZERTY while the game runs, a position-matched binding to QWERTY's Q is triggered by the key labeled A, and a label-matched binding to Q by the key labeled Q, without a restart, and the reported label of the position-matched binding's key changes from Q to A. With a Russian layout, the label-matched binding to Q is triggered by the key in QWERTY's Q position.
- **ENG-PLAT-019** (MUST): Player overrides of bindings persist across restarts and leave the default bindings content unchanged.
  - Accept: Rebinding jump to J in the test game, restarting, and pressing J jumps; the bindings content files are byte-identical before and after.
- **ENG-PLAT-020** (MUST): Actions belong to action sets that application states and screens enable, and an input bound in several enabled sets drives only the action in the first set: screens' sets before the application state's, the top screen's first.
  - Accept: In the test game, E bound to interact in the on-foot set and to the first reply in the dialogue screen's set starts a conversation while walking. With the dialogue screen open, E picks the first reply, and no tick receives an interact edge from that press. With Play enabling two sets that both bind F, F drives the action in the set Play lists first. With a non-pausing test screen and Play both enabling the on-foot set, a jump press the screen consumes reaches no tick, and one it doesn't consume reaches exactly one tick.
- **ENG-PLAT-021** (MUST): Binding one input to two actions in the same action set is reported as a conflict.
  - Accept: Rebinding attack to E in the on-foot set of the test game, where E is bound to interact, shows a conflict naming both actions; a default bindings file with the same duplicate fails validation with the file and line.
- **ENG-PLAT-022** (MUST): Each action accepts up to two bindings per device type.
  - Accept: In the test game, jump bound to Space and J, and to the gamepad's south and west buttons, fires from each of the four inputs. Move bound to W, A, S, D as one binding and to the arrow keys as a second fills both keyboard slots.
- **ENG-PLAT-023** (MUST): A button action reports, on each tick, its press and release edges and its held count, as defined in this spec.
  - Accept: Through the test double, with device events keyed to frames and frame times injected, holding a bound key for exactly 30 ticks reports held counts 1 to 30 on consecutive ticks, at frame caps of 30 fps and 144 fps. A press and release within one frame, at 30 fps, gives the next tick both edges and a held count of 1.
- **ENG-PLAT-024** (MUST): Axis bindings apply a radial dead zone and a response curve from the default bindings, and sensitivity and invert from the player settings.
  - Accept: With a dead zone of 0.15 and a linear curve, stick input at magnitude 0.10 reads 0, at 0.575 reads 0.50 ± 0.01, and at 45° reads equal x and y within 0.01. A stick at (0.6, 0.6) with sensitivity 2.0 reads length 1.0 ± 0.01 at 45°. With the default sensitivity and invert, a stick at (0.6, 0) reads (0.53, 0) ± 0.01, the dead zone's rescaling alone. Setting invert on vertical look and sensitivity 2.0 turns a vertical stick input of 0.25 into −0.235 ± 0.01, and one of 0.75 into −1.0, clamped. Two sticks at equal magnitude give the first-connected one's direction.
- **ENG-PLAT-025** (MUST): The player can cap the frame rate in settings, independently of vsync.
  - Accept: With vsync off, a cap of 60 in the test game's main menu gives a mean frame time of 16.67 ms ± 0.1 ms over 600 frames, and every frame that did not end after its target lasts 16.67 ms ± 1 ms, on both OSes. A cap of 30 gives a mean of 33.33 ms ± 0.2 ms, with vsync off and with vsync on at a 60 Hz refresh.
- **ENG-PLAT-026** (MUST): By default, the user data directory and the cache directory are the OS folders defined in this spec.
  - Accept: On a fresh install of the test game, a save, the settings, and the log appear under `%LOCALAPPDATA%\<Game>\data` on Windows and `~/.local/share/<Game>` on Linux, and the shader cache under `%LOCALAPPDATA%\<Game>\cache` and `~/.cache/<Game>`. Nothing is written under `%APPDATA%`.
- **ENG-PLAT-027** (MUST): The engine runs correctly after its cache directory is deleted.
  - Accept: Deleting the test game's cache directory between two runs leaves saves and settings intact; the second run reaches the main menu and loads a save without errors.
- **ENG-PLAT-028** (MUST): With a file named `portable` next to the executable and no command-line location, the engine creates and writes nothing in the default OS user data and cache directories.
  - Accept: Starting the test game in portable mode, saving, changing settings, and quitting leaves the default OS folders absent, as checked on a fresh user account on both OSes.
- **ENG-PLAT-029** (MUST): Outside portable mode, the engine never writes into the install directory.
  - Accept: With the install directory made read-only, the test game starts, saves, and changes settings without errors.
- **ENG-PLAT-030** (RETIRED): Players can no longer choose the directories' locations; the command-line option and portable mode remain.
- **ENG-PLAT-031** (RETIRED): Moving the user data directory was removed with chosen locations.
- **ENG-PLAT-032** (RETIRED): Chosen locations were removed; a default directory that can't be created or written is a fatal environment error.
- **ENG-PLAT-033** (MUST): A close request emits an event that a game may handle; without a handler, the engine requests Exit, which finishes a save in progress first.
  - Accept: In a build of the test game without a close handler, Alt+F4 during a save exits after the save completes, and the save loads. With the test game's confirmation handler, Alt+F4 shows the confirmation.
  - Refs: ENG-LOOP-020
- **ENG-PLAT-034** (MUST): A second instance using the same user data directory shows a message and exits without writing any file.
  - Accept: Starting the test game while it already runs shows the already-running message in the second instance, which exits. Comparing the user data directory just before and just after the second instance runs, no file is created, deleted, or changed, other than the first instance's own log file. After killing the first instance, the next start succeeds.
- **ENG-PLAT-035** (MUST): The platform crate reports the window's size in physical pixels and the display's scale factor.
  - Accept: In borderless fullscreen on a 3840×2160 display at 150 % scaling, on Windows, X11 with `Xft.dpi` set to 144, and Wayland, the reported size is 3840×2160 and the reported scale factor is 1.5.
- **ENG-PLAT-036** (MUST): Several inputs driving one action combine as defined in this spec: buttons by any input down, axes by the largest magnitude, four keys as a normalized vector, deltas by sum.
  - Accept: In a test of the mapping, W plus a stick pushed forward to 0.5 reads 1.0 forward; W plus D reads (0.71, 0.71) ± 0.01; A plus D reads 0; releasing one of two pressed bindings of a button gives no release edge; two mice moving 10 and 5 counts along x in one tick read 15.
- **ENG-PLAT-037** (MUST): Disabling an action set while one of its inputs is held reads the action as released without a release edge; enabling a set while an input is held reads it as held without a press edge.
  - Accept: In the test game, holding E while the dialogue screen closes gives no release edge to the dialogue set and no press edge to the on-foot set's interact action on any tick, and releasing E afterward gives interact no release edge.
- **ENG-PLAT-038** (MUST): A key repeat on a key bound to an action in a set enabled by a screen reaches that action as a repeat press, for buttons and key-bound axes alike.
  - Accept: Holding the down arrow, bound to the menu navigate axis, for 2 s in the test game's main menu moves focus once on the press and once per OS repeat after that, with the navigate axis reporting a step count of 1 on each such frame and 0 between them, and holding a stick or the d-pad down moves it at the UI toolkit's repeat rate. Holding E past the OS repeat delay while it opens the dialogue screen picks no reply until E is released and pressed again.
- **ENG-PLAT-039** (MUST): No binding is a key combination.
  - Accept: The rebinding screen offers no way to bind a combination, and a default bindings file containing one fails validation with the file and line.
- **ENG-PLAT-040** (MUST): The Linux release build starts with Mesa's Vulkan drivers on the current Fedora release.
  - Accept: On a fresh install of the current Fedora release using Mesa's software Vulkan driver, the test game reaches the main menu, and `ldd` on the executable and every bundled library lists no `libstdc++`.
- **ENG-PLAT-041** (MUST): The Windows build runs on a fresh Windows install without a Visual C++ redistributable.
  - Accept: On a fresh Windows 11 install with only a GPU driver added, the test game reaches the main menu. The imports of the executable and of every shipped DLL list only DLLs that are part of Windows or ship with the game.
- **ENG-PLAT-042** (MUST): On Windows and X11, when the display used for borderless fullscreen is disconnected, the window moves to the primary display and stays in borderless fullscreen.
  - Accept: Unplugging the second display while the test game runs in borderless fullscreen on it, on Windows and X11, leaves the game in borderless fullscreen on the primary display at its resolution within 1 s, without a crash.
  - Why: Wayland is left out because there the compositor, not the engine, places the window.
- **ENG-PLAT-043** (MUST): A button action receives every press and release of its combined state since the previous tick, however many fall into one frame.
  - Accept: Through the test double, 5 wheel-down steps within one frame give the next tick 5 presses and 5 releases of an action bound to wheel down.
- **ENG-PLAT-044** (MUST): An analog input bound to a button action gives a press and a release for a tap shorter than a frame, and no edges while it stays between the release and the press threshold.
  - Accept: Through the test double, at 30 fps, a trigger pressed fully and released within 5 ms gives the next tick a press and a release. With no dead zone and a linear curve, a stick jittering between 0.42 and 0.55 for 2 s, after one press, gives no further edge until it falls below 0.4.
- **ENG-PLAT-045** (MUST): While text input is on, keys that produce text, and the editing keys, drive no action.
  - Accept: Typing "E" into a text field of the test game, with E bound to an action in an enabled set, puts E in the field, and the action receives no press. In a field on a screen that doesn't pause, with the on-foot set enabled, the arrow keys move the caret and the character doesn't move. Esc in the same field still closes the screen.
- **ENG-PLAT-046** (MUST): A failure to initialize SDL, reach a display server, or create the window is a fatal environment error.
  - Accept: Starting the test game on Linux with `WAYLAND_DISPLAY` and `DISPLAY` both unset, and with window creation made to fail by a test hook, each writes a message naming the cause to standard error, exits with a non-zero code, and writes no crash report; the window-creation case also shows it in a native message box.
  - Refs: ENG-ARCH-027
- **ENG-PLAT-047** (MUST): The OS's quit requests skip the game's close handler and request Exit.
  - Accept: With the test game's confirmation handler, SIGTERM and SIGINT in Play on Linux, and logging off Windows with the game in Play, each end the game without showing the confirmation. A SIGTERM 0.5 s into an Exit whose save write is stalled by a test hook is ignored, as a close request would be.
- **ENG-PLAT-048** (MUST): The window mode, display, size, and position are restored on the next start, where the display server allows it.
  - Accept: On Windows and X11, a 1280×720 window on the second display, quit and restarted, opens at the same mode, display, size, and position; on Wayland, the same mode and size. With the second display disconnected before the restart, the window opens on the primary display.
- **ENG-PLAT-049** (MUST): A gamepad mapping in the player's mapping file replaces the game's mapping for that device, which replaces SDL's built-in one.
  - Accept: Through the test double, a test pad's GUID mapped differently in SDL's database, the game's file, and the player's file uses the player's mapping; without the player's file, the game's. A release build of the test game, run with a test pad that only the game's shipped file maps, recognizes it as a gamepad.
- **ENG-PLAT-050** (MUST): A gamepad's rumble stops on focus loss, on its disconnect, and on entering Exit.
  - Accept: For each of the three events during a 10 s rumble, the test double records a stop call within one frame. A rumble request made while the window is unfocused records no call.
- **ENG-PLAT-051** (MUST): A user data or cache directory, or a lock file, that can't be created is a fatal environment error naming the folder.
  - Accept: Starting the test game with `--user-data` pointing into a read-only directory shows a message naming the folder, exits with a non-zero code, and writes no crash report.
  - Refs: ENG-ARCH-027
- **ENG-PLAT-052** (MUST): During mouse capture, the cursor is hidden and locked to the window, and mouse motion arrives as raw counts without OS pointer acceleration.
  - Accept: On Windows, X11, and Wayland, with OS pointer acceleration on, 1,000 counts of captured motion injected at the device level sum to a delta of 1,000 ± 1, the cursor stays hidden inside the window, and after focus is lost and regained, capture stays off until the test game requests it.
- **ENG-PLAT-053** (MUST): Startup messages use the language saved in the settings, otherwise the OS's UI language, otherwise the game's default language, with translations from the game's PO files (ENG-LOC).
  - Accept: With the test game's second language saved in the settings, the already-running message shows in that language. With the settings file unreadable and the OS's UI language set to the second language, it shows in that language too, and with neither, in the default language.
- **ENG-PLAT-054** (MUST): A player override that names an unregistered action, or that conflicts with a default binding added later, is resolved on load with a warning.
  - Accept: An override file with an override for a removed action, and one for a key that a later default bindings file binds to another action in the same set, loads with two warnings: the first override is dropped, and the second keeps the player's key while the conflicting default is unbound.
- **ENG-PLAT-055** (MUST): A second close request while the game's handler is still handling the first requests Exit regardless of the handler.
  - Accept: With the test game's confirmation handler, a second Alt+F4 while the confirmation shows exits, and two Alt+F4 presses read in one frame's events exit too.
  - Refs: ENG-LOOP-020
- **ENG-PLAT-056** (MUST): The `--user-data <path>` option sets the user data directory for one run, in every build, and the cache directory then defaults to a `cache` folder inside it.
  - Accept: A release build of the test game started with `--user-data` pointing to an empty folder writes its settings and log there and its shader cache to the folder's `cache` subfolder, with or without the test-hook option, and in portable mode too.
- **ENG-PLAT-057** (MUST): The `--frame-cap <fps>` option sets the frame cap for one run, in every build, without changing the setting.
  - Accept: A release build of the test game started with `--frame-cap 30`, and no test-hook option, runs its main menu at a mean frame time of 33.33 ms ± 0.2 ms with vsync off, and the settings file still holds the player's cap afterward. `--frame-cap 0` runs it unlimited. `--frame-cap 5`, and `--user-data` without a path, each end the start with a fatal environment error naming the option.
- **ENG-PLAT-058** (MUST): A restored window that would lie partly off-screen, or be larger than its display, is moved and shrunk to fit it.
  - Accept: On Windows and X11, settings that place a 2560×1440 window at x = 1500 on a 1920×1080 display open a window that lies entirely on that display.
- **ENG-PLAT-059** (MUST): On Linux, if the Wayland connection fails, the engine tries X11 before reporting that no display server is reachable.
  - Accept: In an X11 session with `WAYLAND_DISPLAY` set to a socket that doesn't exist, the test game reaches the main menu on X11, and the log names the failed Wayland connection.
- **ENG-PLAT-060** (MUST): Text fields can read and write the clipboard as plain UTF-8 text.
  - Accept: On Windows, Wayland, and X11, text copied from another application, including Cyrillic and Greek letters, pastes into a text field of the test game unchanged, and text copied from the field pastes into another application unchanged.
- **ENG-PLAT-061** (MUST): A binding to a generic joystick drives its action from every connected joystick of that GUID, and each hat counts as four buttons.
  - Accept: Through the test double, two joysticks of one GUID with a button bound to an action drive it from either, combined as for gamepads, and a hat's up position drives an action bound to the hat's up button.
- **ENG-PLAT-062** (MUST): A close request in Boot requests Exit at once, without calling the game's handler.
  - Accept: With the test game's confirmation handler, a close request during a Boot with a changed mod list exits within 1 s, without showing the confirmation.
- **ENG-PLAT-063** (MUST): The release builds ship the same SDL binaries that CI tests.
  - Accept: The SHA-256 of the SDL DLL in the Windows release package equals that of the DLL in the CI build that produced it and the one recorded in the repository, and the same holds for the SDL shared library in the Linux release package.
- **ENG-PLAT-064** (MUST): On a first start without saved window settings, the window opens in windowed mode at 1280×720, centered on the primary display, with the title the game registers, and a windowed window can't be resized below 640×360.
  - Accept: On Windows and X11, with no settings file, the test game opens a 1280×720 window centered on a 1920×1080 primary display, titled with the test game's registered title. Dragging its edge toward a smaller size stops at 640×360.
- **ENG-PLAT-065** (MUST): A malformed or unreadable gamepad mapping file, and a gamepad or joystick subsystem that fails to initialize, are logged and leave the game running.
  - Accept: A game mapping file with one malformed line logs an error naming the file and line, and its valid lines and SDL's database stay in use. A player mapping file made unreadable by a test hook logs one error naming the file. With the gamepad subsystem's initialization forced to fail through the test double, an error is logged and the test game reaches Play with keyboard and mouse.

## Open questions

None.

## References

None.
