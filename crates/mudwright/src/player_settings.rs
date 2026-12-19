//! The engine's player settings and the main loop's handling of them (ENG-UI, Settings
//! mechanism): the settings the engine's subsystems own, which [`crate::Game::new`] registers,
//! what their apply functions set, and each frame the screens' changes, the countdown of a
//! risky change on real frame time, and the settings file, read at start and written when the
//! settings screen closes and at exit. The graphics preset and its single settings are kept in
//! step here: choosing a preset sets its values, and changing one shows the preset it matches,
//! or Custom (ENG-REN, Graphics settings).

use std::path::{Path, PathBuf};
use std::time::Duration;

use mudwright_audio::{Audio, Bus};
use mudwright_content::{VoiceChoice, overrides_from_toml, overrides_to_toml};
use mudwright_platform::{ActionRegistry, FrameCap, Overrides, WindowMode};
use mudwright_render::residency::MIB;
use mudwright_render::{
    AntiAliasing, GraphicsSettings, MAX_RENDER_SCALE, MAX_SHADOWED_LIGHTS, MIN_RENDER_SCALE,
    Preset, TextureQuality,
};
use mudwright_screens::{
    SETTINGS_SCREEN, Screens, SettingDef, SettingValue, Settings, SettingsError, SettingsWarning,
    register_performance_setting, register_subtitle_settings,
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

/// The frame cap setting: unlimited, a preset rate, or custom (ENG-PLAT, Timing).
pub const FRAME_CAP: &str = "platform.frame_cap";
/// The custom frame cap, from 20 to 500 frames per second, used while [`FRAME_CAP`] is
/// `custom`.
pub const FRAME_CAP_CUSTOM: &str = "platform.frame_cap_custom";
/// The graphics preset: `low`, `medium`, `high`, or `custom`.
pub const PRESET: &str = "render.preset";
/// The render scale in percent.
pub const RENDER_SCALE: &str = "render.render_scale";
/// The anti-aliasing mode: `off`, `smaa`, or `taa`.
pub const ANTI_ALIASING: &str = "render.anti_aliasing";
/// The directional light's shadow cascades.
pub const SHADOW_CASCADES: &str = "render.shadow_cascades";
/// How many local lights may cast shadows.
pub const SHADOWED_LOCAL_LIGHTS: &str = "render.shadowed_local_lights";
/// Screen-space ambient occlusion.
pub const SSAO: &str = "render.ssao";
/// Bloom.
pub const BLOOM: &str = "render.bloom";
/// The texture quality: `1_5_gb`, `2_5_gb`, or `full`.
pub const TEXTURE_QUALITY: &str = "render.texture_quality";
/// The draw distance scale in percent.
pub const DRAW_DISTANCE: &str = "render.draw_distance";
/// Vsync, not part of the presets.
pub const VSYNC: &str = "render.vsync";
/// The settings screen page of the graphics settings and the frame cap.
pub const GRAPHICS_CATEGORY: &str = "graphics";

/// The preset setting's choices besides `custom`, in [`Preset::ALL`] order.
const PRESETS: [(&str, Preset); 3] = [
    ("low", Preset::Low),
    ("medium", Preset::Medium),
    ("high", Preset::High),
];
/// The preset setting's choice for settings that match no preset.
const CUSTOM: &str = "custom";
/// The anti-aliasing setting's choices.
const ANTI_ALIASING_MODES: [(&str, AntiAliasing); 3] = [
    ("off", AntiAliasing::Off),
    ("smaa", AntiAliasing::Smaa),
    ("taa", AntiAliasing::Taa),
];
/// The texture quality setting's choices: the caps of the presets' table.
const TEXTURE_QUALITIES: [(&str, TextureQuality); 3] = [
    ("1_5_gb", TextureQuality::Capped(1536 * MIB)),
    ("2_5_gb", TextureQuality::Capped(2560 * MIB)),
    ("full", TextureQuality::Full),
];
/// The frame cap setting's choice without a cap.
const UNLIMITED: &str = "unlimited";
/// The custom frame cap's default rate.
const DEFAULT_CUSTOM_FRAME_CAP: u32 = 60;

/// The window mode setting's choices, in [`WindowMode`] order.
const WINDOW_MODES: [(&str, WindowMode); 2] = [
    ("windowed", WindowMode::Windowed),
    ("borderless_fullscreen", WindowMode::BorderlessFullscreen),
];

/// The `engine` root's messages of the settings the facade registers (ENG-LOC-001), in
/// English: each page's title, each setting's label, and each choice a cycle shows, whose key
/// is the label's and the choice's ([`mudwright_screens::choice_key`]). The language settings'
/// choices show each language's name in itself, which is no message.
pub const SETTINGS_TEXTS: &[(&str, &str)] = &[
    // Pages.
    ("text.settings_audio", "Audio"),
    ("text.settings_display", "Display"),
    ("text.settings_graphics", "Graphics"),
    ("text.settings_localization", "Language"),
    // Audio.
    ("audio.volume.master", "Master volume"),
    ("audio.volume.music", "Music volume"),
    ("audio.volume.ambience", "Ambience volume"),
    ("audio.volume.effects", "Effects volume"),
    ("audio.volume.voice", "Voice volume"),
    ("audio.volume.ui", "Interface volume"),
    ("audio.play_unfocused", "Play audio in the background"),
    // Display.
    ("platform.window.mode", "Window mode"),
    ("platform.window.mode.windowed", "Windowed"),
    (
        "platform.window.mode.borderless_fullscreen",
        "Borderless fullscreen",
    ),
    ("ui.scale", "Interface scale"),
    // Graphics.
    ("render.preset", "Graphics preset"),
    ("render.preset.low", "Low"),
    ("render.preset.medium", "Medium"),
    ("render.preset.high", "High"),
    ("render.preset.custom", "Custom"),
    ("render.render_scale", "Render scale"),
    ("render.anti_aliasing", "Anti-aliasing"),
    ("render.anti_aliasing.off", "Off"),
    ("render.anti_aliasing.smaa", "SMAA"),
    ("render.anti_aliasing.taa", "TAA"),
    ("render.shadow_cascades", "Shadow cascades"),
    ("render.shadowed_local_lights", "Shadowed lights"),
    ("render.ssao", "Ambient occlusion"),
    ("render.bloom", "Bloom"),
    ("render.texture_quality", "Texture quality"),
    ("render.texture_quality.1_5_gb", "1.5 GB"),
    ("render.texture_quality.2_5_gb", "2.5 GB"),
    ("render.texture_quality.full", "Full"),
    ("render.draw_distance", "Draw distance"),
    ("render.vsync", "Vsync"),
    ("platform.frame_cap", "Frame cap"),
    ("platform.frame_cap.unlimited", "Unlimited"),
    ("platform.frame_cap.30", "30 FPS"),
    ("platform.frame_cap.60", "60 FPS"),
    ("platform.frame_cap.120", "120 FPS"),
    ("platform.frame_cap.144", "144 FPS"),
    ("platform.frame_cap.custom", "Custom"),
    ("platform.frame_cap_custom", "Custom frame cap"),
    // Language.
    ("localization.language", "Language"),
    ("localization.voice_language", "Voice language"),
    ("localization.voice_language.same_as_text", "Same as text"),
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
    /// The graphics settings, vsync included.
    pub graphics: GraphicsSettings,
    /// The frame cap setting's choice, `None` for custom.
    pub frame_cap_choice: Option<FrameCap>,
    /// The custom frame cap's rate.
    pub custom_frame_cap: u32,
    /// The language setting's tag, `None` before the setting first applies.
    pub language: Option<String>,
    /// The voice language setting's choice.
    pub voice: VoiceChoice,
}

impl SettingTargets {
    /// The player's frame cap, which `--frame-cap` overrides for one run.
    pub fn frame_cap(&self) -> FrameCap {
        self.frame_cap_choice
            .unwrap_or(FrameCap::Fps(self.custom_frame_cap))
    }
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
            graphics: GraphicsSettings::default(),
            frame_cap_choice: Some(FrameCap::Unlimited),
            custom_frame_cap: DEFAULT_CUSTOM_FRAME_CAP,
            language: None,
            voice: VoiceChoice::SameAsText,
        }
    }
}

