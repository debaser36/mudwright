//! The engine's player settings and the main loop's handling of them (ENG-UI, Settings
//! mechanism): the settings the engine's subsystems own, which [`crate::Game::new`] registers,
//! what their apply functions set, and each frame the screens' changes, the countdown of a
//! risky change on real frame time, and the settings file, read at start and written when the
//! settings screen closes and at exit.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mudwright_audio::{Audio, Bus};
use mudwright_content::{overrides_from_toml, overrides_to_toml};
use mudwright_platform::{ActionRegistry, Overrides, WindowMode};
use mudwright_screens::{
    SETTINGS_SCREEN, Screens, SettingDef, SettingValue, Settings, SettingsError, SettingsWarning,
    register_subtitle_settings,
};

/// The master bus's volume setting.
pub const MASTER_VOLUME: &str = "audio.volume.master";
/// The setting that keeps audio playing while the window has no focus (ENG-AUD-022).
pub const PLAY_UNFOCUSED: &str = "audio.play_unfocused";
/// The window mode setting, risky.
pub const WINDOW_MODE: &str = "platform.window.mode";
/// The UI scale setting, risky (ENG-UI, Scaling).
pub const UI_SCALE: &str = "ui.scale";
/// The settings screen page of the window mode and the UI scale.
pub const DISPLAY_CATEGORY: &str = "display";

/// The window mode setting's choices, in [`WindowMode`] order.
const WINDOW_MODES: [(&str, WindowMode); 2] = [
    ("windowed", WindowMode::Windowed),
    ("borderless_fullscreen", WindowMode::BorderlessFullscreen),
];

/// The volume setting of a bus, such as `audio.volume.music`.
pub fn volume_setting(bus: Bus) -> String {
    let name = match bus {
        Bus::Music => "music",
        Bus::Ambience => "ambience",
        Bus::Effects => "effects",
        Bus::Voice => "voice",
        Bus::Ui => "ui",
    };
    format!("audio.volume.{name}")
}

/// What the engine's player settings set. Their apply functions write here, and the main loop
/// carries it out in the same frame.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingTargets {
    /// The master bus's volume, a linear gain.
    pub master_volume: f32,
    /// Each bus's volume, a linear gain, in [`Bus::ALL`] order.
    pub bus_volumes: [f32; Bus::COUNT],
    /// Audio keeps playing while the window has no focus.
    pub play_unfocused: bool,
    /// The window mode.
    pub window_mode: WindowMode,
    /// The player's UI scale setting, a factor.
    pub ui_scale: f32,
}

impl Default for SettingTargets {
    /// The settings' defaults.
    fn default() -> Self {
        Self {
            master_volume: 1.0,
            bus_volumes: [1.0; Bus::COUNT],
            play_unfocused: false,
            window_mode: WindowMode::Windowed,
            ui_scale: 1.0,
        }
    }
}

/// Registers the engine's player settings: a volume per bus and the master volume, playing
/// while unfocused, the window mode, the UI scale, and the subtitle settings. Volumes go from
/// 0 to 100 % in steps of 5 %, as linear gains; the UI scale from 75 % to 150 % in steps of
/// 5 % (ENG-UI, Scaling).
pub fn register_engine_settings(
    settings: &mut Settings<SettingTargets>,
) -> Result<(), SettingsError> {
    let volume = |name: &str| SettingDef::decimal(name, 0.0, 1.0, 0.05, 1.0);
    settings.register(volume(MASTER_VOLUME), |t: &mut SettingTargets, v| {
        t.master_volume = decimal(v);
    })?;
    for (i, bus) in Bus::ALL.into_iter().enumerate() {
        settings.register(volume(&volume_setting(bus)), move |t, v| {
            t.bus_volumes[i] = decimal(v);
        })?;
    }
    settings.register(SettingDef::toggle(PLAY_UNFOCUSED, false), |t, v| {
        t.play_unfocused = matches!(v, SettingValue::Toggle(true));
    })?;
    let modes = WINDOW_MODES.map(|(name, _)| name);
    let mode = SettingDef::choice(WINDOW_MODE, &modes, modes[0]);
    settings.register(mode.category(DISPLAY_CATEGORY).risky(), |t, v| {
        if let SettingValue::Choice(c) = v
            && let Some(&(_, mode)) = WINDOW_MODES.iter().find(|(n, _)| n == c)
        {
            t.window_mode = mode;
        }
    })?;
    let scale = SettingDef::decimal(UI_SCALE, 0.75, 1.5, 0.05, 1.0);
    settings.register(scale.category(DISPLAY_CATEGORY).risky(), |t, v| {
        t.ui_scale = decimal(v);
    })?;
    register_subtitle_settings(settings)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "volumes and scales are near 1"
)]
fn decimal(value: &SettingValue) -> f32 {
    match value {
        &SettingValue::Decimal(x) => x as f32,
        _ => 1.0,
    }
}

