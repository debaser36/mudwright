---
id: ENG-LOC
title: Localization
status: review
summary: Languages and the default language, text keys and how they stay apart across content roots, translation files, placeholders and plurals, language switching and fallback, stale translations, the translation exchange format, voice clips per language, translation mods, hot reload, failures, and the localization budget.
depends: [ENG-GOAL, ENG-ARCH, ENG-ASSET, ENG-DATA, ENG-DLG, ENG-AUD, ENG-UI, ADR-0030]
---

# Localization

## Purpose

Makes every player-visible string translatable from the first version of the engine, as ENG-GOAL's localization goal requires. It defines how text is keyed, where translations live, how the current language is chosen and falls back, and how text leaves for translators and comes back. Other specs own the pieces it builds on: text layout and fonts (ENG-UI), line tags (ENG-DLG), the text field type (ENG-DATA), and voice playback (ENG-AUD).

## Scope

- In: languages and the default language; text keys for TOML text, for taggable elements, and for the engine's own strings, and how keys from different content roots stay apart; the message syntax (placeholders, plurals, selects); where translations are stored; switching the language and fallback; stale translations; the exchange format, export, and import; voice clips per language and how languages ship; translation mods; hot reload; failures; the localization budget.
- Out: which languages a game ships (each game); text layout, fonts, shaping, and the glyph atlas (ENG-UI); line tags and the tagging command (ENG-DLG); playing voice clips (ENG-AUD); lip sync, and Chinese, Japanese, Korean, and right-to-left text beyond ENG-ARCH's Kept-possible checklist; assets other than voice clips that differ by language (see Voice clips and language packages).

## Design

### Languages

A language is an entry of the engine's `language` content kind. It holds the language's BCP 47 tag in its `tag` field, such as `en`, `de`, or `de-AT`, so a tag with `-` needs no entry ID with one, and its name in itself, such as "Deutsch", for the language setting's list. Its plural categories come from the Unicode CLDR by tag (see Message syntax). Because languages are content, a mod can add one (see Translation mods).

The game registers its **default language**: the language that inline text in its content and its code strings is written in. Every other language is a translation of it.

The engine bundles CLDR plural rules for all languages, which costs a few kilobytes. A tag CLDR has no rules for uses the single category `other`, with one warning. Two language entries with the same tag are invalid content naming both.

On first start, the language setting takes the first of the OS's preferred languages, in the OS's order of preference, that a declared language matches, and the default language otherwise. A declared tag matches if it equals the OS's tag, or else if it equals the OS tag's primary language subtag, so an OS set to `de-DE` matches a declared `de`.

### Text keys

A **text key** names one message across all languages. Keys are scoped by the content root whose content holds the text, so the game's keys, each mod's keys, and the engine's keys never clash. A message is found by its root and its key.

| Text | Key |
| --- | --- |
| A text field of a TOML entry | Derived from kind, entry ID, sub-entry ID, and field (ENG-DATA, Content kinds), such as `quest.missing_smith.ask_around.journal` |
| A taggable element in dialogue | Its line tag (ENG-DLG, Line tags and voice) |
| A string that engine or game code shows | `text.` and the ID of an entry of the engine's `text` content kind, which holds one message, such as `text.settings_title` for the entry `settings_title` |

A text field inside a list of sub-entries has the sub-entry's ID in its key, as the derived key above shows. A player-visible text field inside a plain list or a map, which has no ID to key it by, is invalid content.

Code never holds player-visible text, only keys, so the `text` kind gives code strings the same path through validation, export, and translation as any other text.

**Replaced entries**: a mod's replacement entry belongs to the mod's root, so its text fields have the mod's keys. When a replacement's default-language message is identical to the message it replaces, the replaced root's translations still apply to it. So a mod that only changes a sword's damage keeps the sword's name in every language. Once the mod changes the text, only translations for the mod's root apply. A patch (ADR-0031) is simpler: the text fields it sets have the mod's keys, and the others keep the root and translations they had.

