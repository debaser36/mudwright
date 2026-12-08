//! The glyph atlas (ENG-UI, Text): single-channel pages packed with a rectangle allocator,
//! added as glyphs arrive up to a page limit, after which the glyphs that went longest unused
//! are evicted (ENG-UI-019, ENG-UI-020).

use std::collections::HashMap;

use etagere::{AllocId, AtlasAllocator, size2};
use mudwright_core::math::Vec2;

use crate::font::FontId;
use crate::raster::Bitmap;

/// The width and height of an atlas page in texels.
pub const GLYPH_PAGE_SIZE: u32 = 1024;
/// The most pages the atlas holds.
pub const GLYPH_PAGE_LIMIT: usize = 16;
/// Empty texels around each glyph, so sampling never reaches a neighbor.
const PAD: u32 = 1;

/// A glyph at one size: sizes are in 1/64 physical pixels per em.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    pub(crate) font: FontId,
    pub(crate) glyph: u32,
    pub(crate) size: u32,
}

impl GlyphKey {
    pub(crate) fn new(font: FontId, glyph: u32, size_px: f32) -> Self {
        Self {
            font,
            glyph,
            size: (size_px * 64.0).round().max(0.0) as u32,
        }
    }

    pub(crate) fn size_px(&self) -> f32 {
        self.size as f32 / 64.0
    }
}

/// Where a resident glyph lies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Placed {
    pub(crate) page: u32,
    /// The top-left texel of the glyph's coverage.
    pub(crate) texel: [u32; 2],
    pub(crate) size: [u32; 2],
    /// The coverage's top-left corner from the pen position, in physical pixels, +y down.
    pub(crate) offset: Vec2,
}

struct Entry {
    /// `None` for a glyph without ink, which takes no space.
    placed: Option<(Placed, AllocId)>,
    used: u64,
}

struct Page {
    alloc: AtlasAllocator,
    texels: Vec<u8>,
}

/// The glyph atlas.
pub(crate) struct GlyphAtlas {
    pages: Vec<Page>,
    entries: HashMap<GlyphKey, Entry>,
    frame: u64,
    /// Whether a glyph that didn't fit was reported; once per atlas.
    warned_full: bool,
    /// Glyphs not used this frame, the longest unused last; built at the frame's first
    /// eviction.
    evictable: Vec<GlyphKey>,
    evictable_frame: Option<u64>,
}

