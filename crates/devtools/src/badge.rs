//! The error badge and the log panel (ENG-DIAG, Errors while playing): a small badge in the
//! screen's top-right corner counts the errors and warnings logged since start, and clicking
//! it opens a log panel that filters the recent lines by level and crate.

use std::collections::BTreeSet;

use egui::{Align2, Color32, Context, Id, Order, Rect, RichText, ScrollArea, Window, vec2};
use mudwright_core::LogCounts;

/// The levels a log line can have, most severe first, as the sink writes them.
const LEVELS: [&str; 5] = ["ERROR", "WARN", "INFO", "DEBUG", "TRACE"];

/// The badge's colours: red with errors, amber with only warnings.
const ERROR_COLOR: Color32 = Color32::from_rgb(220, 60, 60);
const WARNING_COLOR: Color32 = Color32::from_rgb(230, 170, 40);

/// The badge and its log panel.
#[derive(Debug)]
pub struct ErrorBadge {
    open: bool,
    /// The most verbose level shown, as an index into [`LEVELS`].
    level: usize,
    /// The crate shown, or every crate.
    krate: Option<String>,
    rect: Option<Rect>,
}

impl Default for ErrorBadge {
    fn default() -> Self {
        Self {
            open: false,
            level: 2,
            krate: None,
            rect: None,
        }
    }
}

/// The text the badge shows for `counts`.
pub fn badge_text(counts: LogCounts) -> String {
    let plural = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    format!(
        "{}, {}",
        plural(counts.errors, "error", "errors"),
        plural(counts.warnings, "warning", "warnings")
    )
}

impl ErrorBadge {
    /// A badge with its panel closed.
    pub fn new() -> Self {
        Self::default()
    }

    /// Draws the badge with `counts`, and the panel if it is open, with the recent log lines
    /// that `lines` returns, oldest first. Clicking the badge opens or closes the panel.
    pub fn ui(&mut self, ctx: &Context, counts: LogCounts, lines: impl FnOnce() -> Vec<String>) {
        let color = if counts.errors > 0 {
            ERROR_COLOR
        } else if counts.warnings > 0 {
            WARNING_COLOR
        } else {
            Color32::GRAY
        };
        let response = egui::Area::new(Id::unique("mudwright error badge"))
            .order(Order::Foreground)
            .anchor(Align2::RIGHT_TOP, vec2(-8.0, 8.0))
            .show(ctx, |ui| {
                ui.button(RichText::new(badge_text(counts)).color(color).small())
            })
            .inner;
        self.rect = Some(response.rect);
        if response.clicked() {
            self.open = !self.open;
        }
        if self.open {
            self.panel(ctx, &lines());
        }
    }

    fn panel(&mut self, ctx: &Context, lines: &[String]) {
        let parsed: Vec<(usize, &str, &str)> = lines
            .iter()
            .filter_map(|l| {
                let (level, target) = level_and_target(l)?;
                Some((level, krate_of(target), l.as_str()))
            })
            .collect();
        let crates: BTreeSet<&str> = parsed.iter().map(|&(_, k, _)| k).collect();
        let mut open = self.open;
        Window::new("Log")
            .open(&mut open)
            .default_size(vec2(640.0, 320.0))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_label("level")
                        .selected_text(LEVELS[self.level])
                        .show_ui(ui, |ui| {
                            for (i, name) in LEVELS.iter().enumerate() {
                                ui.selectable_value(&mut self.level, i, *name);
                            }
                        });
                    let shown = self
                        .krate
                        .clone()
                        .unwrap_or_else(|| "every crate".to_owned());
                    egui::ComboBox::from_label("crate")
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.krate, None, "every crate");
                            for k in &crates {
                                ui.selectable_value(&mut self.krate, Some((*k).to_owned()), *k);
                            }
                        });
                });
                ScrollArea::vertical().stick_to_bottom(true).show(ui, |ui| {
                    for &(level, krate, line) in &parsed {
                        let crate_shown = self.krate.as_deref().is_none_or(|k| k == krate);
                        if level <= self.level && crate_shown {
                            ui.monospace(line.trim_end());
                        }
                    }
                });
            });
        self.open = open;
    }

    /// Where the last frame drew the badge.
    pub fn rect(&self) -> Option<Rect> {
        self.rect
    }

    /// Whether the log panel is open.
    pub fn is_open(&self) -> bool {
        self.open
    }
}

/// A sink line's level, as an index into [`LEVELS`], and its target: the line is the time,
/// the level, the thread, which may hold spaces, then the target and `: ` and the message.
fn level_and_target(line: &str) -> Option<(usize, &str)> {
    let mut words = line.split_whitespace();
    words.next()?;
    let level = words.next()?;
    let level = LEVELS.iter().position(|l| *l == level)?;
    let (head, _) = line.split_once(": ")?;
    let target = head.rsplit(' ').next()?;
    Some((level, target))
}

/// The crate of a target: its first path segment.
fn krate_of(target: &str) -> &str {
    target.split("::").next().unwrap_or(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_gives_its_level_and_crate_with_spaces_in_the_thread_name() {
        let line = "    12.345 WARN  crash helper connect watch mudwright_core::crash: late\n";
        let (level, target) = level_and_target(line).unwrap();
        assert_eq!(LEVELS[level], "WARN");
        assert_eq!(krate_of(target), "mudwright_core");
        assert_eq!(level_and_target("no level here"), None);
    }
}