The engine's own strings, such as the labels of its default screens and settings, live in a built-in `engine` root, compiled into the engine in English like the built-in font (ENG-UI, Failures). They aren't entries of the game's content, so a game's `text` entry may have the same key as an engine string. A mod's entry, by contrast, can't share an ID with an earlier one except by replacing or patching it (ENG-DATA, Files and entries). A game whose default language isn't English translates the `engine` root like any other, and the `engine` root's missing translations fall back to its English messages. The key format joins kind, IDs, and field with dots. A default screen shows its own strings from the `engine` root and content's text, such as an item's name, from the active content. A key that either the engine or the game supplies, such as a setting's label, an action set's heading, or an inventory tab's name, shows from the `engine` root if that root has it, and from the active content otherwise.

### Message syntax

Every player-visible string, in the default language and in each translation, is a **message**: text with optional placeholders, plurals, and selects. One syntax serves TOML text fields, dialogue lines, and engine strings.

- **Placeholders** insert a named value, such as `{count}` or `{item}`. The code or content that shows the message passes the values.
- **Plurals** pick one of several forms by a number, using each language's plural categories from the Unicode CLDR (`one`, `few`, `many`, `other`, and so on). English needs two forms, Russian four.
- **Selects** pick one of several forms by a named value, such as the grammatical gender of the player character.

A translation may use plurals and selects that its default-language message doesn't. So a Russian translator can make a past-tense verb agree with the player character's gender even where the English text has a single form, without asking the writer for a second line.

Plurals and selects read two kinds of values:

- **Passed values**, which the code or content showing the message passes, such as `{count}` and `{item}`.
- **Message globals**, at most 16 named values the game registers, readable by every message without being passed, such as the player character's grammatical gender. Each has a type, a number or one of a fixed list of names, and a function, registered through the world layer, that reads its current value from world state when a message is formatted; the content crate's formatter calls it through that registry and never sees the world. A dialogue line is formatted once, when it starts, so a global that changes during the line doesn't change it; other messages are formatted each frame they are shown.

Only `text` entries declare passed values (see Failures), and only code and the `notify` effect pass them (ENG-UI, Notifications). Every other text, a TOML text field or a dialogue line, reads message globals only. A translation may use the passed values its default-language message uses, plus any message global. The cooker checks this, and a translation that names a value nobody passes is dropped (see Failures). World-state variables can't be read directly, so renaming a variable never breaks a translation.

The syntax is ICU MessageFormat 1 (ADR-0030): `{count, plural, one {# arrow} other {# arrows}}` and `{player_gender, select, feminine {…} other {…}}`. A dialogue line is a message too, but no caller passes it values, so it reads only message globals (ADR-0030, Consequences).

The engine registers no message globals itself.

The engine accepts this subset of ICU MessageFormat 1:

| Syntax | Accepted |
| --- | --- |
| `{name}` | A placeholder. A number is formatted with the language's CLDR decimal and grouping separators, and so is `#` in a plural. |
| `{name, plural, …}` | With CLDR categories and exact matches such as `=0`; `other` is required, and no form may be given twice. |
| `{name, select, …}` | With any form names; `other` is required, and no form may be given twice. |
| Nesting | Plurals and selects nest up to 4 levels deep. |
| Apostrophe | ICU's default "double optional" rule: `'` quotes only before `{`, `}`, or `#`, and `''` is one apostrophe, so "Don't" needs no escaping, and `'{'` is a literal brace (ADR-0030). |
| `selectordinal`, `offset`, and the `number`, `date`, `time`, and other formatters | Not accepted: invalid content, reported with the position. |

ENG-UI's inline markup (ENG-UI, Text) is parsed from the formatted message, after placeholders are filled, and uses no braces, so markup and message syntax never meet.

### Translation files

A language's translations of one content root are one gettext PO file (ADR-0030), at `lang/<language tag>/<root name>.po` under the content root that ships it. So a game ships `lang/de/game.po` and `lang/de/engine.po`, and a fan translation into Polish ships `lang/pl/game.po`, `lang/pl/engine.po`, and a language entry. A PO file is both the stored form and what translators edit.

| PO field | Holds |
| --- | --- |
| `msgctxt` | The text key |
| `msgid` | The default-language message the translation was made from |
| `msgstr` | The translation, in ICU syntax; empty means not translated |
| `#.` comment | Context for the translator, written by the export (see Exchange format) |
| `#, fuzzy` and `#\|` | The stale mark and the previous message (see Stale translations) |

