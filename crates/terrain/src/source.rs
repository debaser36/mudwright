//! The terrain source: its text format and every rule of its field table that needs no image
//! (ENG-TER, Source files, Grid and precision).

use std::fmt;

use mudwright_core::{Classify, Severity};
use toml::{Table, Value};

/// The most terrain layers (ENG-TER-005).
pub const MAX_LAYERS: usize = 16;
/// The most weight images, four layers each.
pub const MAX_WEIGHT_IMAGES: usize = 4;
/// The most kinds of ground cover in a layer.
pub const MAX_COVER_KINDS: usize = 4;
/// The most triangles in a ground cover mesh.
pub const MAX_COVER_TRIANGLES: u32 = 200;
/// The most samples along a grid side (ENG-TER-003).
pub const MAX_SAMPLES: u32 = 8001;
/// The cells along a side of the smallest level-of-detail block; a side is a multiple of it.
pub const BLOCK_CELLS: u32 = 32;
/// A region's bound in meters on every axis (ADR-0004).
pub const BOUND: f32 = 4000.0;
/// The spacing range in meters, and the default (ENG-TER-002).
pub const SPACING_RANGE: (f32, f32) = (0.5, 4.0);
/// The spacing default in meters.
pub const DEFAULT_SPACING: f32 = 1.0;
/// The smallest far shading distance in meters, and its default.
pub const MIN_FAR_SHADING: f32 = 60.0;
/// The far shading distance default in meters.
pub const DEFAULT_FAR_SHADING: f32 = 150.0;
/// The largest cover distance in meters, and its default.
pub const MAX_COVER_DISTANCE: f32 = 200.0;
/// The cover distance default in meters.
pub const DEFAULT_COVER_DISTANCE: f32 = 60.0;

/// Invalid terrain content the cooker rejects: it names the terrain source and, where one is
/// at fault, the image (ENG-TER-028).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TerrainError {
    /// The terrain source's file.
    pub source: String,
    /// The faulty image's logical path, where one is at fault.
    pub image: Option<String>,
    /// What is wrong.
    pub problem: String,
}

impl TerrainError {
    /// An error about the terrain source itself.
    pub fn new(source: &str, problem: impl Into<String>) -> Self {
        Self {
            source: source.to_owned(),
            image: None,
            problem: problem.into(),
        }
    }

    /// An error about one image.
    pub fn in_image(source: &str, image: &str, problem: impl Into<String>) -> Self {
        Self {
            source: source.to_owned(),
            image: Some(image.to_owned()),
            problem: problem.into(),
        }
    }
}

impl fmt::Display for TerrainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.image {
            Some(image) => write!(f, "{}: image `{image}`: {}", self.source, self.problem),
            None => write!(f, "{}: {}", self.source, self.problem),
        }
    }
}

impl std::error::Error for TerrainError {}

impl Classify for TerrainError {
    fn severity(&self) -> Severity {
        Severity::Recoverable
    }
}

/// How many weight points a terrain has per cell: full, half, or quarter of the grid's cells
/// per side (ENG-TER-007).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeightResolution {
    /// One weight point per sample.
    Full,
    /// One weight point per two cells.
    #[default]
    Half,
    /// One weight point per four cells.
    Quarter,
}

impl WeightResolution {
    /// The cells of the grid between neighboring weight points.
    pub fn divisor(self) -> u32 {
        match self {
            Self::Full => 1,
            Self::Half => 2,
            Self::Quarter => 4,
        }
    }

    /// The weight points along a side with `cells` cells.
    pub fn points(self, cells: u32) -> u32 {
        cells / self.divisor() + 1
    }
}

/// One kind of ground cover in a layer.
#[derive(Debug, Clone, PartialEq)]
pub struct Cover {
    /// The mesh's logical path.
    pub mesh: String,
    /// Instances per square meter, above 0 and at most 50.
    pub density: f32,
    /// The smallest and largest scale.
    pub size: (f32, f32),
    /// The layer weight at which it starts to grow.
    pub min_weight: f32,
}

