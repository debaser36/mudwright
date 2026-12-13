//! Localization as the main loop holds it (ENG-LOC, Languages; Switching language and
//! fallback; Voice clips and language packages): the declared languages, the PO files of
//! every active package, the localizer with the current language's table, the installed
//! voice packages, and the language and voice language settings it registers.

use mudwright_content::{
    DefaultMessages, Language, LanguageRules, LanguageTable, Localizer, MessageFormatter, PoSource,
    VoiceChoice, check_po_files, first_start_language, same_tag, voice_language,
};
use mudwright_screens::{SettingDef, SettingValue, Settings, SettingsError};
use mudwright_world::VoiceOver;

use crate::player_settings::SettingTargets;

/// The language setting: a declared language's tag.
pub const LANGUAGE: &str = "localization.language";
/// The voice language setting: [`SAME_AS_TEXT`] or a declared language's tag.
pub const VOICE_LANGUAGE: &str = "localization.voice_language";
/// The voice language setting's choice "same as text".
pub const SAME_AS_TEXT: &str = "same_as_text";

/// A PO file of an active package, in load order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LangFile {
    /// Its logical path, `lang/<language tag>/<root name>.po`.
    pub path: String,
    /// Its text.
    pub text: String,
    /// Whether it is in the game's own files.
    pub own: bool,
}

/// The languages, translations, and voice packages of the active content.
#[derive(Debug)]
pub struct Localization {
    default: String,
    languages: Vec<Language>,
    files: Vec<LangFile>,
    globals: Vec<String>,
    localizer: Localizer,
    voices: Vec<String>,
    voice: VoiceChoice,
    /// The voice language last given to the voice-over, `None` before the first time.
    carried: Option<Option<String>>,
}

impl Localization {
    /// Shows the default language `default`. `languages` are the declared languages in
    /// declaration order; the default language comes first even if no entry declares it.
    /// `files` are the PO files of every active package in load order, of which those for
    /// undeclared languages or at other paths are skipped with one warning each. `voices`
    /// are the declared languages whose voice package is installed, in declaration order.
    pub fn new(
        default: &str,
        mut languages: Vec<Language>,
        defaults: DefaultMessages,
        files: Vec<LangFile>,
        voices: Vec<String>,
        development: bool,
    ) -> Self {
        match languages.iter().position(|l| same_tag(&l.tag, default)) {
            Some(i) => {
                let first = languages.remove(i);
                languages.insert(0, first);
            }
            None => languages.insert(
                0,
                Language {
                    tag: default.to_owned(),
                    name: default.to_owned(),
                },
            ),
        }
        let declared: Vec<&str> = languages.iter().map(|l| l.tag.as_str()).collect();
        check_po_files(&sources(&files), &declared);
        let formatter = MessageFormatter::new(LanguageRules::new(&languages[0].tag));
        Self {
            default: languages[0].tag.clone(),
            localizer: Localizer::new(defaults, formatter, development),
            languages,
            files,
            globals: Vec::new(),
            voices,
            voice: VoiceChoice::SameAsText,
            carried: None,
        }
    }

    /// The same, with the message globals translations may read.
    pub fn with_globals(mut self, globals: &[&str]) -> Self {
        self.globals = globals.iter().map(|&g| g.to_owned()).collect();
        self
    }

    /// The declared languages, the default language first, then in declaration order.
    pub fn languages(&self) -> &[Language] {
        &self.languages
    }

    /// The default language's tag.
    pub fn default_language(&self) -> &str {
        &self.default
    }

    /// The current language's tag.
    pub fn language(&self) -> &str {
        self.localizer.language()
    }

