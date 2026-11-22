//! The physics library is pinned to exact versions (ENG-PHYS-002, ADR-0019).

/// The crates the workspace manifest pins with an `=` version requirement.
pub const EXACT_PINS: [&str; 2] = ["rapier3d", "parry3d"];

/// Each of [`EXACT_PINS`] is declared in `[workspace.dependencies]` of the root manifest text
/// `manifest` with an `=` version requirement. Returns one message per violation.
pub fn check_pins(manifest: &str) -> Vec<String> {
    let table: toml::Table = match manifest.parse() {
        Ok(t) => t,
        Err(e) => return vec![format!("the workspace manifest doesn't parse: {e}")],
    };
    let deps = table
        .get("workspace")
        .and_then(|w| w.get("dependencies"))
        .and_then(|d| d.as_table());
    EXACT_PINS
        .iter()
        .filter_map(|name| {
            let version = deps.and_then(|d| d.get(*name)).and_then(|d| match d {
                toml::Value::String(v) => Some(v.as_str()),
                toml::Value::Table(t) => t.get("version").and_then(|v| v.as_str()),
                _ => None,
            });
            match version {
                None => Some(format!(
                    "{name} has no version in [workspace.dependencies]; it must be pinned with `=`"
                )),
                Some(v) if !v.trim_start().starts_with('=') => Some(format!(
                    "{name} = \"{v}\" in [workspace.dependencies] isn't an exact `=` pin"
                )),
                Some(_) => None,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::check_pins;

    // req: ENG-PHYS-002
    #[test]
    fn a_missing_or_loose_pin_is_reported() {
        let pinned = r#"
            [workspace.dependencies]
            rapier3d = { version = "=0.36.1", default-features = false }
            parry3d = "=0.31.1"
        "#;
        assert_eq!(check_pins(pinned), Vec::<String>::new());

        let loose = r#"
            [workspace.dependencies]
            rapier3d = { version = "0.36.1" }
            parry3d = "^0.31"
        "#;
        let errors = check_pins(loose);
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert!(errors[0].contains("rapier3d") && errors[1].contains("parry3d"));

        let missing = "[workspace.dependencies]\nrapier3d = \"=0.36.1\"\n";
        let errors = check_pins(missing);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("parry3d has no version"));
    }
}