/// Registers the engine's player settings: a volume per bus and the master volume, playing
/// while unfocused, the window mode, the UI scale, the graphics preset with its single settings
/// and vsync, the frame cap, and the subtitle settings. Volumes go from 0 to 100 % in steps of
/// 5 %, as linear gains; the UI scale from 75 % to 150 % in steps of 5 % (ENG-UI, Scaling).
/// Color grading is no setting (ENG-REN-040).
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
    // The performance overlay's toggle, on the display page (ENG-DIAG-011).
    register_performance_setting(settings)?;
    register_graphics_settings(settings)?;
    register_frame_cap(settings)?;
    register_subtitle_settings(settings)
}

/// The graphics settings, each defaulting to High's value, with vsync on.
fn register_graphics_settings(
    settings: &mut Settings<SettingTargets>,
) -> Result<(), SettingsError> {
    let high = GraphicsSettings::default();
    let graphics = |def: SettingDef| def.category(GRAPHICS_CATEGORY);
    let mut presets: Vec<&str> = PRESETS.iter().map(|&(n, _)| n).collect();
    presets.push(CUSTOM);
    // The preset's apply function sets nothing: [`PlayerSettings`] sets its single settings.
    settings.register(
        graphics(SettingDef::choice(PRESET, &presets, "high")),
        |_, _| {},
    )?;
    let scale = SettingDef::whole(
        RENDER_SCALE,
        MIN_RENDER_SCALE.into(),
        MAX_RENDER_SCALE.into(),
        1,
        high.render_scale.into(),
    );
    settings.register(graphics(scale), |t, v| {
        t.graphics.render_scale = small(v);
    })?;
    let modes = ANTI_ALIASING_MODES.map(|(n, _)| n);
    let aa = SettingDef::choice(
        ANTI_ALIASING,
        &modes,
        name_of(&ANTI_ALIASING_MODES, high.anti_aliasing),
    );
    settings.register(graphics(aa), |t, v| {
        if let Some(mode) = chosen(&ANTI_ALIASING_MODES, v) {
            t.graphics.anti_aliasing = mode;
        }
    })?;
    let cascades = SettingDef::whole(SHADOW_CASCADES, 1, 4, 1, high.shadow_cascades.into());
    settings.register(graphics(cascades), |t, v| {
        t.graphics.shadow_cascades = small(v);
    })?;
    let lights = SettingDef::whole(
        SHADOWED_LOCAL_LIGHTS,
        0,
        MAX_SHADOWED_LIGHTS.into(),
        1,
        high.shadowed_local_lights.into(),
    );
    settings.register(graphics(lights), |t, v| {
        t.graphics.shadowed_local_lights = small(v);
    })?;
    settings.register(graphics(SettingDef::toggle(SSAO, high.ssao)), |t, v| {
        t.graphics.ssao = matches!(v, SettingValue::Toggle(true));
    })?;
    settings.register(graphics(SettingDef::toggle(BLOOM, high.bloom)), |t, v| {
        t.graphics.bloom = matches!(v, SettingValue::Toggle(true));
    })?;
    let qualities = TEXTURE_QUALITIES.map(|(n, _)| n);
    let quality = SettingDef::choice(
        TEXTURE_QUALITY,
        &qualities,
        name_of(&TEXTURE_QUALITIES, high.texture_quality),
    );
    settings.register(graphics(quality), |t, v| {
        if let Some(q) = chosen(&TEXTURE_QUALITIES, v) {
            t.graphics.texture_quality = q;
        }
    })?;
    // Every preset's draw distance lies on a step of 5 %.
    let distance = SettingDef::whole(DRAW_DISTANCE, 50, 100, 5, high.draw_distance.into());
    settings.register(graphics(distance), |t, v| {
        t.graphics.draw_distance = small(v);
    })?;
    settings.register(graphics(SettingDef::toggle(VSYNC, high.vsync)), |t, v| {
        t.graphics.vsync = matches!(v, SettingValue::Toggle(true));
    })?;
    Ok(())
}