impl std::fmt::Debug for GlyphAtlas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GlyphAtlas")
            .field("pages", &self.pages.len())
            .field("glyphs", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl GlyphAtlas {
    pub(crate) fn new() -> Self {
        Self {
            pages: Vec::new(),
            entries: HashMap::new(),
            frame: 0,
            evictable: Vec::new(),
            evictable_frame: None,
            warned_full: false,
        }
    }

    /// The glyph's place, rasterizing it with `raster` if it isn't resident; marks it used
    /// this frame. `None` for a glyph without ink, or one that doesn't fit.
    pub(crate) fn get(
        &mut self,
        key: GlyphKey,
        raster: impl FnOnce() -> Option<Bitmap>,
    ) -> Option<Placed> {
        if let Some(e) = self.entries.get_mut(&key) {
            e.used = self.frame;
            return e.placed.map(|(p, _)| p);
        }
        let placed = match raster() {
            Some(bitmap) => Some(self.insert(&bitmap)?),
            None => None,
        };
        self.entries.insert(
            key,
            Entry {
                placed,
                used: self.frame,
            },
        );
        placed.map(|(p, _)| p)
    }

    fn insert(&mut self, b: &Bitmap) -> Option<(Placed, AllocId)> {
        let (w, h) = (b.width + 2 * PAD, b.height + 2 * PAD);
        if w > GLYPH_PAGE_SIZE || h > GLYPH_PAGE_SIZE {
            self.warn_full(b);
            return None;
        }
        let size = size2(w as i32, h as i32);
        let mut found = self
            .pages
            .iter_mut()
            .enumerate()
            .find_map(|(i, p)| p.alloc.allocate(size).map(|a| (i, a)));
        if found.is_none() && self.pages.len() < GLYPH_PAGE_LIMIT {
            let side = GLYPH_PAGE_SIZE as i32;
            let mut alloc = AtlasAllocator::new(size2(side, side));
            if let Some(a) = alloc.allocate(size) {
                self.pages.push(Page {
                    alloc,
                    texels: vec![0; (GLYPH_PAGE_SIZE * GLYPH_PAGE_SIZE) as usize],
                });
                found = Some((self.pages.len() - 1, a));
            }
        }
        let found = found.or_else(|| self.evict_for(size));
        let Some((page, a)) = found else {
            self.warn_full(b);
            return None;
        };
        let r = a.rectangle;
        let (x0, y0) = (r.min.x as u32, r.min.y as u32);
        let texels = &mut self.pages[page].texels;
        for y in 0..b.height + 2 * PAD {
            let row = ((y0 + y) * GLYPH_PAGE_SIZE + x0) as usize;
            let span = &mut texels[row..row + (b.width + 2 * PAD) as usize];
            span.fill(0);
            if (PAD..b.height + PAD).contains(&y) {
                let src = ((y - PAD) * b.width) as usize;
                span[PAD as usize..(PAD + b.width) as usize]
                    .copy_from_slice(&b.coverage[src..src + b.width as usize]);
            }
        }
        let placed = Placed {
            page: page as u32,
            texel: [x0 + PAD, y0 + PAD],
            size: [b.width, b.height],
            offset: b.offset,
        };
        Some((placed, a.id))
    }

    fn warn_full(&mut self, b: &Bitmap) {
        if !self.warned_full {
            self.warned_full = true;
            log::warn!(
                "the glyph atlas has no room for a {}×{} glyph beside the glyphs of its frame; \
                 it isn't drawn",
                b.width,
                b.height
            );
        }
    }

    /// Evicts the glyphs that went longest unused, never one used this frame, until `size`
    /// fits on the page of the last one evicted.
    fn evict_for(&mut self, size: etagere::Size) -> Option<(usize, etagere::Allocation)> {
        if self.evictable_frame != Some(self.frame) {
            self.evictable_frame = Some(self.frame);
            let frame = self.frame;
            let mut old: Vec<(u64, GlyphKey)> = self
                .entries
                .iter()
                .filter(|(_, e)| e.used < frame && e.placed.is_some())
                .map(|(k, e)| (e.used, *k))
                .collect();
            old.sort_unstable_by_key(|&(used, _)| std::cmp::Reverse(used));
            self.evictable = old.into_iter().map(|(_, k)| k).collect();
        }
        while let Some(key) = self.evictable.pop() {
            let Some(e) = self.entries.get(&key) else {
                continue;
            };
            if e.used == self.frame {
                continue;
            }
            let Some(e) = self.entries.remove(&key) else {
                continue;
            };
            let Some((placed, id)) = e.placed else {
                continue;
            };
            let page = placed.page as usize;
            self.pages[page].alloc.deallocate(id);
            if let Some(a) = self.pages[page].alloc.allocate(size) {
                return Some((page, a));
            }
        }
        None
    }

    /// Ends the frame.
    pub(crate) fn end_frame(&mut self) {
        self.frame += 1;
    }

    pub(crate) fn pages(&self) -> impl ExactSizeIterator<Item = &[u8]> {
        self.pages.iter().map(|p| p.texels.as_slice())
    }

    #[cfg(test)]
    pub(crate) fn keys(&self) -> impl Iterator<Item = &GlyphKey> {
        self.entries.keys()
    }

    #[cfg(test)]
    pub(crate) fn resident(&self, key: &GlyphKey) -> bool {
        self.entries.get(key).is_some_and(|e| e.placed.is_some())
    }
}
