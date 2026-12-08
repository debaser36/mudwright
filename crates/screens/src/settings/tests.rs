use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use log::Level;
use mudwright_platform::temporary_path;

use super::*;

/// What the test settings change: each apply call in order.
#[derive(Default)]
struct Machine {
    applied: Vec<(String, SettingValue)>,
}

impl Machine {
    fn last(&self, name: &str) -> Option<&SettingValue> {
        self.applied
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v)
    }
}

const MODE: &str = "platform.window.mode";
const MUSIC: &str = "audio.volume.music";
const MASTER: &str = "audio.volume.master";
const CAP: &str = "platform.frame_cap";
const SUBTITLES: &str = "ui.subtitles.show";
const HINTS: &str = "game.hints";

fn settings() -> Settings<Machine> {
    let mut s = Settings::new();
    for def in [
        SettingDef::choice(MODE, &["windowed", "borderless"], "windowed").risky(),
        SettingDef::decimal(MUSIC, 0.0, 1.0, 0.05, 1.0),
        SettingDef::decimal(MASTER, 0.0, 1.0, 0.05, 1.0),
        SettingDef::whole(CAP, 20, 500, 1, 144),
        SettingDef::toggle(SUBTITLES, true),
        SettingDef::toggle(HINTS, true).category("gameplay"),
    ] {
        let name = def.name.clone();
        s.register(def, move |m: &mut Machine, v: &SettingValue| {
            m.applied.push((name.clone(), v.clone()));
        })
        .unwrap();
    }
    s
}

