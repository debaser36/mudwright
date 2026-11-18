//! Graphics settings and their presets (ENG-REN, Graphics settings), the render scale's 3D
//! image size (ENG-REN, Presentation), and render's command-line option `--vsync on|off`.

use std::ffi::{OsStr, OsString};
use std::fmt;

use crate::residency::MIB;

/// The anti-aliasing modes the player can choose (ENG-REN, Anti-aliasing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AntiAliasing {
    /// No anti-aliasing.
    Off,
    /// Subpixel morphological anti-aliasing.
    Smaa,
    /// Temporal anti-aliasing.
    Taa,
}

/// The graphics presets. Settings that match none of them are shown as Custom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Preset {
    /// The lowest preset.
    Low,
    /// The middle preset.
    Medium,
    /// The default preset, at which the budgets are measured.
    High,
}

impl Preset {
    /// Every preset, lowest first.
    pub const ALL: [Self; 3] = [Self::Low, Self::Medium, Self::High];
}

/// The texture quality setting: the cap on the VRAM budget (ENG-REN, Texture residency and
/// VRAM).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureQuality {
    /// The budget is at most this many bytes.
    Capped(u64),
    /// The budget follows the GPU's dedicated memory only.
    Full,
}

impl TextureQuality {
    /// The cap that [`crate::vram_budget`] takes.
    pub fn cap(self) -> Option<u64> {
        match self {
            Self::Capped(bytes) => Some(bytes),
            Self::Full => None,
        }
    }
}

/// The lowest render scale in percent.
pub const MIN_RENDER_SCALE: u8 = 50;
/// The highest render scale in percent.
pub const MAX_RENDER_SCALE: u8 = 100;

/// The player's graphics settings. Every one takes effect without a restart; vsync is not part
/// of the presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct GraphicsSettings {
    /// The render scale in percent, from 50 to 100.
    pub render_scale: u8,
    /// The anti-aliasing mode.
    pub anti_aliasing: AntiAliasing,
    /// The directional light's shadow cascades.
    pub shadow_cascades: u8,
    /// How many local lights may cast shadows (ENG-REN-005's N).
    pub shadowed_local_lights: u8,
    /// Screen-space ambient occlusion.
    pub ssao: bool,
    /// Bloom.
    pub bloom: bool,
    /// The texture quality.
    pub texture_quality: TextureQuality,
    /// The draw distance scale in percent, applied to objects' maximum draw distances.
    pub draw_distance: u8,
    /// Vsync, on by default.
    pub vsync: bool,
}

impl Default for GraphicsSettings {
    /// High, with vsync on.
    fn default() -> Self {
        Self::preset_values(Preset::High, true)
    }
}

impl GraphicsSettings {
    /// A preset's values from ENG-REN's settings table, with the given vsync.
    pub fn preset_values(preset: Preset, vsync: bool) -> Self {
        let (render_scale, anti_aliasing, shadow_cascades, shadowed_local_lights, ssao) =
            match preset {
                Preset::Low => (67, AntiAliasing::Smaa, 2, 0, false),
                Preset::Medium => (83, AntiAliasing::Taa, 3, 2, true),
                Preset::High => (100, AntiAliasing::Taa, 4, 4, true),
            };
        let (texture_quality, draw_distance) = match preset {
            Preset::Low => (TextureQuality::Capped(1536 * MIB), 60),
            Preset::Medium => (TextureQuality::Capped(2560 * MIB), 80),
            Preset::High => (TextureQuality::Full, 100),
        };
        Self {
            render_scale,
            anti_aliasing,
            shadow_cascades,
            shadowed_local_lights,
            ssao,
            bloom: true,
            texture_quality,
            draw_distance,
            vsync,
        }
    }

    /// Applies a preset's values, keeping vsync.
    pub fn apply(&mut self, preset: Preset) {
        *self = Self::preset_values(preset, self.vsync);
    }

    /// The preset these settings match, or `None` for Custom.
    pub fn preset(&self) -> Option<Preset> {
        Preset::ALL
            .into_iter()
            .find(|&p| Self::preset_values(p, self.vsync) == *self)
    }

    /// These settings with every value in its range, for settings read from a file.
    pub fn clamped(mut self) -> Self {
        self.render_scale = self.render_scale.clamp(MIN_RENDER_SCALE, MAX_RENDER_SCALE);
        self.shadow_cascades = self.shadow_cascades.clamp(1, 4);
        self.shadowed_local_lights = self
            .shadowed_local_lights
            .min(crate::shadow::MAX_SHADOWED_LIGHTS);
        self.draw_distance = self.draw_distance.clamp(1, 100);
        self
    }

    /// The draw distance scale as a factor.
    pub fn draw_distance_scale(&self) -> f32 {
        f32::from(self.draw_distance) / 100.0
    }

    /// The 3D image's size for an output in physical pixels: each dimension times the render
    /// scale, rounded down to a whole pixel, and at least one pixel unless the output is empty.
    pub fn render_size(&self, output: (u32, u32)) -> (u32, u32) {
        let scale = u64::from(self.render_scale.clamp(MIN_RENDER_SCALE, MAX_RENDER_SCALE));
        let side = |s: u32| {
            let scaled = u64::from(s) * scale / 100;
            // At most `s`, since the scale is at most 100 %.
            u32::try_from(scaled).unwrap_or(s).max(s.min(1))
        };
        (side(output.0), side(output.1))
    }
}

/// The option that sets vsync for one run.
pub const VSYNC: &str = "--vsync";

/// A command-line option of render's without its value, or with a value it doesn't take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionError {
    /// The option, such as `--vsync`.
    pub option: &'static str,
    /// What is wrong with it.
    pub problem: String,
}

impl fmt::Display for OptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "option `{}`: {}", self.option, self.problem)
    }
}

impl std::error::Error for OptionError {}

/// Render's command-line options of one run, which work in every build and are not test hooks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Vsync for this run, overriding the setting without changing it.
    pub vsync: Option<bool>,
}

impl Options {
    /// Takes render's options out of the arguments, as `--vsync on` or `--vsync=off`, and
    /// returns the other arguments in order.
    pub fn parse(
        args: impl IntoIterator<Item = OsString>,
    ) -> Result<(Self, Vec<OsString>), OptionError> {
        let mut options = Self::default();
        let mut rest = Vec::new();
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            let Some(inline) = split(&arg) else {
                rest.push(arg);
                continue;
            };
            let value = inline.or_else(|| args.next_if(|n| !n.to_string_lossy().starts_with("--")));
            options.vsync = Some(match value.as_ref().and_then(|v| v.to_str()) {
                Some("on") => true,
                Some("off") => false,
                Some(other) if !other.is_empty() => {
                    return Err(OptionError {
                        option: VSYNC,
                        problem: format!("`{other}` is not `on` or `off`"),
                    });
                }
                _ => {
                    return Err(OptionError {
                        option: VSYNC,
                        problem: "needs `on` or `off`".to_owned(),
                    });
                }
            });
        }
        Ok((options, rest))
    }

    /// The vsync this run uses: the option's if given, else the setting's.
    pub fn vsync(&self, settings: &GraphicsSettings) -> bool {
        self.vsync.unwrap_or(settings.vsync)
    }
}

/// The inline value of a `--vsync` argument: `None` inside for `--vsync` alone.
fn split(arg: &OsStr) -> Option<Option<OsString>> {
    let text = arg.to_str()?;
    if text == VSYNC {
        return Some(None);
    }
    text.strip_prefix(VSYNC)
        .and_then(|r| r.strip_prefix('='))
        .map(|v| Some(OsString::from(v)))
}

#[cfg(test)]
mod tests;
