//! Text styles, shaping and line breaking on parley, and the layout cache (ENG-UI, Text). Only
//! this module and the font registry see parley's types (ADR-0029).

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use mudwright_core::math::Vec2;
use parley::{
    FontFamily, FontFamilyName, Layout, LayoutContext, LineHeight, OverflowWrap,
    PositionedLayoutItem, StyleProperty,
};

use crate::font::{FontId, Fonts};
use crate::rect::Rect;

/// How text looks: a chain of fonts, a size, a color, and a line height (ENG-UI, Text).
#[derive(Debug, Clone, PartialEq)]
pub struct TextStyle {
    /// Fonts tried in order for each character (ENG-UI-018).
    pub fonts: Vec<FontId>,
    /// The size in UI units.
    pub size: f32,
    /// Premultiplied RGBA in sRGB encoding.
    pub color: [u8; 4],
    /// The distance between baselines, as a multiple of the size.
    pub line_height: f32,
}

impl TextStyle {
    /// A style with these fonts and size, white, with a line height of 1.2.
    pub fn new(fonts: Vec<FontId>, size: f32) -> Self {
        Self {
            fonts,
            size,
            color: [255; 4],
            line_height: 1.2,
        }
    }
}

/// A glyph placed in shaped text: its pen position on the baseline, in physical pixels from
/// the text's top-left corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PlacedGlyph {
    pub(crate) font: FontId,
    pub(crate) glyph: u32,
    pub(crate) pen: Vec2,
}

/// Text shaped and broken into lines at one size, in physical pixels.
#[derive(Debug, Default)]
pub(crate) struct Shaped {
    pub(crate) size: Vec2,
    pub(crate) font_px: f32,
    pub(crate) glyphs: Vec<PlacedGlyph>,
    /// Placeholder boxes for characters no font of the chain has.
    pub(crate) boxes: Vec<Rect>,
}

/// What shaped text depends on besides its string: the style's font chain and shaping fields
/// as bits, the width it breaks at, and the UI scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    size: u32,
    line_height: u32,
    width: u32,
    scale: u32,
}

struct Entry {
    text: String,
    fonts: Vec<FontId>,
    key: Key,
    shaped: Arc<Shaped>,
    used: u64,
}

/// Shapes text and caches the result while it is used (ENG-UI-021).
pub(crate) struct TextSystem {
    pub(crate) fonts: Fonts,
    lcx: LayoutContext<()>,
    layout: Layout<()>,
    cache: HashMap<u64, Entry>,
    frame: u64,
    shaped: u32,
    shaped_last: u32,
    warned: HashSet<(Vec<FontId>, char)>,
}

impl std::fmt::Debug for TextSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextSystem")
            .field("fonts", &self.fonts)
            .field("cached", &self.cache.len())
            .field("shaped_last", &self.shaped_last)
            .finish_non_exhaustive()
    }
}

impl TextSystem {
    pub(crate) fn new() -> Self {
        Self {
            fonts: Fonts::new(),
            lcx: LayoutContext::new(),
            layout: Layout::new(),
            cache: HashMap::new(),
            frame: 0,
            shaped: 0,
            shaped_last: 0,
            warned: HashSet::new(),
        }
    }

    /// Texts shaped in the last frame, not taken from the cache.
    pub(crate) fn shaped_last_frame(&self) -> u32 {
        self.shaped_last
    }

