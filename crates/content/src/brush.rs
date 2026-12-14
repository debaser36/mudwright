//! Scatter brush presets: entries of an editor-only content kind that the cooker leaves out
//! (ENG-EDIT, Scenery scatter brush). Every build registers the kind, so content holding
//! presets validates with or without the editor.

use std::sync::Arc;

use crate::parse::Entry;
use crate::schema::{ContentKind, Field, FieldType, Schema};
use crate::value::{Value, ValueKind};

/// The scatter brush preset kind's name.
pub const SCATTER_BRUSH_KIND: &str = "scatter_brush";

/// A scatter brush preset, read from its entry.
#[derive(Debug, Clone, PartialEq)]
pub struct ScatterPreset {
    /// The assets to choose from, with their weights, each above 0.
    pub assets: Vec<(String, f32)>,
    /// Items per square meter.
    pub density: f32,
    /// The minimum horizontal distance between items, in meters.
    pub spacing: f32,
    /// The range of the rotation about the vertical axis, in degrees.
    pub rotation: [f32; 2],
    /// The range of the uniform scale.
    pub scale: [f32; 2],
    /// The range of how far an item sinks into the ground, in meters.
    pub sink: [f32; 2],
    /// Whether items tilt to the ground's slope.
    pub align: bool,
    /// The steepest ground an item goes on, in degrees from level.
    pub slope_limit: f32,
}

/// The scatter brush preset kind.
pub fn scatter_brush_kind() -> ContentKind {
    let range = || FieldType::List(Box::new(FieldType::Float));
    ContentKind {
        name: SCATTER_BRUSH_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required(
                "assets",
                FieldType::List(Box::new(FieldType::Table(Schema::new(vec![
                    Field::required("asset", FieldType::AssetPath),
                    Field::optional("weight", FieldType::Float),
                ])))),
            ),
            Field::required("density", FieldType::Float),
            Field::optional("spacing", FieldType::Float),
            Field::optional("rotation", range()),
            Field::optional("scale", range()),
            Field::optional("sink", range()),
            Field::optional("align", FieldType::Bool),
            Field::optional("slope_limit", FieldType::Float),
        ]),
        cook_version: 1,
        check: Some(Arc::new(|entry| match ScatterPreset::from_entry(entry) {
            Ok(_) => Vec::new(),
            Err(e) => vec![e],
        })),
    }
}

fn number(v: &Value) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(i) => Some(i as f32),
        _ => None,
    }
}

impl ScatterPreset {
    /// The preset an entry of the kind sets, or the byte offset and message of its first
    /// problem.
    pub fn from_entry(entry: &Entry) -> Result<Self, (usize, String)> {
        let fields = &entry.fields;
        let at = |v: Option<&Value>| v.map_or(fields.span.start, |v| v.span.start);
        let float = |key: &str, default: f32, ok: fn(f32) -> bool, what: &str| {
            let v = fields.get(key);
            match v {
                None => Ok(default),
                Some(v) => number(v)
                    .filter(|n| ok(*n))
                    .ok_or_else(|| (v.span.start, format!("`{key}` is {what}"))),
            }
        };
        let range = |key: &str, default: [f32; 2], ok: fn(f32) -> bool, what: &str| {
            let Some(v) = fields.get(key) else {
                return Ok(default);
            };
            let pair = match &v.kind {
                ValueKind::Array(items) => match items.as_slice() {
                    [a, b] => number(a).zip(number(b)),
                    _ => None,
                },
                _ => None,
            };
            match pair {
                Some((a, b)) if a <= b && ok(a) && ok(b) => Ok([a, b]),
                _ => Err((
                    v.span.start,
                    format!("`{key}` is two numbers, `[low, high]`, {what}"),
                )),
            }
        };
        let mut assets = Vec::new();
        if let Some(ValueKind::Array(items)) = fields.get("assets").map(|v| &v.kind) {
            for item in items {
                let path = item.get("asset").and_then(Value::as_str);
                let weight = match item.get("weight") {
                    None => Some(1.0),
                    Some(w) => number(w).filter(|w| *w > 0.0),
                };
                match (path, weight) {
                    (Some(p), Some(w)) => assets.push((p.to_owned(), w)),
                    (None, _) => return Err((item.span.start, "an asset has no `asset`".into())),
                    (_, None) => {
                        return Err((
                            at(item.get("weight")),
                            "an asset's `weight` is a number above 0".to_owned(),
                        ));
                    }
                }
            }
        }
        if assets.is_empty() {
            return Err((
                at(fields.get("assets")),
                "a scatter brush has at least one asset".to_owned(),
            ));
        }
        Ok(Self {
            assets,
            density: float("density", 0.0, |d| d > 0.0, "a number above 0")?,
            spacing: float(
                "spacing",
                0.0,
                |s| s >= 0.0,
                "a number of meters, 0 or more",
            )?,
            rotation: range("rotation", [0.0, 360.0], f32::is_finite, "in degrees")?,
            scale: range("scale", [1.0, 1.0], |s| s > 0.0, "each above 0")?,
            sink: range("sink", [0.0, 0.0], f32::is_finite, "in meters")?,
            align: fields
                .get("align")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            slope_limit: float(
                "slope_limit",
                90.0,
                |s| (0.0..=90.0).contains(&s),
                "a number of degrees from 0 to 90",
            )?,
        })
    }

    /// Whether the preset places this asset, for the erase mode.
    pub fn has_asset(&self, path: &str) -> bool {
        self.assets.iter().any(|(a, _)| a == path)
    }
}

#[cfg(test)]
mod tests;
