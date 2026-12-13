use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, NoValues, declared_languages, validate_stack,
};
use mudwright_screens::{SettingType, SettingsView};
use mudwright_world::{VoiceOver, VoiceSettings};

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-localization-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const GAME: &str = "[[language]]\nid = \"english\"\ntag = \"en\"\nname = \"English\"\n\n\
    [[language]]\nid = \"german\"\ntag = \"de\"\nname = \"Deutsch\"\n\n\
    [[text]]\nid = \"greeting\"\nmessage = \"Hello\"\n";

const POLISH_MOD: &str = "[[language]]\nid = \"polish\"\ntag = \"pl\"\nname = \"Polski\"\n";

fn po(language: &str, text: &str) -> String {
    format!(
        "msgid \"\"\nmsgstr \"\"\n\"Language: {language}\\n\"\n\n\
         msgctxt \"text.greeting\"\nmsgid \"Hello\"\nmsgstr \"{text}\"\n"
    )
}

fn file(path: &str, text: String, own: bool) -> LangFile {
    LangFile {
        path: path.to_owned(),
        text,
        own,
    }
}

/// The test game's localization, with the test mod that adds Polish if `with_mod`, and the
/// voice packages of `voices` installed.
fn localization(with_mod: bool, voices: &[&str]) -> Localization {
    let mut layers = vec![Layer {
        mod_id: None,
        files: vec![("game.toml".to_owned(), GAME.to_owned())],
    }];
    let mut files = vec![file("lang/de/game.po", po("de", "Hallo"), true)];
    if with_mod {
        layers.push(Layer {
            mod_id: Some("fan_pl".to_owned()),
            files: vec![("fan_pl/pl.toml".to_owned(), POLISH_MOD.to_owned())],
        });
        files.push(file("lang/pl/game.po", po("pl", "Cześć"), false));
    }
    let report = validate_stack(
        &layers,
        &KindRegistry::with_engine_kinds(),
        &LogicRegistry::new(),
    );
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    assert!(report.mods.iter().all(|m| m.active), "{:?}", report.mods);
    let entries = report.content.entries.values().map(|c| &c.entry);
    let languages = declared_languages(entries, &layers);
    let voices = voices.iter().map(|&v| v.to_owned()).collect();
    Localization::new("en", languages, report.texts, files, voices, true)
}

fn settings(l: &Localization, os: &[&str]) -> Settings<SettingTargets> {
    let os: Vec<String> = os.iter().map(|&t| t.to_owned()).collect();
    let mut settings = Settings::new();
    register_language_settings(&mut settings, l, &os).unwrap();
    settings
}

fn choices(settings: &Settings<SettingTargets>, name: &str) -> Vec<String> {
    match &settings.def(name).unwrap().ty {
        SettingType::Choice(names) => names.clone(),
        ty => panic!("{name} is a {ty:?}"),
    }
}

fn greeting(l: &mut Localization) -> String {
    l.localizer()
        .format_text("text.greeting", &NoValues, &NoValues)
}

fn choose(
    settings: &mut Settings<SettingTargets>,
    targets: &mut SettingTargets,
    name: &str,
    choice: &str,
) {
    settings
        .set(targets, name, SettingValue::Choice(choice.to_owned()))
        .unwrap();
}

// req: ENG-LOC-015
#[test]
fn a_mods_language_shows_in_the_language_setting_and_choosing_it_shows_its_translations() {
    let plain = localization(false, &[]);
    assert_eq!(choices(&settings(&plain, &[]), LANGUAGE), ["en", "de"]);

    let mut l = localization(true, &[]);
    let mut settings = settings(&l, &[]);
    assert_eq!(choices(&settings, LANGUAGE), ["en", "de", "pl"]);
    // The list shows each language by its name in itself.
    let def = settings.def(LANGUAGE).unwrap();
    assert!(def.shown.contains(&("pl".to_owned(), "Polski".to_owned())));
    assert_eq!(mudwright_screens::choice_text(def, "pl"), "Polski");

    let mut targets = SettingTargets::default();
    let mut voice = VoiceOver::new(VoiceSettings::default());
    assert_eq!(greeting(&mut l), "Hello");
    choose(&mut settings, &mut targets, LANGUAGE, "pl");
    l.carry_out(&targets, &mut voice);
    assert_eq!(l.language(), "pl");
    assert_eq!(greeting(&mut l), "Cześć");
    choose(&mut settings, &mut targets, LANGUAGE, "de");
    l.carry_out(&targets, &mut voice);
    assert_eq!(greeting(&mut l), "Hallo");
    choose(&mut settings, &mut targets, LANGUAGE, "en");
    l.carry_out(&targets, &mut voice);
    assert_eq!(greeting(&mut l), "Hello");
}