The cooker finds a translation by root and key, never by `msgid`, so two keys with the same English text can be translated differently. It checks each translation's syntax, its values (see Message syntax), and its plural categories against the language. The cooked form is one table per language, keyed by root and key, with each message compiled.

The root name of a game is `game`, and of a mod its mod ID. A translation of a key its root doesn't have, such as text a game update removed, is skipped with one warning per file, so a fan translation survives updates to the game.

### Exchange format

The game binary has an **export command**, like the tagging command (ENG-DLG, Line tags and voice). It takes one content root, the game's or a mod's, and refreshes that root's PO files, under that root, from its current default-language messages: one per language the root declares or already ships a file for, except the default language, which has no translations. For a game root, it also refreshes `engine` root files, including for the default language when that isn't English. Each file is written atomically, a second export with no change writes identical bytes, and translator comments, flags, and translations of unchanged keys are kept:

- A new key gets an entry with an empty `msgstr`.
- A key whose default-language message changed gets its new `msgid` and the stale mark (see Stale translations).
- A removed key's entry becomes obsolete (`#~`), so a translation is kept if the text returns: an obsolete entry whose key returns is revived. The cooker ignores obsolete entries.
- It also writes a template per root (`lang/<root name>.pot`) with every key and an empty `msgstr`, for starting a new language.

Import is placing a translated PO file back into the content root; a development build hot-reloads it like any other content (see Hot reload). ENG-GOAL-015's round trip needs nothing more.

The export writes, as `#.` comments, the kind and entry ID, the speaker of a dialogue line, the passed values and message globals the message may use, and the source file position. A release build can export templates from cooked content, so fan translators need no game sources.

### Switching language and fallback

Localization, part of the content crate (ENG-ARCH, Crate layering), owns the language setting (ENG-UI, Settings mechanism); the facade registers it, and the voice language setting, once the active content's languages are known, since the settings registry lies above the content crate. The setting lists each declared language by its name in itself. A changed language applies at once, without a restart (ENG-GOAL-023): messages are looked up when they are shown, so the next frame draws every screen in the new language. Journal text already follows the current language (ENG-DLG, Journal).

A message missing in the current language falls back straight to the default language, with no chain of parent languages. A key missing in the default language shows the key itself and logs an error naming it (ENG-GOAL-024). A language may be partial; its untranslated messages show in the default language.

A voice clip that is playing when the language or the voice language changes plays to its end, and the next line uses the new setting.

### Stale translations

A translation file keeps, with each translation, the default-language message it was made from (see Translation files). A translation is a **stale translation** when that `msgid` differs from the current default-language message, or when its entry carries the fuzzy flag: it still shows, so a typo fix never drops a language back to the default. A development build warns about each stale translation once, and an export marks it for review.

The export marks a stale translation with gettext's fuzzy flag and keeps the previous message beside the new one, so a translator sees what changed; an entry with an empty `msgstr` gets no flag, since there is nothing to review. After the export, the flag alone keeps the translation stale, until a translator clears it.

### Voice clips and language packages

Voice clips are the only assets that differ by language. Every other asset is the same in every language. Text in the world, such as a sign, a book, or a label on a map, is a message drawn as text, not painted into a texture. So a language switch never reloads resident assets other than voice clips.

A dialogue line's clip for a language is the sound asset at the logical path `voice/<language tag>/<root name>/<line tag>`, such as `voice/de/game/k3x9qa`. No table maps lines to clips: a recording studio delivers files named by line tag, which the export's template lists. A voice mod replaces a clip by shipping an asset at the same path. A line whose clip doesn't exist has none (ENG-GOAL-026).

**Voice language**: the clip comes from the **voice language**, a player setting that localization registers beside the language setting, not from the text language. A player can therefore read English subtitles while hearing German voices, which matters for a game that voices only some of its languages. The setting lists the declared languages whose voice package is installed, plus "same as text". A language's voice package counts as installed when any active package, the game's or a mod's, holds an asset under `voice/<language tag>/`. "Same as text" is the default: it uses the text language when its voice package is installed, and otherwise the first declared language whose package is, in declaration order. With no voice package installed, lines play no clip.

