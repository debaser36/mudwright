---
id: ADR-0030
title: Write messages in ICU MessageFormat, and store and exchange translations as gettext PO files
status: accepted
summary: Player-visible text uses ICU MessageFormat 1 syntax for placeholders, plurals, and selects; translations live in gettext PO files per language and target content root, which are both the stored form and the exchange format; no Fluent, MessageFormat 2, XLIFF, or engine-owned translation storage.
depends: [ENG-GOAL, ENG-DATA, ENG-DLG, ADR-0008]
---

# ADR-0030: Write messages in ICU MessageFormat, and store and exchange translations as gettext PO files

## Context

The localization spec, ENG-LOC, needs one message syntax, a stored form for translations, and the standard exchange format that ENG-GOAL requires (ENG-GOAL-015). ENG-GOAL assumed PO or XLIFF. The forces:

- Messages need named placeholders, plurals by CLDR plural categories, and selects. A translator must be able to add a plural or select that the default-language message doesn't have, for example to make a Russian verb agree with the player character's gender.
- Plurals and selects read passed values and message globals that a game registers. The cooker checks every translation against them, with error positions.
- Default-language text is written inline in TOML entries (ENG-DATA) and in dialogue lines (ENG-DLG, ADR-0008), and is found by text key and content root.
- A translation whose default-language message changed is kept, shown, and marked for review.
- Mods translate any content root and add languages, so modders and fan translators use the same files and tools as the game's translators.
- Simplicity ranks first (ENG-GOAL, Quality attributes), and crates are pinned (ADR-0001).

Research as of 2026-11-04:

