//! The UI toolkit (ENG-UI): widgets declared every frame, widget IDs and the state kept per ID,
//! layout, focus and spatial navigation, and the UI scale. It is a layer 2 subsystem and doesn't
//! depend on the ECS (ENG-ARCH, Crate layering): screens in a higher layer declare their widget
//! trees through [`Ui::declare`]. Layout runs on taffy, which none of the public types expose
//! (ADR-0029). The font importer this crate registers makes it deny `unwrap` and `expect`
//! outside tests (ENG-ARCH-043).

#![forbid(clippy::unwrap_used, clippy::expect_used)]

mod decl;
mod id;
mod layout;
mod nav;
mod rect;
mod scale;
mod ui;

#[cfg(test)]
mod testing;
#[cfg(test)]
mod tests;

pub use decl::{Axis, Decl, FocusGroup, Length};
pub use id::{Key, WidgetId};
pub use nav::Dir;
pub use rect::Rect;
pub use scale::{REFERENCE_HEIGHT, Viewport};
pub use ui::{Response, Screen, Ui};
