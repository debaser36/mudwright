---
id: ENG-UI
title: UI
status: review
summary: The UI toolkit and the engine's screens: toolkit model, text layout, screens and focus, navigation by mouse, keyboard, and gamepad, UI scale, the settings mechanism, the engine's default screens, themes, hot reload, failures, and the UI budget.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ENG-LOOP, ENG-ASSET, ENG-DATA, ENG-SAVE, ENG-ENT, ENG-DLG, ENG-REN, ENG-AUD, ADR-0003, ADR-0026, ADR-0029]
---

# UI

## Purpose

Mudwright provides in-game menus, a settings mechanism, and screens for dialogue and inventory (ENG-GOAL, Capability goals). This spec defines the UI toolkit, which sits in layer 2 and doesn't depend on the ECS (ENG-ARCH, Crate layering), text layout, the screens crate in layer 4 that builds the engine's default screens on the toolkit, and how screens take input and focus.

## Scope

- In: the toolkit and its model, text layout (fonts, shaping, line breaking, the glyph atlas), screens and input focus, navigation by mouse, keyboard, and gamepad, UI scale, the settings mechanism and where player settings are stored, the `theme` content kind and the `font` asset kind, the engine's default screens (main menu, pause menu, settings, rebinding, save and load, dialogue with its conversation log, inventory, mod list, subtitles, notifications, and the screens of the built-in states), the `notify` effect, hot reload, failures, and the UI budget.
- Out: game-specific screens such as a HUD, a journal, or a death screen (game crates, ENG-ARCH, Crate layering); the editor's panels and debug overlays, which use egui (ADR-0029, editor spec); translation keys, fallback, placeholders, and the exchange format (localization spec); input devices, bindings, and action sets (ENG-PLAT); drawing 2D draw lists and preview views (ENG-REN); playing sounds (ENG-AUD); an on-screen keyboard; capturing save thumbnails (ENG-REN, Presentation).

## Design

### Boundaries

The engine's UI has two parts:

- The **toolkit** crate (layer 2) holds widgets, layout, text layout, input handling for widgets, and themes. It depends on core, platform, and assets, not on the ECS, so it can be built and tested without a world (ENG-ARCH, Crate layering). It produces its own draw list; a higher layer converts it into render's 2D draw list (ENG-REN, Boundaries).
- The **screens** crate (layer 4) holds the screen framework and the engine's default screens. It reads the world and issues UI commands (ENG-ARCH, Frame sequence, step 4).

The engine ships working default screens for what it owns: settings, rebinding, save and load, dialogue, inventory, and subtitles, plus simple screens for the built-in states. A game uses them as they are, restyles them through a theme, or replaces any of them with its own screen. Game-specific screens, such as a HUD, are always game code. The test game uses the defaults, so every engine screen is exercised (ENG-GOAL-001).

Screens are written in Rust. Their look comes from a **theme**, a data content entry (see Themes), so a game or mod restyles screens without code, and the look hot-reloads. Layout is code: a mod can restyle a screen but not rearrange it.

### Toolkit model

The toolkit is the engine's own, built on taffy for layout and parley for text (ADR-0029). None of their types appear in its API.

**Rebuilt every frame**: in step 4 of the frame sequence, each active screen declares its widget tree from the current world and settings, and the toolkit lays out the whole tree and produces the draw list. Nothing in a widget tree outlives the frame, so a screen can't show stale data and needs no change tracking, and a changed theme shows in the next frame.

**Widget IDs and state**: each widget has an ID derived from its screen, its parent's ID, and a key. The key defaults to the widget's position among its siblings; widgets in lists take a key from their data, such as an item's persistent ID, so their state follows the data when the list changes. The toolkit keeps a small state per ID across frames: focus, hover, scroll position, text cursor, and running transitions. State whose widget wasn't declared in a frame is dropped.

**Input against the previous layout**: step 1 runs before step 4, so the toolkit handles input against the layout of the previous frame. A click hit-tests the previous frame's widget rectangles; an action edge goes to the screen whose action set it belongs to (ENG-PLAT, Action sets). The screen code learns the result, such as a button being activated, while it declares that widget in step 4. A widget that moved since the last frame is therefore hit at its old place for one frame.

**Draw list**: the toolkit's draw list holds textured quads, colors, clip rectangles, and references to textures and preview views (ENG-REN, Cameras and views). Nine-slice images and glyphs are expanded to quads. Draw order is tree order within a screen and screen order across screens (see Screens and focus).

**Transitions**: a widget's look can change over time between states, such as fading in its focus highlight. Durations come from the theme. Transitions run on real frame time, not game time, so they run in Paused and other states without ticks.

The conversion from the toolkit's draw list to render's 2D draw list lives in the facade crate, next to the conversion of egui's output (ADR-0029, Consequences).