/// One terrain layer: a ground material that tiles across the terrain.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    /// The base color texture's logical path.
    pub base_color: String,
    /// The normal texture's logical path.
    pub normal: String,
    /// The occlusion, roughness, and metallic texture's logical path.
    pub orm: String,
    /// The size in meters that one repeat of the textures covers.
    pub tiling: f32,
    /// The kinds of ground cover that grow on it.
    pub cover: Vec<Cover>,
    /// The surface tag for sounds.
    pub surface: Option<String>,
}

/// A parsed terrain source (ENG-TER, Source files).
#[derive(Debug, Clone, PartialEq)]
pub struct TerrainSource {
    /// The heightmap's logical path.
    pub heightmap: String,
    /// The heights of value 0 and value 65,535, in meters.
    pub height_range: (f32, f32),
    /// The region-space X and Z of the first sample; `None` centers the grid on the origin.
    pub origin: Option<[f32; 2]>,
    /// The distance between neighboring samples, in meters.
    pub spacing: f32,
    /// The hole mask's logical path.
    pub hole_mask: Option<String>,
    /// The weight images' logical paths.
    pub weight_images: Vec<String>,
    /// The weight points' density.
    pub weight_resolution: WeightResolution,
    /// The layers: entry n is layer n.
    pub layers: Vec<Layer>,
    /// The distance in meters beyond which terrain shades from the color map alone.
    pub far_shading_distance: f32,
    /// The distance in meters within which ground cover grows.
    pub cover_distance: f32,
}

/// Whether text is a logical path: lower-case ASCII letters, digits, `_`, `-`, and `/`, with
/// no empty segment (ENG-ASSET, Asset identity).
pub fn is_logical_path(text: &str) -> bool {
    !text.is_empty()
        && text.split('/').all(|segment| {
            !segment.is_empty()
                && segment
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
        })
}

struct Parse {
    file: String,
    errors: Vec<TerrainError>,
}

impl Parse {
    fn err(&mut self, problem: String) {
        self.errors.push(TerrainError::new(&self.file, problem));
    }

    fn value(&mut self, t: &mut Table, key: &str, ctx: &str, required: bool) -> Option<Value> {
        let v = t.remove(key);
        if v.is_none() && required {
            self.err(format!("{ctx}`{key}` is required"));
        }
        v
    }

    fn number(&mut self, t: &mut Table, key: &str, ctx: &str, required: bool) -> Option<f64> {
        match self.value(t, key, ctx, required)? {
            Value::Float(f) if f.is_finite() => Some(f),
            Value::Integer(i) => Some(i as f64),
            _ => {
                self.err(format!("{ctx}`{key}` must be a finite number"));
                None
            }
        }
    }

    fn text(&mut self, t: &mut Table, key: &str, ctx: &str, required: bool) -> Option<String> {
        match self.value(t, key, ctx, required)? {
            Value::String(s) => Some(s),
            _ => {
                self.err(format!("{ctx}`{key}` must be text"));
                None
            }
        }
    }

    fn path(&mut self, t: &mut Table, key: &str, ctx: &str, required: bool) -> Option<String> {
        let p = self.text(t, key, ctx, required)?;
        self.checked_path(p, key, ctx)
    }

    fn checked_path(&mut self, p: String, key: &str, ctx: &str) -> Option<String> {
        if is_logical_path(&p) {
            Some(p)
        } else {
            self.err(format!(
                "{ctx}`{key}` is `{p}`, which isn't a logical path: lower-case letters, digits, `_`, `-`, and `/` only"
            ));
            None
        }
    }

    fn pair(&mut self, t: &mut Table, key: &str, ctx: &str, required: bool) -> Option<[f64; 2]> {
        let found = match self.value(t, key, ctx, required)? {
            Value::Array(a) => match a.as_slice() {
                [a, b] => as_number(a).zip(as_number(b)).map(|(a, b)| [a, b]),
                _ => None,
            },
            _ => None,
        };
        if found.is_none() {
            self.err(format!("{ctx}`{key}` must be a list of two numbers"));
        }
        found
    }

