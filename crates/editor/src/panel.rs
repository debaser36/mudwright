//! Panels: the editor's views and a game's, drawn with egui, and the API through which they
//! edit content, so their edits are commits in the undo history (ENG-EDIT, Panels and game
//! extensions; ADR-0029).

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily, Ui};

use crate::{Commit, EditError, ReloadBatch, Sources};

/// The name of the built-in font in the editor's egui fonts.
const FONT: &str = "built-in";

/// An egui context for the editor, using the UI toolkit's built-in font for all text.
pub fn editor_context() -> egui::Context {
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

/// The editor's API for one pass of panels: reads source files and queues commits. Panels
/// draw in passes, and egui may discard a pass and run it again, so `editor_frame` writes only
/// the commits of the pass it keeps, each one step of the undo history.
pub struct Edits<'s> {
    sources: &'s Sources,
    commits: Vec<Commit>,
    errors: Vec<EditError>,
}

impl<'s> Edits<'s> {
    /// Edits of these sources.
    pub fn new(sources: &'s Sources) -> Self {
        Self {
            sources,
            commits: Vec::new(),
            errors: Vec::new(),
        }
    }

    /// A source file's text, as on disk now; `None` if it doesn't exist.
    pub fn read(&self, file: &str) -> Result<Option<String>, EditError> {
        self.sources.read(file)
    }

    /// Queues a commit, written as one history step after the pass.
    pub fn commit(&mut self, commit: Commit) {
        self.commits.push(commit);
    }

    /// Keeps an error for the problems list.
    pub fn report(&mut self, error: EditError) {
        self.errors.push(error);
    }

    /// The commits queued so far in this pass.
    pub fn commits(&self) -> &[Commit] {
        &self.commits
    }

    /// The queued commits, and the errors reported.
    pub fn finish(self) -> (Vec<Commit>, Vec<EditError>) {
        (self.commits, self.errors)
    }
}

/// What one editor frame gave.
pub struct EditorFrame {
    /// egui's output, to draw and to hand to the platform.
    pub output: egui::FullOutput,
    /// The files the frame's commits wrote, to hand to hot reload.
    pub reload: ReloadBatch,
    /// Errors for the problems list: refused input and refused commits.
    pub errors: Vec<EditError>,
}

/// Runs one frame of the editor's UI, then writes the commits of its last pass, in order.
pub fn editor_frame(
    ctx: &egui::Context,
    input: egui::RawInput,
    sources: &mut Sources,
    mut draw: impl FnMut(&mut Ui, &mut Edits<'_>),
) -> EditorFrame {
    let mut kept = (Vec::new(), Vec::new());
    let output = ctx.run_ui(input, |ui| {
        let mut edits = Edits::new(sources);
        draw(ui, &mut edits);
        kept = edits.finish();
    });
    let (commits, mut errors) = kept;
    let mut reload = ReloadBatch::new();
    for commit in &commits {
        match sources.commit(commit) {
            Ok(batch) => reload.extend(batch),
            Err(e) => errors.push(e),
        }
    }
    EditorFrame {
        output,
        reload,
        errors,
    }
}

/// A view of the editor, the engine's or a game's.
pub trait Panel {
    /// The title it shows.
    fn title(&self) -> &str;
    /// Draws it for one frame; it edits content only through `edits`.
    fn ui(&mut self, ui: &mut Ui, edits: &mut Edits<'_>);
}

/// The registered panels.
#[derive(Default)]
pub struct Panels {
    panels: Vec<Box<dyn Panel>>,
}

impl Panels {
    /// No panels.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a panel, a game's through the editor crate.
    pub fn register(&mut self, panel: impl Panel + 'static) {
        self.panels.push(Box::new(panel));
    }

    /// The titles of the registered panels, in registration order.
    pub fn titles(&self) -> Vec<&str> {
        self.panels.iter().map(|p| p.title()).collect()
    }

    /// Draws every panel, each in a window of its own.
    pub fn show(&mut self, ctx: &egui::Context, edits: &mut Edits<'_>) {
        for panel in &mut self.panels {
            let title = panel.title().to_owned();
            egui::Window::new(title).show(ctx, |ui| panel.ui(ui, edits));
        }
    }
}