| Candidate | Rust support | Translation tools | Source changes |
| --- | --- | --- | --- |
| Fluent | fluent-bundle 0.16.0 and fluent-syntax 0.12.0 (2025-05), kept by community contributors; plural rules from intl_pluralrules 7.0.2 (2022-10) | Weblate (since 4.8) and Crowdin read FTL but list plurals as unsupported; Pontoon | No source text in target files; Pontoon doesn't unapprove changed sources; Mozilla's rule is a new ID per changed message |
| ICU MessageFormat 1 in PO | PO: polib 0.3.0 (2025-12); ferrocat 3.4.2 parses PO and ICU but is from 2026-03 with an unsettled API | Poedit, Weblate (ICU check by flag; extra placeholders allowed with `-extra`), Crowdin (ICU editor creates the target language's plural categories) | msgid is the source; native `#, fuzzy` and `#|` previous-msgid lines |
| MessageFormat 2 | ICU4X has no public API; its parser pull request is still open; the `mf2` crate has one author and 125 downloads | No translation management system has announced support | Depends on the container |
| XLIFF 2 | The `xliff` crate is a 2020 alpha for XLIFF 1.2 | CAT tools; ICU nested in segments is reported to break segmentation | `state` attribute; no plural provision |

icu_plurals 2.4.0 (2026-10, Unicode) provides CLDR plural rules for every option. gettext's own plurals (`msgid_plural` and the `Plural-Forms` header) select by integer only, with three forms for Russian where CLDR has four. Other engines: Godot uses PO and skips fuzzy entries; Unreal exports PO and has its own `|plural` and `|gender` syntax with CLDR keywords; Unity's Smart Strings follow CLDR plurals; bevy_fluent uses Fluent. Sources are listed under References.

## Options

### ICU MessageFormat 1 in PO files

Writers use ICU syntax inline, such as `{count, plural, one {# arrow} other {# arrows}}`. Each language has one PO file per content root it translates; an entry's msgctxt is the text key, its msgid the default-language message, and its msgstr the translation in ICU syntax. Export refreshes the PO files from the sources, and import is placing a translated file back.

- Pros: one format for storage and exchange, so there is no converter to keep lossless. PO is the most widely read format among translation tools, and its fuzzy flag and previous msgid are exactly the stale-translation mark. ICU allows a translation to be structured differently from its source. The PO and ICU grammars are small enough for the engine to parse itself.
- Cons: ICU's nested braces are hard for writers to read. Whether tools let a translator add a select is undocumented, and Weblate needs the `-extra` flag to accept it. The default-language text appears twice, in the content and as msgid. gettext's own plurals go unused.

### Fluent everywhere

Writers use Fluent syntax inline, such as `{ $count -> [one] one arrow *[other] { $count } arrows }`. Translations are FTL files per language and content root, which are also the exchange format.

- Pros: the only syntax built for translators adding selects and plurals that the source lacks. Easier to read than ICU.
- Cons: neither PO nor XLIFF, so ENG-GOAL's assumption changes. The Rust crates are kept by volunteers and pull in plural rules from 2022. Major tools edit FTL but not its plurals. FTL target files hold no source text, so a stale mark needs a comment that tools ignore, and Pontoon doesn't flag changed sources.

### Own storage with PO export

Translations are stored in an engine-owned TOML file per language and content root, with key, source hash, and ICU message. Export and import commands convert to and from PO.

- Pros: the stored form fits the engine exactly, and the exchange format stays replaceable.
- Cons: two formats and a round trip that must stay lossless, including comments and fuzzy state. Every translator and modder works through the commands, never on the stored files directly.

### Dropped

MessageFormat 2 is stable as a specification but has no usable Rust implementation and no tool support. XLIFF 2 has no maintained crate, no plurals, and reported problems with ICU nested in segments.

## Decision

Messages use ICU MessageFormat 1 syntax, and translations are stored and exchanged as gettext PO files.

The deciding reason is simplicity (rank 1): one file format serves as both the stored form and the exchange format, so ENG-GOAL-015's round trip has no converter in it. PO also records stale translations natively. ICU's syntax is harder to read than Fluent's, but its tool support is wider, and the engine writes its own small parser either way.

## Consequences

- Required: ENG-LOC defines the subset of ICU syntax the engine accepts, the PO file layout per language and content root, the export and import commands, and how the cooker checks a translation's values against its default-language message and the message globals.
- Required: a stale translation is detected by comparing the msgid with the current default-language message, so no separate source hash is stored.
- Required: braces in player-visible text are syntax. A literal brace is escaped as ICU defines.
- Changed: ENG-DLG's assumption that line text has no variable interpolation. A dialogue line is a message that may read message globals, but no passed values, since no caller passes any.
- Easier: Poedit, Weblate, Crowdin, and other PO tools work on a game's or mod's translations unchanged.
- Harder: writers read and write ICU braces in TOML and dialogue. Translation tools may need configuration, such as Weblate's ICU flags, to check and accept translator-added selects.
- Not decided here: gettext's own plurals stay unused; a translation file that uses them is invalid content.

## References

- [fluent-bundle on crates.io](https://crates.io/crates/fluent-bundle), [fluent-rs commits](https://github.com/projectfluent/fluent-rs/commits/main), [Project Fluent](https://projectfluent.org/)
- [intl_pluralrules](https://crates.io/crates/intl_pluralrules), [icu_plurals](https://crates.io/crates/icu_plurals)
- [Pontoon and moz.l10n toward MessageFormat 2](https://github.com/mozilla/pontoon/issues/3538), [Pontoon and changed sources](https://discourse.mozilla.org/t/unapproving-translations-whose-source-strings-have-been-updated/52234), [Mozilla: making string changes](https://mozilla-l10n.github.io/documentation/localization/making_string_changes.html)
- [Weblate checks](https://docs.weblate.org/en/latest/user/checks.html), [Weblate Fluent format](https://docs.weblate.org/en/latest/formats/fluent.html), [Weblate gettext format](https://docs.weblate.org/en/latest/formats/gettext.html)
- [Crowdin ICU message syntax](https://support.crowdin.com/enterprise/icu-message-syntax/), [Crowdin FTL](https://store.crowdin.com/ftl)
- [polib](https://crates.io/crates/polib), [ferrocat](https://github.com/sebastian-software/ferrocat)
- [CLDR 47: MessageFormat 2 stable](https://cldr.unicode.org/index/downloads/cldr-47), [ICU4X MessageFormat 2 epic](https://github.com/unicode-org/icu4x/issues/3028), [ICU4X parser pull request](https://github.com/unicode-org/icu4x/pull/8568), [mf2 crate](https://crates.io/crates/mf2)
- [XLIFF 2.2 core](https://docs.oasis-open.org/xliff/xliff-core/v2.2/xliff-core-v2.2-part1.html), [Okapi on ICU in segments (2021)](https://groups.google.com/g/okapi-devel/c/OJwHnGbdTrE)
- [Godot: localization using gettext](https://docs.godotengine.org/en/stable/tutorials/i18n/localization_using_gettext.html), [Unreal: text localization](https://dev.epicgames.com/documentation/en-us/unreal-engine/text-localization-in-unreal-engine), [Unity: plural formatter](https://docs.unity3d.com/Packages/com.unity.localization@1.5/manual/Smart/Plural-Formatter.html)
- [Veloren: Weblate administration](https://book.veloren.net/contributors/translators/weblate-admin.html)