/// The player settings as the main loop holds them: the registry with the engine's and the
/// game's settings, what they set, and their file.
pub struct PlayerSettings {
    /// The registry.
    pub settings: Settings<SettingTargets>,
    /// What the settings set.
    pub targets: SettingTargets,
    path: PathBuf,
    /// The targets as last carried out to the audio, `None` before the first time.
    carried_audio: Option<SettingTargets>,
    /// The window mode last carried out to the window.
    carried_mode: Option<WindowMode>,
    /// Whether the settings screen was open after the previous update.
    screen_open: bool,
}

impl PlayerSettings {
    /// The settings with their file at `path`, each at its default until [`Self::load`].
    pub fn new(settings: Settings<SettingTargets>, path: PathBuf) -> Self {
        Self {
            settings,
            targets: SettingTargets::default(),
            path,
            carried_audio: None,
            carried_mode: None,
            screen_open: false,
        }
    }

    /// The settings file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the settings file and applies every setting once (ENG-UI, Storage).
    pub fn load(&mut self) -> Vec<SettingsWarning> {
        self.settings.load(&mut self.targets, &self.path)
    }

    /// The end of step 4: reverts a risky change waiting for confirmation if a state
    /// transition applied this frame, runs its countdown on `frame_time`, carries out the
    /// changes the screens asked for, and writes the file if the settings screen closed.
    pub fn update(&mut self, screens: &mut Screens, frame_time: Duration, transitioned: bool) {
        if transitioned && self.settings.revert(&mut self.targets) {
            log::info!("a state transition reverted the change waiting for confirmation");
        }
        if self.settings.advance(&mut self.targets, frame_time) {
            log::info!("an unconfirmed change reverted after 15 s");
        }
        for request in screens.take_setting_requests() {
            self.settings.request(&mut self.targets, request);
        }
        let open = screens.is_open(SETTINGS_SCREEN);
        if self.screen_open && !open {
            self.store();
        }
        self.screen_open = open;
    }

    /// The binding overrides the settings file holds; an override that can't be read is
    /// dropped with a warning (ENG-UI, Storage).
    pub fn overrides(&self) -> Overrides {
        let Some(table) = self.settings.bindings() else {
            return Overrides::new();
        };
        let (overrides, warnings) = overrides_from_toml(table);
        for w in warnings {
            log::warn!("{w}");
        }
        overrides
    }

    /// Sets the binding overrides the settings file is written with, keeping only those
    /// that name an action `registry` holds, so a dropped override stays dropped.
    pub fn set_overrides(&mut self, overrides: &Overrides, registry: &ActionRegistry) {
        let registered =
            |set: &str, action: &str| registry.set(set).and_then(|s| registry.action(s, action));
        let mut kept = overrides.clone();
        kept.bindings
            .retain(|o| registered(&o.set, &o.action).is_some());
        kept.tuning
            .retain(|o| registered(&o.set, &o.action).is_some());
        let table = (kept != Overrides::new()).then(|| overrides_to_toml(&kept));
        self.settings.set_bindings(table);
    }

    /// Writes the settings file, after reverting a risky change waiting for confirmation. A
    /// failure is logged, and the settings stay as they are.
    pub fn store(&mut self) {
        match self
            .settings
            .store(&mut self.targets, &self.path, &mut |_| {})
        {
            Ok(()) => log::info!("settings written to {}", self.path.display()),
            Err(e) => log::error!("can't write the settings to {}: {e}", self.path.display()),
        }
    }

    /// Step 6: sends the volumes that changed since the last call to the audio, all of them
    /// the first time.
    pub fn carry_out_audio(&mut self, audio: &mut Audio) {
        let t = &self.targets;
        let last = self.carried_audio.as_ref();
        if last.is_none_or(|l| l.master_volume != t.master_volume) {
            audio.set_master_volume(t.master_volume);
        }
        for (i, bus) in Bus::ALL.into_iter().enumerate() {
            if last.is_none_or(|l| l.bus_volumes[i] != t.bus_volumes[i]) {
                audio.set_bus_volume(bus, t.bus_volumes[i]);
            }
        }
        self.carried_audio = Some(t.clone());
    }

    /// The window mode to switch the window to: the target's, if it changed since the last
    /// call or differs from `current` the first time.
    pub fn window_mode_change(&mut self, current: WindowMode) -> Option<WindowMode> {
        let target = self.targets.window_mode;
        let last = self.carried_mode.replace(target).unwrap_or(current);
        (last != target).then_some(target)
    }
}

#[cfg(test)]
mod tests;
