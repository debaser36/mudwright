use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::{AssetId, CookedAsset, KindId, ShippedPackage, open_shipped, write_package};

use super::*;
use crate::testlog::{capture_log, take_logged};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-choice-{}-{}",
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

fn asset(name: &str) -> CookedAsset {
    CookedAsset {
        id: AssetId::of(name),
        name: name.to_owned(),
        kind: KindId::of("sound"),
        parts: vec![vec![1, 2, 3, 4]],
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: true,
    }
}

/// Writes a package of the named assets into `dir`.
fn package(dir: &Path, file: &str, assets: &[&str]) {
    let assets: Vec<_> = assets.iter().map(|a| asset(a)).collect();
    write_package(&dir.join(file), &assets).unwrap();
}

fn shipped(name: &str, required: bool) -> ShippedPackage {
    ShippedPackage {
        name: name.to_owned(),
        required,
    }
}

fn os(tags: &[&str]) -> Vec<String> {
    tags.iter().map(|t| (*t).to_owned()).collect()
}

// req: ENG-LOC-022
#[test]
fn a_first_start_takes_the_os_language_a_declared_language_matches_else_the_default() {
    let declared = ["en", "de"];
    assert_eq!(first_start_language(&os(&["de-DE"]), &declared, "en"), "de");
    assert_eq!(first_start_language(&os(&["fr-FR"]), &declared, "en"), "en");
    assert_eq!(first_start_language(&os(&["fr"]), &declared, "en"), "en");
    assert_eq!(first_start_language(&[], &declared, "en"), "en");
    // An exact tag wins over a primary subtag; tags compare without regard to case or `_`.
    let regional = ["de", "de-AT", "en"];
    assert_eq!(
        first_start_language(&os(&["de_at"]), &regional, "en"),
        "de-AT"
    );
    assert_eq!(first_start_language(&os(&["de-CH"]), &regional, "en"), "de");
    // The OS's preferred languages are tried in order of preference.
    assert_eq!(
        first_start_language(&os(&["fr-FR", "de-DE"]), &declared, "en"),
        "de"
    );
    assert_eq!(
        first_start_language(&os(&["de-DE", "en-US"]), &declared, "en"),
        "de"
    );
}

// req: ENG-LOC-025
#[test]
fn same_as_text_uses_the_text_languages_voice_package_else_the_first_declared_installed_one() {
    let dir = Dir::new();
    package(&dir.0, "game.pak", &["textures/wood"]);
    package(&dir.0, "voice-de.pak", &["voice/de/game/k3x9qa"]);
    let list = [
        shipped("game.pak", true),
        shipped("voice-de.pak", false),
        shipped("voice-en.pak", false),
    ];
    // The test game declares German, then English; only the German package is installed.
    let declared = ["de", "en"];
    let (stack, _) = open_shipped(&dir.0, &list).unwrap();
    let installed = installed_voices_in(&stack, &declared);
    assert_eq!(installed, ["de"]);
    let same = VoiceChoice::SameAsText;
    assert_eq!(
        voice_language(&same, "en", &installed).as_deref(),
        Some("de")
    );
    assert_eq!(
        voice_language(&same, "de", &installed).as_deref(),
        Some("de")
    );
    assert_eq!(
        voice_options(&installed),
        [VoiceChoice::SameAsText, VoiceChoice::Language("de".into())]
    );

    // Once the English package is installed, English text plays English clips.
    package(&dir.0, "voice-en.pak", &["voice/en/game/k3x9qa"]);
    let (stack, _) = open_shipped(&dir.0, &list).unwrap();
    let installed = installed_voices_in(&stack, &declared);
    assert_eq!(installed, ["de", "en"]);
    assert_eq!(
        voice_language(&same, "en", &installed).as_deref(),
        Some("en")
    );
    // Text in a language without a package takes the first declared installed one.
    assert_eq!(
        voice_language(&same, "pl", &installed).as_deref(),
        Some("de")
    );

    // A test mod that adds Polish and ships clips under `voice/pl/` lists Polish; the
    // language alone, without clips, doesn't.
    let with_pl = ["de", "en", "pl"];
    assert_eq!(installed_voices_in(&stack, &with_pl), ["de", "en"]);
    package(
        &dir.0,
        "mod.pak",
        &["voice/pl/fan_mod/k3x9qa", "lang/pl/game.po"],
    );
    let list = [&list[..], &[shipped("mod.pak", true)]].concat();
    let (stack, _) = open_shipped(&dir.0, &list).unwrap();
    let installed = installed_voices_in(&stack, &with_pl);
    assert_eq!(installed, ["de", "en", "pl"]);
    assert_eq!(
        voice_options(&installed).last(),
        Some(&VoiceChoice::Language("pl".into()))
    );
    let polish = VoiceChoice::Language("pl".into());
    assert_eq!(
        voice_language(&polish, "en", &installed).as_deref(),
        Some("pl")
    );
}