**Packages**: every language's translations cook into the game's main package. Each language's voice clips cook into a **voice package** of their own (ENG-ASSET, Packages), which a store can offer as a separate download. Unlike other shipped packages, a voice package is optional: when it is missing, its lines play no clip and show their subtitles, and that is not an error. The language list never depends on which voice packages are installed.

A line's clip is a streamed sound asset (ENG-AUD). The voice package a game ships for a language is named `voice-<language tag>`; a mod's clips come in its own cooked package.

### Translation mods

A mod can provide translations for any content root's keys, not only its own, and can add a language entry. So a fan translation of the game, or of another mod, is an ordinary mod. When two active mods translate the same key into the same language, the later one in load order wins.

Translation conflicts are per key, not per file, like field conflicts in entries (ADR-0031). A mod that adds a language whose characters the game's fonts lack ships its fonts and extends the theme's text styles (ENG-UI, Themes).

### Hot reload

In a development build, a changed PO file is parsed and checked again, and its language's table is replaced in step 2 of the frame sequence, like changed data content (ENG-DATA, Hot reload). A changed default-language message shows on the next frame. Its translations become stale, and the development build warns about each once. The UI's layout cache is keyed by the formatted string (ENG-UI, Text), so changed text is shaped again without extra steps. A voice clip changes like any sound asset (ENG-AUD).

### Failures

No localization failure ends the process or stops play (ENG-GOAL-032).

| Failure | Result |
| --- | --- |
| A key missing in the default language | The key is shown, and an error naming it is logged once (ENG-GOAL-024). |
| A message missing in the current language | The default language's message shows. Not an error. |
| An invalid translation: a syntax error, an unknown value, a plural category the language doesn't have, gettext's own plurals (`msgid_plural`), or an entry without `msgctxt` | Reported with its file position and treated as missing, in every build. Cook mode fails if the translation is in the game's own files. |
| A PO file that can't be parsed, or whose `Language` header is missing or doesn't match its path, compared without regard to case and with `_` read as `-` | Every translation in it is treated as missing, with one error naming the file and position. Cook mode fails for the game's own files. |
| A language's table over 16 MiB | Cook mode fails for the game's own files; in a mod, that language's translations from the mod are treated as missing, with one error. |
| A PO file for a language tag no language entry declares, or not at `lang/<language tag>/<root name>.po` | Skipped with one warning. |
| A translation of a key its root doesn't have | Skipped with one warning per file. |
| A stale translation | Shown; a development build warns once per translation. |
| A value missing at run time, for example code that doesn't pass `{count}`, or a plural's value that isn't a finite number | The placeholder shows as `{count}`, a plural or select without its value takes its `other` form, and an error naming the key and value is logged once. |
| A missing voice clip or voice package | No clip plays, and the subtitle shows. Not an error. |

Invalid translations are an exception to ENG-DATA's rule that invalid content disables a mod as a whole: a fan translation with one broken string keeps the rest. A dropped translation leaves nothing inconsistent, because the default-language message is always valid.

A `text` entry declares the passed values its message takes, so the cooker can check its translations, and code passes values by name.

### Budget

Only the current language's table and the default language's table are in memory, apart from a switch. A language's table is merged at load from the per-root tables of every active package, in load order. A language switch loads the new table on a worker (ENG-ASSET, Background loading) and applies it in step 2 of the frame after it arrives, freeing the previous one then; until then, the previous language shows. Building a table runs longer than ENG-ASSET's job length, so it is an exempt job under the same limit as cook jobs. A switch made before the previous one's table arrives replaces it, and that table is dropped.

Formatting runs on the main thread inside the UI update's budget (ENG-UI, Budget), since screens are rebuilt every frame, and the detail timer `text_format` (ENG-CORE, Per-phase timers) times it. A message without plurals or selects is stored pre-split into text and placeholders, so formatting it is a copy.

A language's table takes at most 16 MiB, which fits about a million words of Cyrillic text. A switch applies within 0.5 s. Formatting every message of ENG-UI's budget scene, about 90 a frame since its lists declare only the rows in view, takes at most 0.1 ms on the reference machine.

## Requirements

