use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use mudwright_content::{
    KindRegistry, Layer, LogicRegistry, NoValues, declared_languages, po_path, validate_stack,
};
use mudwright_core::WorkerPool;
use mudwright_screens::{LocalizerTexts, SettingType, SettingsView, ShownTexts};
use mudwright_world::{Slot, VoiceOver, VoiceSettings};

use super::*;
use crate::exit::ExitReport;
use crate::states::FatalError;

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

fn file(path: &str, text: String, own: bool) -> (LangFile, String) {
    let path = path.to_owned();
    (LangFile { path, own }, text)
}

/// Waits for the chosen language's table and applies it, as step 2 does.
fn settle(l: &mut Localization, pool: &mut WorkerPool<()>) {
    while l.loading() {
        pool.wait_for_results(1);
        pool.apply_results(&mut (), || true);
        l.apply_loaded();
    }
}

/// Carries out the settings and waits for the chosen language's table.
fn carry_out(l: &mut Localization, targets: &SettingTargets, voice: &mut VoiceOver) {
    let mut pool = WorkerPool::new();
    l.carry_out(targets, voice, &mut pool);
    settle(l, &mut pool);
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
    let files = LangFiles::in_memory(files);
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
    assert_eq!(
        mudwright_screens::choice_text(ShownTexts::keys(), def, "pl"),
        "Polski"
    );

    let mut targets = SettingTargets::default();
    let mut voice = VoiceOver::new(VoiceSettings::default());
    assert_eq!(greeting(&mut l), "Hello");
    choose(&mut settings, &mut targets, LANGUAGE, "pl");
    carry_out(&mut l, &targets, &mut voice);
    assert_eq!(l.language(), "pl");
    assert_eq!(greeting(&mut l), "Cześć");
    choose(&mut settings, &mut targets, LANGUAGE, "de");
    carry_out(&mut l, &targets, &mut voice);
    assert_eq!(greeting(&mut l), "Hallo");
    choose(&mut settings, &mut targets, LANGUAGE, "en");
    carry_out(&mut l, &targets, &mut voice);
    assert_eq!(greeting(&mut l), "Hello");
}

/// A start with the settings file at `dir`: the language setting registered for the OS's
/// preferred languages `os`, the file loaded, and the settings carried out.
fn start(dir: &Dir, os: &[&str]) -> (Localization, Settings<SettingTargets>) {
    let mut l = localization(false, &[]);
    let mut settings = settings(&l, os);
    let mut targets = SettingTargets::default();
    settings.load(&mut targets, &dir.0.join("settings.toml"));
    carry_out(
        &mut l,
        &targets,
        &mut VoiceOver::new(VoiceSettings::default()),
    );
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
    assert_eq!(
        mudwright_screens::choice_text(ShownTexts::keys(), def, "de"),
        "Deutsch"
    );
    assert_eq!(
        mudwright_screens::choice_text(ShownTexts::keys(), def, SAME_AS_TEXT),
        "localization.voice_language.same_as_text"
    );
    assert_eq!(
        settings.value(VOICE_LANGUAGE),
        Some(&SettingValue::Choice(SAME_AS_TEXT.to_owned()))
    );

    let mut targets = SettingTargets::default();
    let mut voice = VoiceOver::new(VoiceSettings::default());
    settings.load(&mut targets, &Dir::new().0.join("settings.toml"));
    carry_out(&mut l, &targets, &mut voice);
    assert_eq!(voice.language(), Some("en"));

    // English text with German voice.
    choose(&mut settings, &mut targets, VOICE_LANGUAGE, "de");
    carry_out(&mut l, &targets, &mut voice);
    assert_eq!(l.language(), "en");
    assert_eq!(greeting(&mut l), "Hello");
    assert_eq!(voice.language(), Some("de"));

    // Setting the voice language to English plays English clips from then on.
    choose(&mut settings, &mut targets, VOICE_LANGUAGE, "en");
    carry_out(&mut l, &targets, &mut voice);
    assert_eq!(voice.language(), Some("en"));

    // Same as text follows the text language.
    choose(&mut settings, &mut targets, VOICE_LANGUAGE, SAME_AS_TEXT);
    choose(&mut settings, &mut targets, LANGUAGE, "de");
    carry_out(&mut l, &targets, &mut voice);
    assert_eq!(voice.language(), Some("de"));
}