fn choice(name: &str) -> SettingValue {
    SettingValue::Choice(name.to_owned())
}

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-settings-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn file(&self) -> PathBuf {
        self.0.join(SETTINGS_FILE)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const FRAME: Duration = Duration::from_nanos(16_666_667);

// req: ENG-UI-027
#[test]
fn a_risky_change_reverts_15_s_later_without_confirmation() {
    let mut m = Machine::default();
    let mut s = settings();
    assert_eq!(
        s.set(&mut m, MODE, choice("borderless")),
        Ok(Change::AwaitsConfirmation)
    );
    assert_eq!(m.last(MODE), Some(&choice("borderless")));
    let mut waited = Duration::ZERO;
    while !s.advance(&mut m, FRAME) {
        waited += FRAME;
        assert_eq!(s.confirmation().unwrap().name, MODE);
        assert_eq!(s.confirmation().unwrap().left, CONFIRM_TIME - waited);
        assert!(waited < Duration::from_secs(16), "never reverted");
    }
    waited += FRAME;
    let secs = waited.as_secs_f64();
    assert!((secs - 15.0).abs() <= 0.1, "reverted after {secs} s");
    assert_eq!(s.get(MODE), Some(&choice("windowed")));
    assert_eq!(m.last(MODE), Some(&choice("windowed")));
    assert_eq!(s.confirmation(), None);
}

// req: ENG-UI-027
#[test]
fn confirming_within_15_s_keeps_a_risky_change() {
    let mut m = Machine::default();
    let mut s = settings();
    s.set(&mut m, MODE, choice("borderless")).unwrap();
    for _ in 0..60 * 14 {
        assert!(!s.advance(&mut m, FRAME));
    }
    s.confirm();
    for _ in 0..60 * 20 {
        assert!(!s.advance(&mut m, FRAME));
    }
    assert_eq!(s.get(MODE), Some(&choice("borderless")));
    assert_eq!(m.applied, [(MODE.to_owned(), choice("borderless"))]);
}

// req: ENG-UI-027
#[test]
fn quitting_5_s_after_a_risky_change_stores_the_previous_value() {
    let dir = Dir::new();
    let mut m = Machine::default();
    let mut s = settings();
    s.set(&mut m, MODE, choice("borderless")).unwrap();
    for _ in 0..60 * 5 {
        s.advance(&mut m, FRAME);
    }
    // Exit reverts before it writes.
    s.store(&mut m, &dir.file(), &mut |_| {}).unwrap();
    assert_eq!(m.last(MODE), Some(&choice("windowed")));
    let text = std::fs::read_to_string(dir.file()).unwrap();
    let table: Table = text.parse().unwrap();
    assert_eq!(
        table["platform"]["window"]["mode"].as_str(),
        Some("windowed")
    );

    // The file text never holds a change still waiting for confirmation.
    s.set(&mut m, MODE, choice("borderless")).unwrap();
    assert!(s.to_toml().contains("mode = \"windowed\""));
}

// req: ENG-UI-028
#[test]
fn changed_settings_come_back_after_a_restart() {
    let dir = Dir::new();
    let mut m = Machine::default();
    let mut s = settings();
    assert!(s.load(&mut m, &dir.file()).is_empty());
    s.set(&mut m, MUSIC, SettingValue::Decimal(0.5)).unwrap();
    s.set(&mut m, CAP, SettingValue::Whole(60)).unwrap();
    s.set(&mut m, HINTS, SettingValue::Toggle(false)).unwrap();
    s.store(&mut m, &dir.file(), &mut |_| {}).unwrap();

    // A restart: new subsystems, a new registry, and the file.
    let mut m = Machine::default();
    let mut s = settings();
    assert!(s.load(&mut m, &dir.file()).is_empty());
    for (name, value) in [
        (MUSIC, SettingValue::Decimal(0.5)),
        (CAP, SettingValue::Whole(60)),
        (HINTS, SettingValue::Toggle(false)),
    ] {
        assert_eq!(s.get(name), Some(&value));
        // Loading applies each value once.
        assert_eq!(m.last(name), Some(&value));
    }
    assert_eq!(m.applied.len(), 6);
    assert_eq!(s.get(MASTER), Some(&SettingValue::Decimal(1.0)));
}

// req: ENG-UI-029
#[test]
fn an_invalid_value_and_an_unknown_name_are_dropped_with_warnings() {
    let dir = Dir::new();
    std::fs::write(
        dir.file(),
        "[audio.volume]\nmusic = 1.5\nmaster = 0.25\ncowbell = 0.3\n\n\
         [platform.window]\nmode = \"borderless\"\n\n[ui.subtitles]\nshow = false\n",
    )
    .unwrap();
    crate::testlog::capture();
    let mut m = Machine::default();
    let mut s = settings();
    let warnings = s.load(&mut m, &dir.file());
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert!(warnings.contains(&SettingsWarning::Invalid {
        name: MUSIC.to_owned(),
        value: "1.5".to_owned()
    }));
    assert!(warnings.contains(&SettingsWarning::Unknown("audio.volume.cowbell".to_owned())));
    let logged = crate::testlog::logged(Level::Warn);
    assert_eq!(logged.len(), 2, "{logged:?}");
    assert!(logged.iter().any(|l| l.contains(MUSIC)));
    assert!(logged.iter().any(|l| l.contains("audio.volume.cowbell")));
    assert_eq!(s.get(MUSIC), Some(&SettingValue::Decimal(1.0)));
    assert_eq!(s.get(MASTER), Some(&SettingValue::Decimal(0.25)));
    assert_eq!(s.get(MODE), Some(&choice("borderless")));
    assert_eq!(s.get(SUBTITLES), Some(&SettingValue::Toggle(false)));
}

// req: ENG-UI-029
#[test]
fn a_file_that_is_not_toml_gives_every_default_with_one_warning() {
    let dir = Dir::new();
    std::fs::write(dir.file(), "[audio.volume\nmusic = 0.5\n").unwrap();
    let mut m = Machine::default();
    let mut s = settings();
    let warnings = s.load(&mut m, &dir.file());
    assert_eq!(warnings.len(), 1);
    assert!(matches!(&warnings[0], SettingsWarning::Unreadable { .. }));
    assert_eq!(s.get(MUSIC), Some(&SettingValue::Decimal(1.0)));
    assert_eq!(m.applied.len(), 6);
}

/// Set in the child process of the test below: the settings file to write before ending.
const CHILD: &str = "MUDWRIGHT_SETTINGS_CHILD";
/// The child's exit code once its hook ended it.
const ENDED: i32 = 86;

// req: ENG-UI-030
#[test]
fn a_process_ended_during_the_write_leaves_the_settings_as_before() {
    if let Ok(file) = std::env::var(CHILD) {
        // The child: change the music volume and end while the new file is being written.
        let file = PathBuf::from(file);
        let mut m = Machine::default();
        let mut s = settings();
        s.load(&mut m, &file);
        s.set(&mut m, MUSIC, SettingValue::Decimal(0.75)).unwrap();
        let _ = s.store(&mut m, &file, &mut |step| {
            if matches!(step, ReplaceStep::Written(_)) {
                std::process::exit(ENDED);
            }
        });
        unreachable!("the hook ends the process");
    }
    let dir = Dir::new();
    let mut m = Machine::default();
    let mut s = settings();
    s.set(&mut m, MUSIC, SettingValue::Decimal(0.25)).unwrap();
    s.store(&mut m, &dir.file(), &mut |_| {}).unwrap();

    let out = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "settings::tests::a_process_ended_during_the_write_leaves_the_settings_as_before",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, dir.file())
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(ENDED),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The child got as far as writing the new file beside the old one.
    let tmp = std::fs::read_to_string(temporary_path(&dir.file())).unwrap();
    assert!(tmp.contains("music = 0.75"), "{tmp}");

    // The next start reads the settings as they were before the write.
    let mut m = Machine::default();
    let mut s = settings();
    assert!(s.load(&mut m, &dir.file()).is_empty());
    assert_eq!(s.get(MUSIC), Some(&SettingValue::Decimal(0.25)));

    // A partial file left by a process ended earlier in the write changes nothing either, and
    // the next write replaces it.
    std::fs::write(temporary_path(&dir.file()), "[audio.vol").unwrap();
    assert!(s.load(&mut m, &dir.file()).is_empty());
    assert_eq!(s.get(MUSIC), Some(&SettingValue::Decimal(0.25)));
    s.set(&mut m, MUSIC, SettingValue::Decimal(0.5)).unwrap();
    s.store(&mut m, &dir.file(), &mut |_| {}).unwrap();
    assert!(!temporary_path(&dir.file()).exists());
    assert!(s.load(&mut m, &dir.file()).is_empty());
    assert_eq!(s.get(MUSIC), Some(&SettingValue::Decimal(0.5)));
}