The widget set is panel (a box with an optional nine-slice background), label, image (a texture or a preview view), button, toggle, slider, cycle (steps through a list of values with left and right, instead of a drop-down, because it suits a gamepad), text field, scroll area, list, grid, tooltip, and input prompt (an action's binding glyph, ENG-PLAT, Devices). Lists and grids create widgets only for visible rows, so long inventories stay within the budget.

### Text

ENG-UI owns text layout: fonts, shaping, line breaking, and the glyph cache. The localization spec owns translation keys, fallback, and the exchange format. The design meets the Chinese, Japanese, and Korean check of ENG-ARCH's Kept-possible checklist.

**Fonts**: a **font** asset kind holds TrueType and OpenType fonts. Screens use only the fonts a game or mod ships, never the OS's fonts, so text looks the same on every machine. A theme names **text styles**, each with a chain of fonts, a size in UI units, a color, a line height, and an optional outline and shadow (see Themes).

**Shaping and line breaking**: parley shapes text, orders mixed-direction runs, and breaks lines (ADR-0029). Line breaking follows the Unicode line breaking algorithm, which doesn't depend on spaces between words. A word with no break opportunity that is wider than its line, such as a long name or path, breaks between characters instead of overflowing its label. When the first font of a style's chain has no glyph for a character, the next font is tried; when none has it, a placeholder box is drawn and a warning is logged once per font chain and character.

**Rasterizing**: glyphs are rasterized at their final size in physical pixels, with grayscale antialiasing, into the **glyph atlas**. An outline is a separately rasterized, widened glyph drawn below the glyph; a shadow is the glyph drawn again at an offset. A changed UI scale rasterizes the visible glyphs again at their new size.

**Glyph atlas**: atlas pages are single-channel textures, packed with a rectangle allocator. The atlas adds pages as glyphs arrive, up to a limit, and then evicts the glyphs that went longest unused. It can hold thousands of glyphs, as the Kept-possible check requires.

**Layout cache**: since screens are rebuilt every frame (see Toolkit model), shaping every label each frame would cost too much. Shaped and broken text is cached by its string, style, width, and UI scale, and an entry not used for a frame is dropped.

**Text input**: a focused text field turns on the platform's text input stream and reads composed text and the editing keys it needs (ENG-PLAT, Input devices). The field reports its caret's rectangle, so an input method editor can be added later.

**Inline markup**: text can embed an input prompt, such as the glyph of the confirm action's binding, and switch to another text style of the theme for a span. The localization spec defines placeholders for values, such as a count or a name, in translated text.

Fonts cook as they are, without subsetting. Atlas pages are 1024×1024, and the atlas holds up to 16 pages (16 MiB). parley's dictionary-based breaking for Chinese, Japanese, and Korean stays off until a game needs those languages.

### Screens and focus

A **screen** is a Rust type that declares its widget tree in step 4, reading the world and the settings, and turns player actions into UI commands (ENG-ARCH, Frame sequence). Each screen declares:

| Declaration | Meaning |
| --- | --- |
| Kind | **Modal**: takes input focus and blocks the pointer and focus of the screens below it, such as the inventory or a confirmation dialog. **Overlay**: never takes focus or the pointer, such as a HUD or the subtitles. |
| Action sets | The action sets it enables while it is open (ENG-PLAT, Action sets). |
| Pauses | Whether it pauses the game while it is open (see below). |
| Passes input | For a modal screen: whether the action sets of the screens below it and of the state stay enabled. Off by default. |

**Screen stack**: the open screens form one ordered stack. The current application state's screens (ENG-LOOP, State model) are at the bottom in the order the state declares them; screens opened later go on top. Screens are declared and drawn from the bottom up, so a screen on top draws over the ones below.

**Input focus**: the topmost modal screen holds **input focus**. It alone moves its focus and receives pointer input. Screens below it still draw. Unless it passes input, the action sets of the screens below it and of the state are disabled while it is open, so opening the inventory stops the player walking. Without a modal screen, no screen holds input focus, and only action sets reach the screens and the simulation, as ENG-PLAT orders them.

**Opening and closing**: screen code, game code, and effects request that a screen open or close. A screen is registered under a unique name, and a screen registered under a name already taken replaces the earlier one. The state's screens open and close only with its transitions, so a request to close one is ignored with a warning. Requests take effect at the end of step 4 of frame N. The screen's action sets are enabled, and those it blocks disabled, from frame N + 1 on, so a key held under it doesn't reach the screens below. It is first declared in step 4 of frame N + 1, its default focus is set at the end of that declaration, and its widgets take input from frame N + 2, since step 1 hits the previous frame's layout. The back action closes the topmost modal screen unless that screen declared, in the previous frame's step 4, that it handles back itself, as a rebinding screen does while it listens for an input; such a screen also takes no navigation, confirm, or pointer input while it listens. Back leaves a state's screen open, without a warning.

**Mouse capture**: opening a modal screen releases mouse capture and shows the OS cursor (ENG-PLAT, OS events). Closing the last modal screen requests capture again if capture was on when the first of them opened.

**Pausing**: opening a pausing screen in Play requests Paused, and closing the last pausing screen requests Play again, if the pause was theirs and the state is still Paused. Only screens opened on top of the state's screens pause. A screen opened on top of the state's screens stays open through transitions among Play, Paused, and Hold, in any order, so a teleport during a conversation keeps the dialogue screen open through the Hold; every other state transition closes it.

A game that needs different pausing, such as a dialogue screen that pauses only some of the time, opens or requests states itself.

### Navigation

Each screen has at most one **focused widget**. Only the screen that holds input focus moves it (see Screens and focus).

**Menu actions**: the engine registers the actions that every screen uses, in a menu action set (ENG-PLAT, Bindings): navigate (a 2D axis), confirm, back, previous page, and next page. Games bind them in their default bindings like any action, so menus are rebindable. Navigate receives key repeat (ENG-PLAT, From device input to action values), so holding a direction scrolls through a list.

**Spatial navigation**: a navigate input moves focus to the nearest focusable widget in that direction, in the previous frame's layout. A navigate input's direction is its dominant axis. Only widgets whose center lies past the focused widget's leading edge in that direction count, and each scores the gap from the focused widget's leading edge to its own near edge along the direction, plus twice the offset between the two centers across it; the lowest score wins, and a tie goes to the earlier widget in tree order. A screen can override this:

- **Explicit neighbor**: a widget names the widget that a direction leads to.
- **Focus group**: a container whose children are navigated among themselves first. A group can wrap at its edges, as a row of an inventory grid does, and can remember its last focused child, so leaving and re-entering a tab bar returns to the same tab.

When a screen opens, focus goes to the widget the screen names as its default, or else to its first focusable widget in tree order. If the focused widget disappears, focus moves to the nearest remaining focusable widget.

**Pointer and focus**: the last device used decides how focus shows. Moving the mouse shows the cursor, and hovering a focusable widget focuses it. Pressing a gamepad or keyboard input hides the cursor and shows the focus highlight. A screen has one focus whichever device is used, so switching devices never leaves two widgets highlighted. Clicking a widget activates it like confirm, and the scroll wheel scrolls the scroll area under the cursor.

Sticks and the d-pad have no OS repeat, so the UI toolkit repeats their navigation itself (ENG-PLAT, From device input to action values). A stick deflected past half its range, or a d-pad direction held, moves focus once, and moves it again after 0.4 s and then every 0.1 s while held, like key repeat.

The engine has no on-screen keyboard. Every engine screen that has a text field gives it a default, such as a save's name, so play with a gamepad alone never requires typing.

### Scaling

Screens are laid out in **UI units** on a reference height of 1080. The **UI scale** turns them into physical pixels:

UI scale = window height in physical pixels / 1080 × the player's UI scale setting

So a screen looks the same at 1080p, 1440p, and 2160p in borderless fullscreen, and a small window shows a small UI. The display's scale factor (ENG-PLAT, Window and display) doesn't enter the formula. The layout's width in UI units is the window's width divided by the UI scale, so a wider window gives a wider layout, and screens anchor to its edges.

Text is shaped and rasterized at its final size in physical pixels, never scaled as a bitmap, and the 2D pass draws at the output size whatever the render scale (ENG-REN-067).

The UI scale setting ranges from 75 % to 150 % in steps of 5 %, with a default of 100 %. Engine screens are tested at aspect ratios from 16:10 to 21:9 at every step of the setting.

### Settings mechanism

**Player settings** are the choices a player makes for their own machine and taste, such as volumes, graphics, the frame cap, and the language. They are not world state and are not saved in saves.

**Registry**: each engine crate and the game register their player settings at startup, as they register components. A setting has a name, a type, a default, a category, a text key for its label, and a function that applies a new value. The types are toggle, whole or decimal number in a range with a step, and choice from a list. The settings screen is built from the registry, so a setting a game registers shows up in it without screen code.

| Owner | Settings |
| --- | --- |
| Platform (ENG-PLAT) | Window mode, display, frame cap, binding overrides, sensitivity and invert per axis |
| Render (ENG-REN, Graphics settings) | Preset and its single settings, vsync |
| Audio (ENG-AUD) | Volume per bus and master, muting when the window loses focus |
| UI (this spec) | UI scale, subtitle settings (see Subtitles) |
| Localization | Language (ENG-GOAL-023), voice language (ENG-LOC, Voice clips and language packages) |

**Applying**: a changed setting applies at once, so the player sees or hears its effect while still on the settings screen. A setting registered as **risky**, one that can leave the player unable to see or use the screen, asks for confirmation after the change and reverts to its previous value after 15 s without it. Window mode, display, and UI scale are risky. The confirmation is a modal screen that only confirm or revert closes, and its 15 s run on real frame time, so they run in Paused too. Closing the settings screen, a state transition, or exit while it is open reverts the change before anything is written.

**Storage**: settings and binding overrides are stored in one file in the user data directory (ENG-PLAT, File system paths), written when the settings screen closes and at exit, with an atomic replace. On start, a setting missing from the file takes its default. A value that is invalid, or a name no setting is registered under, is dropped with a warning, and the other settings load. A number inside its range but between two steps is valid and moves to the nearest step.

The file is TOML (ADR-0008), named `settings.toml`, with binding overrides in their own table. That `bindings` table holds an `override` array, one table per overridden slot in the order they apply, with `set`, `action`, `device` (`keyboard_mouse`, `gamepad`, or `joystick`), `slot` (`primary` or `secondary`), and either `binding`, written with the fields of the `bindings` content kind (ENG-DATA, Default bindings), or `unbound = true`; and a `tuning` array with `set`, `action`, `sensitivity`, `invert_x`, and `invert_y`. Only overrides of registered actions are written back, so one dropped on load stays dropped. A setting's name is namespaced by its owner, such as `audio.volume.music`, as world-state variables are.

### Themes

A **theme** is an entry of the engine's `theme` content kind (ENG-DATA, Content kinds). It holds:

- **Text styles**: named, each with its font chain, size, color, line height, outline, and shadow (see Text).
- **Widget styles**: named styles for each widget kind, such as button `default` and button `danger`. A widget style gives a look for each state the widget can be in: normal, focused, pressed, and disabled. A look sets a background (a color or a nine-slice image), a border, padding, a text style, and the sounds played on focus and activation, which name sound events (ADR-0026).
- **Transitions**: the duration and easing of the change between two states' looks.
- **Shared values**: named colors and spacings that styles refer to, so a palette changes in one place.

A screen names the widget style of each widget it declares; a widget without one uses its kind's `default` style. Styles don't cascade or inherit from a parent widget, so a widget's look depends only on its style and its state.

The game registers which theme entry is active. A mod restyles screens by replacing that entry or by adding a style to it, as for any entry (ENG-GOAL, Mods). A theme is checked like other content: a widget kind without a `default` style, or a reference to a missing text style, font, image, or sound event, is invalid content.

The engine ships a plain built-in theme, used when the game registers none and as the fallback for an invalid theme (see Failures). Shared values are written in the theme entry only; one theme entry can't include another.

### Default screens

The engine's default screens are built from the toolkit's widgets and styled by the theme. Each one is a screen like any game screen, and a game can register its own screen in its place (see Boundaries). The text of every default screen is referenced by key (ENG-GOAL-014).

#### Main menu and pause menu

The main menu offers continue (the newest save of any playthrough), new game, load, settings, mods, and quit, and in a build with the editor also the editor (ENG-GOAL-017). The pause menu offers resume, save, load, settings, quit to the main menu, and quit the game. A game function decides whether saving is allowed at the moment, and the pause menu shows save disabled with the function's reason otherwise. When to save is each game's choice (ENG-SAVE, Scope). Quitting with unsaved progress asks for confirmation.

#### Settings

The settings screen is built from the settings registry (see Settings mechanism): one page per category, each setting shown by its type as a toggle, slider, or cycle. A category's tab shows the text key `text.settings_` followed by the category, such as `text.settings_audio`, and a cycle shows its setting's label key, a dot, and the choice's name. A risky change shows the confirmation with its countdown. The page for bindings, shown when a set is rebindable, opens the rebinding screen; its tab shows `text.settings_bindings`.

#### Rebinding

The rebinding screen lists the actions of each action set that a game marks rebindable, with a primary and a secondary binding per device type (ENG-PLAT, Default bindings and overrides). A set's heading shows the text key `text.bindings_` followed by the set's name, and an action the set's key, a dot, and the action's name, such as `text.bindings_on_foot.jump`. Choosing a binding listens for the next pressed input that fits the slot's device type and the action: a key, a mouse button or wheel step, a gamepad or joystick button, or a stick, trigger, hat, or joystick axis moved past half its range. Other inputs are ignored. A keyboard slot of an axis action listens for its key group key by key: up, down, left, and right for a 2D axis, and negative before positive for a 1D axis.

An input already bound in the same set is reported as a conflict on a screen of its own, naming both actions, and the player either swaps the two bindings or cancels; back cancels too. A swap gives the other action's slot the binding the chosen slot held. It is offered only when the input is a single input, not part of a key group, and the binding it would give fits the other action. Each action and the whole screen can be reset to the default bindings; resetting an action unbinds the bindings of other actions that conflict with its defaults.

While listening, the Escape key and a gamepad's Start button cancel, and both stay bound to back and pause in every set, so a player can never rebind themselves out of the menus. A slot that holds one of them can be focused but not chosen, and neither can be bound to another action.

#### Save and load

The save screen and the load screen list the saves of the current playthrough first and other playthroughs below, each newest first, from each file's listing (ENG-SAVE, Save files and slots): thumbnail, kind, play time, the real date, and the lines a game adds through registered functions of the listing, such as name, location, and in-game time from the game's own value, which the engine doesn't interpret. An invalid save shows its reason and can only be deleted. The save screen creates a new manual save or replaces a chosen manual save of the current playthrough after confirmation.

Loading a save starts the save check (ENG-SAVE). If the check reports mods that differ from the active ones, the load screen names them, both of two swapped mods included, and asks before it requests Loading (ENG-GOAL-022). Closing the screen without loading frees the checked save (ENG-SAVE-067).

#### Dialogue

The dialogue screen shows the current line with the speaker's name, the topic menu, and choice groups (ENG-DLG). A choice already told is drawn in a dimmer style; a choice that is shown disabled can be focused but not picked. A choice is picked by focus and confirm, by click, or by its number key. Confirm advances a line that waits, and a skip action skips the line being shown.

The engine registers a dialogue action set, which the dialogue screen enables: `choice_1` to `choice_9` for the number keys of the first nine choices or menu entries, `skip`, and `log`, which opens and closes the conversation log. Games bind them in their default bindings like the menu actions. The screen opens on top when a conversation starts and closes when it ends. Back closes the log and otherwise leaves the screen open, since only the leave choice leaves a conversation.

The screen keeps a **conversation log** of the lines and picked choices of the current conversation, which the player can open and scroll. The log is transient: it starts empty with each conversation and isn't saved, so a conversation continued after loading a save shows only the lines from then on.

Whether the dialogue screen pauses is the game's choice; ENG-DLG-017 makes the conversation run either way. Camera shots and the speakers' animation are game code.

#### Inventory

The inventory screen shows the player's carried stacks in a list sorted by name, filtered by tabs. A game defines the tabs as text keys with tag filters, and an "all" tab is always present. Each row shows icon, name, count, and an equipped mark. A details panel shows the focused item's description and a preview view of its mesh, turning (ENG-REN, Cameras and views). A container item, such as a keyring, opens as a nested list.

The actions are use, equip or unequip, drop, and, in a transfer, move. Equip puts the item in the first of its slots that is empty, else in its first slot. A use that is unavailable is shown disabled (ENG-ENT, Item use). An action refused by the transfer check or the equip check shows the check's reason (ENG-ENT-022, ENG-ENT-031). Every action is a UI command.

Opening a container or a body shows a **transfer view**: the player's list and the other carrier's list side by side, with move and move all. A game adds columns to the rows and lines to the details panel through registered functions that return text for an item, such as weight or value, since the engine has neither (ENG-ENT).

Game code starts a transfer by naming the other carrier in the world, such as when the player opens a chest; the inventory screen then opens as the transfer view, and closing it, or back from it, ends the transfer. Moving a stack moves all of it to the other list; a separate action asks for a count with a slider, and move all moves every stack the focused stack's list shows.

#### Mod list

The mod list shows the installed mods in load order: each one active or inactive, with its errors if it was disabled (ENG-DATA-033) and the conflicts it is part of (ENG-GOAL-021). The player turns mods on and off and moves them in the load order. Changes take effect at the next start, when Boot cooks the changed mods (ENG-LOOP, Built-in state lifecycles), and the screen offers to restart. It also shows what ENG-MOD requires of it: each mod's state for this run, such as skipped or broken (ENG-MOD-021), both versions next to a disabled mod's errors (ENG-MOD-007), and conflicts grouped by pair of mods with a count (ENG-MOD-035).

#### Screens of the built-in states

| State | Default screen |
| --- | --- |
| Boot | The game's logo, if it registers one, else an empty screen. While mods cook, each cooking mod's progress and a button that starts the game without them (ENG-MOD, Cooking mods). |
| Loading | A progress indicator, and the prompt of a key-press ready gate when one is waiting (ENG-LOOP, Built-in state lifecycles). |
| Hold | A fade to black with a small indicator after 1 s. |
| Exit | "Saving" while a save is being written, and the failure with a confirmation when it fails (ENG-LOOP, Built-in state lifecycles). |

#### Subtitles

The subtitle screen is an overlay that shows the subtitles of barks (ENG-DLG, Barks). The lines of a conversation are shown by the dialogue screen. Both follow these settings:

| Setting | Values | Default |
| --- | --- | --- |
| Conversation subtitles | On, off | On |
| Bark subtitles | On, off | On |
| Text size | Small, medium, large | Medium |
| Background opacity | 0 to 100 % | 50 % |
| Speaker names | On, off | On |

With conversation subtitles off, the dialogue screen still shows the speaker's name, if that setting is on, and the choices, and a line without a clip in the current voice language still shows its text, since nothing else would carry it. A bark's subtitle shows only while its speaker is within the bark subtitle distance of the camera and in front of it, meaning the direction from the camera to the speaker makes an angle below 90° with the camera's forward direction. The distance is a game setting, set at registration.

The bark subtitle distance defaults to 15 m. Text sizes are 28, 36, and 46 UI units; the text size setting overrides the size of the theme's subtitle text style. Several barks at once stack, newest at the bottom, up to 3; a fourth removes the oldest.

#### Notifications

The notification screen is an overlay that shows short messages, such as "Journal updated" or "Received: 3 arrows". Engine code, game code, and the engine's `notify(key, values)` effect post them, with a text key and optional passed values. Code passes values by name; the effect names a `text` entry and passes its values after it, in the order the entry declares them, since effect calls have no named arguments (ENG-DATA, Condition language). Every poster puts the message in a transient queue in the world, which the overlay reads, since the world layer can't call screens (ENG-ARCH, Crate layering). Messages are transient: a save drops them.

Up to 4 messages show at once, each for 4 s and then fading out over 0.5 s; further messages wait in order. At most 64 wait, more than a minute of messages; one posted while 64 wait is dropped, with a warning in the log. The notification screen is shown in every state, above the state's own screens, so a message posted in Paused shows at once.

### Hot reload

In development builds:

- A changed theme entry applies from the next frame (ENG-DATA, Hot reload). Widget state, such as focus and scroll positions, is kept, since it is keyed by widget ID, not by style.
- A changed font is swapped in place like other assets (ENG-ASSET, Asset hot reload). Its glyphs are dropped from the glyph atlas and its entries from the layout cache, and are rasterized and shaped again as they are drawn.
- Images and sound events that a theme names are reloaded by their owners (ENG-REN, ENG-AUD).
- Screen code is Rust and doesn't hot-reload.

The settings file isn't watched; changes to it made while the game runs are overwritten at the next write.

### Failures

| Failure | Response |
| --- | --- |
| The active theme entry is invalid, or the game registers none | The built-in theme is used, and the error is logged (ENG-DATA, Validation and invalid content). A mod's invalid theme disables the mod as ENG-DATA says, and the game's theme stays. |
| A font fails to load | The next font in the style's chain is used; if none is left, the built-in font. One error per font is logged. |
| A character has no glyph in any font of the chain | A placeholder box is drawn, and a warning is logged once per chain and character. |
| An image fails to load | Render draws its placeholder (ENG-REN-033). |
| The glyph atlas is full of glyphs used in the current frame | The glyphs that don't fit aren't drawn in that frame, and a warning is logged once. The atlas never grows past its limit. |
| Two widgets in one frame have the same ID | The second gets no state of its own. Development builds log an error naming the screen and the ID. |
| The settings file can't be read or parsed | All settings take their defaults, the file is kept beside the new one under another name, and a warning is logged. |

The engine compiles in one built-in font with Latin, Cyrillic, and Greek glyphs under the SIL Open Font License, used by the built-in theme and as the last fallback. A panic in screen code is handled like any panic (ENG-ARCH, Error handling and panics).

### Budget

The UI update has 1.0 ms of main-thread time per frame (ENG-ARCH, Frame budget). It covers declaring every open screen, layout, handling the input of step 1, shaping and rasterizing text, and building the toolkit's draw list and its conversion into render's 2D draw list. The 2D pass gets 0.3 ms of GPU time (ENG-REN, GPU budget).

A frame that rasterizes many new glyphs at once, after a UI scale or language change or when a screen is first opened, may exceed the budget; ordinary play stays within it.

The budget scene is the inventory's transfer view with 200 stacks on each side, over a game HUD of about 50 widgets, with 3 bark subtitles and 4 notifications showing. The glyph atlas uses at most 16 MiB of VRAM, inside render's VRAM budget.

## Requirements

- **ENG-UI-001** (MUST): Every default screen can be operated with a gamepad alone.
  - Accept: A scripted run of the test game with only gamepad input starts a new game, equips an item in the inventory, moves part of a stack in a transfer view with the count slider, picks a choice in a conversation, changes a volume and rebinds an action in the settings, disables a mod and moves another in the load order in the mod list, saves, loads that save and confirms the mod-difference prompt, and quits to the main menu, with no keyboard or mouse event.
- **ENG-UI-002** (MUST): Every default screen can be operated with a keyboard alone.
  - Accept: The ENG-UI-001 run, scripted with only keyboard input, completes with no gamepad or mouse event.
- **ENG-UI-003** (MUST): A game can register its own screen in place of any default screen, without changes to engine source.
  - Accept: The test game registers a replacement inventory screen; the inventory action opens it, and the default inventory screen is never declared.
- **ENG-UI-004** (MUST): A screen shows the world as it is after the frame's last tick.
  - Accept: With the inventory open in Play without pausing, an effect that adds an item in a tick shows the item in the list in the same frame.
- **ENG-UI-005** (MUST): A widget keyed by its data keeps its state when the list around it changes.
  - Accept: With focus on the fifth row of the inventory list, an effect that adds an item sorted above it leaves focus on the same item, now the sixth row.
- **ENG-UI-006** (MUST): In development builds, two widgets with the same ID in one frame log an error naming the screen and the ID.
  - Accept: A test screen that declares two buttons with the same key logs one error per frame naming both, and the first button keeps its focus state.
- **ENG-UI-007** (MUST): A navigate input moves focus to the nearest focusable widget in its direction, unless the screen overrides it.
  - Accept: In a test screen with a 3 × 3 grid of buttons and focus on the center, each of the four directions focuses the adjacent button. With an explicit neighbor set for right, right focuses that neighbor instead.
- **ENG-UI-008** (MUST): A focus group that wraps moves focus from its last child to its first in the direction of travel.
  - Accept: In a wrapping test row of 5 buttons, right on the fifth focuses the first, and left on the first focuses the fifth.
- **ENG-UI-009** (MUST): A screen has at most one focused widget, and exactly one whenever it has a focusable widget, shown by the cursor's hover after mouse input and by the focus highlight after gamepad or keyboard input.
  - Accept: On a test menu, moving the mouse over the second button and then pressing down on a gamepad shows the cursor hidden and the highlight on the third button in the next frame, with no other widget highlighted.
- **ENG-UI-010** (MUST): A newly opened screen focuses the widget it names as its default.
  - Accept: Opening the pause menu focuses resume, the default it names, at the end of its first declaration, so the frame it first draws shows resume focused.
- **ENG-UI-011** (MUST): Only the topmost modal screen receives pointer and navigation input.
  - Accept: With a confirmation dialog open over the inventory, a click on an inventory row outside the dialog and a navigate input change neither the inventory's focus nor the world.
- **ENG-UI-012** (MUST): A modal screen that doesn't pass input disables the action sets of the screens below it and of the state while it is open.
  - Accept: With a non-pausing test inventory open in Play, holding the forward input for 2 s moves the player 0 m. After closing it, the still-held input moves the player without a press edge.
- **ENG-UI-013** (MUST): Opening a pausing screen in Play requests Paused, and closing the last pausing screen requests Play.
  - Accept: Opening the inventory as a pausing screen enters Paused at the start of the next frame; opening and closing a second pausing screen on top keeps Paused; closing the inventory then enters Play.
- **ENG-UI-014** (MUST): A screen opened in frame N masks the input below it from frame N + 1 and takes widget input from frame N + 2.
  - Accept: A confirm edge in frame N, when a test dialog is requested, or in frame N + 1 doesn't activate the dialog's default button; a confirm edge in frame N + 2 does. A movement key held from frame N reaches no tick from frame N + 1 on.
- **ENG-UI-015** (MUST): The UI scale is the window's height in physical pixels divided by 1080, times the UI scale setting, whatever the display's scale factor.
  - Accept: A test panel 100 UI units high measures 100 px at 1920×1080, 200 px at 3840×2160, and 150 px at 1920×1080 with the setting at 150 %. On a display with a scale factor of 1.5, it measures the same as at 1.0.
- **ENG-UI-016** (MUST): Glyphs are rasterized at their final size in physical pixels.
  - Accept: A test label at 24 UI units draws glyphs from atlas entries rasterized at 24 px at a UI scale of 1 and at 48 px at a UI scale of 2.
- **ENG-UI-017** (MUST): Line breaking follows the Unicode line breaking algorithm, and doesn't depend on spaces.
  - Accept: The line breaking test file of the Unicode version the toolkit pins gives the expected break opportunities for every Latin, Cyrillic, and Greek case. A 200-character test string with no spaces in a label 300 UI units wide breaks into lines no wider than 300 UI units.
- **ENG-UI-018** (MUST): A character missing in a font is taken from the next font in the text style's chain, and a character missing in all of them draws a placeholder box with one warning.
  - Accept: A style with a Latin-only font followed by a Greek font draws a Greek test string with the second font. A character in neither draws a box, and 60 frames of it log one warning.
- **ENG-UI-019** (MUST): The glyph atlas holds at least 5,000 distinct glyphs at once.
  - Accept: A test screen showing 5,000 distinct glyphs at 24 px from a test font draws every glyph in each of 60 frames, with no glyph evicted.
- **ENG-UI-020** (MUST): The glyph atlas never exceeds its page limit, and evicts the glyphs that went longest unused.
  - Accept: Showing 20,000 distinct glyphs in sequence, 2,000 per second, keeps the atlas at or below 16 pages in every frame; the glyphs of the last second are all resident.
- **ENG-UI-021** (MUST): Text that is unchanged since the previous frame isn't shaped again.
  - Accept: On the second and later frames of an unchanged settings screen, the toolkit's shaping counter reads 0.
- **ENG-UI-022** (MUST): In development builds, a changed theme entry applies from the next frame, and focus and scroll positions are kept.
  - Accept: Saving a changed button color in the test game's theme source shows the new color within 2 s, with focus on the same button and the list at the same scroll position.
- **ENG-UI-023** (MUST): A disabled widget can be focused but not activated.
  - Accept: A disabled test button takes focus by navigation; confirm and a click on it issue no UI command and play no activation sound.
- **ENG-UI-024** (MUST): A theme without a `default` style for a widget kind, or with a reference to a missing text style, font, image, or sound event, is invalid content.
  - Accept: Five test themes, each with one of these faults, fail the cook with an error naming the theme entry and the missing style or reference.
- **ENG-UI-025** (MUST): When the active theme is invalid, or the game registers none, screens use the built-in theme.
  - Accept: The test game started from sources with an invalid theme reaches the main menu, drawn in the built-in theme, and logs the theme's error.
- **ENG-UI-026** (MUST): A changed setting applies before the settings screen closes.
  - Accept: Lowering the music volume by 50 % on the settings screen lowers the music bus by 6 ± 0.5 dB within 100 ms, with the screen still open.
- **ENG-UI-027** (MUST): A risky setting reverts to its previous value 15 s after the change unless the player confirms it.
  - Accept: Changing the window mode and giving no input restores the previous mode 15 ± 0.1 s later; confirming within 15 s keeps the new mode. Quitting the game 5 s after changing it leaves the previous mode in `settings.toml`.
- **ENG-UI-028** (MUST): Player settings persist across restarts and are not part of saves.
  - Accept: Changing 3 settings, quitting, and restarting shows the 3 new values. Loading a save made before the changes keeps them.
- **ENG-UI-029** (MUST): An invalid value or an unknown name in the settings file is dropped with a warning, and every other setting loads.
  - Accept: A test settings file with one out-of-range volume, one unknown name, and 3 valid settings loads the 3 valid ones and the volume's default, and logs 2 warnings.
- **ENG-UI-030** (MUST): The settings file is written with an atomic replace.
  - Accept: With a test hook that ends the process during the write, the next start reads the settings as they were before the write.
- **ENG-UI-031** (MUST): A setting registered by a game shows on the settings screen without screen code.
  - Accept: The test game registers a toggle in a gameplay category; the settings screen shows it on that page, and changing it calls its apply function once.
- **ENG-UI-032** (MUST): The rebinding screen reports a binding that conflicts with another in the same action set before it is applied.
  - Accept: Binding jump to the key bound to crouch in the same set shows a conflict naming crouch, and cancelling leaves both bindings unchanged; swapping exchanges them.
- **ENG-UI-033** (MUST): The Escape key and a gamepad's Start button stay bound to back in every menu set.
  - Accept: The rebinding screen offers no way to unbind them or bind them to another action, and after resetting no binding, both still close the topmost modal screen.
- **ENG-UI-034** (MUST): The load screen shows an invalid save with its reason and offers only deleting it.
  - Accept: The ENG-SAVE-063 test files each show in the list with their reason; confirm on one offers delete and never starts the save check.
- **ENG-UI-035** (MUST): The dialogue screen picks a choice by its number key.
  - Accept: In a test group of 3 choices, pressing 2 issues the UI command for the second choice.
- **ENG-UI-036** (MUST): The conversation log shows the lines and picked choices of the current conversation only.
  - Accept: After a test conversation of 4 lines and 1 choice, the log lists those 5 in order. A second conversation's log starts empty.
- **ENG-UI-037** (MUST): An inventory tab shows exactly the carried stacks that have one of its tags.
  - Accept: With a weapons tab filtering on `weapon`, a test carrier with 3 weapons and 4 other items shows 3 rows in the tab and 7 in the all tab.
- **ENG-UI-038** (MUST): An inventory action refused by the transfer or equip check shows the check's reason.
  - Accept: With a test transfer check that refuses with a reason text, dropping an item shows that text and changes no world state.
- **ENG-UI-039** (MUST): A game adds columns and detail lines to the inventory through registered functions.
  - Accept: The test game registers a weight column; each row shows the value its function returns for that item.
- **ENG-UI-040** (MUST): Mod list changes take effect at the next start.
  - Accept: Turning off an active test mod and moving another up in the mod list changes nothing in the running game; after a restart, the first mod's content is gone and the order is the new one.
- **ENG-UI-041** (MUST): A bark's subtitle shows only while its speaker is within the bark subtitle distance of the camera and in front of it.
  - Accept: With a distance of 15 m, a test bark 10 m in front of the camera shows its subtitle; one 20 m in front and one 10 m behind don't. A fourth bark at once removes the oldest of the three shown.
- **ENG-UI-042** (MUST): The `notify` effect shows its message in the notification overlay.
  - Accept: A test effect list with 6 `notify` effects shows 4 messages at once, and the other 2 after the first ones fade, in order.
- **ENG-UI-043** (MUST): The UI update stays within 1.0 ms per frame in the budget scene.
  - Accept: On the reference machine, 60 s of navigating the budget scene with a gamepad, after its first frame, gives a 99th-percentile UI update time of at most 1.0 ms on the per-phase timers.
- **ENG-UI-044** (MUST): A screen opened on top of the state's screens stays open through transitions among Play, Paused, and Hold.
  - Accept: A test conversation whose effect teleports the player 2 km into an unloaded area keeps the dialogue screen open through the Hold, and the conversation continues after it; quitting to the main menu closes it.
- **ENG-UI-045** (MUST): Spatial navigation moves focus to the candidate ahead with the lowest score: the gap along the direction plus twice the center offset across it.
  - Accept: On a test screen with the focused button at the left, one candidate 100 units right and 60 units up and another 160 units right in line, pressing right focuses the second (score 160) over the first (score 220). A diagonal stick input mostly to the right acts as right.
- **ENG-UI-046** (MUST): Opening a modal screen releases mouse capture, and closing the last one restores it if it was on.
  - Accept: Opening the inventory during mouse-look shows a free OS cursor, and mouse-look deltas read 0; closing it captures the mouse again.

## Open questions

None.

## References

- [Unicode Standard Annex #14: Unicode Line Breaking Algorithm](https://www.unicode.org/reports/tr14/)
- [Game Accessibility Guidelines](https://gameaccessibilityguidelines.com/): subtitle size, background, and speaker names.
- [Unreal Engine CommonUI](https://dev.epicgames.com/documentation/en-us/unreal-engine/common-ui-plugin-for-advanced-user-interfaces-in-unreal-engine): input routing among stacked screens and gamepad focus.
