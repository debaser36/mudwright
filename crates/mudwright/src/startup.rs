//! The startup messages (ENG-PLAT, File system paths; ENG-PLAT-053): player-visible text
//! shown before content loads, so its translations are compiled into the executable. They
//! show in the language saved in the settings, else the OS's UI language, else the game's
//! default language.

use std::collections::HashMap;
use std::path::Path;

use mudwright_assets::{PackageError, RequiredPackageError};
use mudwright_content::{
    Arg, ExportText, LanguageRules, Message, NoValues, Values, first_start_language, parse_message,
    parse_po, same_tag,
};
use mudwright_platform::PlatformError;
use mudwright_screens::SCREEN_TEXTS;

use crate::exit::EXIT_TEXTS;
use crate::localization::LANGUAGE;
use crate::player_settings::SETTINGS_TEXTS;

/// The engine's startup messages, in the `engine` root: text key and English message.
pub const STARTUP_TEXTS: &[(&str, &str)] = &[
    ("text.startup_option", "option `{option}`: {problem}"),
    (
        "text.startup_no_home",
        "can't find the user data folder: `{variable}` is not set",
    ),
    (
        "text.startup_create_dir",
        "can't create the folder {path}: {cause}",
    ),
    (
        "text.startup_lock_file",
        "can't create the lock file in the folder {path}: {cause}",
    ),
    (
        "text.startup_already_running",
        "the game is already running with the user data folder {path}",
    ),
    ("text.startup_sdl_init", "SDL failed to initialize: {cause}"),
    (
        "text.startup_no_display",
        "no display server is reachable: {cause}",
    ),
    (
        "text.startup_window",
        "the window can't be created: {cause}",
    ),
    (
        "text.startup_package_unreadable",
        "the game file {path} is missing or can't be read: {cause}",
    ),
    (
        "text.startup_package_damaged",
        "the game file {path} is damaged: {cause}",
    ),
    (
        "text.startup_package_corrupt",
        "the game file {path} is damaged: the asset `{asset}` fails its checksum",
    ),
];

/// One language's translations of the `engine` root, compiled into the game's executable by
/// [`startup_translations!`](crate::startup_translations).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartupTranslation {
    /// The language's BCP 47 tag.
    pub tag: &'static str,
    /// The text of its `lang/<tag>/engine.po` file.
    pub po: &'static str,
}

/// Compiles a game's `engine` PO files into its executable for the startup messages: given
/// the content root's directory, relative to the game crate, and the language tags, it reads
/// `<root>/lang/<tag>/engine.po` for each.
///
/// ```text
/// game.startup_translations = mudwright::startup_translations!("content", "de");
/// ```
#[macro_export]
macro_rules! startup_translations {
    ($root:literal $(, $tag:literal)* $(,)?) => {
        vec![$($crate::StartupTranslation {
            tag: $tag,
            po: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"), "/", $root, "/lang/", $tag, "/engine.po"
            )),
        }),*]
    };
}

/// The language saved in the settings file at `path`, if the file can be read and names one.
/// Only the language is read, before the settings registry exists.
pub fn saved_language(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let table: toml::Table = text.parse().ok()?;
    let mut parts = LANGUAGE.split('.');
    let mut value = table.get(parts.next()?)?;
    for part in parts {
        value = value.get(part)?;
    }
    value.as_str().map(str::to_owned)
}

/// The language of the startup messages: the saved one, else the first of the OS's preferred
/// languages `os` that the default language or a compiled-in translation matches, else the
/// default language.
pub fn startup_language(
    saved: Option<&str>,
    os: &[String],
    default: &str,
    translations: &[StartupTranslation],
) -> String {
    if let Some(saved) = saved {
        return saved.to_owned();
    }
    let mut known: Vec<&str> = vec![default];
    known.extend(translations.iter().map(|t| t.tag));
    first_start_language(os, &known, default)
}

/// The startup messages in one language: its translations, else the default language's, else
/// the engine's English (ENG-LOC, Text keys).
#[derive(Debug)]
pub struct StartupMessages {
    rules: LanguageRules,
    messages: HashMap<&'static str, Message>,
}

impl StartupMessages {
    /// The messages in `language`, for a game whose default language is `default`.
    pub fn new(language: &str, default: &str, translations: &[StartupTranslation]) -> Self {
        let mut messages = HashMap::new();
        let mut names = HashMap::new();
        for &(key, text) in STARTUP_TEXTS {
            if let Ok(message) = parse_message(text) {
                let used = message
                    .names()
                    .iter()
                    .map(|(n, _)| (*n).to_owned())
                    .collect();
                names.insert(key, used);
                messages.insert(key, message);
            }
        }
        let mut layers = vec![default];
        if !same_tag(language, default) {
            layers.push(language);
        }
        for tag in layers {
            for t in translations.iter().filter(|t| same_tag(t.tag, tag)) {
                overlay(&mut messages, &names, t.po);
            }
        }
        Self {
            rules: LanguageRules::new(language),
            messages,
        }
    }

    /// The messages in the language the settings at `settings` save, else the OS's, else
    /// the default language; with no settings path, the OS's or the default.
    pub fn for_start(
        settings: Option<&Path>,
        default: &str,
        translations: &[StartupTranslation],
    ) -> Self {
        let saved = settings.and_then(saved_language);
        let os = mudwright_platform::preferred_languages();
        let language = startup_language(saved.as_deref(), &os, default, translations);
        Self::new(&language, default, translations)
    }