- **ENG-LOC-001** (MUST): Engine code and the screens it ships show player-visible text only through text keys, except names that aren't messages: each language's name in itself, mod names, authors, and descriptions, the details of the mod errors the mod list shows, save names, version numbers, and key names the OS supplies.
  - Accept: In a test language that prefixes every message with `@`, a scripted visit of every default screen of ENG-UI shows no string without the prefix, other than those exceptions.
  - Refs: ENG-GOAL-023
- **ENG-LOC-002** (MUST): A message is found by its content root and its text key, so equal keys in different roots never clash.
  - Accept: The test game has a `text` entry `greeting`, and the `engine` root a string with the same key `text.greeting`, with different messages and German translations. In German, each shows its own translation.
- **ENG-LOC-003** (MUST): A replacement entry whose default-language message is identical to the replaced one keeps the replaced root's translations, and one whose message differs doesn't.
  - Accept: A test mod replaces two items, keeping one's name and changing the other's. In German, the first shows the game's translation and the second the mod's default-language name.
- **ENG-LOC-004** (MUST): A plural picks its form by the current language's CLDR plural categories.
  - Accept: A Russian test message shows the forms `one`, `few`, `many`, `one`, and `other` for the counts 1, 2, 5, 21, and 1.5.
- **ENG-LOC-005** (MUST): A translation may use a select or plural that its default-language message doesn't have.
  - Accept: An English test message with no select has a Russian translation that selects on a test message global. Changing the global's value changes the Russian text and leaves the English text unchanged.
- **ENG-LOC-006** (MUST): A translation that names a value its default-language message doesn't use and that isn't a message global is reported with its file position and treated as missing.
  - Accept: A test PO file with one such translation logs one error naming the file and line, and that message shows in the default language while the file's other translations show.
- **ENG-LOC-007** (MUST): A dialogue line may read message globals, and a dialogue line that names any other value is invalid content.
  - Accept: A test line that selects on a test message global shows the form for its value. A test line that names `{count}` fails the cook with an error at its position, and so does an item description that names `{count}`.
  - Refs: ADR-0030
- **ENG-LOC-008** (MUST): Translations are read from the PO file `lang/<language tag>/<root name>.po` and found by `msgctxt`, not by `msgid`.
  - Accept: Two test keys with the same English message have different German translations in `lang/de/game.po`, and each shows its own.
  - Refs: ADR-0030
- **ENG-LOC-009** (MUST): The export command adds new keys with an empty translation, marks changed messages fuzzy with their previous message, and makes removed keys obsolete.
  - Accept: After adding one text, changing one, and removing one in a test game, an export changes exactly those three entries of each language's PO file in the stated way. A second export changes no byte. Restoring the removed text and exporting again revives its translation.
- **ENG-LOC-010** (MUST): Exported PO files and templates are valid for GNU gettext.
  - Accept: `msgfmt --check` reports no error for every file an export of the test game writes.
  - Refs: ENG-GOAL-015
- **ENG-LOC-011** (MUST): A stale translation still shows, and a development build warns once about it.
  - Accept: After changing a test message's English text, its German translation still shows in German, and 60 s of showing it log one warning naming the key. After an export, the translation still shows and still warns once in a new run; after the fuzzy flag is cleared, it doesn't warn.
- **ENG-LOC-012** (MUST): A language switch applies within 0.5 s, without a restart.
  - Accept: On the reference machine, switching from English to a test language with a 10 MiB table changes every visible string within 0.5 s.
  - Refs: ENG-GOAL-023
- **ENG-LOC-013** (MUST): Only the current and the default language's tables are in memory.
  - Accept: With four test languages of 10 MiB each and German current, the memory report shows the English and German tables only.
- **ENG-LOC-014** (MUST): A mod can translate any content root, and when two mods translate the same key into one language, the later one in load order wins.
  - Accept: Two test mods both translate one game key into German, and the first also translates a key of a third test mod. In German, the second mod's translation of the game key shows, and so does the first's translation of the third mod's key.
- **ENG-LOC-015** (MUST): A mod can add a language, which then appears in the language setting.
  - Accept: With a test mod that adds `pl` and a Polish PO file, the language setting lists Polish, and choosing it shows the mod's translations.