#[test]
fn a_change_applies_once_and_only_when_the_value_changes() {
    let mut m = Machine::default();
    let mut s = settings();
    assert_eq!(
        s.set(&mut m, MUSIC, SettingValue::Decimal(0.5)),
        Ok(Change::Applied)
    );
    assert_eq!(
        s.set(&mut m, MUSIC, SettingValue::Decimal(0.5)),
        Ok(Change::Unchanged)
    );
    assert_eq!(m.applied, [(MUSIC.to_owned(), SettingValue::Decimal(0.5))]);
    // Values snap to the step; values outside the range or of another type are refused.
    s.set(&mut m, CAP, SettingValue::Whole(61)).unwrap();
    assert_eq!(s.get(CAP), Some(&SettingValue::Whole(61)));
    s.set(&mut m, MASTER, SettingValue::Decimal(0.32)).unwrap();
    let Some(&SettingValue::Decimal(v)) = s.get(MASTER) else {
        panic!("not a decimal");
    };
    assert!((v - 0.3).abs() < 1e-9, "{v}");
    for (name, value) in [
        (MUSIC, SettingValue::Decimal(1.01)),
        (MUSIC, SettingValue::Whole(1)),
        (CAP, SettingValue::Whole(19)),
        (MODE, choice("fullscreen")),
    ] {
        assert!(matches!(
            s.set(&mut m, name, value),
            Err(SettingsError::Invalid { .. })
        ));
    }
    assert_eq!(
        s.set(&mut m, "audio.volume.cowbell", SettingValue::Decimal(0.5)),
        Err(SettingsError::Unknown("audio.volume.cowbell".to_owned()))
    );
    assert_eq!(m.applied.len(), 3);
}

