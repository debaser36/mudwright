use super::*;
use crate::{KindRegistry, LogicRegistry, cook_entries, validate};

const ROCKS: &str = r#"[[scatter_brush]]
id = "rocks"
assets = [{ asset = "rocks/small", weight = 3 }, { asset = "rocks/big" }]
density = 0.1
spacing = 1.5
scale = [0.8, 1.2]
sink = [0.0, 0.1]
align = true
slope_limit = 30
"#;

fn checked(text: &str) -> crate::Validated {
    validate(
        &[("brushes.toml".to_owned(), text.to_owned())],
        &KindRegistry::with_engine_kinds(),
        &LogicRegistry::new(),
    )
}

#[test]
fn a_preset_reads_its_fields_and_the_defaults_of_those_it_leaves_out() {
    let v = checked(ROCKS);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let entry = &v.get(SCATTER_BRUSH_KIND, "rocks").unwrap().entry;
    assert_eq!(
        ScatterPreset::from_entry(entry).unwrap(),
        ScatterPreset {
            assets: vec![
                ("rocks/small".to_owned(), 3.0),
                ("rocks/big".to_owned(), 1.0)
            ],
            density: 0.1,
            spacing: 1.5,
            rotation: [0.0, 360.0],
            scale: [0.8, 1.2],
            sink: [0.0, 0.1],
            align: true,
            slope_limit: 30.0,
        }
    );
}

#[test]
fn a_preset_with_a_reversed_range_no_assets_or_no_density_is_invalid() {
    for (bad, says) in [
        ("scale = [1.2, 0.8]", "`scale` is two numbers"),
        ("scale = [0.0, 1.0]", "`scale` is two numbers"),
        ("slope_limit = 95", "`slope_limit`"),
        ("density = 0", "`density` is a number above 0"),
    ] {
        let text = format!(
            "[[scatter_brush]]\nid = \"b\"\nassets = [{{ asset = \"a\" }}]\n{}{bad}\n",
            if bad.starts_with("density") {
                ""
            } else {
                "density = 1\n"
            }
        );
        let v = checked(&text);
        assert_eq!(v.errors.len(), 1, "{bad}: {:?}", v.errors);
        assert!(v.errors[0].message.contains(says), "{bad}: {}", v.errors[0]);
    }
    let v = checked("[[scatter_brush]]\nid = \"b\"\nassets = []\ndensity = 1\n");
    assert!(
        v.errors[0].message.contains("at least one asset"),
        "{:?}",
        v.errors
    );
}

#[test]
fn the_cooker_leaves_presets_out() {
    let v = checked(&format!(
        "{ROCKS}\n[[text]]\nid = \"t\"\nmessage = \"Hi\"\n"
    ));
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let cooked = cook_entries(&v, &KindRegistry::with_engine_kinds());
    assert!(!cooked.is_empty());
    assert!(
        cooked.iter().all(|a| !a.name.contains("scatter_brush")),
        "{:?}",
        cooked.iter().map(|a| &a.name).collect::<Vec<_>>()
    );
}
