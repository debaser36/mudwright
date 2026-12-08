//! Glyph rasterizing: a glyph's outline at its final size in physical pixels, as grayscale
//! coverage (ENG-UI, Text). Curves are flattened to lines, and each line adds its signed area
//! to the cells it crosses; a running sum over each row then gives the coverage.

use mudwright_core::math::Vec2;
use skrifa::instance::{LocationRef, Size};
use skrifa::outline::{DrawSettings, OutlinePen};
use skrifa::{FontRef, GlyphId, MetadataProvider};

/// A rasterized glyph.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bitmap {
    pub(crate) width: u32,
    pub(crate) height: u32,
    /// The bitmap's top-left corner from the pen position, in physical pixels, +y down.
    pub(crate) offset: Vec2,
    /// One byte of coverage per pixel, row by row from the top.
    pub(crate) coverage: Vec<u8>,
}

/// Collects an outline as lines, in pixels, +y up.
#[derive(Default)]
struct Lines {
    lines: Vec<(Vec2, Vec2)>,
    start: Vec2,
    at: Vec2,
}

impl Lines {
    fn line(&mut self, to: Vec2) {
        if to != self.at {
            self.lines.push((self.at, to));
        }
        self.at = to;
    }

    /// Enough segments that a curve with this control polygon deviation stays within a small
    /// fraction of a pixel.
    fn segments(deviation: f32) -> u32 {
        (1.0 + (deviation * 3.0).sqrt().sqrt()).min(32.0) as u32
    }
}

impl OutlinePen for Lines {
    fn move_to(&mut self, x: f32, y: f32) {
        self.close();
        self.start = Vec2::new(x, y);
        self.at = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.line(Vec2::new(x, y));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        let (p0, p1, p2) = (self.at, Vec2::new(cx0, cy0), Vec2::new(x, y));
        let n = Self::segments((p0 - 2.0 * p1 + p2).length());
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            self.line(u * u * p0 + 2.0 * u * t * p1 + t * t * p2);
        }
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        let (p0, p1, p2, p3) = (
            self.at,
            Vec2::new(cx0, cy0),
            Vec2::new(cx1, cy1),
            Vec2::new(x, y),
        );
        let dev = (p0 - 2.0 * p1 + p2)
            .length()
            .max((p1 - 2.0 * p2 + p3).length());
        let n = Self::segments(dev * 1.5);
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let u = 1.0 - t;
            self.line(
                u * u * u * p0 + 3.0 * u * u * t * p1 + 3.0 * u * t * t * p2 + t * t * t * p3,
            );
        }
    }

    fn close(&mut self) {
        let start = self.start;
        self.line(start);
    }
}

/// Rasterizes `glyph` of `font` at `size_px` pixels per em; `None` for a glyph without an
/// outline or without ink, such as a space.
pub(crate) fn rasterize(font: &FontRef<'_>, glyph: u32, size_px: f32) -> Option<Bitmap> {
    let outline = font.outline_glyphs().get(GlyphId::new(glyph))?;
    let mut pen = Lines::default();
    let settings = DrawSettings::unhinted(Size::new(size_px), LocationRef::default());
    outline.draw(settings, &mut pen).ok()?;
    pen.close();
    let (mut min, mut max) = (Vec2::splat(f32::MAX), Vec2::splat(f32::MIN));
    for &(a, b) in &pen.lines {
        min = min.min(a).min(b);
        max = max.max(a).max(b);
    }
    if pen.lines.is_empty() || !min.is_finite() || !max.is_finite() {
        return None;
    }
    let (left, bottom) = (min.x.floor(), min.y.floor());
    let (right, top) = (max.x.ceil(), max.y.ceil());
    let (width, height) = ((right - left) as u32, (top - bottom) as u32);
    if width == 0 || height == 0 || width > 4096 || height > 4096 {
        return None;
    }
    let mut acc = Accumulator::new(width as usize, height as usize);
    for &(a, b) in &pen.lines {
        let flip = |p: Vec2| Vec2::new(p.x - left, top - p.y);
        acc.line(flip(a), flip(b));
    }
    Some(Bitmap {
        width,
        height,
        offset: Vec2::new(left, -top),
        coverage: acc.coverage(),
    })
}

/// Signed area per cell, summed along each row into coverage.
struct Accumulator {
    w: usize,
    h: usize,
    cells: Vec<f32>,
}

impl Accumulator {
    fn new(w: usize, h: usize) -> Self {
        // One cell past each row's end takes the area right of the last pixel; the running
        // sum carries it into the next row, where it cancels.
        Self {
            w,
            h,
            cells: vec![0.0; w * h + w + 2],
        }
    }

    fn add(&mut self, i: isize, v: f32) {
        if let Some(c) = usize::try_from(i).ok().and_then(|i| self.cells.get_mut(i)) {
            *c += v;
        }
    }

    /// Adds a line in pixels from the bitmap's top-left corner, +y down.
    fn line(&mut self, p0: Vec2, p1: Vec2) {
        if (p0.y - p1.y).abs() <= f32::EPSILON {
            return;
        }
        let (dir, p0, p1) = if p0.y < p1.y {
            (1.0, p0, p1)
        } else {
            (-1.0, p1, p0)
        };
        let dxdy = (p1.x - p0.x) / (p1.y - p0.y);
        let mut x = p0.x;
        if p0.y < 0.0 {
            x -= p0.y * dxdy;
        }
        let y_end = (p1.y.ceil().max(0.0) as usize).min(self.h);
        for y in (p0.y.max(0.0) as usize)..y_end {
            let row = (y * self.w) as isize;
            let dy = ((y + 1) as f32).min(p1.y) - (y as f32).max(p0.y);
            let x_next = x + dxdy * dy;
            let d = dy * dir;
            let (x0, x1) = if x < x_next { (x, x_next) } else { (x_next, x) };
            let x0_floor = x0.floor();
            let x0i = x0_floor as isize;
            let x1_ceil = x1.ceil();
            let x1i = x1_ceil as isize;
            if x1i <= x0i + 1 {
                // Within one pixel: split the area at the line's mean x.
                let xm = 0.5 * (x + x_next) - x0_floor;
                self.add(row + x0i, d - d * xm);
                self.add(row + x0i + 1, d * xm);
            } else {
                let s = (x1 - x0).recip();
                let x0f = x0 - x0_floor;
                let a0 = 0.5 * s * (1.0 - x0f) * (1.0 - x0f);
                let x1f = x1 - x1_ceil + 1.0;
                let am = 0.5 * s * x1f * x1f;
                self.add(row + x0i, d * a0);
                if x1i == x0i + 2 {
                    self.add(row + x0i + 1, d * (1.0 - a0 - am));
                } else {
                    let a1 = s * (1.5 - x0f);
                    self.add(row + x0i + 1, d * (a1 - a0));
                    for xi in x0i + 2..x1i - 1 {
                        self.add(row + xi, d * s);
                    }
                    let a2 = a1 + (x1i - x0i - 3) as f32 * s;
                    self.add(row + x1i - 1, d * (1.0 - a2 - am));
                }
                self.add(row + x1i, d * am);
            }
            x = x_next;
        }
    }

    fn coverage(&self) -> Vec<u8> {
        let mut sum = 0.0f32;
        self.cells[..self.w * self.h]
            .iter()
            .map(|c| {
                sum += c;
                (sum.abs().min(1.0) * 255.0 + 0.5) as u8
            })
            .collect()
    }
}