#[test]
fn a_second_change_to_a_risky_setting_restarts_its_wait_and_another_change_reverts_it() {
    let mut m = Machine::default();
    let mut s = settings();
    s.set(&mut m, MODE, choice("borderless")).unwrap();
    for _ in 0..60 * 10 {
        s.advance(&mut m, FRAME);
    }
    // Changing it back needs no confirmation.
    assert_eq!(s.set(&mut m, MODE, choice("windowed")), Ok(Change::Applied));
    assert_eq!(s.confirmation(), None);
    s.set(&mut m, MODE, choice("borderless")).unwrap();
    assert_eq!(s.confirmation().unwrap().left, CONFIRM_TIME);
    // Another change while the confirmation waits reverts the risky one first.
    s.set(&mut m, MUSIC, SettingValue::Decimal(0.5)).unwrap();
    assert_eq!(s.get(MODE), Some(&choice("windowed")));
    assert_eq!(s.confirmation(), None);
    assert!(!s.revert(&mut m));
}

#[test]
fn registration_refuses_names_types_and_defaults_the_file_cannot_hold() {
    let mut s = settings();
    let mut register = |def: SettingDef| s.register(def, |_: &mut Machine, _: &SettingValue| {});
    for name in [
        "volume",
        "Audio.volume",
        "audio..volume",
        "bindings.look",
        "audio.vol-ume",
    ] {
        assert_eq!(
            register(SettingDef::toggle(name, true)),
            Err(SettingsError::BadName(name.to_owned()))
        );
    }
    assert_eq!(
        register(SettingDef::toggle(MUSIC, true)),
        Err(SettingsError::Taken(MUSIC.to_owned()))
    );
    assert_eq!(
        register(SettingDef::toggle("audio.volume", true)),
        Err(SettingsError::Clash {
            name: "audio.volume".to_owned(),
            with: MUSIC.to_owned()
        })
    );
    assert!(matches!(
        register(SettingDef::toggle("ui.subtitles.show.size", true)),
        Err(SettingsError::Clash { .. })
    ));
    assert_eq!(
        register(SettingDef::whole("ui.scale", 5, 1, 1, 3)),
        Err(SettingsError::BadType("ui.scale".to_owned()))
    );
    assert_eq!(
        register(SettingDef::choice("ui.font", &["a", "a"], "a")),
        Err(SettingsError::BadType("ui.font".to_owned()))
    );
    assert_eq!(
        register(SettingDef::decimal("ui.scale", 0.5, 2.0, 0.1, 3.0)),
        Err(SettingsError::BadDefault("ui.scale".to_owned()))
    );
    assert_eq!(
        register(SettingDef::decimal("ui.scale", 0.5, 2.0, 0.1, 1.0)),
        Ok(())
    );
    assert_eq!(s.categories(), ["platform", "audio", "ui", "gameplay"]);
}

#[test]
fn the_bindings_table_is_kept_through_a_load_and_a_store() {
    let dir = Dir::new();
    std::fs::write(
        dir.file(),
        "[audio.volume]\nmusic = 0.5\n\n[bindings.menu.back]\nkeyboard = [\"Escape\"]\n",
    )
    .unwrap();
    let mut m = Machine::default();
    let mut s = settings();
    assert!(s.load(&mut m, &dir.file()).is_empty());
    s.store(&mut m, &dir.file(), &mut |_| {}).unwrap();
    let table: Table = std::fs::read_to_string(dir.file())
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        table["bindings"]["menu"]["back"]["keyboard"][0].as_str(),
        Some("Escape")
    );
    assert_eq!(table["audio"]["volume"]["music"].as_float(), Some(0.5));
}
