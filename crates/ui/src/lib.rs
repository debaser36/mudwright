//! The UI toolkit (ENG-UI): widgets declared every frame, widget IDs and the state kept per ID,
//! layout, focus and spatial navigation, the UI scale, text, themes with the built-in theme and
//! font, and the draw list. It is a layer 2 subsystem and doesn't depend on the ECS (ENG-ARCH,
//! Crate layering): screens in a higher layer declare their widget trees through
//! [`Ui::declare`]. Layout runs on taffy and text on parley, which none of the public types
//! expose (ADR-0029). The font importer this crate registers makes it deny `unwrap` and
//! `expect` outside tests (ENG-ARCH-043).

#![forbid(clippy::unwrap_used, clippy::expect_used)]

mod atlas;
mod decl;
mod draw;
mod field;
mod font;
mod font_asset;
mod id;
mod layout;
mod nav;
mod raster;
mod rect;
mod scale;
mod text;
mod theme;
mod ui;

#[cfg(test)]
mod field_tests;
#[cfg(test)]
mod list_tests;
#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
#[cfg(test)]
mod theme_tests;
#[cfg(test)]
mod widget_tests;

pub use atlas::{GLYPH_PAGE_LIMIT, GLYPH_PAGE_SIZE};
pub use decl::{Axis, Decl, FocusGroup, Length};
pub use draw::{DrawList, DrawTexture, Quad};
pub use field::{Clipboard, Edit, MemoryClipboard};
pub use font::{FontError, FontId};
pub use font_asset::{FONT_COOK_VERSION, FONT_KIND, FontData, font_kind};
pub use id::{Key, WidgetId};
pub use nav::Dir;
pub use rect::Rect;
pub use scale::{REFERENCE_HEIGHT, Viewport};
pub use text::TextStyle;
pub use theme::{
    BUILT_IN_FONT, Background, Border, Easing, Look, Theme, ThemeImage, Transition, WidgetKind,
    WidgetState, WidgetStyle,
};
pub use ui::{Response, Screen, Ui};