    /// The message of `key` with passed `values`; the key itself if it isn't a startup
    /// message.
    pub fn format(&self, key: &str, values: &dyn Values) -> String {
        let Some(message) = self.messages.get(key) else {
            return key.to_owned();
        };
        let mut out = String::new();
        message.format(&self.rules, values, &NoValues, &mut out, &mut |_, _| {});
        out
    }

    /// The startup message of a required shipped package that is missing or damaged, naming
    /// it (ENG-LOOP-048).
    pub fn package_error(&self, error: &RequiredPackageError) -> String {
        let path = |p: &Path| p.display().to_string();
        let (key, values) = match &error.0 {
            PackageError::Io { package, source } => (
                "text.startup_package_unreadable",
                [("path", path(package)), ("cause", source.to_string())],
            ),
            PackageError::Damaged { package, problem } => (
                "text.startup_package_damaged",
                [("path", path(package)), ("cause", problem.clone())],
            ),
            PackageError::Corrupt { asset, package } => (
                "text.startup_package_corrupt",
                [("path", path(package)), ("asset", asset.clone())],
            ),
        };
        let args: Vec<(&str, Arg<'_>)> = values
            .iter()
            .map(|(n, v)| (*n, Arg::Text(v.as_str())))
            .collect();
        self.format(key, &args)
    }

    /// The startup message of a platform error.
    pub fn platform_error(&self, error: &PlatformError) -> String {
        let text = |name, value: &str| (name, value.to_owned());
        let (key, values): (&str, Vec<(&str, String)>) = match error {
            PlatformError::Option { option, problem } => (
                "text.startup_option",
                vec![text("option", option), text("problem", problem)],
            ),
            PlatformError::NoHome { variable } => {
                ("text.startup_no_home", vec![text("variable", variable)])
            }
            PlatformError::CreateDir { path, source } => (
                "text.startup_create_dir",
                vec![
                    text("path", &path.display().to_string()),
                    text("cause", &source.to_string()),
                ],
            ),
            PlatformError::LockFile { path, source } => (
                "text.startup_lock_file",
                vec![
                    text("path", &path.display().to_string()),
                    text("cause", &source.to_string()),
                ],
            ),
            PlatformError::AlreadyRunning { path } => (
                "text.startup_already_running",
                vec![text("path", &path.display().to_string())],
            ),
            PlatformError::SdlInit { cause } => {
                ("text.startup_sdl_init", vec![text("cause", cause)])
            }
            PlatformError::NoDisplay { cause } => {
                ("text.startup_no_display", vec![text("cause", cause)])
            }
            PlatformError::Window { cause } => ("text.startup_window", vec![text("cause", cause)]),
        };
        let args: Vec<(&str, Arg<'_>)> = values
            .iter()
            .map(|(n, v)| (*n, Arg::Text(v.as_str())))
            .collect();
        self.format(key, &args)
    }
}

/// Puts a PO file's translations of startup messages over `messages`. A translation that
/// can't be parsed or names a value its English message doesn't pass is skipped, keeping the
/// message below it; a stale one still shows (ENG-LOC, Stale translations).
fn overlay(
    messages: &mut HashMap<&'static str, Message>,
    names: &HashMap<&'static str, Vec<String>>,
    po: &str,
) {
    let Ok(file) = parse_po(po) else {
        return;
    };
    for entry in file.entries.iter().filter(|e| !e.obsolete) {
        let Some(context) = entry.context.as_deref() else {
            continue;
        };
        let Some(&(key, _)) = STARTUP_TEXTS.iter().find(|(k, _)| *k == context) else {
            continue;
        };
        if entry.text.is_empty() {
            continue;
        }
        let Ok(message) = parse_message(&entry.text) else {
            continue;
        };
        let passed = names.get(key).map_or(&[][..], Vec::as_slice);
        if message
            .names()
            .iter()
            .all(|(n, _)| passed.iter().any(|p| p == n))
        {
            messages.insert(key, message);
        }
    }
}

/// The `engine` root's messages as the export writes them to its files: the startup
/// messages, then the messages of the engine's screens, then those of the settings the
/// facade registers, then those of Exit's reports (ENG-LOC-001).
pub fn engine_export_texts() -> Vec<ExportText> {
    let startup = "a startup message, shown before the game's content loads";
    let screens = "shown on the engine's screens";
    let settings = "an engine setting's page, label, or choice on the settings screen";
    let exit = "a report shown when the game closes: a save that wasn't written, or an error";
    let texts = STARTUP_TEXTS.iter().map(|t| (t, startup));
    texts
        .chain(SCREEN_TEXTS.iter().map(|t| (t, screens)))
        .chain(SETTINGS_TEXTS.iter().map(|t| (t, settings)))
        .chain(EXIT_TEXTS.iter().map(|t| (t, exit)))
        .map(|(&(key, text), note)| {
            let mut notes = vec![note.to_owned()];
            if let Ok(message) = parse_message(text) {
                let names: Vec<&str> = message.names().iter().map(|(n, _)| *n).collect();
                if !names.is_empty() {
                    notes.push(format!("values: {}", names.join(", ")));
                }
            }
            ExportText {
                key: key.to_owned(),
                text: text.to_owned(),
                notes,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests;
