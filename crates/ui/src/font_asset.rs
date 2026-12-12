//! The `font` asset kind (ENG-UI, Text): TrueType and OpenType fonts a game or mod ships,
//! cooked as their bytes after a check that they parse, and loaded as [`FontData`] for
//! [`crate::Ui::add_font`]. A font that fails falls back along its text style's chain to the
//! built-in font (ENG-UI, Failures), so the kind has a placeholder.

use std::sync::Arc;

use mudwright_assets::{AssetKind, CookFn, CookOutput, CookedPart, LoadFn};
use skrifa::FontRef;

/// The font kind's name.
pub const FONT_KIND: &str = "font";

/// The font kind's cook version.
pub const FONT_COOK_VERSION: u32 = 1;

/// A loaded font: its file's bytes, checked to parse.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FontData(pub Vec<u8>);

fn check(bytes: &[u8]) -> Result<(), String> {
    FontRef::from_index(bytes, 0)
        .map(|_| ())
        .map_err(|e| format!("not a TrueType or OpenType font: {e}"))
}

/// The `font` asset kind, for `.ttf` and `.otf` files.
pub fn font_kind() -> AssetKind {
    let cook: CookFn = Box::new(|input, _read| {
        check(input.bytes)?;
        Ok(CookOutput {
            assets: vec![CookedPart {
                sub_asset: None,
                parts: vec![input.bytes.to_vec()],
                references: Vec::new(),
                kind: None,
            }],
            other_files: Vec::new(),
            warnings: Vec::new(),
        })
    });
    let load: LoadFn = Arc::new(|_, bytes| {
        let bytes = bytes.into_vec();
        check(&bytes)?;
        Ok(Arc::new(FontData(bytes)))
    });
    AssetKind {
        name: FONT_KIND.to_owned(),
        extensions: vec!["ttf".to_owned(), "otf".to_owned()],
        cook_version: FONT_COOK_VERSION,
        settings: Default::default(),
        cook,
        load: Some(load),
        placeholder: true,
        adds_to: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mudwright_assets::{Blocks, CookInput};

    const FONT: &[u8] = include_bytes!("../fonts/SourceSans3-Regular.ttf");

    #[test]
    fn a_font_cooks_to_its_bytes_and_loads_and_other_bytes_fail() {
        let kind = font_kind();
        let settings = Default::default();
        let input = |bytes| CookInput {
            bytes,
            file: std::path::Path::new("fonts/body.ttf"),
            settings: &settings,
        };
        let out = (kind.cook)(&input(FONT), &|_| None).unwrap();
        assert_eq!(out.assets[0].parts, vec![FONT.to_vec()]);
        let load = kind.load.unwrap();
        let value = load(0, Blocks::from(FONT.to_vec())).unwrap();
        assert_eq!(value.downcast_ref::<FontData>().unwrap().0, FONT);
        let error = (kind.cook)(&input(b"not a font"), &|_| None).unwrap_err();
        assert!(error.contains("not a TrueType or OpenType font"), "{error}");
        assert!(load(0, Blocks::from(b"junk".to_vec())).is_err());
    }
}