/// A start with the settings file at `dir`: the language setting registered for the OS's
/// preferred languages `os`, the file loaded, and the settings carried out.
fn start(dir: &Dir, os: &[&str]) -> (Localization, Settings<SettingTargets>) {
    let mut l = localization(false, &[]);
    let mut settings = settings(&l, os);
    let mut targets = SettingTargets::default();
    settings.load(&mut targets, &dir.0.join("settings.toml"));
    l.carry_out(&targets, &mut VoiceOver::new(VoiceSettings::default()));
    (l, settings)
}

// req: ENG-LOC-022
#[test]
fn a_first_start_shows_the_os_language_if_declared_and_later_starts_the_saved_one() {
    let dir = Dir::new();
    let (mut l, _) = start(&dir, &["de-DE"]);
    assert_eq!(l.language(), "de");
    assert_eq!(greeting(&mut l), "Hallo");

    let (mut l, _) = start(&dir, &["fr-FR"]);
    assert_eq!(l.language(), "en");
    assert_eq!(greeting(&mut l), "Hello");

    // Once the settings file holds a language, the OS's no longer decides.
    let path = dir.0.join("settings.toml");
    let (_, mut settings) = start(&dir, &["de-DE"]);
    settings
        .store(&mut SettingTargets::default(), &path, &mut |_| {})
        .unwrap();
    let (mut l, _) = start(&dir, &["fr-FR"]);
    assert_eq!(l.language(), "de");
    assert_eq!(greeting(&mut l), "Hallo");
}

// req: ENG-LOC-024
#[test]
fn the_voice_language_is_a_setting_apart_from_the_language_and_sets_the_voice_over() {
    let mut l = localization(false, &["en", "de"]);
    let mut settings = settings(&l, &[]);
    assert_eq!(
        choices(&settings, VOICE_LANGUAGE),
        [SAME_AS_TEXT, "en", "de"]
    );
    let def = settings.def(VOICE_LANGUAGE).unwrap();
    assert_eq!(mudwright_screens::choice_text(def, "de"), "Deutsch");
    assert_eq!(
        mudwright_screens::choice_text(def, SAME_AS_TEXT),
        "localization.voice_language.same_as_text"
    );
    assert_eq!(
        settings.value(VOICE_LANGUAGE),
        Some(&SettingValue::Choice(SAME_AS_TEXT.to_owned()))
    );

    let mut targets = SettingTargets::default();
    let mut voice = VoiceOver::new(VoiceSettings::default());
    settings.load(&mut targets, &Dir::new().0.join("settings.toml"));
    l.carry_out(&targets, &mut voice);
    assert_eq!(voice.language(), Some("en"));

    // English text with German voice.
    choose(&mut settings, &mut targets, VOICE_LANGUAGE, "de");
    l.carry_out(&targets, &mut voice);
    assert_eq!(l.language(), "en");
    assert_eq!(greeting(&mut l), "Hello");
    assert_eq!(voice.language(), Some("de"));

    // Setting the voice language to English plays English clips from then on.
    choose(&mut settings, &mut targets, VOICE_LANGUAGE, "en");
    l.carry_out(&targets, &mut voice);
    assert_eq!(voice.language(), Some("en"));

    // Same as text follows the text language.
    choose(&mut settings, &mut targets, VOICE_LANGUAGE, SAME_AS_TEXT);
    choose(&mut settings, &mut targets, LANGUAGE, "de");
    l.carry_out(&targets, &mut voice);
    assert_eq!(voice.language(), Some("de"));
}

#[test]
fn the_default_language_comes_first_and_an_undeclared_tag_changes_nothing() {
    let mut l = localization(true, &[]);
    assert_eq!(l.default_language(), "en");
    l.set_language("pt");
    assert_eq!(l.language(), "en");
    let declared = vec![Language {
        tag: "de".to_owned(),
        name: "Deutsch".to_owned(),
    }];
    let l = Localization::new(
        "en",
        declared,
        DefaultMessages::new(),
        Vec::new(),
        Vec::new(),
        true,
    );
    let tags: Vec<&str> = l.languages().iter().map(|g| g.tag.as_str()).collect();
    assert_eq!(tags, ["en", "de"]);
}
