//! Interior volumes placed as scenery items (ADR-0018; ADR-0027): a box with its own ambient
//! light, exposure bias, and directional-light switch for render (ENG-REN, Lighting), and a
//! reverb preset for audio (ENG-AUD, Reverb).

use std::sync::Arc;

use mudwright_audio::ReverbPreset;
use mudwright_content::{Field, FieldType as T, Schema, Value};
use mudwright_core::math::Vec3;
use mudwright_ecs::Transform;
use mudwright_render::InteriorVolume;

use crate::place::vec3;
use crate::sound_event::number;

/// A reverb preset with a linear scale of its wet level.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reverb {
    /// The preset.
    pub preset: ReverbPreset,
    /// The scale of the preset's wet level.
    pub wet_scale: f32,
}

impl Reverb {
    /// A preset at its own wet level.
    pub const fn of(preset: ReverbPreset) -> Self {
        Self {
            preset,
            wet_scale: 1.0,
        }
    }
}

/// An interior volume scenery item: its box's full size before the item's scale, its
/// lighting, and the reverb it names, if any.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Volume {
    pub(crate) size: Vec3,
    pub(crate) ambient_color: Vec3,
    pub(crate) ambient_intensity: f32,
    pub(crate) exposure_bias: f32,
    pub(crate) directional_off: bool,
    pub(crate) reverb: Option<Reverb>,
}

/// The schema of a scenery item's `volume` table.
pub(crate) fn volume_schema() -> Schema {
    let three = || T::List(Box::new(T::Float));
    Schema::new(vec![
        Field::required("size", three()),
        Field::optional("ambient_color", three()),
        Field::optional("ambient_intensity", T::Float),
        Field::optional("exposure_bias", T::Float),
        Field::optional("directional_off", T::Bool),
        Field::optional("reverb", T::Text),
        Field::optional("reverb_wet", T::Float),
    ])
}

fn at_least_zero(table: &Value, field: &str, default: f32) -> Option<f32> {
    table
        .get(field)
        .map_or(Some(default), number)
        .filter(|v| *v >= 0.0 && v.is_finite())
}

impl Volume {
    /// The volume of a scenery item's `volume` table; `None` if it is invalid, which the
    /// place check reports.
    pub(crate) fn of_content(table: &Value) -> Option<Self> {
        let size = table.get("size").and_then(vec3)?;
        let ambient_color = table.get("ambient_color").map_or(Some(Vec3::ONE), vec3)?;
        if !size.cmpgt(Vec3::ZERO).all() || !ambient_color.cmpge(Vec3::ZERO).all() {
            return None;
        }
        let reverb = match table.get("reverb") {
            None => None,
            Some(v) => Some(Reverb {
                preset: ReverbPreset::from_name(v.as_str()?)?,
                wet_scale: at_least_zero(table, "reverb_wet", 1.0)?,
            }),
        };
        Some(Self {
            size,
            ambient_color,
            ambient_intensity: at_least_zero(table, "ambient_intensity", 0.0)?,
            exposure_bias: table.get("exposure_bias").map_or(Some(0.0), number)?,
            directional_off: table
                .get("directional_off")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            reverb,
        })
    }

    /// Whether `point` lies inside its box, placed at `t`.
    pub(crate) fn contains(&self, t: &Transform, point: Vec3) -> bool {
        let local = t.rotation.inverse() * (point - t.translation);
        local.abs().cmple(self.size * t.scale * 0.5).all()
    }

    /// Its box's volume in cubic meters, placed at `t`.
    pub(crate) fn box_volume(&self, t: &Transform) -> f32 {
        let s = self.size * t.scale;
        s.x * s.y * s.z
    }

    /// The volume as render applies it, placed at `t`, the item at `index` of the scenery
    /// of the place entry `entry`.
    pub(crate) fn interior(&self, t: &Transform, entry: &Arc<str>, index: u32) -> InteriorVolume {
        InteriorVolume {
            position: t.translation,
            rotation: t.rotation,
            size: self.size * t.scale,
            ambient_color: self.ambient_color,
            ambient_intensity: self.ambient_intensity,
            exposure_bias: self.exposure_bias,
            directional_off: self.directional_off,
            entry: Arc::clone(entry),
            index,
        }
    }
}

/// The names of the reverb presets, for messages.
fn preset_names() -> String {
    ReverbPreset::ALL
        .iter()
        .map(|p| format!("`{}`", p.name()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The problem with a reverb preset name, if it isn't one (ENG-AUD, Reverb).
pub(crate) fn check_preset(what: &str, v: &Value) -> Option<(usize, String)> {
    v.as_str()
        .and_then(ReverbPreset::from_name)
        .is_none()
        .then(|| {
            (
                v.span.start,
                format!(
                    "{what} names an unknown reverb preset; the presets are {}",
                    preset_names()
                ),
            )
        })
}

/// The problems of a scenery item's `volume` table, each with its byte offset.
pub(crate) fn check_volume(what: &str, table: &Value) -> Vec<(usize, String)> {
    let at = |field: &str| table.get(field).map_or(table.span.start, |v| v.span.start);
    let mut out = Vec::new();
    if table
        .get("size")
        .and_then(vec3)
        .is_none_or(|s| !s.cmpgt(Vec3::ZERO).all())
    {
        out.push((
            at("size"),
            format!("{what}'s interior volume needs `size = [x, y, z]`, each above 0 m"),
        ));
    }
    if table
        .get("ambient_color")
        .is_some_and(|v| vec3(v).is_none_or(|c| !c.cmpge(Vec3::ZERO).all()))
    {
        out.push((
            at("ambient_color"),
            format!("{what}'s `ambient_color` is three numbers of at least 0"),
        ));
    }
    for field in ["ambient_intensity", "reverb_wet"] {
        if table.get(field).is_some() && at_least_zero(table, field, 0.0).is_none() {
            out.push((
                at(field),
                format!("{what}'s `{field}` is a number of at least 0"),
            ));
        }
    }
    if let Some(v) = table.get("reverb") {
        out.extend(check_preset(&format!("{what}'s interior volume"), v));
    }
    out
}
