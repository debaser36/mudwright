//! The `theme` content kind (ENG-UI, Themes): its schema and check, its resolution into the
//! toolkit's [`Theme`], and the choice of the theme screens use (ENG-UI, Failures).
//!
//! An entry's fields, in TOML:
//!
//! ```text
//! [[theme]]
//! id = "main"
//! colors = { ink = "#e8e0d0", accent = "#c89632" }   # shared colors
//! spacings = { pad = 8 }                               # shared spacings, in UI units
//!
//! [theme.text_styles.body]
//! fonts = ["fonts/serif.ttf", "fonts/symbols.ttf"]     # the font chain
//! size = 24
//! color = "ink"
//! line_height = 1.2
//!
//! [theme.styles.button.default]                        # a style of each widget kind
//! normal = { background = "#3a3a3a", border = { width = "2", color = "accent" }, padding = "pad", text = "body", focus_sound = "ui_tick", activate_sound = "ui_click" }
//! focused = { background = "accent" }                  # overrides the normal look
//! # A nine-slice image: `image = "ui/frame.png"`, `slice = [left, top, right, bottom]` in texels.
//!
//! [[theme.transitions]]
//! from = "normal"
//! to = "focused"
//! duration = 0.15                                      # seconds
//! easing = "ease_out"                                  # linear, ease_in, ease_out, ease_in_out
//! ```
//!
//! A color is `#rrggbb`, `#rrggbbaa`, or a shared color's name; a spacing is a number in a
//! string, such as `"8"`, or a shared spacing's name. The schema's closed set of types has no
//! field that takes either a number or a name, so spacings are strings.

use std::collections::HashMap;
use std::sync::Arc;

use mudwright_content::{ContentKind, Entry, Field, FieldType as T, Schema, Value, ValueKind};
use mudwright_ui::{
    Background, Border, Easing, FontId, Look, TextStyle, Theme, ThemeImage, Transition, Ui,
    WidgetKind, WidgetState, WidgetStyle,
};

/// The theme kind's name.
pub const THEME_KIND: &str = "theme";

/// The sound event kind that looks name (ENG-AUD, Naming sounds).
const SOUND_EVENT_KIND: &str = "sound_event";

/// What the cook knows of the assets a theme names.
pub trait ThemeAssets: Send + Sync {
    /// Whether a font asset exists at this logical path.
    fn has_font(&self, path: &str) -> bool;
    /// Whether an image asset exists at this logical path.
    fn has_image(&self, path: &str) -> bool;
}

/// What a running game reads a theme's fonts and images from.
pub trait ThemeSource {
    /// The bytes of the font asset at a logical path.
    fn font(&self, path: &str) -> Option<Vec<u8>>;
    /// The size in texels of the image asset at a logical path.
    fn image_size(&self, path: &str) -> Option<[u32; 2]>;
}

/// The `theme` kind, checking fonts and images against `assets` (ENG-UI-024).
pub fn theme_kind(assets: Arc<dyn ThemeAssets>) -> ContentKind {
    let text = || T::Text;
    let look = Schema::new(vec![
        Field::optional("background", text()),
        Field::optional("image", T::AssetPath),
        Field::optional("slice", T::List(Box::new(T::Float))),
        Field::optional(
            "border",
            T::Table(Schema::new(vec![
                Field::required("width", text()),
                Field::required("color", text()),
            ])),
        ),
        Field::optional("padding", text()),
        Field::optional("text", text()),
        Field::optional("focus_sound", T::EntryRef(SOUND_EVENT_KIND.to_owned())),
        Field::optional("activate_sound", T::EntryRef(SOUND_EVENT_KIND.to_owned())),
    ]);
    let style = Schema::new(
        WidgetState::ALL
            .iter()
            .map(|s| Field::optional(s.name(), T::Table(look.clone())))
            .collect(),
    );
    let text_style = Schema::new(vec![
        Field::required("fonts", T::List(Box::new(T::AssetPath))),
        Field::required("size", T::Float),
        Field::optional("color", text()),
        Field::optional("line_height", T::Float),
    ]);
    let transition = Schema::new(vec![
        Field::required("from", text()),
        Field::required("to", text()),
        Field::required("duration", T::Float),
        Field::optional("easing", text()),
    ]);
    ContentKind {
        name: THEME_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::optional("colors", T::Map(Box::new(text()))),
            Field::optional("spacings", T::Map(Box::new(T::Float))),
            Field::optional("text_styles", T::Map(Box::new(T::Table(text_style)))),
            Field::required(
                "styles",
                T::Map(Box::new(T::Map(Box::new(T::Table(style))))),
            ),
            Field::optional("transitions", T::List(Box::new(T::Table(transition)))),
        ]),
        cook_version: 1,
        check: Some(Arc::new(move |entry| check_theme(entry, &*assets))),
    }
}