#[test]
fn the_default_language_comes_first_and_an_undeclared_tag_changes_nothing() {
    let mut l = localization(true, &[]);
    assert_eq!(l.default_language(), "en");
    l.set_language("pt", &mut WorkerPool::<()>::new());
    assert_eq!(l.language(), "en");
    let declared = vec![Language {
        tag: "de".to_owned(),
        name: "Deutsch".to_owned(),
    }];
    let l = Localization::new(
        "en",
        declared,
        DefaultMessages::new(),
        LangFiles::none(),
        Vec::new(),
        true,
    );
    let tags: Vec<&str> = l.languages().iter().map(|g| g.tag.as_str()).collect();
    assert_eq!(tags, ["en", "de"]);
}

const MIB: usize = 1 << 20;
/// Messages in a big test table: with the texts below, about 11 MiB per language.
const BIG: usize = 19_000;

fn english(i: usize) -> String {
    format!("Message {i} of the test game, long enough that its table weighs what a real one does")
}

/// A big PO file for `tag` with the keys of [`big_defaults`].
fn big_po(tag: &str) -> String {
    let mut out = format!("msgid \"\"\nmsgstr \"\"\n\"Language: {tag}\\n\"\n\n");
    for i in 0..BIG {
        out.push_str(&format!(
            "msgctxt \"text.m{i}\"\nmsgid \"{}\"\nmsgstr \"[{tag}] Nachricht {i} des Testspiels, \
             lang genug, dass ihre Tabelle so viel wiegt wie eine echte\"\n\n",
            english(i)
        ));
    }
    out
}

fn big_defaults() -> DefaultMessages {
    let mut defaults = DefaultMessages::new();
    for i in 0..BIG {
        defaults
            .insert("game", &format!("text.m{i}"), &english(i))
            .unwrap();
    }
    defaults
}

fn declared(tags: &[&str]) -> Vec<Language> {
    tags.iter()
        .map(|&tag| Language {
            tag: tag.to_owned(),
            name: tag.to_owned(),
        })
        .collect()
}

/// The localization of a game with big tables for `tags` after English, whose files are
/// generated when read; every read is counted in `reads`.
fn big(tags: &[&str], reads: &Arc<std::sync::Mutex<Vec<String>>>) -> Localization {
    let list = tags
        .iter()
        .map(|t| LangFile {
            path: format!("lang/{t}/game.po"),
            own: true,
        })
        .collect();
    let reads = Arc::clone(reads);
    let files = LangFiles::new(list, move |path| {
        reads.lock().unwrap().push(path.to_owned());
        let (tag, _) = po_path(path).unwrap();
        Ok(big_po(tag))
    });
    let mut languages = declared(&["en"]);
    languages.extend(declared(tags));
    Localization::new("en", languages, big_defaults(), files, Vec::new(), false)
}

fn shown(l: &mut Localization, i: usize) -> String {
    l.localizer()
        .format("game", &format!("text.m{i}"), &NoValues, &NoValues)
}

// req: ENG-LOC-012
#[test]
fn a_switch_to_a_language_with_a_10_mib_table_changes_every_string_within_half_a_second() {
    let reads = Arc::default();
    let mut l = big(&["de"], &reads);
    let mut pool = WorkerPool::<()>::new();
    // The strings a screen shows, as many as ENG-UI's budget scene has.
    let visible: Vec<usize> = (0..500).map(|i| i * (BIG / 500)).collect();
    assert!(visible.iter().all(|&i| shown(&mut l, i) == english(i)));

    let start = Instant::now();
    l.set_language("de", &mut pool);
    // Until the table arrives, the previous language shows.
    assert_eq!(l.language(), "en");
    // The frames that follow: step 2 applies what arrived, then the screens are drawn.
    loop {
        pool.wait_for_results(1);
        pool.apply_results(&mut (), || true);
        if l.apply_loaded() {
            break;
        }
    }
    let german = visible
        .iter()
        .all(|&i| shown(&mut l, i).starts_with("[de] Nachricht"));
    let elapsed = start.elapsed();
    assert!(german);
    assert_eq!(l.language(), "de");
    let bytes = l.memory()[1].bytes;
    assert!((10 * MIB..16 * MIB).contains(&bytes), "{bytes} bytes");
    assert!(elapsed.as_secs_f64() <= 0.5, "the switch took {elapsed:?}");
}

