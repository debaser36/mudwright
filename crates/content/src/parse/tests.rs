use super::*;
use crate::index::check_root;
use crate::schema::{ContentKind, Field};

/// An item kind and a quest kind with steps as sub-entries.
fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::new();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::required("value", FieldType::Int),
            Field::optional("weight", FieldType::Float),
            Field::optional("name", FieldType::PlayerText),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![Field::required(
            "steps",
            FieldType::SubEntries(Schema::new(vec![Field::optional("goal", FieldType::Text)])),
        )]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
        .collect()
}

fn at(e: &ContentError) -> (String, u32, u32, String) {
    match e.location.position() {
        Position::LineColumn { line, column } => (
            e.location.file().to_owned(),
            *line,
            *column,
            e.location.entry().to_owned(),
        ),
        Position::KeyPath(_) => unreachable!(),
    }
}

// req: ENG-DATA-001
#[test]
fn one_file_holds_several_entries() {
    let text = "[[item]]\nid = \"iron_sword\"\nvalue = 12\n\n[[item]]\nid = \"steel_sword\"\nvalue = 18\n\n[[item]]\nid = \"bread\"\nvalue = 1\n";
    let parsed = parse_file("items.toml", text, &kinds());
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let ids: Vec<&str> = parsed.entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["iron_sword", "steel_sword", "bread"]);
    let report = check_root(&files(&[("items.toml", text)]), &kinds());
    let steel = &report.entries[&("item".to_owned(), "steel_sword".to_owned())];
    assert_eq!(
        steel.fields.get("value").map(|v| &v.kind),
        Some(&ValueKind::Int(18))
    );
}

// req: ENG-DATA-002
#[test]
fn two_entries_with_one_id_in_one_root_are_invalid_naming_both() {
    let report = check_root(
        &files(&[
            ("a.toml", "[[item]]\nid = \"sword\"\nvalue = 1\n"),
            ("b/c.toml", "\n[[item]]\nid = \"sword\"\nvalue = 2\n"),
        ]),
        &kinds(),
    );
    assert!(report.entries.is_empty());
    assert_eq!(report.errors.len(), 2);
    let text = report.errors[0].to_string();
    assert!(
        text.contains("a.toml, line 2") && text.contains("b/c.toml, line 3"),
        "{text}"
    );
}

// req: ENG-DATA-004
#[test]
fn an_unknown_field_is_invalid_naming_file_position_and_entry() {
    let parsed = parse_file(
        "items.toml",
        "[[item]]\nid = \"sword\"\nvalue = 1\nheft = 2.5\n",
        &kinds(),
    );
    assert_eq!(parsed.errors.len(), 1);
    assert_eq!(
        at(&parsed.errors[0]),
        ("items.toml".to_owned(), 4, 1, "sword".to_owned())
    );
    assert!(parsed.errors[0].message.contains("`heft`"));
}

// req: ENG-DATA-005
#[test]
fn an_unknown_kind_is_invalid_naming_file_and_position() {
    let parsed = parse_file("x.toml", "\n\n[[items]]\nid = \"sword\"\n", &kinds());
    assert_eq!(parsed.errors.len(), 1);
    let (file, line, _, _) = at(&parsed.errors[0]);
    assert_eq!((file.as_str(), line), ("x.toml", 3));
    assert!(
        parsed.errors[0]
            .message
            .contains("unknown content kind `items`")
    );
}

// req: ENG-DATA-006, ENG-DATA-034
#[test]
fn every_error_is_reported_and_a_syntax_error_hides_only_its_file() {
    let broken = "[[item]]\nid = \"a\"\nvalue = 1\n[[item]]\nid = \"b\"\nvalue = 1\n[[item]]\nid = \"c\"\nvalue = 1\n[[item]]\nid = \"d\"\nvalue = = 1\n[[item]]\nid = \"e\"\nvalue = 1\n";
    let report = check_root(
        &files(&[
            ("one.toml", "[[item]]\nid = \"x\"\nvalue = \"many\"\n"),
            ("two.toml", "[[item]]\nid = \"y\"\n"),
            (
                "three.toml",
                "[[item]]\nid = \"z\"\nvalue = 1\nbogus = true\n",
            ),
            ("broken.toml", broken),
            ("fine.toml", "[[item]]\nid = \"ok\"\nvalue = 1\n"),
        ]),
        &kinds(),
    );
    assert_eq!(report.errors.len(), 4, "{:#?}", report.errors);
    // The syntax error drops all 5 of its file's entries, with one error at its position.
    let syntax: Vec<_> = report
        .errors
        .iter()
        .filter(|e| e.message.starts_with("syntax error"))
        .collect();
    assert_eq!(syntax.len(), 1);
    assert_eq!(at(syntax[0]).1, 12);
    assert_eq!(report.entries.len(), 1, "only `ok` remains");
}