fn table(v: Option<&Value>) -> &[(String, std::ops::Range<usize>, Value)] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Table(t)) => t,
        _ => &[],
    }
}

fn items(v: Option<&Value>) -> &[Value] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Array(a)) => a,
        _ => &[],
    }
}

fn number(v: &Value) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(i) => Some(i as f32),
        _ => None,
    }
}

/// A `#rrggbb` or `#rrggbbaa` color, premultiplied.
fn hex(text: &str) -> Option<[u8; 4]> {
    let digits = text.strip_prefix('#')?;
    if !matches!(digits.len(), 6 | 8) || !digits.is_ascii() {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&digits[i..i + 2], 16).ok();
    let a = if digits.len() == 8 { byte(6)? } else { 255 };
    let pre = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
    Some([pre(byte(0)?), pre(byte(2)?), pre(byte(4)?), a])
}

/// A theme's shared values.
struct Shared<'a> {
    colors: HashMap<&'a str, &'a str>,
    spacings: HashMap<&'a str, f32>,
}

impl<'a> Shared<'a> {
    fn of(fields: &'a Value) -> Self {
        let colors = table(fields.get("colors"))
            .iter()
            .filter_map(|(k, _, v)| Some((k.as_str(), v.as_str()?)))
            .collect();
        let spacings = table(fields.get("spacings"))
            .iter()
            .filter_map(|(k, _, v)| Some((k.as_str(), number(v)?)))
            .collect();
        Self { colors, spacings }
    }

    fn color(&self, text: &str) -> Option<[u8; 4]> {
        hex(text).or_else(|| hex(self.colors.get(text)?))
    }

    fn spacing(&self, text: &str) -> Option<f32> {
        match text.parse::<f32>() {
            Ok(n) => Some(n).filter(|n| n.is_finite() && *n >= 0.0),
            Err(_) => self.spacings.get(text).copied(),
        }
    }
}

