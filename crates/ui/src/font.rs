//! The fonts a game or mod ships, registered for shaping and rasterizing (ENG-UI, Text). The
//! OS's fonts are never used.

use std::collections::HashMap;

use parley::FontContext;
use parley::fontique::{Blob, Collection, CollectionOptions, FontInfoOverride, SourceCache};
use skrifa::FontRef;

/// A font registered with the toolkit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FontId(u32);

impl FontId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Why a font couldn't be registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontError(String);

impl std::fmt::Display for FontError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FontError {}

/// The registered fonts. Each is its own family in parley's collection, named after its ID, so
/// a text style's chain names exactly the fonts it lists.
pub(crate) struct Fonts {
    pub(crate) cx: FontContext,
    pub(crate) families: Vec<String>,
    data: Vec<Blob<u8>>,
    by_blob: HashMap<u64, FontId>,
}

impl std::fmt::Debug for Fonts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Fonts")
            .field("count", &self.data.len())
            .finish_non_exhaustive()
    }
}

impl Fonts {
    pub(crate) fn new() -> Self {
        let collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        Self {
            cx: FontContext {
                collection,
                source_cache: SourceCache::default(),
            },
            families: Vec::new(),
            data: Vec::new(),
            by_blob: HashMap::new(),
        }
    }

    /// Registers a TrueType or OpenType font; of a collection, its first font.
    pub(crate) fn add(&mut self, bytes: Vec<u8>) -> Result<FontId, FontError> {
        self.add_blob(Blob::from(bytes))
    }

    /// Registers a font compiled into the engine, without copying it.
    pub(crate) fn add_static(&mut self, bytes: &'static [u8]) -> Result<FontId, FontError> {
        self.add_blob(Blob::new(std::sync::Arc::new(bytes)))
    }

    fn add_blob(&mut self, blob: Blob<u8>) -> Result<FontId, FontError> {
        if let Err(e) = FontRef::from_index(blob.data(), 0) {
            return Err(FontError(format!("not a TrueType or OpenType font: {e}")));
        }
        let id = FontId(self.data.len() as u32);
        let family = format!("mudwright font {}", id.0);
        let over = FontInfoOverride {
            family_name: Some(&family),
            ..FontInfoOverride::default()
        };
        if self
            .cx
            .collection
            .register_fonts(blob.clone(), Some(over))
            .is_empty()
        {
            return Err(FontError("the font has no usable face".to_owned()));
        }
        self.by_blob.insert(blob.id(), id);
        self.data.push(blob);
        self.families.push(family);
        Ok(id)
    }

    /// The font whose data a shaped run uses.
    pub(crate) fn id_of(&self, blob: &Blob<u8>) -> Option<FontId> {
        self.by_blob.get(&blob.id()).copied()
    }

    /// The font's outlines and tables.
    pub(crate) fn font_ref(&self, id: FontId) -> Option<FontRef<'_>> {
        let blob = self.data.get(id.0 as usize)?;
        FontRef::from_index(blob.data(), 0).ok()
    }
}