    /// Shows a declared language: its table, built from the PO files, replaces the previous
    /// one, which is freed, so only the current and the default language's messages are held
    /// (ENG-LOC, Budget). A tag no language declares changes nothing, with one warning.
    pub fn set_language(&mut self, tag: &str) {
        if same_tag(tag, self.language()) {
            return;
        }
        let Some(language) = self.languages.iter().find(|l| same_tag(&l.tag, tag)) else {
            log::warn!("no language entry declares `{tag}`, so the language stays as it is");
            return;
        };
        if same_tag(&language.tag, &self.default) {
            self.localizer.set_language(None);
            return;
        }
        let globals: Vec<&str> = self.globals.iter().map(String::as_str).collect();
        let (table, _) = LanguageTable::build(
            LanguageRules::new(&language.tag),
            &sources(&self.files),
            self.localizer.defaults(),
            &globals,
        );
        self.localizer.set_language(Some(table));
    }

    /// The localizer, which shows messages in the current language.
    pub fn localizer(&mut self) -> &mut Localizer {
        &mut self.localizer
    }

    /// The declared languages whose voice package is installed, in declaration order.
    pub fn installed_voices(&self) -> &[String] {
        &self.voices
    }

    /// Sets the voice language setting's choice.
    pub fn set_voice(&mut self, choice: VoiceChoice) {
        self.voice = choice;
    }

    /// The language whose clips lines play, or `None` for no clips.
    pub fn voice_language(&self) -> Option<String> {
        voice_language(&self.voice, self.language(), &self.voices)
    }

    /// Carries out the language and voice language settings, and gives the voice-over the
    /// voice language when it changed since the last call, or the first time; a clip
    /// already playing plays to its end, and the next line uses the new setting.
    pub fn carry_out(&mut self, targets: &SettingTargets, voice_over: &mut VoiceOver) {
        if let Some(tag) = &targets.language {
            self.set_language(tag);
        }
        self.voice = targets.voice.clone();
        let now = self.voice_language();
        if self.carried.as_ref() != Some(&now) {
            voice_over.set_language(now.as_deref());
            self.carried = Some(now);
        }
    }
}

fn sources(files: &[LangFile]) -> Vec<PoSource<'_>> {
    files
        .iter()
        .map(|f| PoSource {
            path: &f.path,
            text: &f.text,
            own: f.own,
        })
        .collect()
}

/// Registers the language setting, listing every declared language by its name in itself,
/// whose default, for a first start, is the first of the OS's preferred languages `os` that a
/// declared language matches, else the default language; and the voice language setting,
/// listing "same as text", its default, and each language whose voice package is installed.
pub fn register_language_settings(
    settings: &mut Settings<SettingTargets>,
    localization: &Localization,
    os: &[String],
) -> Result<(), SettingsError> {
    let tags: Vec<&str> = localization
        .languages
        .iter()
        .map(|l| l.tag.as_str())
        .collect();
    let first = first_start_language(os, &tags, &localization.default);
    let names = localization
        .languages
        .iter()
        .map(|l| (l.tag.clone(), l.name.clone()))
        .collect();
    let language = SettingDef::choice(LANGUAGE, &tags, &first).shown_as(names);
    settings.register(language, |t: &mut SettingTargets, v| {
        if let SettingValue::Choice(tag) = v {
            t.language = Some(tag.clone());
        }
    })?;
    let voices: Vec<&str> = std::iter::once(SAME_AS_TEXT)
        .chain(localization.voices.iter().map(String::as_str))
        .collect();
    let names = localization
        .voices
        .iter()
        .filter_map(|v| {
            let found = localization.languages.iter().find(|l| same_tag(&l.tag, v));
            found.map(|l| (v.clone(), l.name.clone()))
        })
        .collect();
    let voice = SettingDef::choice(VOICE_LANGUAGE, &voices, SAME_AS_TEXT).shown_as(names);
    settings.register(voice, |t: &mut SettingTargets, v| {
        t.voice = match v {
            SettingValue::Choice(c) if c != SAME_AS_TEXT => VoiceChoice::Language(c.clone()),
            _ => VoiceChoice::SameAsText,
        };
    })
}

#[cfg(test)]
mod tests;