/// The frame cap: a choice of unlimited, the preset rates, and custom, with the custom rate as
/// a setting of its own.
fn register_frame_cap(settings: &mut Settings<SettingTargets>) -> Result<(), SettingsError> {
    let rates = FrameCap::PRESETS.map(|fps| fps.to_string());
    let mut choices = vec![UNLIMITED];
    choices.extend(rates.iter().map(String::as_str));
    choices.push(CUSTOM);
    let cap = SettingDef::choice(FRAME_CAP, &choices, UNLIMITED).category(GRAPHICS_CATEGORY);
    settings.register(cap, |t, v| {
        t.frame_cap_choice = match v {
            SettingValue::Choice(c) if c == CUSTOM => None,
            SettingValue::Choice(c) => Some(
                c.parse()
                    .ok()
                    .and_then(FrameCap::from_value)
                    .unwrap_or_default(),
            ),
            _ => Some(FrameCap::Unlimited),
        };
    })?;
    let custom = SettingDef::whole(
        FRAME_CAP_CUSTOM,
        FrameCap::MIN.into(),
        FrameCap::MAX.into(),
        1,
        DEFAULT_CUSTOM_FRAME_CAP.into(),
    );
    settings.register(custom.category(GRAPHICS_CATEGORY), |t, v| {
        // The setting's range is the custom cap's.
        if let &SettingValue::Whole(fps) = v
            && let Ok(fps) = u32::try_from(fps)
        {
            t.custom_frame_cap = fps;
        }
    })
}

