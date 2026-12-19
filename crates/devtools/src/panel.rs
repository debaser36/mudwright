//! The diagnostics view's list of debug views, drawn with egui (ADR-0029): one switch per
//! registered view, with its help line on hover (ENG-DIAG, Debug views).

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily, Rect, Ui};

use crate::DebugViews;

/// The name of the built-in font in the development tools' egui fonts.
const FONT: &str = "built-in";

/// An egui context for the development tools, using the UI toolkit's built-in font for all
/// text.
pub fn devtools_context() -> egui::Context {
    let ctx = egui::Context::default();
    let mut fonts = FontDefinitions::empty();
    fonts.font_data.insert(
        FONT.to_owned(),
        Arc::new(FontData::from_static(mudwright_ui::BUILT_IN_FONT)),
    );
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        fonts.families.insert(family, vec![FONT.to_owned()]);
    }
    ctx.set_fonts(fonts);
    ctx
}

/// The list of debug views, and where the last frame drew each switch, for scripted input.
#[derive(Debug, Default)]
pub struct ViewList {
    drawn: BTreeMap<String, Rect>,
}

impl ViewList {
    /// A list not drawn yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws one switch per view; clicking one switches its view on or off.
    pub fn ui(&mut self, ui: &mut Ui, views: &mut DebugViews) {
        self.drawn.clear();
        ui.heading("Debug views");
        if views.is_empty() {
            ui.label("No debug views are registered.");
            return;
        }
        let list: Vec<(String, String, bool)> = views
            .list()
            .map(|(n, h, on)| (n.to_owned(), h.to_owned(), on))
            .collect();
        for (name, help, mut on) in list {
            let response = ui.checkbox(&mut on, name.as_str()).on_hover_text(help);
            if response.changed() {
                // The name comes from the registered list, so switching it can't fail.
                let _ = views.set(&name, on);
            }
            self.drawn.insert(name, response.rect);
        }
    }

    /// Where the last frame drew a view's switch.
    pub fn rect_of(&self, name: &str) -> Option<Rect> {
        self.drawn.get(name).copied()
    }
}