- **ENG-LOC-016** (MUST): A translation of a key its root doesn't have is skipped with one warning per file.
  - Accept: A test PO file with three translations of removed keys logs one warning naming the file, and its other translations show.
- **ENG-LOC-017** (MUST): Cook mode fails on an invalid translation in the game's own files.
  - Accept: Cook mode on a test game with one ICU syntax error in `lang/de/game.po` exits with a non-zero code and an error naming the file and line.
- **ENG-LOC-018** (RETIRED): Duplicated ENG-LOC-024, which owns which language's clip a line plays.
- **ENG-LOC-019** (MUST): A missing voice package is not an error, and its language's lines show their subtitles only.
  - Accept: With the German voice package removed, the test game starts and logs no error or warning about it, and a German test line shows its subtitle without a clip.
- **ENG-LOC-020** (MUST): A missing passed value shows as its placeholder name and logs one error.
  - Accept: Showing a test message without its `{count}` value for 60 frames displays `{count}` and logs one error naming the key and value.
- **ENG-LOC-021** (MUST): In a development build, a changed PO file applies without a restart.
  - Accept: Saving one changed German translation in the test game shows it on screen within 1 s.
- **ENG-LOC-022** (SHOULD): On first start, the language setting takes the OS's preferred language if a declared language matches it.
  - Accept: With the OS set to German (`de-DE`) and `de` declared, a first start shows German; with the OS set to French, it shows the default language.
- **ENG-LOC-023** (MUST): Formatting the messages of ENG-UI's budget scene stays within 0.1 ms of main-thread time per frame.
  - Accept: On the reference machine, the per-phase timers' `text_format` detail timer shows at most 0.1 ms in the 99th percentile frame over 60 s of the budget scene.
- **ENG-LOC-024** (MUST): Dialogue lines play the clips of the voice language, which a player can set apart from the text language.
  - Accept: With English text and German voice set, and both voice packages installed, a test line shows its English subtitle and plays `voice/de/game/<tag>`. Setting the voice language to English plays the English clip from the next line on.
- **ENG-LOC-025** (MUST): "Same as text" uses the text language's voice package when installed, and otherwise the first declared language whose voice package is installed.
  - Accept: In a test game declaring German then English, with only the German voice package installed, English text with the voice language on "same as text" plays German clips. After the English package is installed, it plays English clips. A test mod that ships clips under `voice/pl/` makes Polish appear in the voice language list.
- **ENG-LOC-026** (MUST): Messages accept exactly the ICU subset of Message syntax, and anything outside it is invalid content with a position.
  - Accept: Test messages with an exact `=0` plural form, a select nested 4 levels deep, `Don't`, and `'{'` format as written; a plural without `other`, a 5-level nesting, a `selectordinal`, and a `{count, number}` each fail the cook with an error at the position.
- **ENG-LOC-027** (MUST): Numbers in messages are formatted with the current language's decimal and grouping separators.
  - Accept: A test message `{gold} gold` with 12345.5 passed shows `12,345.5 gold` in English and `12.345,5 gold` in German.
- **ENG-LOC-028** (MUST): A PO file that can't be parsed, whose header doesn't match its path, or that a declared language doesn't cover is handled as Failures says.
  - Accept: A test PO file with a truncated entry, one at `lang/de-at/game.po` with the header `de_AT` and `de-AT` declared, and one at `lang/xx/game.po` with no `xx` language: the first logs one error and shows the default language, the second loads, and the third is skipped with one warning.

## Open questions

None.

## References

- [GNU gettext manual: PO files](https://www.gnu.org/software/gettext/manual/html_node/PO-Files.html): `msgctxt`, fuzzy entries, previous `msgid` lines, and obsolete entries.
- [Unicode CLDR plural rules](https://cldr.unicode.org/index/cldr-spec/plural-rules): plural categories per language.
- [ICU MessageFormat](https://unicode-org.github.io/icu/userguide/format_parse/messages/): placeholder, plural, and select syntax.
- [Godot: localization using gettext](https://docs.godotengine.org/en/stable/tutorials/i18n/localization_using_gettext.html), [Unreal: text localization](https://dev.epicgames.com/documentation/en-us/unreal-engine/text-localization-in-unreal-engine): how other engines key, export, and track changed text.
- ADR-0030 lists the research behind the format choice.