/// A whole-number setting's value as a small number; settings registered with it stay in
/// range.
fn small(value: &SettingValue) -> u8 {
    match value {
        &SettingValue::Whole(n) => u8::try_from(n).unwrap_or(u8::MAX),
        _ => 0,
    }
}

/// The choice a table names for `value`.
fn name_of<T: PartialEq + Copy>(table: &[(&'static str, T)], value: T) -> &'static str {
    table
        .iter()
        .find(|&&(_, v)| v == value)
        .map_or("", |&(n, _)| n)
}

/// The value a table holds for a choice setting's value.
fn chosen<T: Copy>(table: &[(&str, T)], value: &SettingValue) -> Option<T> {
    match value {
        SettingValue::Choice(c) => table.iter().find(|(n, _)| n == c).map(|&(_, v)| v),
        _ => None,
    }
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
    /// The preset's value and the graphics settings, vsync aside, as last kept in step.
    synced: Option<(SettingValue, GraphicsSettings)>,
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
            synced: None,
        }
    }

    /// The settings file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Reads the settings file and applies every setting once (ENG-UI, Storage).
    /// The preset then shows the one the single settings match, or Custom.
    pub fn load(&mut self) -> Vec<SettingsWarning> {
        let warnings = self.settings.load(&mut self.targets, &self.path);
        self.synced = None;
        self.sync_preset();
        warnings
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
        self.sync_preset();
        let open = screens.is_open(SETTINGS_SCREEN);
        if self.screen_open && !open {
            self.store();
        }
        self.screen_open = open;
    }

    /// Keeps the preset and its single settings in step after changes: a preset chosen since
    /// the last call sets its values, and otherwise single settings changed since then, or the
    /// first call, set the preset they match, or Custom. Choosing Custom changes no value.
    pub fn sync_preset(&mut self) {
        let preset = self.settings.get(PRESET).cloned();
        let singles = |t: &SettingTargets| GraphicsSettings {
            vsync: false,
            ..t.graphics
        };
        let chosen = |v: &SettingValue| match v {
            SettingValue::Choice(c) => PRESETS.iter().find(|(n, _)| n == c).map(|&(_, p)| p),
            _ => None,
        };
        match (&self.synced, &preset) {
            (Some((last, _)), Some(now)) if last != now && chosen(now).is_some() => {
                if let Some(p) = chosen(now) {
                    self.set_singles(GraphicsSettings::preset_values(p, false));
                }
            }
            (Some((_, last)), _) if *last == singles(&self.targets) => {}
            _ => {
                let matched = self.targets.graphics.preset();
                let name = matched.map_or(CUSTOM, |p| name_of(&PRESETS, p));
                let value = SettingValue::Choice(name.to_owned());
                if let Err(e) = self.settings.set(&mut self.targets, PRESET, value) {
                    log::error!("{e}");
                }
            }
        }
        if let Some(now) = self.settings.get(PRESET).cloned() {
            self.synced = Some((now, singles(&self.targets)));
        }
    }

    /// Sets each single graphics setting to `values`' and applies it.
    fn set_singles(&mut self, values: GraphicsSettings) {
        let whole = |n: u8| SettingValue::Whole(n.into());
        let choice = |n: &str| SettingValue::Choice(n.to_owned());
        let changes = [
            (RENDER_SCALE, whole(values.render_scale)),
            (
                ANTI_ALIASING,
                choice(name_of(&ANTI_ALIASING_MODES, values.anti_aliasing)),
            ),
            (SHADOW_CASCADES, whole(values.shadow_cascades)),
            (SHADOWED_LOCAL_LIGHTS, whole(values.shadowed_local_lights)),
            (SSAO, SettingValue::Toggle(values.ssao)),
            (BLOOM, SettingValue::Toggle(values.bloom)),
            (
                TEXTURE_QUALITY,
                choice(name_of(&TEXTURE_QUALITIES, values.texture_quality)),
            ),
            (DRAW_DISTANCE, whole(values.draw_distance)),
        ];
        for (name, value) in changes {
            if let Err(e) = self.settings.set(&mut self.targets, name, value) {
                log::error!("{e}");
            }
        }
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