    /// `text` in `style` at `scale` physical pixels per UI unit, broken into lines no wider
    /// than `width` physical pixels, or unbroken without a width.
    pub(crate) fn shape(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: Option<f32>,
        scale: f32,
    ) -> Arc<Shaped> {
        let width = width.map(|w| w.max(0.0));
        let key = Key {
            size: style.size.to_bits(),
            line_height: style.line_height.to_bits(),
            width: width.map_or(u32::MAX, f32::to_bits),
            scale: scale.to_bits(),
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (text, &style.fonts, key).hash(&mut h);
        let hash = h.finish();
        if let Some(e) = self.cache.get_mut(&hash)
            && (e.text.as_str(), &e.fonts, e.key) == (text, &style.fonts, key)
        {
            e.used = self.frame;
            return e.shaped.clone();
        }
        let shaped = Arc::new(self.shape_now(text, style, width, scale));
        self.shaped += 1;
        self.cache.insert(
            hash,
            Entry {
                text: text.to_owned(),
                fonts: style.fonts.clone(),
                key,
                shaped: shaped.clone(),
                used: self.frame,
            },
        );
        shaped
    }

    fn shape_now(
        &mut self,
        text: &str,
        style: &TextStyle,
        width: Option<f32>,
        scale: f32,
    ) -> Shaped {
        let font_px = style.size * scale;
        let Fonts { cx, families, .. } = &mut self.fonts;
        let chain: Vec<FontFamilyName<'_>> = style
            .fonts
            .iter()
            .filter_map(|f| families.get(f.index()))
            .map(|name| FontFamilyName::Named(Cow::Borrowed(name.as_str())))
            .collect();
        // A word wider than its line breaks between characters (ENG-UI, Shaping and line
        // breaking): text that overflows its width is laid out again with overflow wrap.
        // A width of 0 is the layout's min-content probe, which measures the widest word, as
        // CSS's `break-word` leaves min-content sizing alone; breaking there would squeeze
        // every label in a row to one character.
        for wrap in [OverflowWrap::Normal, OverflowWrap::BreakWord] {
            let mut b = self.lcx.ranged_builder(cx, text, 1.0, true);
            b.push_default(StyleProperty::FontFamily(FontFamily::List(Cow::Borrowed(
                &chain,
            ))));
            b.push_default(StyleProperty::FontSize(font_px));
            b.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(
                style.line_height,
            )));
            b.push_default(StyleProperty::OverflowWrap(wrap));
            b.build_into(&mut self.layout, text);
            self.layout.break_all_lines(width);
            if width.is_none_or(|w| w <= 0.0 || self.layout.width() <= w) {
                break;
            }
        }

        let mut out = Shaped {
            size: Vec2::new(self.layout.width(), self.layout.height()),
            font_px,
            ..Shaped::default()
        };
        for line in self.layout.lines() {
            for item in line.items() {
                let PositionedLayoutItem::GlyphRun(run) = item else {
                    continue;
                };
                let font = self.fonts.id_of(&run.run().font().data);
                let mut x = run.offset();
                let baseline = run.baseline();
                for cluster in run.run().visual_clusters() {
                    let ch = text
                        .get(cluster.text_range())
                        .and_then(|s| s.chars().next());
                    for g in cluster.glyphs() {
                        let pen = Vec2::new(x + g.x, baseline + g.y);
                        x += g.advance;
                        if g.id != 0 {
                            if let Some(font) = font {
                                out.glyphs.push(PlacedGlyph {
                                    font,
                                    glyph: g.id,
                                    pen,
                                });
                            }
                            continue;
                        }
                        let Some(ch) = ch.filter(|c| !c.is_control()) else {
                            continue;
                        };
                        out.boxes.push(placeholder(pen, g.advance, font_px));
                        if self.warned.insert((style.fonts.clone(), ch)) {
                            log::warn!(
                                "no font of the text style chain {:?} has U+{:04X} `{ch}`; a \
                                 placeholder box is drawn",
                                style.fonts,
                                ch as u32
                            );
                        }
                    }
                }
            }
        }
        out
    }

    /// Ends the frame: drops cached text that this frame didn't use.
    pub(crate) fn end_frame(&mut self) {
        let frame = self.frame;
        self.cache.retain(|_, e| e.used == frame);
        self.frame += 1;
        self.shaped_last = std::mem::take(&mut self.shaped);
    }
}

/// The box drawn for a missing character with this pen position and advance.
fn placeholder(pen: Vec2, advance: f32, font_px: f32) -> Rect {
    let w = (advance * 0.8).max(font_px * 0.3);
    let h = font_px * 0.7;
    Rect::new(
        Vec2::new(pen.x + (advance - w) * 0.5, pen.y - h),
        Vec2::new(w, h),
    )
}