/// The check of a theme: every widget kind has a `default` style, and every text style, font,
/// image, color, and spacing it names exists (ENG-UI-024). The references stage checks the
/// sound events.
fn check_theme(entry: &Entry, assets: &dyn ThemeAssets) -> Vec<(usize, String)> {
    let f = &entry.fields;
    let shared = Shared::of(f);
    let mut errors = Vec::new();
    for (name, _, v) in table(f.get("colors")) {
        if v.as_str().and_then(hex).is_none() {
            let m = format!("the shared color `{name}` must be `#rrggbb` or `#rrggbbaa`");
            errors.push((v.span.start, m));
        }
    }
    let color = |errors: &mut Vec<_>, v: Option<&Value>, at: &str| {
        if let Some(v) = v
            && v.as_str().and_then(|t| shared.color(t)).is_none()
        {
            let m = format!("`{at}` is neither `#rrggbb`, `#rrggbbaa`, nor a shared color");
            errors.push((v.span.start, m));
        }
    };
    let spacing = |errors: &mut Vec<_>, v: Option<&Value>, at: &str| {
        if let Some(v) = v
            && v.as_str().and_then(|t| shared.spacing(t)).is_none()
        {
            let m = format!("`{at}` is neither a number of at least 0 nor a shared spacing");
            errors.push((v.span.start, m));
        }
    };
    let text_styles = table(f.get("text_styles"));
    for (name, _, style) in text_styles {
        let fonts = items(style.get("fonts"));
        if fonts.is_empty() {
            let m = format!("the text style `{name}` names no font");
            errors.push((style.span.start, m));
        }
        for font in fonts {
            if let Some(path) = font.as_str()
                && !assets.has_font(path)
            {
                let m =
                    format!("the text style `{name}` names the font `{path}`, which doesn't exist");
                errors.push((font.span.start, m));
            }
        }
        for (key, v) in [
            ("size", style.get("size")),
            ("line_height", style.get("line_height")),
        ] {
            if let Some(v) = v
                && number(v).is_none_or(|n| n <= 0.0)
            {
                let m = format!("`text_styles.{name}.{key}` must be above 0");
                errors.push((v.span.start, m));
            }
        }
        color(
            &mut errors,
            style.get("color"),
            &format!("text_styles.{name}.color"),
        );
    }
    let styles = f.get("styles");
    for (kind, span, _) in table(styles) {
        if WidgetKind::from_name(kind).is_none() {
            let names: Vec<_> = WidgetKind::ALL.iter().map(|k| k.name()).collect();
            let m = format!(
                "`{kind}` is not a widget kind, which are {}",
                names.join(", ")
            );
            errors.push((span.start, m));
        }
    }
    for kind in WidgetKind::ALL {
        let of_kind = styles.and_then(|s| s.get(kind.name()));
        if of_kind.and_then(|s| s.get("default")).is_none() {
            let at = of_kind.or(styles).map_or(f.span.start, |v| v.span.start);
            errors.push((
                at,
                format!("the widget kind `{}` has no `default` style", kind.name()),
            ));
        }
    }
    for (kind, _, of_kind) in table(styles) {
        for (name, _, style) in table(Some(of_kind)) {
            for (state, _, look) in table(Some(style)) {
                let at = format!("styles.{kind}.{name}.{state}");
                color(
                    &mut errors,
                    look.get("background"),
                    &format!("{at}.background"),
                );
                spacing(&mut errors, look.get("padding"), &format!("{at}.padding"));
                if let Some(border) = look.get("border") {
                    color(
                        &mut errors,
                        border.get("color"),
                        &format!("{at}.border.color"),
                    );
                    spacing(
                        &mut errors,
                        border.get("width"),
                        &format!("{at}.border.width"),
                    );
                }
                if let Some(v) = look.get("text")
                    && let Some(t) = v.as_str()
                    && !text_styles.iter().any(|(n, _, _)| n == t)
                {
                    let m = format!(
                        "`{at}.text` names the text style `{t}`, which the theme doesn't have"
                    );
                    errors.push((v.span.start, m));
                }
                if let Some(v) = look.get("image")
                    && let Some(path) = v.as_str()
                    && !assets.has_image(path)
                {
                    let m = format!("`{at}.image` names the image `{path}`, which doesn't exist");
                    errors.push((v.span.start, m));
                }
                if let Some(v) = look.get("slice") {
                    let insets = items(Some(v));
                    if look.get("image").is_none()
                        || insets.len() != 4
                        || insets.iter().any(|i| number(i).is_none_or(|n| n < 0.0))
                    {
                        let m = format!("`{at}.slice` needs an image and 4 insets of at least 0");
                        errors.push((v.span.start, m));
                    }
                }
            }
        }
    }
    for t in items(f.get("transitions")) {
        for key in ["from", "to"] {
            if let Some(v) = t.get(key)
                && v.as_str().and_then(WidgetState::from_name).is_none()
            {
                let m =
                    format!("a transition's `{key}` is not normal, focused, pressed, or disabled");
                errors.push((v.span.start, m));
            }
        }
        if let Some(v) = t.get("duration")
            && number(v).is_none_or(|d| d < 0.0)
        {
            errors.push((
                v.span.start,
                "a transition's `duration` must be at least 0".to_owned(),
            ));
        }
        if let Some(v) = t.get("easing")
            && v.as_str().and_then(Easing::from_name).is_none()
        {
            let m = "a transition's `easing` is not linear, ease_in, ease_out, or ease_in_out";
            errors.push((v.span.start, m.to_owned()));
        }
    }
    errors
}

/// A look from its table, over `base`: the fields it sets replace `base`'s.
fn look_of(
    v: Option<&Value>,
    base: &Look,
    shared: &Shared<'_>,
    images: &mut dyn FnMut(&str) -> u32,
) -> Look {
    let mut look = base.clone();
    let Some(v) = v else {
        return look;
    };
    let str_of = |key: &str| v.get(key).and_then(Value::as_str);
    if let Some(c) = str_of("background").and_then(|t| shared.color(t)) {
        look.background = Background::Color(c);
    }
    if let Some(path) = str_of("image") {
        let mut insets = [0.0; 4];
        for (i, n) in items(v.get("slice"))
            .iter()
            .filter_map(number)
            .take(4)
            .enumerate()
        {
            insets[i] = n;
        }
        look.background = Background::Image {
            image: images(path),
            insets,
        };
    }
    if let Some(b) = v.get("border") {
        let width = b
            .get("width")
            .and_then(Value::as_str)
            .and_then(|t| shared.spacing(t));
        let color = b
            .get("color")
            .and_then(Value::as_str)
            .and_then(|t| shared.color(t));
        if let (Some(width), Some(color)) = (width, color) {
            look.border = Some(Border { width, color });
        }
    }
    if let Some(p) = str_of("padding").and_then(|t| shared.spacing(t)) {
        look.padding = p;
    }
    let owned = |key: &str| str_of(key).map(str::to_owned);
    look.text = owned("text").or(look.text);
    look.focus_sound = owned("focus_sound").or(look.focus_sound);
    look.activate_sound = owned("activate_sound").or(look.activate_sound);
    look
}

