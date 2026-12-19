//! The engine's player settings as the main loop handles them, on the screens a game starts
//! with and frame times passed in.

use std::path::PathBuf;
use std::time::Duration;

use mudwright_platform::{FrameCap, WindowMode};
use mudwright_screens::{
    CONFIRM_SCREEN, SETTINGS_FILE, SETTINGS_SCREEN, Screens, SettingRequest, SettingValue,
    StateClass, Views,
};
use mudwright_ui::{Ui, Viewport};

use super::*;
use crate::Game;

/// One frame at 60 fps.
const FRAME: Duration = Duration::from_nanos(16_666_667);

/// A folder of its own under the system's temporary folder, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("mudwright-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The screens and player settings of a new game, with step 4 run as the main loop runs it.
struct Harness {
    screens: Screens,
    ui: Ui,
    player: PlayerSettings,
}

impl Harness {
    fn new(dir: &TempDir) -> Self {
        let mut game = Game::new("mudwright-settings-test", "Settings test");
        let mut player = PlayerSettings::new(
            std::mem::take(&mut game.settings),
            dir.0.join(SETTINGS_FILE),
        );
        assert!(player.load().is_empty());
        Self {
            screens: std::mem::take(&mut game.screens),
            ui: Ui::new(),
            player,
        }
    }

    /// Step 4 of one frame in Paused, then the end of step 4 as the main loop runs it.
    fn frame_with(
        &mut self,
        frame_time: Duration,
        transitioned: bool,
        requests: &[SettingRequest],
    ) {
        self.ui.begin_frame(Viewport::new(1920, 1080));
        self.screens
            .declare(&mut self.ui, Views::new(&self.player.settings));
        self.ui.end_frame();
        self.screens.end_update(StateClass::Paused, false);
        // The requests stand in for the screens' own: the screens crate tests those.
        let mut taken = self.screens.take_setting_requests();
        taken.extend_from_slice(requests);
        for r in taken {
            self.player.settings.request(&mut self.player.targets, r);
        }
        self.player
            .update(&mut self.screens, frame_time, transitioned);
    }

    fn frame(&mut self) {
        self.frame_with(FRAME, false, &[]);
    }

    fn set(&mut self, name: &str, value: SettingValue) {
        let request = SettingRequest::Set {
            name: name.to_owned(),
            value,
        };
        self.frame_with(FRAME, false, &[request]);
    }

    fn mode(&self) -> WindowMode {
        self.player.targets.window_mode
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.player.path()).unwrap_or_default()
    }
}

fn fullscreen() -> SettingValue {
    SettingValue::Choice("borderless_fullscreen".to_owned())
}

#[test]
fn a_new_game_registers_the_engines_settings_at_their_defaults() {
    let game = Game::new("mudwright-settings-test", "Settings test");
    let names: Vec<&str> = game.settings.defs().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        [
            MASTER_VOLUME,
            "audio.volume.music",
            "audio.volume.ambience",
            "audio.volume.effects",
            "audio.volume.voice",
            "audio.volume.ui",
            PLAY_UNFOCUSED,
            WINDOW_MODE,
            UI_SCALE,
            mudwright_screens::PERFORMANCE_OVERLAY,
            PRESET,
            RENDER_SCALE,
            ANTI_ALIASING,
            SHADOW_CASCADES,
            SHADOWED_LOCAL_LIGHTS,
            SSAO,
            BLOOM,
            TEXTURE_QUALITY,
            DRAW_DISTANCE,
            VSYNC,
            FRAME_CAP,
            FRAME_CAP_CUSTOM,
            mudwright_screens::CONVERSATION_SUBTITLES,
            mudwright_screens::BARK_SUBTITLES,
            mudwright_screens::SUBTITLE_SIZE,
            mudwright_screens::SUBTITLE_BACKGROUND,
            mudwright_screens::SPEAKER_NAMES,
        ]
    );
    let risky: Vec<&str> = game
        .settings
        .defs()
        .filter(|d| d.risky)
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(risky, [WINDOW_MODE, UI_SCALE]);
    assert_eq!(
        game.settings.categories(),
        [
            "audio",
            DISPLAY_CATEGORY,
            GRAPHICS_CATEGORY,
            mudwright_screens::SUBTITLES_CATEGORY
        ]
    );
}

