use super::*;
use crate::schema::{ComponentLogic, ContentKind, Field};

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(ContentKind {
        name: "item".to_owned(),
        schema: Schema::new(vec![
            Field::optional("value", FieldType::Int),
            Field::optional("when", FieldType::Condition),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds.register(ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![
            Field::optional("reward", FieldType::EntryRef("item".to_owned())),
            Field::optional("next", FieldType::SubEntryRef("quest".to_owned())),
            Field::optional("when", FieldType::Condition),
            Field::optional("effects", FieldType::Effects),
            Field::optional(
                "scene",
                FieldType::Table(Schema::new(vec![
                    Field::optional("title", FieldType::PlayerText),
                    Field::optional("when", FieldType::Condition),
                ])),
            ),
            Field::optional(
                "steps",
                FieldType::SubEntries(Schema::new(vec![Field::optional(
                    "when",
                    FieldType::Condition,
                )])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    kinds
}

fn logic() -> LogicRegistry {
    let mut r = LogicRegistry::new();
    r.query("has_item", vec![Type::Entry("item".to_owned())], Type::Bool);
    r.query(
        "nearby_npcs",
        vec![],
        Type::Collection(Box::new(Type::Entity)),
    );
    r.query("is_hostile", vec![Type::Entity], Type::Bool);
    r.effect("log", vec![Type::Int]);
    r
}

fn files(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(f, t)| ((*f).to_owned(), (*t).to_owned()))
        .collect()
}

fn run(list: &[(&str, &str)]) -> Validated {
    validate(&files(list), &kinds(), &logic())
}

fn line_col(e: &ContentError) -> (u32, u32) {
    match e.location.position() {
        Position::LineColumn { line, column } => (*line, *column),
        Position::KeyPath(_) => unreachable!(),
    }
}

// req: ENG-DATA-007
#[test]
fn an_error_inside_a_condition_points_into_the_file() {
    let cases = [
        // A literal string.
        (
            "[[quest]]\nid = \"q\"\nwhen = 'has_item(sword) and bogus'\n",
            (3, 29),
        ),
        // A multi-line string.
        (
            "[[quest]]\nid = \"q\"\nwhen = \"\"\"\nhas_item(sword)\n  and bogus\"\"\"\n",
            (5, 7),
        ),
        // A basic string with an escape before the name.
        (
            "[[quest]]\nid = \"q\"\nwhen = \"has_item(sword) \\u0061nd bogus\"\n",
            (3, 34),
        ),
        // CRLF line ends.
        (
            "[[quest]]\r\nid = \"q\"\r\nwhen = 'has_item(sword) and bogus'\r\n",
            (3, 29),
        ),
        // Non-ASCII text before the name, on the same line.
        (
            "[[quest]]\nid = \"q\"\nscene = { title = \"Schmied ärger\", when = 'has_item(sword) and bogus' }\n",
            (3, 64),
        ),
    ];
    for (text, at) in cases {
        let v = run(&[("q.toml", text), ("i.toml", "[[item]]\nid = \"sword\"\n")]);
        assert_eq!(v.errors.len(), 1, "{text}: {:?}", v.errors);
        assert_eq!(line_col(&v.errors[0]), at, "{text}: {}", v.errors[0]);
        assert!(v.errors[0].message.contains("unknown name"));
    }
}

// req: ENG-DATA-011
#[test]
fn an_invalid_entry_is_dropped_and_the_rest_stay() {
    let mut text = String::new();
    for i in 0..100 {
        let value = if i == 42 {
            "\"many\"".to_owned()
        } else {
            i.to_string()
        };
        text.push_str(&format!("[[item]]\nid = \"item_{i}\"\nvalue = {value}\n\n"));
    }
    let v = run(&[("items.toml", &text)]);
    assert_eq!(v.entries.len(), 99);
    assert_eq!(v.errors.len(), 1);
    assert_eq!(v.errors[0].location.entry(), "item_42");
}

// req: ENG-DATA-012, ENG-DATA-006
#[test]
fn an_entry_that_refers_to_a_dropped_one_is_dropped_naming_the_cause() {
    let v = run(&[
        ("items.toml", "[[item]]\nid = \"letter\"\nwhen = 'bogus'\n"),
        (
            "quests.toml",
            "[[quest]]\nid = \"smith\"\nreward = \"letter\"\n",
        ),
    ]);
    assert!(v.entries.is_empty());
    assert_eq!(v.errors.len(), 2);
    let quest = v
        .errors
        .iter()
        .find(|e| e.location.entry() == "smith")
        .unwrap();
    assert!(
        quest.message.contains("`letter`") && quest.message.contains("invalid"),
        "{}",
        quest.message
    );
}

// req: ENG-DATA-017
#[test]
fn named_conditions_that_use_each_other_are_invalid_naming_both() {
    let v = run(&[(
        "c.toml",
        "[[condition]]\nid = \"is_day\"\nwhen = 'not is_night'\n\n[[condition]]\nid = \"is_night\"\nwhen = 'not is_day'\n",
    )]);
    let cycle: Vec<_> = v
        .errors
        .iter()
        .filter(|e| e.message.starts_with("named conditions use each other"))
        .collect();
    assert_eq!(cycle.len(), 1, "{:?}", v.errors);
    assert!(cycle[0].message.contains("is_day") && cycle[0].message.contains("is_night"));
}

// req: ENG-DATA-022
#[test]
fn a_reference_to_a_missing_entry_or_sub_entry_is_invalid() {
    let v = run(&[("q.toml", "[[quest]]\nid = \"smith\"\nreward = \"letter\"\n")]);
    let text = v.errors[0].to_string();
    assert!(
        text.contains("smith") && text.contains("`letter`"),
        "{text}"
    );
    let v = run(&[(
        "q.toml",
        "[[quest]]\nid = \"smith\"\nnext = \"smith#nowhere\"\nsteps = [{ id = \"ask\" }]\n",
    )]);
    assert!(
        v.errors[0].message.contains("`smith#nowhere`"),
        "{}",
        v.errors[0]
    );
    assert!(
        run(&[(
            "q.toml",
            "[[quest]]\nid = \"smith\"\nnext = \"smith#ask\"\nsteps = [{ id = \"ask\" }]\n"
        )])
        .errors
        .is_empty()
    );
}

// req: ENG-DATA-043
#[test]
fn a_named_condition_with_a_quantifier_cant_be_used_inside_one() {
    let v = run(&[
        (
            "c.toml",
            "[[condition]]\nid = \"danger\"\nwhen = 'any(n in nearby_npcs(): is_hostile(n))'\n",
        ),
        (
            "q.toml",
            "[[quest]]\nid = \"q\"\nwhen = 'all(n in nearby_npcs(): danger)'\n",
        ),
    ]);
    assert!(
        v.errors
            .iter()
            .any(|e| e.message.contains("`danger` contains a quantifier")),
        "{:?}",
        v.errors
    );
}

// req: ENG-DATA-048
#[test]
fn every_check_runs_against_current_declarations() {
    let quest = (
        "q.toml",
        "[[quest]]\nid = \"q\"\nvars = { tries = 0 }\nwhen = 'tries > 2'\n",
    );
    assert!(run(&[quest]).errors.is_empty());
    // The declaration changes its type; the unchanged condition now fails.
    let changed = (
        "q.toml",
        "[[quest]]\nid = \"q\"\nvars = { tries = false }\nwhen = 'tries > 2'\n",
    );
    let v = run(&[changed]);
    assert_eq!(v.errors.len(), 1);
    assert!(
        v.errors[0].message.contains("two numbers"),
        "{}",
        v.errors[0]
    );
}

// req: ENG-DATA-055
#[test]
fn a_variable_takes_its_type_from_its_default() {
    let v = run(&[
        ("i.toml", "[[item]]\nid = \"letter\"\n"),
        (
            "q.toml",
            "[[quest]]\nid = \"q\"\nvars = { asked = false, tries = 0, weight = 1.5, carried = { ref = \"item\", default = \"letter\" } }\n",
        ),
    ]);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let types: Vec<(String, Type)> = v
        .get("quest", "q")
        .unwrap()
        .vars
        .iter()
        .map(|x| (x.full_name.clone(), x.ty.clone()))
        .collect();
    assert_eq!(
        types,
        [
            ("quest.q.asked".to_owned(), Type::Bool),
            ("quest.q.carried".to_owned(), Type::Entry("item".to_owned())),
            ("quest.q.tries".to_owned(), Type::Int),
            ("quest.q.weight".to_owned(), Type::Float),
        ]
    );
    let v = run(&[(
        "q.toml",
        "[[quest]]\nid = \"q\"\nvars = { carried = { ref = \"item\", default = \"nothing\" } }\n",
    )]);
    assert!(v.errors[0].message.contains("`nothing`"), "{}", v.errors[0]);
    // A variable named after a keyword breaks the naming rule.
    let v = run(&[("q.toml", "[[quest]]\nid = \"q\"\nvars = { any = 1 }\n")]);
    assert!(v.errors[0].message.contains("`any`"));
}

// req: ENG-DATA-027
#[test]
fn effects_compile_in_written_order() {
    let v = run(&[(
        "q.toml",
        "[[quest]]\nid = \"q\"\nvars = { n = 0 }\neffects = ['n = 1', 'log(2)', 'n = 3', 'log(4)', 'n = 5']\n",
    )]);
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let (_, list) = &v.get("quest", "q").unwrap().effects[0];
    let order: Vec<i64> = list
        .iter()
        .map(|e| match e {
            CompiledEffect::Assign {
                value: Compiled::Int(i),
                ..
            } => *i,
            CompiledEffect::Call { args, .. } => match args[0] {
                Compiled::Int(i) => i,
                _ => -1,
            },
            _ => -1,
        })
        .collect();
    assert_eq!(order, [1, 2, 3, 4, 5]);
}

// req: ENG-DATA-018, ENG-DATA-028, ENG-DATA-043, ENG-DATA-050
#[test]
fn logic_errors_fail_validation_giving_the_position() {
    let deep = |n: usize| format!("{}true{}", "(".repeat(n), ")".repeat(n));
    let cases = [
        // An undeclared variable.
        ("when = 'nope > 1'", 9),
        // A boolean variable compared with an integer.
        ("vars = { asked = false }\nwhen = 'asked > 1'", 9),
        // Multiplication, division, and modulo.
        ("when = '1 * 2 > 0'", 11),
        ("when = '1 / 2 > 0'", 11),
        ("when = '1 % 2 > 0'", 11),
        // A quantifier inside a quantifier.
        (
            "when = 'any(n in nearby_npcs(): any(m in nearby_npcs(): is_hostile(m)))'",
            33,
        ),
        // 33 levels of parentheses.
        (&*format!("when = '{}'", deep(33)), 41),
    ];
    for (fields, column) in cases {
        let text = format!("[[quest]]\nid = \"q\"\n{fields}\n");
        let v = run(&[("q.toml", &text)]);
        assert_eq!(v.errors.len(), 1, "{fields}: {:?}", v.errors);
        let (line, col) = line_col(&v.errors[0]);
        let expected_line = 2 + fields.lines().count() as u32;
        assert_eq!(line, expected_line, "{fields}: {}", v.errors[0]);
        assert!(
            col >= column && col < column + 30,
            "{fields}: column {col}: {}",
            v.errors[0]
        );
    }
    // 32 levels cook.
    let text = format!("[[quest]]\nid = \"q\"\nwhen = '{}'\n", deep(32));
    assert!(run(&[("q.toml", &text)]).errors.is_empty());
    // A named condition holding a quantifier, used inside one: at the use.
    let v = run(&[
        (
            "c.toml",
            "[[condition]]\nid = \"crowd\"\nwhen = 'count(n in nearby_npcs(): is_hostile(n)) > 2'\n",
        ),
        (
            "q.toml",
            "[[quest]]\nid = \"q\"\nwhen = 'any(n in nearby_npcs(): crowd)'\n",
        ),
    ]);
    let e = v.errors.iter().find(|e| e.location.entry() == "q").unwrap();
    assert_eq!(line_col(e), (3, 33), "{e}");
}

#[test]
fn a_component_s_logic_compiles_where_a_component_table_sets_it_with_its_own_names() {
    let mut kinds = kinds();
    kinds.register(ContentKind {
        name: "spot".to_owned(),
        schema: Schema::new(vec![Field::optional(
            "entities",
            FieldType::SubEntries(Schema::new(vec![Field::optional(
                "components",
                FieldType::Components,
            )])),
        )]),
        cook_version: 1,
        check: None,
    });
    kinds.register_component_logic(
        "zone",
        ComponentLogic {
            fields: Schema::new(vec![
                Field::optional("condition", FieldType::Condition),
                Field::optional("enter", FieldType::Effects),
            ]),
            names: vec![("other".to_owned(), Type::Entity)],
        },
    );
    let text = "[[spot]]\nid = \"s\"\nentities = [{ id = \"gate\", components = { zone = { condition = \"is_hostile(other)\", enter = ['log(1)'], size = 2 }, plain = { when = \"nonsense(\" } } }]\n";
    let v = validate(&files(&[("s.toml", text)]), &kinds, &logic());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
    let c = v.get("spot", "s").unwrap();
    let conditions: Vec<&str> = c.conditions.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(conditions, ["entities#gate.components.zone.condition"]);
    let effects: Vec<(&str, usize)> = c
        .effects
        .iter()
        .map(|(p, l)| (p.as_str(), l.len()))
        .collect();
    assert_eq!(effects, [("entities#gate.components.zone.enter", 1)]);
    // The component's names are its own: the rest of the entry can't use them.
    let v = validate(
        &files(&[(
            "q.toml",
            "[[quest]]\nid = \"q\"\nwhen = \"is_hostile(other)\"\n",
        )]),
        &kinds,
        &logic(),
    );
    assert_eq!(v.errors.len(), 1, "{:?}", v.errors);
}

// req: ENG-LOC-026
#[test]
fn a_message_outside_the_subset_fails_validation_at_its_position() {
    let cases = [
        ("Hi {count, plural, one {# arrow}}", 4),
        (
            "{a, select, x {{b, select, x {{c, select, x {{d, select, x {{e, select, x {5} \
             other {e}}} other {d}}} other {c}}} other {b}}} other {a}}",
            61,
        ),
        ("You came {n, selectordinal, one {#st} other {#th}}", 14),
        ("Count: {count, number}", 16),
    ];
    for (message, column) in cases {
        let text = format!("[[quest]]\nid = \"q\"\nscene = {{ title = '{message}' }}\n");
        let v = run(&[("q.toml", &text)]);
        assert_eq!(v.errors.len(), 1, "{message}: {:?}", v.errors);
        assert!(v.get("quest", "q").is_none(), "{message}");
        // `scene = { title = '` is 19 characters.
        assert_eq!(
            line_col(&v.errors[0]),
            (3, 19 + column),
            "{message}: {}",
            v.errors[0]
        );
        assert!(
            v.errors[0].message.contains("message syntax"),
            "{}",
            v.errors[0]
        );
    }
    // The accepted forms pass, in a `text` entry, whose message may read passed values.
    for message in ["{count, plural, =0 {none} other {#}}", "Don't", "'{'"] {
        let text = format!("[[text]]\nid = \"t\"\nmessage = \"{message}\"\nvalues = [\"count\"]\n");
        let v = run(&[("q.toml", &text)]);
        assert!(v.errors.is_empty(), "{message}: {:?}", v.errors);
    }
}