    fn tables(&mut self, t: &mut Table, key: &str, ctx: &str) -> Vec<Table> {
        match t.remove(key) {
            None => Vec::new(),
            Some(Value::Array(a)) if a.iter().all(Value::is_table) => a
                .into_iter()
                .filter_map(|v| match v {
                    Value::Table(t) => Some(t),
                    _ => None,
                })
                .collect(),
            Some(_) => {
                self.err(format!("{ctx}`{key}` must be a list of tables"));
                Vec::new()
            }
        }
    }

    /// A number within `lo..=hi`, as `f32`.
    fn within(&mut self, v: Option<f64>, key: &str, ctx: &str, lo: f32, hi: f32) -> Option<f32> {
        let v = v? as f32;
        if (lo..=hi).contains(&v) {
            Some(v)
        } else {
            self.err(format!("{ctx}`{key}` is {v}, outside {lo} to {hi}"));
            None
        }
    }

    fn unknown(&mut self, t: Table, ctx: &str) {
        for key in t.keys() {
            self.err(format!("{ctx}unknown key `{key}`"));
        }
    }
}

fn as_number(v: &Value) -> Option<f64> {
    match v {
        Value::Float(f) if f.is_finite() => Some(*f),
        Value::Integer(i) => Some(*i as f64),
        _ => None,
    }
}

impl Parse {
    fn cover(&mut self, mut t: Table, ctx: &str) -> Option<Cover> {
        let mesh = self.path(&mut t, "mesh", ctx, true);
        let density = self.number(&mut t, "density", ctx, true);
        let density = match density {
            Some(d) if d > 0.0 && d <= 50.0 => Some(d as f32),
            Some(d) => {
                self.err(format!(
                    "{ctx}`density` is {d}, above 0 and at most 50 needed"
                ));
                None
            }
            None => None,
        };
        let size = self.pair(&mut t, "size", ctx, false);
        let size = match size {
            Some([lo, hi]) if lo > 0.0 && lo <= hi => Some((lo as f32, hi as f32)),
            Some(_) => {
                self.err(format!(
                    "{ctx}`size` needs both scales above 0, minimum not above maximum"
                ));
                None
            }
            None => Some((1.0, 1.0)),
        };
        let min_weight = self.number(&mut t, "min_weight", ctx, false);
        let min_weight = match min_weight {
            Some(w) => self.within(Some(w), "min_weight", ctx, 0.0, 1.0),
            None => Some(0.5),
        };
        self.unknown(t, ctx);
        Some(Cover {
            mesh: mesh?,
            density: density?,
            size: size?,
            min_weight: min_weight?,
        })
    }

    fn layer(&mut self, mut t: Table, n: usize) -> Option<Layer> {
        let ctx = format!("layer {n}: ");
        let base_color = self.path(&mut t, "base_color", &ctx, true);
        let normal = self.path(&mut t, "normal", &ctx, true);
        let orm = self.path(&mut t, "orm", &ctx, true);
        let tiling = self.number(&mut t, "tiling", &ctx, true);
        let tiling = match tiling {
            Some(v) if v > 0.0 => Some(v as f32),
            Some(v) => {
                self.err(format!("{ctx}`tiling` is {v}, above 0 needed"));
                None
            }
            None => None,
        };
        let surface = self.text(&mut t, "surface", &ctx, false);
        let covers = self.tables(&mut t, "cover", &ctx);
        if covers.len() > MAX_COVER_KINDS {
            self.err(format!(
                "{ctx}{} ground cover entries, at most {MAX_COVER_KINDS} allowed",
                covers.len()
            ));
        }
        let cover: Vec<Option<Cover>> = covers
            .into_iter()
            .enumerate()
            .map(|(i, c)| self.cover(c, &format!("layer {n} cover {i}: ")))
            .collect();
        self.unknown(t, &ctx);
        Some(Layer {
            base_color: base_color?,
            normal: normal?,
            orm: orm?,
            tiling: tiling?,
            cover: cover.into_iter().collect::<Option<_>>()?,
            surface,
        })
    }
}