// req: ENG-UI-027
#[test]
fn an_unconfirmed_window_mode_reverts_15_s_later_on_frame_time_and_the_window_follows() {
    let dir = TempDir::new("settings-revert");
    let mut h = Harness::new(&dir);
    assert_eq!(h.player.window_mode_change(WindowMode::Windowed), None);
    h.set(WINDOW_MODE, fullscreen());
    assert_eq!(h.mode(), WindowMode::BorderlessFullscreen);
    assert_eq!(
        h.player.window_mode_change(WindowMode::Windowed),
        Some(WindowMode::BorderlessFullscreen)
    );
    // No input: 14.9 s of frames keep the new mode, and by 15.1 s the previous one is back.
    let mut waited = Duration::ZERO;
    while waited + FRAME <= Duration::from_millis(14_900) {
        h.frame();
        waited += FRAME;
    }
    assert_eq!(h.mode(), WindowMode::BorderlessFullscreen);
    assert_eq!(h.player.window_mode_change(h.mode()), None);
    while h.mode() == WindowMode::BorderlessFullscreen {
        h.frame();
        waited += FRAME;
        assert!(waited <= Duration::from_millis(15_100), "{waited:?}");
    }
    assert!(waited >= Duration::from_millis(14_900), "{waited:?}");
    assert_eq!(
        h.player
            .window_mode_change(WindowMode::BorderlessFullscreen),
        Some(WindowMode::Windowed)
    );

    // Confirmed within 15 s, the new mode stays.
    h.set(WINDOW_MODE, fullscreen());
    for _ in 0..600 {
        h.frame();
    }
    h.frame_with(FRAME, false, &[SettingRequest::Confirm]);
    for _ in 0..1200 {
        h.frame();
    }
    assert_eq!(h.mode(), WindowMode::BorderlessFullscreen);
}

// req: ENG-UI-027
#[test]
fn quitting_5_s_after_a_risky_change_writes_the_previous_mode_and_a_transition_reverts_it() {
    let dir = TempDir::new("settings-exit");
    let mut h = Harness::new(&dir);
    h.set(WINDOW_MODE, fullscreen());
    for _ in 0..300 {
        h.frame();
    }
    // At exit, the main loop writes the file.
    h.player.store();
    assert!(h.file().contains("mode = \"windowed\""), "{}", h.file());
    assert_eq!(h.mode(), WindowMode::Windowed);

    h.set(UI_SCALE, SettingValue::Decimal(1.5));
    assert!((h.player.targets.ui_scale - 1.5).abs() < 1e-6);
    h.frame_with(FRAME, true, &[]);
    assert!((h.player.targets.ui_scale - 1.0).abs() < 1e-6);
    assert!(h.player.settings.confirmation().is_none());
}

// req: ENG-UI-028
#[test]
fn changed_settings_are_written_when_the_settings_screen_closes_and_load_at_the_next_start() {
    let dir = TempDir::new("settings-close");
    let mut h = Harness::new(&dir);
    h.screens.open(SETTINGS_SCREEN);
    h.frame();
    h.frame();
    assert!(
        h.screens.is_open(SETTINGS_SCREEN),
        "a new game registers the settings screen"
    );
    h.set("audio.volume.music", SettingValue::Decimal(0.5));
    h.set(PLAY_UNFOCUSED, SettingValue::Toggle(true));
    h.set(MASTER_VOLUME, SettingValue::Decimal(0.8));
    assert!(
        h.file().is_empty(),
        "nothing is written while the screen is open"
    );
    h.screens.close(SETTINGS_SCREEN);
    h.frame();
    assert!(!h.screens.is_open(SETTINGS_SCREEN) && !h.screens.is_open(CONFIRM_SCREEN));
    assert!(!h.file().is_empty(), "closing the screen writes the file");

    // The next start: a new game's registry loads the three values and applies them.
    let h = Harness::new(&dir);
    let t = &h.player.targets;
    assert!((t.bus_volumes[0] - 0.5).abs() < 1e-6);
    assert!((t.master_volume - 0.8).abs() < 1e-6);
    assert!(t.play_unfocused);
    assert_eq!(
        h.player.settings.get(PLAY_UNFOCUSED),
        Some(&SettingValue::Toggle(true))
    );
}

fn choice(name: &str) -> SettingValue {
    SettingValue::Choice(name.to_owned())
}

