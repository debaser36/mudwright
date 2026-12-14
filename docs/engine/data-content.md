---
id: ENG-DATA
title: Data content
status: review
summary: The data content framework: the text format, files and entries, content kinds and their registration, references, validation and the fate of invalid content, cooked form, hot reload, the condition language, and world-state variables.
depends: [ENG-GOAL, ENG-ARCH, ENG-CORE, ENG-PLAT, ENG-LOOP, ENG-ASSET, ADR-0003, ADR-0006, ADR-0008, ADR-0013, ADR-0031]
---

# Data content

## Purpose

Data content holds what a game is made of besides code and media: dialogue, quests, characters, items, and places. This spec defines the framework every content kind shares: how content is written, identified, checked, cooked, and reloaded, and how logic inside it reads and changes world state. It is the source-format and logic counterpart to ENG-ASSET.

## Scope

- In: the text format, files and entries, content kinds and their registration, references between entries and to assets, validation and the fate of invalid content, the cooked form of entries, hot reload of data content and what happens to running state, the condition language, how content names effects, world-state variables (declaration, types, namespaces), and the default-bindings content kind.
- Out: the fields of each content kind (the specs that own the kind, such as ENG-WORLD or ENG-DLG), except default bindings; storing variables and the state of unloaded areas in saves (ENG-SAVE); mod conflicts and the patch rules (ENG-MOD, ADR-0031); localization keys, fallback, and the exchange format (ENG-LOC); asset kinds and packages (ENG-ASSET).

## Design

### Source formats

Data content is written in two source formats (ADR-0008):

- The **general format** is TOML, used by every content kind except dialogue.
- The **dialogue syntax** is a screenplay-like format for dialogue entries. ENG-DLG defines it.

Both end in the same place: each file yields entries with content locations (ENG-CORE), which pass through the same validation, cooking, and hot reload. Conditions and effects are written the same way in both and go through one parser, so an author learns the condition language once. Nothing after parsing depends on the source format.

In TOML, an entry is a table in an array named after its content kind, and its `id` key holds the entry ID:

```toml
[[item]]
id = "iron_sword"
components = { game_weapon = { damage = 12 } }

[[item]]
id = "steel_sword"
components = { game_weapon = { damage = 18 } }
```

Every kind's TOML has four reserved keys that no schema can redefine: `id`, `replace` and `patch` (see Files and entries; ADR-0031), and `vars` (see World-state variables).

The file extension selects the source format: `.toml` for the general format, with the dialogue syntax's extension set by ENG-DLG. Sources are TOML 1.1, whose multi-line inline tables ADR-0008 relies on. Cook and load read TOML through a tree API with a byte range per value, not through serde, so positions survive every value type (ADR-0008).

### Files and entries

A content file holds one or more entries. Small entries, such as 30 swords, can share a file, and a long quest can have one to itself. An entry is still the unit that mods replace: a replacement provides the whole entry. A mod can instead patch an entry, listing only the fields it changes (ADR-0031); ENG-MOD defines patches and their conflicts.

Each entry declares its **entry ID**, which is unique within its content kind and content root. Content refers to an entry by this ID, never by file. So the engine gives a file's name and directory no meaning for entries, and moving an entry to another file changes nothing: not its references, nor the persistent IDs derived from a place entry (ENG-ARCH, Entity identity), nor a mod's replacement of it. A mod needs no copy of the game's file layout. The cost is that the author writes every ID, and the cooker must check them across all files.

Two entries of one kind with the same ID in one content root are invalid content.

An import rules file uses the same text format but holds no entries, so content ignores it (ENG-ASSET, Import settings).

A mod replaces an earlier entry by declaring the same content kind and entry ID, plus the **replace marker**, `replace = true` (ENG-GOAL-011). The cooker compares both against the content before the mod in load order:

| The earlier content | Marker present | Marker absent |
| --- | --- | --- |
| Has this entry | The entry is replaced. If another mod replaces it too, that is a conflict (ENG-GOAL-021). | Invalid content: an accidental clash. |
| Lacks this entry | Invalid content: nothing to replace, usually a mistyped ID. | The entry is added. |

A patch, an entry with `patch = true`, follows the replace marker's row: it needs an earlier entry to merge into, and one for an entry the earlier content lacks is invalid content (ADR-0031).

So neither an accidental clash nor a mistyped ID changes the game silently. The cost is one line per replaced entry, and a mod fails with an error if the game later adds or removes an ID it depends on. Two mods that each add an entry with the same ID are a clash, not a conflict: the later mod is invalid content, not the winner under ENG-GOAL-021, because neither meant to change the other's entry.

An entry ID or sub-entry ID starts with a lower-case ASCII letter, continues with lower-case ASCII letters, digits, and `_`, and is not a keyword of the condition language. IDs appear bare in conditions, so unlike logical paths they can't contain `-`, which would read as subtraction.

Every entry states its content kind, so one file can mix kinds.

### Content kinds