/// Parses a terrain source and checks every rule of its field table that needs no image. Every
/// error names the source (ENG-TER-028).
pub fn parse_source(file: &str, bytes: &[u8]) -> Result<TerrainSource, Vec<TerrainError>> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Err(vec![TerrainError::new(file, "isn't UTF-8 text")]);
    };
    let mut t: Table = text.parse().map_err(|e: toml::de::Error| {
        let line = e.span().map_or(1, |s| {
            text[..s.start.min(text.len())].lines().count().max(1)
        });
        vec![TerrainError::new(
            file,
            format!("doesn't parse, line {line}: {}", e.message()),
        )]
    })?;
    let mut p = Parse {
        file: file.to_owned(),
        errors: Vec::new(),
    };
    let heightmap = p.path(&mut t, "heightmap", "", true);
    let range = p.pair(&mut t, "height_range", "", true);
    let height_range = match range {
        Some([lo, hi])
            if lo < hi && lo.abs() <= f64::from(BOUND) && hi.abs() <= f64::from(BOUND) =>
        {
            Some((lo as f32, hi as f32))
        }
        Some([lo, hi]) => {
            p.err(format!(
                "`height_range` is {lo} to {hi}: the minimum must be below the maximum, both within ±{BOUND} m"
            ));
            None
        }
        None => None,
    };
    let origin = p
        .pair(&mut t, "origin", "", false)
        .map(|[x, z]| [x as f32, z as f32]);
    let spacing = p.number(&mut t, "spacing", "", false);
    let spacing = match spacing {
        None => Some(DEFAULT_SPACING),
        s => p.within(s, "spacing", "", SPACING_RANGE.0, SPACING_RANGE.1),
    };
    let hole_mask = p.path(&mut t, "hole_mask", "", false);
    let mut weight_images = Vec::new();
    match t.remove("weight_images") {
        None => {}
        Some(Value::Array(a)) => {
            if a.len() > MAX_WEIGHT_IMAGES {
                p.err(format!(
                    "`weight_images` lists {} images, at most {MAX_WEIGHT_IMAGES} allowed",
                    a.len()
                ));
            }
            for v in a {
                match v {
                    Value::String(s) => {
                        weight_images.extend(p.checked_path(s, "weight_images", ""))
                    }
                    _ => p.err("`weight_images` must list logical paths".to_owned()),
                }
            }
        }
        Some(_) => p.err("`weight_images` must be a list of logical paths".to_owned()),
    }
    let weight_resolution = match p.text(&mut t, "weight_resolution", "", false).as_deref() {
        None | Some("half") => WeightResolution::Half,
        Some("full") => WeightResolution::Full,
        Some("quarter") => WeightResolution::Quarter,
        Some(other) => {
            p.err(format!(
                "`weight_resolution` is `{other}`, `full`, `half`, or `quarter` needed"
            ));
            WeightResolution::Half
        }
    };
    let far = p.number(&mut t, "far_shading_distance", "", false);
    let far_shading_distance = match far {
        None => Some(DEFAULT_FAR_SHADING),
        s => p.within(s, "far_shading_distance", "", MIN_FAR_SHADING, f32::MAX),
    };
    let cover = p.number(&mut t, "cover_distance", "", false);
    let cover_distance = match cover {
        None => Some(DEFAULT_COVER_DISTANCE),
        s => p.within(s, "cover_distance", "", 0.0, MAX_COVER_DISTANCE),
    };
    let entries = p.tables(&mut t, "layer", "");
    if entries.is_empty() || entries.len() > MAX_LAYERS {
        p.err(format!(
            "{} layers, 1 to {MAX_LAYERS} needed",
            entries.len()
        ));
    }
    let layers: Vec<Option<Layer>> = entries
        .into_iter()
        .enumerate()
        .map(|(n, l)| p.layer(l, n))
        .collect();
    p.unknown(t, "");
    if !p.errors.is_empty() {
        return Err(p.errors);
    }
    // Every `?` below holds: a missing value recorded an error above.
    let all = (|| {
        Some(TerrainSource {
            heightmap: heightmap?,
            height_range: height_range?,
            origin,
            spacing: spacing?,
            hole_mask,
            weight_images,
            weight_resolution,
            layers: layers.into_iter().collect::<Option<_>>()?,
            far_shading_distance: far_shading_distance?,
            cover_distance: cover_distance?,
        })
    })();
    all.ok_or_else(|| vec![TerrainError::new(file, "isn't valid")])
}