// req: ENG-DATA-031
#[test]
fn a_field_of_the_wrong_type_is_invalid() {
    let parsed = parse_file(
        "items.toml",
        "[[item]]\nid = \"sword\"\nvalue = \"twelve\"\n",
        &kinds(),
    );
    assert_eq!(
        at(&parsed.errors[0]),
        ("items.toml".to_owned(), 3, 9, "sword".to_owned())
    );
    assert!(parsed.errors[0].message.contains("must be an integer"));
    // An integer is a valid float; nothing else converts.
    assert!(
        parse_file(
            "i.toml",
            "[[item]]\nid = \"a\"\nvalue = 1\nweight = 2\n",
            &kinds()
        )
        .errors
        .is_empty()
    );
}

// req: ENG-DATA-032
#[test]
fn a_missing_required_field_is_invalid_naming_entry_and_field() {
    let parsed = parse_file("items.toml", "[[item]]\nid = \"sword\"\n", &kinds());
    assert_eq!(parsed.errors.len(), 1);
    let text = parsed.errors[0].to_string();
    assert!(
        text.contains("`sword`") && text.contains("`value`"),
        "{text}"
    );
}

// req: ENG-DATA-036
#[test]
fn content_cant_hold_a_non_finite_float() {
    for f in ["inf", "-inf", "nan"] {
        let parsed = parse_file(
            "i.toml",
            &format!("[[item]]\nid = \"a\"\nvalue = 1\nweight = {f}\n"),
            &kinds(),
        );
        assert_eq!(parsed.errors.len(), 1, "{f}");
        assert!(parsed.errors[0].message.contains("isn't finite"));
        // A variable default the same.
        let parsed = parse_file(
            "i.toml",
            &format!("[[item]]\nid = \"a\"\nvalue = 1\nvars = {{ w = {f} }}\n"),
            &kinds(),
        );
        assert_eq!(parsed.errors.len(), 1, "vars {f}: {:?}", parsed.errors);
        assert!(parsed.errors[0].message.contains("isn't finite"));
    }
}

// req: ENG-DATA-037
#[test]
fn two_sub_entries_with_one_id_are_invalid_naming_both() {
    let parsed = parse_file(
        "quests.toml",
        "[[quest]]\nid = \"smith\"\nsteps = [\n  { id = \"ask\" },\n  { id = \"ask\" },\n]\n",
        &kinds(),
    );
    assert_eq!(parsed.errors.len(), 1, "{:?}", parsed.errors);
    let text = parsed.errors[0].to_string();
    assert!(text.contains("line 4") && text.contains("line 5"), "{text}");
}

// req: ENG-DATA-045
#[test]
fn ids_against_the_naming_rule_are_invalid_naming_them() {
    for id in ["iron-sword", "1st_sword", "Sword", "any"] {
        let parsed = parse_file(
            "i.toml",
            &format!("[[item]]\nid = \"{id}\"\nvalue = 1\n"),
            &kinds(),
        );
        assert_eq!(parsed.errors.len(), 1, "{id}");
        assert!(
            parsed.errors[0].message.contains(&format!("`{id}`")),
            "{id}"
        );
    }
    // An integer literal outside the 64-bit signed range.
    let parsed = parse_file(
        "i.toml",
        "[[item]]\nid = \"a\"\nvalue = 9223372036854775808\n",
        &kinds(),
    );
    assert!(parsed.errors[0].message.contains("64-bit"));
}

// req: ENG-DATA-047
#[test]
fn a_schema_that_redefines_a_reserved_key_panics_naming_kind_and_key() {
    let message = std::panic::catch_unwind(|| {
        let mut kinds = KindRegistry::new();
        kinds.register(ContentKind {
            name: "lamp".to_owned(),
            schema: Schema::new(vec![Field::required("id", FieldType::Int)]),
            cook_version: 1,
            check: None,
        });
    })
    .unwrap_err()
    .downcast::<String>()
    .map(|s| *s)
    .unwrap();
    assert!(
        message.contains("`lamp`") && message.contains("`id`"),
        "{message}"
    );
}

#[test]
fn an_import_rules_file_holds_no_entries() {
    let rules = "[[rule]]\nfiles = \"*_n.png\"\nnormal_map = true\n";
    let parsed = parse_source("textures/import-rules.toml", rules, &kinds());
    assert!(parsed.entries.is_empty() && parsed.errors.is_empty());
    assert!(
        !parse_source("rules.toml", rules, &kinds())
            .errors
            .is_empty()
    );
}