/// Resolves a valid theme entry for the toolkit. A font that doesn't load drops out of its
/// chain, and a chain left empty takes the built-in font (ENG-UI, Failures).
pub fn resolve_theme(
    entry: &Entry,
    fonts: &mut dyn FnMut(&str) -> Option<FontId>,
    image_size: &dyn Fn(&str) -> Option<[u32; 2]>,
    built_in: Option<FontId>,
) -> Theme {
    let f = &entry.fields;
    let shared = Shared::of(f);
    let mut theme = Theme::new(Theme::built_in(built_in).fallback_text);
    for (name, _, v) in table(f.get("text_styles")) {
        let mut chain: Vec<FontId> = items(v.get("fonts"))
            .iter()
            .filter_map(|p| fonts(p.as_str()?))
            .collect();
        if chain.is_empty() {
            chain.extend(built_in);
        }
        let mut style = TextStyle::new(chain, v.get("size").and_then(number).unwrap_or(24.0));
        if let Some(c) = v
            .get("color")
            .and_then(Value::as_str)
            .and_then(|t| shared.color(t))
        {
            style.color = c;
        }
        if let Some(h) = v.get("line_height").and_then(number) {
            style.line_height = h;
        }
        theme.text_styles.insert(name.clone(), style);
    }
    let mut images: Vec<ThemeImage> = Vec::new();
    let mut image = |path: &str| {
        let i = match images.iter().position(|i| i.path == path) {
            Some(i) => i,
            None => {
                let size = image_size(path).unwrap_or([1, 1]);
                images.push(ThemeImage {
                    path: path.to_owned(),
                    size,
                });
                images.len() - 1
            }
        };
        i as u32
    };
    for (kind, _, of_kind) in table(f.get("styles")) {
        let Some(kind) = WidgetKind::from_name(kind) else {
            continue;
        };
        for (name, _, style) in table(Some(of_kind)) {
            let normal = look_of(style.get("normal"), &Look::default(), &shared, &mut image);
            let looks = WidgetState::ALL.map(|s| match s {
                WidgetState::Normal => normal.clone(),
                _ => look_of(style.get(s.name()), &normal, &shared, &mut image),
            });
            theme.set_style(kind, name, WidgetStyle { looks });
        }
    }
    theme.images = images;
    for t in items(f.get("transitions")) {
        let state = |key: &str| {
            t.get(key)
                .and_then(Value::as_str)
                .and_then(WidgetState::from_name)
        };
        if let (Some(from), Some(to)) = (state("from"), state("to")) {
            theme.transitions.push(Transition {
                from,
                to,
                duration: t.get("duration").and_then(number).unwrap_or(0.0),
                easing: t
                    .get("easing")
                    .and_then(Value::as_str)
                    .and_then(Easing::from_name)
                    .unwrap_or_default(),
            });
        }
    }
    theme
}

/// Chooses and resolves the theme screens use, and keeps the fonts it registered with the
/// toolkit, so a reloaded theme doesn't register them again.
#[derive(Debug, Default)]
pub struct Themes {
    fonts: HashMap<String, Option<FontId>>,
}

impl Themes {
    /// No fonts registered yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the toolkit's theme from the game's active theme entry: `active` is the ID the
    /// game registered, and `entry` that entry if it is valid. Without a registered theme,
    /// or with an invalid one, screens use the built-in theme, and an invalid one is logged
    /// (ENG-UI-025). Call it again when hot reload changes the entry (ENG-UI-022).
    pub fn apply(
        &mut self,
        ui: &mut Ui,
        active: Option<&str>,
        entry: Option<&Entry>,
        source: &dyn ThemeSource,
    ) {
        let built_in = ui.built_in_font();
        let theme = match (active, entry) {
            (None, _) => Theme::built_in(built_in),
            (Some(id), None) => {
                log::error!(
                    "the theme `{id}` is invalid or missing, so screens use the built-in theme"
                );
                Theme::built_in(built_in)
            }
            (Some(_), Some(entry)) => {
                let cache = &mut self.fonts;
                let mut font = |path: &str| {
                    *cache.entry(path.to_owned()).or_insert_with(|| {
                        let added = source
                            .font(path)
                            .ok_or_else(|| "it can't be read".to_owned())
                            .and_then(|bytes| ui.add_font(bytes).map_err(|e| e.to_string()));
                        added
                            .inspect_err(|e| {
                                log::error!("the font `{path}` doesn't load, so text skips it: {e}")
                            })
                            .ok()
                    })
                };
                resolve_theme(entry, &mut font, &|p| source.image_size(p), built_in)
            }
        };
        ui.set_theme(theme);
    }
}

#[cfg(test)]
mod tests;
