use super::*;

const GERMAN: &str = "msgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n\n\
    msgctxt \"text.startup_already_running\"\n\
    msgid \"the game is already running with the user data folder {path}\"\n\
    msgstr \"Das Spiel läuft bereits mit dem Benutzerdatenordner {path}\"\n\n\
    #, fuzzy\n\
    msgctxt \"text.startup_window\"\n\
    msgid \"the window can't be created\"\n\
    msgstr \"Das Fenster kann nicht erstellt werden: {cause}\"\n\n\
    msgctxt \"text.startup_sdl_init\"\n\
    msgid \"SDL failed to initialize: {cause}\"\n\
    msgstr \"SDL: {reason}\"\n\n\
    msgctxt \"text.startup_no_display\"\n\
    msgid \"no display server is reachable: {cause}\"\n\
    msgstr \"\"\n";

const FRENCH: &str = "msgid \"\"\nmsgstr \"\"\n\"Language: fr\\n\"\n\n\
    msgctxt \"text.startup_already_running\"\n\
    msgid \"the game is already running with the user data folder {path}\"\n\
    msgstr \"le jeu tourne déjà avec le dossier {path}\"\n";

fn translations() -> Vec<StartupTranslation> {
    vec![
        StartupTranslation {
            tag: "de",
            po: GERMAN,
        },
        StartupTranslation {
            tag: "fr",
            po: FRENCH,
        },
    ]
}

fn running(messages: &StartupMessages) -> String {
    messages.platform_error(&PlatformError::AlreadyRunning {
        path: "/data".into(),
    })
}

struct Dir(std::path::PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-startup-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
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

// req: ENG-PLAT-053
#[test]
fn the_saved_language_wins_then_the_os_language_then_the_default() {
    let t = translations();
    let os = |tags: &[&str]| tags.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    assert_eq!(
        startup_language(Some("de"), &os(&["fr-FR"]), "en", &t),
        "de"
    );
    assert_eq!(startup_language(None, &os(&["de-DE"]), "en", &t), "de");
    // The first OS language a translation or the default matches.
    assert_eq!(
        startup_language(None, &os(&["pl-PL", "fr-FR", "de-DE"]), "en", &t),
        "fr"
    );
    assert_eq!(startup_language(None, &os(&["pl-PL"]), "en", &t), "en");
    assert_eq!(startup_language(None, &[], "en", &t), "en");
}

// req: ENG-PLAT-053
#[test]
fn only_the_language_is_read_from_the_settings_file_and_an_unreadable_one_gives_none() {
    let dir = Dir::new();
    let path = dir.0.join("settings.toml");
    assert_eq!(saved_language(&path), None);
    std::fs::write(
        &path,
        "[localization]\nlanguage = \"de\"\n\n[display]\nwindow_mode = 3\n",
    )
    .unwrap();
    assert_eq!(saved_language(&path).as_deref(), Some("de"));
    std::fs::write(&path, "[localization\nlanguage = \"de\"").unwrap();
    assert_eq!(saved_language(&path), None);
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert_eq!(saved_language(&path), None);
}

// req: ENG-PLAT-053
#[test]
fn messages_show_the_translation_else_the_default_languages_else_english() {
    let t = translations();
    let german = StartupMessages::new("de", "en", &t);
    assert_eq!(
        running(&german),
        "Das Spiel läuft bereits mit dem Benutzerdatenordner /data"
    );
    // A stale translation still shows.
    let window = PlatformError::Window {
        cause: "no GPU".to_owned(),
    };
    assert_eq!(
        german.platform_error(&window),
        "Das Fenster kann nicht erstellt werden: no GPU"
    );
    // A translation naming a value nobody passes, and an empty one, fall back to English.
    let sdl = PlatformError::SdlInit {
        cause: "x".to_owned(),
    };
    assert_eq!(german.platform_error(&sdl), "SDL failed to initialize: x");
    let display = PlatformError::NoDisplay {
        cause: "x".to_owned(),
    };
    assert_eq!(
        german.platform_error(&display),
        "no display server is reachable: x"
    );
    // A language without a translation shows the default language's, here English.
    assert_eq!(
        running(&StartupMessages::new("pl", "en", &t)),
        "the game is already running with the user data folder /data"
    );
    // A game whose default language is French shows French where German lacks a message.
    let french_game = StartupMessages::new("pl", "fr", &t);
    assert_eq!(
        running(&french_game),
        "le jeu tourne déjà avec le dossier /data"
    );
    assert_eq!(
        StartupMessages::new("de", "fr", &t).platform_error(&sdl),
        "SDL failed to initialize: x"
    );
}

// req: ENG-PLAT-053
#[test]
fn the_export_writes_every_startup_message_with_its_values() {
    let texts = engine_export_texts();
    // The startup messages come first, then the screens' and the settings' (ENG-LOC-001).
    let screens = mudwright_screens::SCREEN_TEXTS;
    let settings = crate::SETTINGS_TEXTS;
    assert_eq!(
        texts.len(),
        STARTUP_TEXTS.len() + screens.len() + settings.len() + crate::EXIT_TEXTS.len()
    );
    assert!(
        texts[..STARTUP_TEXTS.len()]
            .iter()
            .all(|t| t.key.starts_with("text.startup_"))
    );
    let count = texts
        .iter()
        .find(|t| t.key == "text.inventory_count")
        .unwrap();
    assert!(count.notes.iter().any(|n| n == "values: count"));
    let running = texts
        .iter()
        .find(|t| t.key == "text.startup_already_running")
        .unwrap();
    assert!(running.notes.iter().any(|n| n == "values: path"));
    for (key, text) in STARTUP_TEXTS {
        assert!(parse_message(text).is_ok(), "{key}");
    }
}

// req: ENG-LOC-001
#[test]
fn a_missing_or_damaged_required_package_shows_a_startup_message_naming_it() {
    use mudwright_assets::{PackageError, RequiredPackageError, ShippedPackage, open_shipped};
    // The test language prefixes every startup message.
    let mut po = String::from("msgid \"\"\nmsgstr \"\"\n\"Language: de\\n\"\n");
    for (key, text) in STARTUP_TEXTS {
        let text = text.replace('"', "\\\"");
        po.push_str(&format!(
            "\nmsgctxt \"{key}\"\nmsgid \"{text}\"\nmsgstr \"@{text}\"\n"
        ));
    }
    let t = [StartupTranslation {
        tag: "de",
        po: Box::leak(po.into_boxed_str()),
    }];
    let german = StartupMessages::new("de", "en", &t);
    // A package that isn't there, as boot meets it.
    let install = std::env::temp_dir().join(format!("mudwright-no-install-{}", std::process::id()));
    let shipped = [ShippedPackage {
        name: "base.mwp".to_owned(),
        required: true,
    }];
    let Err(missing) = open_shipped(&install, &shipped) else {
        panic!("a missing required package opens");
    };
    let text = german.package_error(&missing);
    assert!(text.starts_with("@the game file "), "{text}");
    assert!(text.contains("base.mwp"), "{text}");
    let package = std::path::PathBuf::from("base.mwp");
    let damaged = RequiredPackageError(PackageError::Damaged {
        package: package.clone(),
        problem: "bad magic".to_owned(),
    });
    assert_eq!(
        german.package_error(&damaged),
        "@the game file base.mwp is damaged: bad magic"
    );
    let corrupt = RequiredPackageError(PackageError::Corrupt {
        asset: "tex/a".to_owned(),
        package,
    });
    assert_eq!(
        german.package_error(&corrupt),
        "@the game file base.mwp is damaged: the asset `tex/a` fails its checksum"
    );
}