// req: ENG-LOC-013
#[test]
fn only_the_current_and_the_default_languages_tables_are_in_memory() {
    let reads = Arc::default();
    let mut l = big(&["de", "fr", "it", "pl"], &reads);
    let mut pool = WorkerPool::<()>::new();
    let tags =
        |l: &Localization| -> Vec<String> { l.memory().into_iter().map(|m| m.tag).collect() };
    assert_eq!(tags(&l), ["en"]);

    // A switch superseded before its table arrives never shows, and its table is dropped.
    l.set_language("fr", &mut pool);
    l.set_language("de", &mut pool);
    settle(&mut l, &mut pool);
    assert_eq!(l.language(), "de");
    let memory = l.memory();
    let tags_now: Vec<&str> = memory.iter().map(|m| m.tag.as_str()).collect();
    assert_eq!(tags_now, ["en", "de"]);
    assert!(memory.iter().all(|m| m.bytes >= 10 * MIB), "{memory:?}");
    // Only the chosen languages' files were read, never Italian or Polish.
    let read = reads.lock().unwrap().clone();
    assert!(
        read.iter()
            .all(|p| p == "lang/fr/game.po" || p == "lang/de/game.po"),
        "{read:?}"
    );

    // A switch frees the previous table once the new one shows.
    l.set_language("pl", &mut pool);
    settle(&mut l, &mut pool);
    assert_eq!(tags(&l), ["en", "pl"]);
    // Back to the default language, only its messages stay.
    l.set_language("en", &mut pool);
    assert_eq!(tags(&l), ["en"]);
}

// req: ENG-LOC-021
#[test]
fn a_changed_po_file_applies_without_a_restart_within_a_second() {
    let dir = Dir::new();
    let po_file = dir.0.join("lang/de/game.po");
    std::fs::create_dir_all(po_file.parent().unwrap()).unwrap();
    std::fs::write(&po_file, po("de", "Hallo")).unwrap();
    std::fs::create_dir_all(dir.0.join("lang/fr")).unwrap();
    let mut defaults = DefaultMessages::new();
    defaults.insert("game", "text.greeting", "Hello").unwrap();
    let files = LangFiles::under(&dir.0, true);
    let languages = declared(&["en", "de", "fr"]);
    let mut l = Localization::new("en", languages, defaults, files, Vec::new(), true)
        .watching(&dir.0, true);
    let mut pool = WorkerPool::<()>::new();
    let greeting = |l: &mut Localization| {
        l.localizer()
            .format("game", "text.greeting", &NoValues, &NoValues)
    };
    l.set_language("de", &mut pool);
    settle(&mut l, &mut pool);
    assert_eq!(greeting(&mut l), "Hallo");

    // A file of a language not shown is read when that language is chosen.
    std::fs::write(dir.0.join("lang/fr/game.po"), po("fr", "Bonjour")).unwrap();
    assert!(!l.poll(Instant::now(), &mut pool));
    assert!(!l.loading());

    // The steps below advance a synthetic clock; the watch's real interval is what bounds the 1 s.
    assert!(POLL_INTERVAL <= Duration::from_millis(500));
    // The translator saves one changed German translation.
    let saved = Instant::now();
    std::fs::write(&po_file, po("de", "Servus")).unwrap();
    let mut now = saved + POLL_INTERVAL;
    while !l.poll(now, &mut pool) {
        assert!(
            saved.elapsed().as_secs_f64() < 1.0,
            "the change wasn't seen"
        );
        now += POLL_INTERVAL;
    }
    // Until the new table arrives, the previous one shows.
    assert_eq!(greeting(&mut l), "Hallo");
    settle(&mut l, &mut pool);
    assert_eq!(greeting(&mut l), "Servus");
    assert!(
        saved.elapsed().as_secs_f64() <= 1.0,
        "it took {:?}",
        saved.elapsed()
    );

    l.set_language("fr", &mut pool);
    settle(&mut l, &mut pool);
    assert_eq!(greeting(&mut l), "Bonjour");
}