A **content kind** is registered at startup by the engine or the game, like an asset kind (ENG-ASSET, Asset kinds). This spec defines what every kind has in common; the spec that owns a kind defines its fields. Each kind registers:

- Its name, which is also its TOML array name.
- Its **schema**: each field's name, type from the closed set below, and whether it is required.
- Which of its lists hold sub-entries (see below).
- A **check function** for rules the schema can't express, such as a quest step that names a step that doesn't exist.
- A **reload function**, which applies a new definition to running state (see Hot reload).

The kind registry is complete after startup and never changes afterward (ENG-ARCH, Threading).

A **sub-entry** is an identified part of an entry that running state can point at, such as a quest step or a dialogue node. Its ID is its `id` key, reserved in sub-entries as in entries, and is unique within the entry, and a duplicate is invalid content. Other content refers to it by the entry ID, a `#`, and the sub-entry ID, as with sub-assets: `missing_smith#ask_around`. An owning spec defines any order among its sub-entries by ID, not by position in the file, so inserting a step never changes what a reference means.

Schema field types form a closed set, which the editor's generic inspector (ENG-EDIT) and the patch merge (ADR-0031) rely on:

| Type | TOML form | Checked in stage |
| --- | --- | --- |
| Boolean, integer, float | TOML boolean, integer, float | Schema |
| Text | String, not player-visible, such as a debug name | Schema |
| Player-visible text | String in the default language | Schema |
| Entry reference of a kind | String holding an entry ID | References |
| Sub-entry reference of a kind | String `<entry ID>#<sub-entry ID>` | References |
| Asset path | String holding a logical path | References, against ENG-ASSET's packages |
| Condition | String in the condition language | Logic |
| Effect list | Array of strings, one effect each | Logic |
| List | Array of one element type; a list of sub-entries is an array of tables | Schema |
| Table | Inline or standard table with its own fields | Schema |
| Map | Table whose keys are names the kind's check function validates, such as `actions` in `bindings` | Schema and Kind |
| Component table | Table of components by registered name, each value in its component's form, such as `components` in a defining entry (ENG-ARCH-015). A form may hold conditions and effect lists, which may use names its component binds, such as a trigger's entering entity | Schema, Logic, and Kind |

A kind can mark fields that the cooker leaves out of cooked content, such as a character's notes, which only the editor reads (ENG-ENT, Entity definitions).

Player-visible text holds the default language inline, and its key derives from the kind, entry ID, sub-entry ID, and field (ENG-GOAL, Other capabilities); ENG-LOC defines the rest.

### Default bindings

The `bindings` content kind holds a game's default bindings (ENG-PLAT, Default bindings and overrides). This spec defines its fields because ENG-PLAT comes earlier in the spec order and can't build on this spec. The platform crate defines the binding types and the mapping to actions; the content crate parses entries into those types and checks them.

Each entry binds the actions of one action set, and its entry ID is the set's registered name. Under `actions`, each action of the set lists its bindings per device type in the fields `keyboard_mouse`, `gamepad`, and `joystick`, at most two each: the first is the primary binding, the second the secondary.

```toml
[[bindings]]
id = "on_foot"

[bindings.actions.jump]
keyboard_mouse = [{ key = "Space", match = "position" }]
gamepad = [{ button = "south" }]

[bindings.actions.move]
keyboard_mouse = [{ keys = { up = "W", down = "S", left = "A", right = "D" }, match = "position" }]
gamepad = [{ stick = "left", dead_zone = 0.15, curve = "linear" }]

[bindings.actions.inventory]
keyboard_mouse = [{ key = "I", match = "label", position = "I" }]
```

A binding names one source:

| Source | Fields |
| --- | --- |
| A key | `key`, `match` (`position` or `label`), and for `label` a fallback `position` |
| A key group | `keys`, with `negative` and `positive` for a 1D axis, or `up`, `down`, `left`, and `right` for a 2D axis, and `match` as for a key |
| Mouse | `mouse_button` (`left`, `right`, `middle`, `x1`, `x2`); `wheel`: `up` or `down` as a button, or `x` or `y` as an axis; or `mouse_motion = true` |
| Gamepad | `button` (SDL's standard layout names, such as `south` or `left_shoulder`); `trigger` (`left` or `right`); `stick` (`left` or `right`), with an optional `direction` (`up`, `down`, `left`, or `right`) that binds one direction of the stick to a button action; `dpad = true`, the d-pad's four directions as a 2D axis; or `axis` (`left_x`, `left_y`, `right_x`, `right_y`) |
| Joystick | `guid`, and one of `axis` or `button`, each an index from 0, or `hat`, an index from 0, with `direction` (`up`, `down`, `left`, or `right`) |

Analog sources add the tuning fields `dead_zone`, `press`, and `release`, floats from 0 to 1, and `curve` (`linear` or `squared`); `press` and `release` only when bound to a button action. Missing tuning fields take ENG-PLAT's defaults. A `position` names a key by SDL's scancode name, such as `W` or `Left Shift`, and a `label` key by SDL's key name; both are only names in the content, which the platform crate maps, so no SDL type leaves it.

The check function reports invalid content, naming the file, line, entry, and action, when an entry ID names no registered action set, an action isn't in that set, a source doesn't fit the action's value type (such as a key group on a button action), a device type has more than two bindings, one input is bound twice within the set or in both slots of one action (ENG-PLAT-021), or a source is a key combination (ENG-PLAT-039).

Mods replace or patch `bindings` entries like any other kind (ENG-MOD; ADR-0031): a patch to `actions.jump.gamepad` replaces that one list. Player overrides apply on top of the active content (ENG-PLAT-054).

On hot reload, the reload function hands the new bindings to the platform crate, which applies them at the next step 1. An input that is no longer bound reads as released, without a release edge, as when its set is disabled (ENG-PLAT, Action sets).

### References

Content refers to an entry by its entry ID and to an asset by its logical path (ADR-0006). A reference carries no kind prefix: the field's schema type, or the parameter type of a query function or effect, says which kind it means. So `has_item(letter)` looks `letter` up among items.

Inside conditions and effects, an asset's logical path can contain `/` and `-`, so it is a quoted literal, `"sfx/door-1"`, allowed only where a parameter expects an asset.

The cooker resolves references against all active content in load order, so a mod can refer to the game's entries and to those of earlier mods.

### Validation and invalid content

Validation runs the same stages wherever content is parsed:

1. **Parse**: TOML or dialogue syntax. A syntax error makes the whole file unusable, since nothing after it can be trusted.
2. **Schema**: every field exists, has the right type, and no required field is missing.
3. **Index**: all active entries are collected with their variables, which gives later stages the names and types of everything. Duplicate IDs, replace markers, and patch markers are checked here, and each patch is merged into the entry before it in load order (ADR-0031), so the later stages check the merged entry.
4. **Logic**: conditions and effects compile, and their names and types check against the index and the registries (ENG-ARCH-009).
5. **Kind**: the kind's check function.
6. **References**: references between entries, and cycles among named conditions.

Stages 1 and 2 work on one file at a time. The others see all active content, so an entry is always checked against the current declarations of everything it uses.

Validation reports every error it can in one run. A syntax error hides the rest of its own file and nothing else. An entry with an error in one stage is still checked in the others where possible. An entry that fails only because it refers to an invalid entry gets one error naming that cause, not a chain of unrelated ones.

Each error carries a content location (ENG-CORE). A column is 1-based and counts Unicode scalar values. CRLF and LF each end a line, and a byte order mark is skipped. An error inside a condition points at the position in the source file, not within the condition string. Literal strings map directly. In a string with escapes, the parser's offsets go through a table built by rescanning the string's source text, and an escape maps to where it starts.

What happens to invalid content depends on where it is found:

| Where | Result |
| --- | --- |
| Cook mode | The cook fails after reporting all errors, and writes no package (ENG-GOAL-010). |
| Mod cook | The whole mod is disabled. The mod list names it and its errors, and the game runs without it. What remains is always consistent, so a mod is never half applied. A later mod that refers to its entries then fails the reference check and is disabled too, with an error naming the cause. |
| Development build, game content | The invalid entry is dropped and reported, so work can continue. A file with a syntax error drops all its entries. An entry that refers to a dropped entry is dropped too, and its error names the original cause. |
| Development build, mod content | The same rule as a mod cook. |
| Hot reload | The previous version stays active (see Hot reload). |

An entry dropped in this way is simply absent. The game runs without it, and this is not a load failure (ENG-LOOP, Hold) unless the surroundings the player needs depend on it, for example when a place entry itself was dropped.

An unknown field and an unknown content kind are errors, not warnings, because a misspelled optional field would otherwise silently do nothing.

### Cooked form

An entry cooks to binary bytes with its conditions and effects compiled (ENG-ARCH, Logic in content), stored in packages as ENG-ASSET defines (ENG-ASSET, Packages). Nothing at run time depends on the source format, so release builds contain the parsers only because the mod cooker needs them.

A use of a named condition stays a reference in cooked form, so a mod that replaces one affects the game's unchanged entries that use it.

Release builds have no game sources, so the mod cooker decodes the game's cooked entries and runs stages 3 to 6 over them together with the mods' entries, which lets it notice a mod that breaks one. An error in a game entry found this way gives the entry's key path, since there is no source line.

A cooked entry's field values also decode back into a field tree by its kind's schema, so the mod cooker can merge a patch into a shipped entry in a release build (ADR-0031). Compiled conditions and effects keep their source text for this, since a patch replaces them whole.

Data content has no cook cache. Stages 2 to 6 depend on other entries and on signatures in game code, so a per-file cache could go stale silently. A development build parses and checks all data content at startup, on workers, and re-checks everything on each reload. Assumption: parsing and checking the test game's data content takes under 500 ms on the reference machine, so a full re-check fits the hot-reload budget; ENG-GOAL-008's measurements confirm it, and a game that misses it needs a cache keyed on all of those inputs. A cooked mod is reused while the mod list, the mod sources, and the game build are unchanged, so a game update cooks mods again.

An entry's package key is the hash of its kind and entry ID, computed like an asset ID (ADR-0006), so a mod's replacement is a table-of-contents override and the cooker's collision check covers entries too. A kind's cook version is bumped by hand, as for asset kinds. Each kind declares whether its entries all load at Boot, such as items and quests, or load on demand, such as place entries.

### Hot reload

Development builds reload changed data content while running (ENG-GOAL-008), through the file watcher shared with assets (ENG-ASSET, Asset hot reload):

1. The watcher reports changed files. Changes are collected into a **reload batch**, which closes 100 ms after its last change, or 500 ms after its first change if changes keep arriving, such as from a formatter or a branch checkout. Both times count toward the 2 s budget.
2. A job parses the batch, together with any files that failed in an earlier batch, and validates the result against all active content.
3. Step 2 of the frame sequence applies the batch's result as one unit, never split across frames: it replaces the changed entries and calls each kind's reload function, so content never sees half a batch.

A development tool may hand changed files to hot reload as a batch of their own, without the quiet period; the watcher's later event for a file whose content equals what was just applied is then ignored.

Batches and retries make a move between files one change: an entry written to a new file and removed from the old one in the same batch counts as moved, with no absence and no duplicate. Saving the two files seconds apart is two batches. The entry is then removed by the first and returns with the second, so its running state ends, which is accepted because it only happens in development builds. Pasting first and removing second avoids this: the paste fails as a duplicate, and the retry succeeds once the original is gone.

Validation decides per entry: an invalid entry keeps its previous version and reports the error, and valid entries in the same file apply (ENG-GOAL-027). A syntax error keeps the previous version of every entry in the file.

An entry removed from its file is removed from the game, unless other active content still refers to it. That counts as an invalid edit: the entry stays active, and the error names what refers to it, until a later batch resolves that. Run time therefore never meets a dangling reference, at the cost that the game briefly disagrees with the file.

**Running state** follows one rule. A new definition takes effect at once, and running state refers to entries and sub-entries by ID, never by index, so it finds its place again:

- If the entry and sub-entry it points at still exist, it continues from there, under the new definition.
- If either is gone, that running state ends, and a warning names it. The spec that owns the kind defines what ending means, for example a quest returning to not started.

Edits are therefore visible at once, and only the running state an edit actually removed is lost. The cost is that kinds need sub-entries, and an author may have to restart a quest after removing its current step. Restoring a play-test snapshot resolves it against current content by this same rule (ENG-ARCH, Edit mode). ENG-SAVE applies the same rule when a save refers to content that is no longer there, such as an entry of a disabled mod.

Hot reload is excluded from reproducibility (ENG-ARCH-002) and lies outside the frame budgets (ENG-ARCH, Frame budget).

### Condition language

A condition is an expression that yields a boolean. It reads like prose:

```text
has_item(letter) and quest_at(missing_smith#ask_around) and not asked
```

The grammar, loosest binding first:

```text
effect     = call | name "=" expr
expr       = and { "or" and }
and        = not { "and" not }
not        = "not" not | compare
compare    = sum [ ( "==" | "!=" | "<" | "<=" | ">" | ">=" ) sum ]
sum        = unary { ( "+" | "-" ) unary }
unary      = "-" unary | atom
atom       = literal | name | call | quantifier | "(" expr ")"
literal    = "true" | "false" | integer | float | asset_path
name       = ident { "." ident } [ "#" ident ]
call       = ident "(" [ expr { "," expr } ] ")"
quantifier = ( "any" | "all" | "count" ) "(" ident "in" call ":" expr ")"
```

The keywords are `and`, `or`, `not`, `any`, `all`, `count`, `in`, `true`, and `false`. Comparisons don't chain: `a < b < c` is a syntax error. An `ident` follows the entry-ID rule (see Files and entries), and so do variable names. An `integer` is decimal digits, and one outside the 64-bit signed range is invalid content. A `float` is digits, a point, and digits, with no exponent. An `asset_path` is a quoted logical path (see References). There is no multiplication, division, or modulo: offsets such as `hour() >= start + 2` read naturally, and anything more goes through a query function, which keeps the language from growing (ADR-0003).

Value types are boolean, 64-bit integer, float, reference to an entry of a given kind, reference to a sub-entry of a given kind, entity (ADR-0013), and collection of these. There is no string type. A sub-entry reference can be a call argument and an operand of `==` and `!=`, but no variable holds one.

| Operator | Operands | Result |
| --- | --- | --- |
| `and`, `or`, `not` | Booleans | Boolean |
| `==`, `!=` | Two values of one non-collection type | Boolean |
| `<`, `<=`, `>`, `>=` | Two numbers of one type | Boolean |
| `+`, `-` | Two numbers of one type | That type |
| `any`, `all` | A collection and a boolean body | Boolean |
| `count` | A collection and a boolean body | Integer |

An integer literal converts to float where a float parameter is expected, and where the other operand of `+`, `-`, or a comparison is a float, so `1 + 2.5` and `2 > 1.5` are floats. No other conversion exists, so a float variable and an integer variable can't be compared.

**Numbers can't fail.** Integer overflow saturates, a float result that isn't finite clamps to the largest finite value of its sign, and TOML's `inf` and `nan` are rejected in content, because content must never be able to cause a panic or produce an undefined result (ENG-GOAL-032).

**Calls** name registered query functions only (ADR-0003).

**Names** resolve by where they stand:

- In a call argument for a reference parameter, a bare name is an entry of that kind, with an optional `#` sub-entry, or a name that holds such a reference.
- In a call argument for an entity parameter, a bare name is a unique entry, a placed entity as `<place entry>#<name>`, or a name that holds an entity (ADR-0013).
- Elsewhere, a bare name is a quantifier's bound name, a name the entry's kind binds for its logic (ADR-0013), a variable of the current entry, or a named condition.
- A name with dots is a variable's full name (see World-state variables).

A bare name that could mean two things is invalid content, so nothing shadows anything and an author renames rather than memorizes an order. The check runs again whenever the content before a mod changes, so a game update that adds a named condition with the name of a mod's variable disables that mod with an error naming both. An unknown name is reported with its position.

**Quantifiers** run over a finite collection that a query function returns, for example `any(n in nearby_npcs(): is_hostile(n))`. The bound name has the collection's element type and exists only in the body. A quantifier contains no other quantifier, in its body or in the arguments of its collection call, also not through a named condition, so a quantifier costs one scan of its collection, which keeps conditions affordable within the content logic budget (ENG-ARCH, Frame budget). A check across two collections is a query function.

Entry names have no quotes, so conditions need no escaping inside TOML strings.

A **named condition** is an entry of the engine's condition kind, `condition`, which holds its condition in the required field `when`, and is used by its ID wherever a condition is expected. A cycle among named conditions is invalid content, which keeps termination true by construction (ADR-0003).

An expression nests at most 32 levels deep, counting parentheses, `not`, and unary minus. It holds at most 1,024 tokens, so no chain of `and`, `or`, `+`, or `-` builds a tree deep enough to exhaust the stack of a pass over it. `and` and `or` evaluate from left to right and stop early. A query function that returns a float that isn't finite has it clamped at the call, like a float result, and one error names the function, once per process run.

### Effects in content

Effects are written as calls, in the same syntax and through the same parser as conditions, so they read the same in TOML and in the dialogue syntax:

```toml
effects = ['give_item(letter)', 'asked = true', 'tries = tries + 1']
```

A call names a registered effect type (ADR-0003), and its parameter types resolve bare names as in conditions. An assignment is the engine's effect for setting a variable, and its right side is an expression of the condition language. The effects of a list are queued in order (ENG-ARCH, Logic in content).

Effects are strings to TOML, so text editors don't highlight them, and the editor parses them to show a form.

An effect list has no branching. Whether a list runs is decided by a `when` condition on the part of the entry that holds it, which keeps effects a flat list.

### World-state variables

Every world-state variable is declared, with a type and a default value, so every use can be checked at cook time. An entry declares its own variables in its `vars` table, which live under its namespace (ADR-0003). A default's TOML type gives the variable's type, and a reference names its kind:

```toml
[[quest]]
id = "missing_smith"
vars = { asked = false, tries = 0, carried = { ref = "item", default = "letter" } }
```

Inside the entry, a variable is used by its short name, `asked`. Anywhere else, it has a full name, `quest.missing_smith.asked`; the kind is part of the name because entry IDs are unique only within a kind.

All content can read and change every variable. Consequences across quests and dialogue therefore need no extra steps, and there is one rule to learn. Nothing stops unrelated content or a mod from changing a variable, so finding out who set one relies on tools: searching content, and a development log of effects.

Variables that belong to no single entry are declared in an entry of the engine's `vars` kind, which has no fields besides its `vars` table, so they follow the same rule: `vars.world.flood_year`. Game code declares variables in the same namespace.

When hot reload removes a variable that nothing uses, its value is dropped, with a warning. A new variable starts at its default. A variable whose type changed resets to its default, with a warning. A removal or type change that breaks a use is an invalid edit, as for an entry that is still referred to (see Hot reload).

A variable has any value type except collection, entity (ADR-0013), and sub-entry reference, so a reference variable always holds a valid entry; there is no null. A variable's default is content that refers to its entry, so removing that entry is an invalid edit; a variable's current value isn't, so when hot reload removes the entry a reference variable holds, the variable resets to its default, with one warning naming the variable and the entry. Per-entity state belongs to ENG-ENT, not to variables.

## Requirements

- **ENG-DATA-001** (MUST): One content file can hold several entries, in both source formats.
  - Accept: A test file with 3 item entries and a test dialogue file with 2 dialogue entries each cook and load, and every entry can be read by its ID.
- **ENG-DATA-002** (MUST): The cooker reports two entries of one content kind with the same entry ID in one content root as invalid content.
  - Accept: Two test item entries with one ID, in different files, fail the cook with an error naming both locations.
- **ENG-DATA-003** (MUST): Moving an entry to another file changes neither its identity nor anything derived from it.
  - Accept: Moving a test place entry to another file leaves the persistent ID of every entity placed in it unchanged, and a save made before the move loads with all references resolved. Running state across a hot reload is covered by ENG-DATA-030.
- **ENG-DATA-004** (MUST): The cooker reports an unknown field as invalid content.
  - Accept: A test entry with a misspelled field fails the cook with an error naming the file, line and column, and entry.
- **ENG-DATA-005** (MUST): The cooker reports an unknown content kind as invalid content.
  - Accept: A test file with an array named after no registered kind fails the cook with an error naming the file and position.
- **ENG-DATA-006** (MUST): One cook reports the errors of every entry and file. A syntax error hides only the rest of its own file.
  - Accept: A test content root with 3 invalid entries in different files, plus a file with a syntax error, reports 4 errors in one cook. An entry that refers to one of the invalid entries gets one error naming that cause.
- **ENG-DATA-007** (MUST): An error inside a condition gives the line and column of the fault in the source file, with columns counted in Unicode scalar values from 1.
  - Accept: A test condition with an unknown name reports that name's position in a literal string, a multi-line string, a basic string with an escape before the name, a file with CRLF line ends, a line with non-ASCII text before the name, and the dialogue syntax.
  - Refs: ADR-0008
- **ENG-DATA-008** (MUST): A cook with invalid content fails and writes no package.
  - Accept: Cook mode on a test content root with one invalid entry exits with a non-zero code, and no package file is created or changed.
- **ENG-DATA-009** (MUST): A mod with invalid content is disabled as a whole, and the game runs without it.
  - Accept: With a test mod of 10 valid entries and 1 invalid entry, none of its 11 entries is active, and the game reaches Play.
- **ENG-DATA-010** (MUST): A mod that refers to an entry of a disabled mod is disabled too, and its error names the cause.
  - Accept: With test mod B referring to an entry of test mod A, and A invalid, both are disabled, and B's error names A.
- **ENG-DATA-011** (MUST): In a development build, invalid game content is dropped by entry, and everything else stays available.
  - Accept: A development build started with one invalid entry among 100 reaches Play with the other 99, and one error names the entry.
- **ENG-DATA-012** (MUST): In a development build, an entry that refers to a dropped entry is dropped too, and its error names the original cause.
  - Accept: With a test quest referring to an invalid item, both are dropped, and the quest's error names the item.
- **ENG-DATA-013** (MUST): After a hot reload, running state whose entry and sub-entry still exist continues under the new definition.
  - Accept: With a test quest at step `ask_around`, editing that step's text, inserting a step before it, and removing the step after it keeps the quest at `ask_around`, and the new text shows.
- **ENG-DATA-014** (MUST): After a hot reload, running state whose entry or sub-entry is gone ends, and a warning names it.
  - Accept: With a test quest at step `ask_around`, removing that step ends the quest's running state as its kind defines, logs one warning naming the quest and step, and the game keeps running.
- **ENG-DATA-015** (MUST): On hot reload, an invalid entry keeps its previous version while valid entries in the same file apply.
  - Accept: Editing 2 entries of a test file, one validly and one invalidly, applies the first, keeps the second, and reports one error.
- **ENG-DATA-016** (MUST): Restoring a play-test snapshot resolves running state against current content as hot reload does.
  - Accept: Starting a play test with a test quest at step `ask_around`, removing that step during the play test, then stopping it ends that quest's running state with a warning, and the game keeps running.
- **ENG-DATA-017** (MUST): The cooker reports a cycle among named conditions as invalid content.
  - Accept: Two test named conditions that use each other fail the cook with an error naming both.
- **ENG-DATA-018** (MUST): The cooker reports a use of an undeclared variable, or one of the wrong type, as invalid content.
  - Accept: A test condition reading an undeclared variable, and one comparing a boolean variable with an integer, each fail the cook with an error giving the position.
- **ENG-DATA-019** (MUST): Any content can read and change any declared variable by its full name.
  - Accept: A test dialogue reads a variable declared by a test quest and changes it through an effect, and the quest's condition sees the new value in the next tick.
- **ENG-DATA-020** (MUST): A variable that hot reload removes or retypes, with no use broken, is dropped or reset with a warning, and the game keeps running.
  - Accept: Removing an unused test variable logs one warning, and changing another unused variable's type resets it to its default with one warning.
- **ENG-DATA-021** (MUST): The TOML path, the dialogue syntax parser, and the condition and effect parser survive malformed input.
  - Accept: A CI fuzz run of 1 hour against each of the three, including deep nesting, finds no panic and no stack overflow. It runs nightly, not per commit.
  - Refs: ADR-0008, ENG-GOAL-032
- **ENG-DATA-022** (MUST): The cooker reports a reference to a missing entry or sub-entry as invalid content.
  - Accept: Removing an item that a test quest refers to fails the next cook with an error naming the quest and the item. A reference to a sub-entry that doesn't exist fails in the same way.
- **ENG-DATA-023** (MUST): A mod entry with the kind and ID of earlier content, and neither a replace marker nor a patch marker (ADR-0031), is invalid content.
  - Accept: A test mod that adds an item with the ID of a game item, without the marker, is disabled with an error naming both locations, and the game's item stays unchanged.
- **ENG-DATA-024** (MUST): A replace marker with no earlier entry to replace is invalid content.
  - Accept: A test mod with `replace = true` on a mistyped item ID is disabled with an error naming the entry.
- **ENG-DATA-025** (MUST): A replace marker in the game's own content is invalid content.
  - Accept: A game item with `replace = true` fails the cook with an error naming the entry.
- **ENG-DATA-026** (MUST): An effect compiles to the same cooked form in both source formats.
  - Accept: One test effect list written in TOML and in the dialogue syntax cooks to identical compiled effects.
- **ENG-DATA-027** (MUST): The effects of a list are queued in the order written.
  - Accept: A test list of 5 assignments to one integer variable, each with a different value, leaves the last value. A test effect type that logs its argument, used 5 times in a list, logs the values in written order.
- **ENG-DATA-028** (MUST): The condition language rejects multiplication, division, and modulo.
  - Accept: Test conditions using `*`, `/`, and `%` each fail the cook with a syntax error giving the position.
  - Refs: ADR-0003
- **ENG-DATA-029** (MUST): Integer arithmetic in content saturates.
  - Accept: A test condition and a test effect that add 1 to the largest integer yield the largest integer, and subtracting 1 from the smallest yields the smallest. The game keeps running.
- **ENG-DATA-030** (MUST): Hot reload treats changes within the quiet period as one batch, so an entry moved between files in one batch keeps its running state.
  - Accept: A script moves a test quest at step `ask_around` to another file, writing both files within 50 ms. The quest stays at that step, and no error is reported. A script that writes a test file every 50 ms for 2 s gives batches that each close 500 ms after their first change, and a test observer that reads two entries changed together in every write never sees one changed without the other.
- **ENG-DATA-031** (MUST): The cooker reports a field of the wrong type as invalid content.
  - Accept: A test entry with a text value in an integer field fails the cook with an error naming the file, line and column, and entry.
- **ENG-DATA-032** (MUST): The cooker reports a missing required field as invalid content.
  - Accept: A test entry without a required field fails the cook with an error naming the entry and the field.
- **ENG-DATA-033** (MUST): The mod list names a disabled mod and its errors.
  - Accept: With the ENG-DATA-009 test mod, the mod list shows it as disabled, with the invalid entry's error.
- **ENG-DATA-034** (MUST): In a development build, a file with a syntax error drops all its entries, and one error gives the position.
  - Accept: A test file of 5 entries with a syntax error in the fourth leaves none of them active, and the game reaches Play.
- **ENG-DATA-035** (MUST): On hot reload, a syntax error keeps the previous version of every entry in the file.
  - Accept: Adding a syntax error to a test file of 2 entries, and editing both, leaves both unchanged, with one error giving the position.
- **ENG-DATA-036** (MUST): Float arithmetic in content yields finite results, and content can't hold a non-finite float.
  - Accept: Adding the largest float to itself yields the largest float. A test entry with `inf` or `nan` in a float field or variable default fails the cook. A test query function that returns infinity yields the largest float in a condition and logs one error naming the function.
- **ENG-DATA-037** (MUST): The cooker reports two sub-entries with one ID in one entry as invalid content.
  - Accept: A test quest with two steps of one ID fails the cook with an error naming both locations.
- **ENG-DATA-038** (MUST): When two mods add an entry with one kind and ID, the later mod is invalid content.
  - Accept: Two test mods that each add item `relic`, without the marker, leave the earlier mod active and the later one disabled, with an error naming both.
- **ENG-DATA-039** (MUST): On hot reload, an entry removed from its file stays active while other active content refers to it, and an error names what refers to it.
  - Accept: Removing an item that a test quest refers to keeps the item in game and reports one error naming the quest. Removing that reference afterward removes the item.
- **ENG-DATA-040** (MUST): On hot reload, a removed entry that nothing refers to is removed from the game.
  - Accept: Removing an unreferenced test item makes reading it by its ID report it as missing.
- **ENG-DATA-041** (MUST): A mod can refer to the entries of the game and of earlier mods, and not of later mods.
  - Accept: Test mod B refers to an entry of the game and one of test mod A. With A before B, both cook. With B before A, B is disabled with an error naming the missing entry.
- **ENG-DATA-042** (MUST): A dropped entry is not a load failure unless the surroundings the player needs depend on it.
  - Accept: In a development build, a dropped test item leaves Loading to end normally. A dropped place entry under the player's start position ends in Main menu with an error naming the entry.
  - Refs: ENG-LOOP-025
- **ENG-DATA-043** (MUST): The cooker reports a quantifier inside a quantifier's body as invalid content, also through a named condition.
  - Accept: A test condition with `any` inside `any`, and one whose `any` body uses a named condition that contains `count`, each fail the cook with an error giving the position.
- **ENG-DATA-044** (MUST): Expressions parse with the grammar's precedence.
  - Accept: `a or b and c` evaluates as `a or (b and c)`, `not a == b` as `not (a == b)`, and `1 + 2 < 4` as `(1 + 2) < 4`. `a < b < c` fails the cook with a syntax error.
- **ENG-DATA-045** (MUST): The cooker reports an entry or sub-entry ID that breaks the naming rule as invalid content.
  - Accept: Test entries with the IDs `iron-sword`, `1st_sword`, `Sword`, and `any` each fail the cook with an error naming the ID, and so do a test variable named `any` and a condition with the literal `9223372036854775808`.
- **ENG-DATA-046** (MUST): The cooker reports a bare name with two possible meanings as invalid content.
  - Accept: A test quest with a variable and a named condition of the same name, used bare in a condition, fails the cook with an error naming both.
- **ENG-DATA-047** (MUST): Registering a schema that redefines a reserved key panics at startup, naming the kind and the key.
  - Accept: In an unwinding test, a test kind with a field named `id` panics at registration with a message naming both.
- **ENG-DATA-048** (MUST): Every check runs against current declarations, so a changed declaration fails unchanged entries that no longer fit.
  - Accept: Changing a test variable's type from integer to boolean fails the next cook with an error naming an unchanged condition that compares it with an integer.
- **ENG-DATA-049** (MUST): A cooked mod is cooked again when the game build changes.
  - Accept: A release build reuses a cooked test mod across restarts, and a new game build whose registered effect signature changed cooks the mod again, which reports the mismatch as invalid content.
- **ENG-DATA-050** (MUST): The cooker reports an expression nested beyond the limit as invalid content.
  - Accept: A test condition with 33 levels of parentheses fails the cook with an error giving the position. One with 32 cooks.
- **ENG-DATA-051** (MUST): An integer literal converts to float, and no other numeric conversion exists.
  - Accept: `hour() > 8` cooks when `hour` returns a float. Comparing an integer variable with a float variable fails the cook with an error giving the position.
- **ENG-DATA-052** (MUST): Every reload batch retries files that failed in an earlier batch.
  - Accept: Pasting a test entry into a second file fails as a duplicate. Removing it from the first file, in a later batch, applies the entry from the second file, and no error remains.
- **ENG-DATA-053** (MUST): A mod that replaces a named condition affects the game's unchanged entries that use it.
  - Accept: In a release build, a test mod replaces a named condition used by a shipped quest, and the quest behaves by the new condition.
- **ENG-DATA-054** (MUST): The mod cooker reports a mod that breaks a use by game content as invalid content.
  - Accept: In a release build with no game sources, a test mod that replaces a quest and changes the type of a variable used by a shipped dialogue is disabled, with an error naming the dialogue entry.
- **ENG-DATA-055** (MUST): Every variable declared in a `vars` table gets its type from its default, or from `ref` for a reference.
  - Accept: A test entry declaring a boolean, an integer, a float, and a reference to an item, with defaults, gives each its type, and a reference default that names no item fails the cook.
- **ENG-DATA-056** (MUST): A `bindings` entry that names an unregistered action set or action, binds a source that doesn't fit the action's value type, or holds more than two bindings for one device type is reported as invalid content.
  - Accept: Three test bindings files, each with one of these faults, fail the cook with an error naming the file, the line, the entry, and the action; the same files loaded from sources in a development build report the same errors. Two more files, one binding one input twice within a set and one binding a key combination, fail the same way.
- **ENG-DATA-057** (MUST): A mod can change one action's bindings for one device type without replacing its set's entry.
  - Accept: A test mod that patches `actions.jump.gamepad` of the test game's `on_foot` entry changes jump's gamepad binding, and every other binding of the set stays as the base content has it.
- **ENG-DATA-058** (MUST): A release build's mod cooker merges a patch into a shipped entry from its cooked form.
  - Accept: In a release build with no game sources, a test mod that patches one field of a shipped item shows that field changed in game and every other field of the item unchanged.
  - Refs: ADR-0031
- **ENG-DATA-059** (MUST): When hot reload removes the entry a reference variable holds, the variable resets to its default with one warning.
  - Accept: With a test variable whose default is `letter` set to a test item `map`, removing `map` from its file makes the variable read `letter`, and one warning names the variable and `map`.

## Open questions

- None. Conflict granularity is settled by ADR-0031 and ENG-MOD.

## References

None.