// req: ENG-REN-038
#[test]
fn high_is_the_default_choosing_low_applies_its_values_and_one_change_makes_custom() {
    let dir = TempDir::new("settings-preset");
    let mut h = Harness::new(&dir);
    // A fresh install: High with the settings table's values, TAA among them, and vsync on.
    let get = |h: &Harness, name: &str| h.player.settings.get(name).cloned();
    assert_eq!(get(&h, PRESET), Some(choice("high")));
    assert_eq!(
        h.player.targets.graphics,
        GraphicsSettings::preset_values(Preset::High, true)
    );
    assert_eq!(h.player.targets.graphics.anti_aliasing, AntiAliasing::Taa);
    assert_eq!(get(&h, ANTI_ALIASING), Some(choice("taa")));
    // Choosing Low applies its values in the same frame, on the targets and on the settings
    // the screen shows; vsync isn't part of the preset.
    h.set(PRESET, choice("low"));
    assert_eq!(get(&h, PRESET), Some(choice("low")));
    assert_eq!(
        h.player.targets.graphics,
        GraphicsSettings::preset_values(Preset::Low, true)
    );
    assert_eq!(get(&h, RENDER_SCALE), Some(SettingValue::Whole(67)));
    assert_eq!(get(&h, ANTI_ALIASING), Some(choice("smaa")));
    assert_eq!(get(&h, SHADOW_CASCADES), Some(SettingValue::Whole(2)));
    assert_eq!(get(&h, SHADOWED_LOCAL_LIGHTS), Some(SettingValue::Whole(0)));
    assert_eq!(get(&h, SSAO), Some(SettingValue::Toggle(false)));
    assert_eq!(get(&h, TEXTURE_QUALITY), Some(choice("1_5_gb")));
    assert_eq!(get(&h, DRAW_DISTANCE), Some(SettingValue::Whole(60)));
    assert_eq!(get(&h, VSYNC), Some(SettingValue::Toggle(true)));
    // Changing one setting afterward shows the preset as Custom, and keeps the others.
    h.set(SSAO, SettingValue::Toggle(true));
    assert_eq!(get(&h, PRESET), Some(choice("custom")));
    assert!(h.player.targets.graphics.ssao);
    assert_eq!(h.player.targets.graphics.render_scale, 67);
    // Vsync changes no preset; Medium's values match Medium again after single changes.
    h.set(PRESET, choice("medium"));
    h.set(VSYNC, SettingValue::Toggle(false));
    assert_eq!(get(&h, PRESET), Some(choice("medium")));
    h.set(SSAO, SettingValue::Toggle(false));
    h.set(SSAO, SettingValue::Toggle(true));
    assert_eq!(get(&h, PRESET), Some(choice("medium")));
    // Choosing Custom changes no value.
    h.set(PRESET, choice("custom"));
    h.frame();
    assert_eq!(get(&h, PRESET), Some(choice("custom")));
    assert_eq!(
        h.player.targets.graphics,
        GraphicsSettings::preset_values(Preset::Medium, false)
    );
}

// req: ENG-REN-038
#[test]
fn a_file_with_single_settings_loads_them_and_shows_the_preset_they_match() {
    let dir = TempDir::new("settings-preset-file");
    let path = dir.0.join(SETTINGS_FILE);
    std::fs::write(&path, "[render]\npreset = \"high\"\nssao = false\n").unwrap();
    let h = Harness::new(&dir);
    assert_eq!(h.player.settings.get(PRESET), Some(&choice("custom")));
    assert!(!h.player.targets.graphics.ssao);
    let low = "[render]\npreset = \"custom\"\nrender_scale = 67\nanti_aliasing = \"smaa\"\n\
        shadow_cascades = 2\nshadowed_local_lights = 0\nssao = false\n\
        texture_quality = \"1_5_gb\"\ndraw_distance = 60\n";
    std::fs::write(&path, low).unwrap();
    let h = Harness::new(&dir);
    assert_eq!(h.player.settings.get(PRESET), Some(&choice("low")));
}

// req: ENG-REN-040
#[test]
fn no_setting_is_about_color_grading() {
    let game = Game::new("mudwright-settings-test", "Settings test");
    for def in game.settings.defs() {
        let text = format!("{} {}", def.name, def.label);
        assert!(
            !text.contains("grading") && !text.contains("color"),
            "{text}"
        );
    }
}

// req: ENG-PLAT-025
#[test]
fn the_frame_cap_setting_takes_its_presets_unlimited_and_a_custom_rate() {
    let dir = TempDir::new("settings-frame-cap");
    let mut h = Harness::new(&dir);
    assert_eq!(h.player.targets.frame_cap(), FrameCap::Unlimited);
    let def = h.player.settings.def(FRAME_CAP).unwrap();
    assert_eq!(
        def.ty,
        mudwright_screens::SettingType::Choice(
            ["unlimited", "30", "60", "120", "144", "custom"]
                .map(str::to_owned)
                .to_vec()
        )
    );
    h.set(FRAME_CAP, choice("60"));
    assert_eq!(h.player.targets.frame_cap(), FrameCap::Fps(60));
    // The custom rate goes from 20 to 500, and applies only while custom is chosen.
    h.set(FRAME_CAP_CUSTOM, SettingValue::Whole(500));
    assert_eq!(h.player.targets.frame_cap(), FrameCap::Fps(60));
    h.set(FRAME_CAP, choice("custom"));
    assert_eq!(h.player.targets.frame_cap(), FrameCap::Fps(500));
    h.set(FRAME_CAP_CUSTOM, SettingValue::Whole(19));
    h.set(FRAME_CAP_CUSTOM, SettingValue::Whole(20));
    assert_eq!(h.player.targets.frame_cap(), FrameCap::Fps(20));
    // The frame cap is no graphics preset value: choosing one leaves it.
    h.set(PRESET, choice("low"));
    assert_eq!(h.player.targets.frame_cap(), FrameCap::Fps(20));
    h.set(FRAME_CAP, choice("unlimited"));
    assert_eq!(h.player.targets.frame_cap(), FrameCap::Unlimited);
}