// req: ENG-LOC-001
#[test]
fn the_main_loops_localization_shows_the_engines_messages_and_the_contents_texts() {
    let dir = Dir::new();
    let lang = dir.0.join("lang/de");
    std::fs::create_dir_all(&lang).unwrap();
    std::fs::write(lang.join("game.po"), po("de", "Hallo")).unwrap();
    let engine = "msgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n\n\
        msgctxt \"text.menu_quit\"\nmsgid \"Quit\"\nmsgstr \"Beenden\"\n";
    std::fs::write(lang.join("engine.po"), engine).unwrap();
    let kinds = KindRegistry::with_engine_kinds();
    let files = vec![("game.toml".to_owned(), GAME.to_owned())];
    let (store, errors) = ContentStore::load(files, &kinds, &LogicRegistry::new());
    assert!(errors.is_empty(), "{errors:?}");
    let asked = RefCell::new(Vec::new());
    let mut l = Localization::for_content("en", Some((&store, &kinds, &dir.0)), &[], |tags| {
        asked
            .borrow_mut()
            .extend(tags.iter().map(|&t| t.to_owned()));
        vec!["de".to_owned()]
    });
    assert_eq!(*asked.borrow(), ["en", "de"]);
    assert_eq!(l.installed_voices(), ["de"]);
    let shown = |l: &mut Localization| {
        let texts = LocalizerTexts::new(l.localizer(), &NoValues);
        let t = ShownTexts::new(&texts);
        (t.engine("text.menu_quit"), t.content("text.greeting"))
    };
    assert_eq!(shown(&mut l), ("Quit".to_owned(), "Hello".to_owned()));

    let targets = SettingTargets {
        language: Some("de".to_owned()),
        ..SettingTargets::default()
    };
    let mut pool = WorkerPool::new();
    l.carry_out_language(&targets, &mut pool);
    settle(&mut l, &mut pool);
    assert_eq!(shown(&mut l), ("Beenden".to_owned(), "Hallo".to_owned()));

    // Without content, the engine's messages show in the default language.
    let mut l = Localization::for_content("en", None, &[], |_| Vec::new());
    assert_eq!(l.languages().len(), 1);
    assert_eq!(shown(&mut l).0, "Quit");
}

/// A PO file of `language` that translates every message of the `engine` root to itself
/// with `@` before it (ENG-LOC-001's test language).
fn prefixed_engine_po(language: &str) -> String {
    let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let mut po = format!("msgid \"\"\nmsgstr \"\"\n\"Language: {language}\\n\"\n");
    let all = STARTUP_TEXTS
        .iter()
        .chain(SCREEN_TEXTS)
        .chain(crate::SETTINGS_TEXTS)
        .chain(crate::EXIT_TEXTS);
    for &(key, text) in all {
        let (k, t) = (quote(key), quote(text));
        po.push_str(&format!(
            "\nmsgctxt \"{k}\"\nmsgid \"{t}\"\nmsgstr \"@{t}\"\n"
        ));
    }
    po
}