// req: ENG-LOC-019
#[test]
fn a_missing_voice_package_logs_nothing_and_its_language_plays_no_clips() {
    let dir = Dir::new();
    package(&dir.0, "game.pak", &["textures/wood", "lang/de/game.po"]);
    package(&dir.0, "voice-en.pak", &["voice/en/game/k3x9qa"]);
    let list = [
        shipped("game.pak", true),
        shipped("voice-de.pak", false),
        shipped("voice-en.pak", false),
    ];
    capture_log();
    let (stack, _) = open_shipped(&dir.0, &list).unwrap();
    let installed = installed_voices_in(&stack, &["en", "de"]);
    let german = VoiceChoice::Language("de".into());
    assert_eq!(voice_language(&german, "de", &installed), None);
    // The language list doesn't depend on voice packages; the voice list does.
    assert_eq!(
        voice_options(&installed),
        [VoiceChoice::SameAsText, VoiceChoice::Language("en".into())]
    );
    // With no voice package at all, lines play no clips.
    assert_eq!(voice_language(&VoiceChoice::SameAsText, "de", &[]), None);
    assert_eq!(take_logged(), []);
}

#[test]
fn only_assets_under_a_language_folder_count_as_its_voice_package() {
    let paths = [
        "voice/de",
        "voice/de/",
        "voices/en/game/a",
        "voice/EN/game/a",
    ];
    assert_eq!(installed_voices(paths, &["de", "en"]), ["en"]);
}

fn layer(mod_id: Option<&str>, file: &str, text: &str) -> Layer {
    Layer {
        mod_id: mod_id.map(str::to_owned),
        files: vec![(file.to_owned(), text.to_owned())],
    }
}

fn language(id: &str, tag: &str, name: &str) -> String {
    format!("[[language]]\nid = \"{id}\"\ntag = \"{tag}\"\nname = \"{name}\"\n\n")
}

// req: ENG-LOC-015
#[test]
fn a_mods_language_is_declared_after_the_games_in_load_order() {
    let game = format!(
        "{}{}",
        language("german", "de", "Deutsch"),
        language("english", "en", "English")
    );
    let layers = [
        layer(None, "languages.toml", &game),
        layer(
            Some("fan_pl"),
            "fan_pl/a.toml",
            &language("polish", "pl", "Polski"),
        ),
        // A second mod declaring a tag again, spelled otherwise, adds nothing.
        layer(
            Some("again"),
            "again/a.toml",
            &language("polish_2", "PL", "Polnisch"),
        ),
    ];
    let kinds = crate::schema::KindRegistry::with_engine_kinds();
    let report = crate::stack::validate_stack(&layers, &kinds, &crate::logic::LogicRegistry::new());
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    let entries = report.content.entries.values().map(|c| &c.entry);
    let declared = declared_languages(entries, &layers);
    let tags: Vec<(&str, &str)> = declared
        .iter()
        .map(|l| (l.tag.as_str(), l.name.as_str()))
        .collect();
    assert_eq!(
        tags,
        [("de", "Deutsch"), ("en", "English"), ("pl", "Polski")]
    );
}
