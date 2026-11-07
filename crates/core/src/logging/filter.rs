//! The per-crate log level filter that `MUDWRIGHT_LOG` sets (ENG-CORE, Logging).

use log::{Level, LevelFilter};

/// The short names of the engine's crates, from ENG-ARCH's crate layering. A filter name
/// that is one of them refers to the engine crate, never to a third-party crate of that name.
pub const ENGINE_CRATES: &[&str] = &[
    "assets",
    "audio",
    "content",
    "core",
    "devtools",
    "ecs",
    "editor",
    "navigation",
    "physics",
    "platform",
    "render",
    "screens",
    "terrain",
    "ui",
    "world",
];

/// The level for each log target: a default, and per-crate overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    default: LevelFilter,
    /// Normalized names with their levels, the last of a repeated name kept.
    names: Vec<(String, LevelFilter)>,
}

/// The default level: info in release builds, debug in development builds.
pub fn default_level() -> LevelFilter {
    if cfg!(debug_assertions) {
        LevelFilter::Debug
    } else {
        LevelFilter::Info
    }
}

/// A name or target with `-` read as `_` and the engine's `mudwright_` prefix removed; the
/// second value says whether the prefix was there.
fn normalize(name: &str) -> (String, bool) {
    let name = name.trim().replace('-', "_");
    match name.strip_prefix("mudwright_") {
        Some(short) => (short.to_owned(), true),
        None => (name, false),
    }
}

fn parse_level(text: &str) -> Option<LevelFilter> {
    match text.trim().to_ascii_lowercase().as_str() {
        "error" => Some(LevelFilter::Error),
        "warn" => Some(LevelFilter::Warn),
        "info" => Some(LevelFilter::Info),
        "debug" => Some(LevelFilter::Debug),
        "trace" => Some(LevelFilter::Trace),
        _ => None,
    }
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            default: default_level(),
            names: Vec::new(),
        }
    }
}

impl Filter {
    /// Parses a `MUDWRIGHT_LOG` value such as `info,render=trace`. An unset or empty value
    /// gives the defaults. A malformed one, with an unknown level or an empty item, gives
    /// the defaults and the warning to log.
    pub fn parse(value: Option<&str>) -> (Self, Option<String>) {
        let Some(value) = value.filter(|v| !v.trim().is_empty()) else {
            return (Self::default(), None);
        };
        let mut filter = Self::default();
        for item in value.split(',') {
            let item = item.trim();
            let parsed = match item.split_once('=') {
                None => parse_level(item).map(|level| filter.default = level),
                Some((name, level)) => {
                    let (name, _) = normalize(name);
                    match parse_level(level) {
                        Some(level) if !name.is_empty() => {
                            filter.names.retain(|(n, _)| *n != name);
                            filter.names.push((name, level));
                            Some(())
                        }
                        _ => None,
                    }
                }
            };
            if parsed.is_none() {
                let warning = format!(
                    "MUDWRIGHT_LOG=`{value}` is malformed at item `{item}`; the default log \
                     levels apply"
                );
                return (Self::default(), Some(warning));
            }
        }
        (filter, None)
    }

    /// The level that applies to a log target.
    pub fn level_for(&self, target: &str) -> LevelFilter {
        let (target, engine) = normalize(target);
        let first = target.split("::").next().unwrap_or("");
        for (name, level) in &self.names {
            if first == name && (engine || !ENGINE_CRATES.contains(&name.as_str())) {
                return *level;
            }
        }
        self.default
    }

    /// Whether a line at `level` from `target` passes.
    pub fn enabled(&self, target: &str, level: Level) -> bool {
        level <= self.level_for(target)
    }

    /// The most verbose level any target can pass, for `log::set_max_level`.
    pub fn max_level(&self) -> LevelFilter {
        self.names
            .iter()
            .map(|(_, l)| *l)
            .fold(self.default, |a, b| a.max(b))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &str) -> (Filter, Option<String>) {
        Filter::parse(Some(value))
    }

    // req: ENG-CORE-059
    #[test]
    fn mudwright_log_sets_levels_per_crate() {
        let (f, warning) = parse("warn,render=trace");
        assert!(warning.is_none());
        assert!(f.enabled("mudwright_render", Level::Trace));
        assert!(f.enabled("mudwright_render::passes", Level::Trace));
        assert!(!f.enabled("mudwright_ui", Level::Info));
        assert!(!f.enabled("wgpu_core", Level::Info));
        assert!(f.enabled("wgpu_core", Level::Warn));

        for same in ["warn,mudwright-render=trace", "warn , render=trace"] {
            assert_eq!(parse(same).0, f, "{same}");
        }
        assert_eq!(parse(""), (Filter::default(), None));
        assert_eq!(Filter::parse(None), (Filter::default(), None));

        let (debug, _) = parse("DEBUG");
        assert!(
            debug.enabled("mudwright_ecs", Level::Debug) && debug.enabled("other", Level::Debug)
        );

        let (last, _) = parse("warn,render=trace,render=error");
        assert!(!last.enabled("mudwright_render", Level::Trace));
        assert!(!last.enabled("mudwright_render", Level::Warn));

        let (ui, _) = parse("warn,ui=trace");
        assert!(ui.enabled("mudwright_ui::layout", Level::Trace));
        assert!(
            !ui.enabled("ui::widget", Level::Trace),
            "the third-party `ui` crate"
        );

        for malformed in ["loud", "warn,,render=trace", "render=loud", "=trace"] {
            let (f, warning) = parse(malformed);
            assert_eq!(f, Filter::default(), "{malformed}");
            assert!(
                warning.is_some_and(|w| w.contains(malformed)),
                "{malformed}"
            );
        }
    }

    #[test]
    fn max_level_covers_every_override() {
        assert_eq!(parse("warn,render=trace").0.max_level(), LevelFilter::Trace);
        assert_eq!(parse("error").0.max_level(), LevelFilter::Error);
    }
}