// req: ENG-LOC-001
#[test]
fn every_engine_setting_shows_its_page_label_and_choices_as_engine_messages() {
    let dir = Dir::new();
    let lang = dir.0.join("lang/de");
    std::fs::create_dir_all(&lang).unwrap();
    std::fs::write(lang.join("engine.po"), prefixed_engine_po("de")).unwrap();
    let kinds = KindRegistry::with_engine_kinds();
    let files = vec![("game.toml".to_owned(), GAME.to_owned())];
    let (store, errors) = ContentStore::load(files, &kinds, &LogicRegistry::new());
    assert!(errors.is_empty(), "{errors:?}");
    let mut l = Localization::for_content("en", Some((&store, &kinds, &dir.0)), &[], |_| {
        vec!["de".to_owned()]
    });
    let mut settings = Settings::new();
    crate::register_engine_settings(&mut settings).unwrap();
    register_language_settings(&mut settings, &l, &[]).unwrap();
    let targets = SettingTargets {
        language: Some("de".to_owned()),
        ..SettingTargets::default()
    };
    let mut pool = WorkerPool::new();
    l.carry_out_language(&targets, &mut pool);
    settle(&mut l, &mut pool);

    // What the settings screen shows of each page and setting: the page's title, the
    // setting's label, and each choice of a cycle (ENG-UI, Settings mechanism).
    let texts = LocalizerTexts::new(l.localizer(), &NoValues);
    let t = ShownTexts::new(&texts);
    let mut shown = Vec::new();
    for category in settings.categories() {
        shown.push(t.either(&mudwright_screens::category_key(category)));
    }
    let mut names = Vec::new();
    for def in settings.defs() {
        names.extend(def.shown.iter().map(|(_, name)| name.clone()));
        shown.push(t.either(&def.label));
        if let SettingType::Choice(choices) = &def.ty {
            for c in choices {
                shown.push(mudwright_screens::choice_text(t, def, c));
            }
        }
    }
    // Every page of the engine's settings is there, the language page among them.
    for page in ["@Audio", "@Display", "@Graphics", "@Language", "@Subtitles"] {
        assert!(shown.iter().any(|s| s == page), "{page} in {shown:?}");
    }
    assert!(shown.iter().any(|s| s == "@Same as text"), "{shown:?}");
    // The only texts without the prefix are the languages' names in themselves.
    assert_eq!(names, ["English", "Deutsch", "Deutsch"]);
    let unprefixed: Vec<&String> = shown
        .iter()
        .filter(|s| !s.starts_with('@') && !names.contains(s))
        .collect();
    assert_eq!(unprefixed, Vec::<&String>::new());
}

// req: ENG-LOC-001
#[test]
fn exits_reports_show_as_messages_but_a_manual_saves_name() {
    let dir = Dir::new();
    let lang = dir.0.join("lang/de");
    std::fs::create_dir_all(&lang).unwrap();
    std::fs::write(lang.join("engine.po"), prefixed_engine_po("de")).unwrap();
    std::fs::write(lang.join("game.po"), po("de", "@Hallo")).unwrap();
    let kinds = KindRegistry::with_engine_kinds();
    let files = vec![("game.toml".to_owned(), GAME.to_owned())];
    let (store, errors) = ContentStore::load(files, &kinds, &LogicRegistry::new());
    assert!(errors.is_empty(), "{errors:?}");
    let mut l = Localization::for_content("en", Some((&store, &kinds, &dir.0)), &[], |_| {
        vec!["de".to_owned()]
    });
    let targets = SettingTargets {
        language: Some("de".to_owned()),
        ..SettingTargets::default()
    };
    let mut pool = WorkerPool::new();
    l.carry_out_language(&targets, &mut pool);
    settle(&mut l, &mut pool);

    let texts = LocalizerTexts::new(l.localizer(), &NoValues);
    let t = ShownTexts::new(&texts);
    let shown = |r: ExitReport| r.shown(t);
    // Each save that wasn't written, named by its kind's message or its file name.
    assert_eq!(
        shown(ExitReport::SaveFailed(Slot::Quick)),
        "@The save @Quicksave couldn't be written."
    );
    assert_eq!(
        shown(ExitReport::SaveDropped(Slot::Auto)),
        "@The save @Autosave wasn't written."
    );
    assert_eq!(
        shown(ExitReport::SaveFailed(Slot::NewManual)),
        "@The save @Save couldn't be written."
    );
    assert_eq!(
        shown(ExitReport::SaveDropped(Slot::Manual("slot3".to_owned()))),
        "@The save slot3 wasn't written."
    );
    // The facade's fatal error, with render's description of the failure as its cause.
    assert_eq!(
        shown(ExitReport::Fatal(crate::gpu_failure(
            "the GPU device was lost"
        ))),
        "@The graphics device failed, so the game has to close: the GPU device was lost"
    );
    // A game's fatal error shows its key from the active content.
    assert_eq!(
        shown(ExitReport::Fatal(FatalError::new("text.greeting"))),
        "@Hallo"
    );
}
