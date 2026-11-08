use super::*;
use crate::condition::{parse_condition, parse_effect};

fn registry() -> LogicRegistry {
    let mut r = LogicRegistry::new();
    r.query("hour", vec![], Type::Float);
    r.query("has_item", vec![Type::Entry("item".to_owned())], Type::Bool);
    r.query(
        "quest_at",
        vec![Type::SubEntry("quest".to_owned())],
        Type::Bool,
    );
    r.query(
        "nearby_npcs",
        vec![],
        Type::Collection(Box::new(Type::Entity)),
    );
    r.query("is_hostile", vec![Type::Entity], Type::Bool);
    r.query("big", vec![], Type::Float);
    r.effect("give_item", vec![Type::Entry("item".to_owned())]);
    r.effect("play", vec![Type::Asset]);
    r
}

fn names() -> Names {
    let mut n = Names::default();
    n.entries
        .insert("item".to_owned(), vec!["letter".to_owned()]);
    n.sub_entries.insert(
        ("quest".to_owned(), "missing_smith".to_owned()),
        vec!["ask_around".to_owned()],
    );
    for (name, t) in [
        ("quest.missing_smith.asked", Type::Bool),
        ("quest.missing_smith.tries", Type::Int),
        ("quest.missing_smith.weight", Type::Float),
        ("vars.world.gold", Type::Int),
        ("vars.world.max", Type::Int),
        ("vars.world.huge", Type::Float),
    ] {
        n.vars.insert(name.to_owned(), t);
    }
    n.named.push("is_night".to_owned());
    n
}

fn scope() -> Scope {
    Scope {
        kind: "quest".to_owned(),
        id: "missing_smith".to_owned(),
        kind_names: Vec::new(),
    }
}

fn condition(text: &str) -> Result<CompiledCondition, LogicError> {
    compile_condition(
        &parse_condition(text).unwrap(),
        &registry(),
        &names(),
        &scope(),
    )
}

fn effect(text: &str) -> Result<CompiledEffect, LogicError> {
    compile_effect(
        &parse_effect(text).unwrap(),
        &registry(),
        &names(),
        &scope(),
    )
}

// req: ENG-ARCH-009
#[test]
fn every_call_resolves_to_a_registered_function_or_effect_type() {
    assert!(
        condition("has_item(letter) and quest_at(missing_smith#ask_around) and not asked").is_ok()
    );
    assert!(effect("give_item(letter)").is_ok());
    let e = condition("asked and teleport(letter)").unwrap_err();
    assert!(e.message.contains("unknown query function `teleport`"));
    assert_eq!(e.at, 10);
    let e = effect("summon(letter)").unwrap_err();
    assert!(e.message.contains("unknown effect type `summon`"));
    // Argument types check against the signature.
    assert!(condition("has_item(missing_smith#ask_around)").is_err());
    assert!(condition("quest_at(missing_smith#nowhere)").is_err());
}

// req: ENG-DATA-051
#[test]
fn an_integer_literal_converts_to_float_and_nothing_else_converts() {
    assert!(condition("hour() > 8").is_ok());
    assert!(condition("1 + 2.5 > hour()").is_ok());
    let e = condition("tries < weight").unwrap_err();
    assert_eq!(e.at, 6);
    assert!(e.message.contains("two numbers of one type"));
}

struct World {
    vars: BTreeMap<String, RunValue>,
}

impl Env for World {
    fn query(&self, index: usize, _: &[RunValue]) -> RunValue {
        match index {
            0 => RunValue::Float(10.0),
            5 => RunValue::Float(f64::INFINITY),
            _ => RunValue::Bool(true),
        }
    }
    fn var(&self, name: &str) -> RunValue {
        self.vars.get(name).cloned().unwrap_or(RunValue::Int(0))
    }
    fn kind_name(&self, _: &str) -> RunValue {
        RunValue::Bool(false)
    }
    fn named(&self, _: &str) -> Option<&Compiled> {
        None
    }
    fn query_name(&self, index: usize) -> String {
        registry()
            .query_sig(index)
            .map_or_else(String::new, |q| q.name.clone())
    }
}

fn world() -> World {
    let mut vars = BTreeMap::new();
    vars.insert("vars.world.max".to_owned(), RunValue::Int(i64::MAX));
    vars.insert("vars.world.gold".to_owned(), RunValue::Int(i64::MIN));
    vars.insert("vars.world.huge".to_owned(), RunValue::Float(f64::MAX));
    World { vars }
}

// req: ENG-DATA-029
#[test]
fn integer_arithmetic_saturates() {
    let w = world();
    let c = condition("vars.world.max + 1 == vars.world.max").unwrap();
    assert_eq!(eval(&c.tree, &w), RunValue::Bool(true));
    let c = condition("vars.world.gold - 1 == vars.world.gold").unwrap();
    assert_eq!(eval(&c.tree, &w), RunValue::Bool(true));
    // An effect that adds 1 to the largest integer sets it to the largest integer.
    let CompiledEffect::Assign { value, .. } =
        effect("vars.world.max = vars.world.max + 1").unwrap()
    else {
        panic!("an assignment");
    };
    assert_eq!(eval(&value, &w), RunValue::Int(i64::MAX));
}

// req: ENG-DATA-036
#[test]
fn float_results_stay_finite() {
    let w = world();
    let CompiledEffect::Assign { value, .. } =
        effect("vars.world.huge = vars.world.huge + vars.world.huge").unwrap()
    else {
        panic!("an assignment");
    };
    assert_eq!(eval(&value, &w), RunValue::Float(f64::MAX));
    // A query function's non-finite result is clamped at the call.
    let c = condition("big() > 0.0").unwrap();
    let Compiled::Compare(_, call, _) = &c.tree else {
        panic!()
    };
    assert_eq!(eval(call, &w), RunValue::Float(f64::MAX));
    // It was reported naming `big`, once per process run: a second call reports nothing.
    assert!(!report_non_finite("big"), "`big` was reported already");
    assert_eq!(eval(call, &w), RunValue::Float(f64::MAX));
}

// req: ENG-DATA-046
#[test]
fn a_bare_name_with_two_meanings_is_invalid() {
    let mut n = names();
    n.named.push("asked".to_owned());
    let e = compile_condition(
        &parse_condition("not asked").unwrap(),
        &registry(),
        &n,
        &scope(),
    )
    .unwrap_err();
    assert!(e.message.contains("`asked` could mean"), "{}", e.message);
    assert_eq!(e.at, 4);
    // An entry ID and a name holding a reference collide too.
    let mut n = names();
    n.vars.insert(
        "quest.missing_smith.letter".to_owned(),
        Type::Entry("item".to_owned()),
    );
    assert!(
        compile_condition(
            &parse_condition("has_item(letter)").unwrap(),
            &registry(),
            &n,
            &scope()
        )
        .is_err()
    );
}

// req: ENG-DATA-043
#[test]
fn a_quantifier_inside_a_quantifier_is_invalid() {
    assert!(condition("any(n in nearby_npcs(): is_hostile(n))").is_ok());
    let e =
        condition("any(n in nearby_npcs(): any(m in nearby_npcs(): is_hostile(m)))").unwrap_err();
    assert!(e.message.contains("another quantifier"));
}

// req: ENG-DATA-018, ENG-DATA-019
#[test]
fn variables_are_declared_and_typed_and_read_by_full_name_anywhere() {
    // Any content reads and changes any declared variable by its full name.
    let other = Scope {
        kind: "dialogue".to_owned(),
        id: "smith_talk".to_owned(),
        kind_names: Vec::new(),
    };
    let n = names();
    let r = registry();
    assert!(
        compile_condition(
            &parse_condition("quest.missing_smith.tries > 2").unwrap(),
            &r,
            &n,
            &other
        )
        .is_ok()
    );
    assert!(
        compile_effect(
            &parse_effect("quest.missing_smith.asked = true").unwrap(),
            &r,
            &n,
            &other
        )
        .is_ok()
    );
    // The other entry's effect changes the quest's variable, and the quest's own
    // condition sees the new value.
    let bump = compile_effect(
        &parse_effect("quest.missing_smith.tries = quest.missing_smith.tries + 1").unwrap(),
        &r,
        &n,
        &other,
    )
    .unwrap();
    let quest_condition = condition("tries > 2").unwrap();
    let mut w = world();
    w.vars
        .insert("quest.missing_smith.tries".to_owned(), RunValue::Int(2));
    assert_eq!(eval(&quest_condition.tree, &w), RunValue::Bool(false));
    let CompiledEffect::Assign { var, value } = bump else {
        panic!("an assignment");
    };
    assert_eq!(var, "quest.missing_smith.tries");
    let new = eval(&value, &w);
    w.vars.insert(var, new);
    assert_eq!(eval(&quest_condition.tree, &w), RunValue::Bool(true));
    // Undeclared, or of the wrong type.
    let e = effect("quest.missing_smith.askd = true").unwrap_err();
    assert!(e.message.contains("unknown variable"));
    let e = effect("tries = true").unwrap_err();
    assert!(e.message.contains("expected an integer"), "{}", e.message);
    // A short name works only inside its entry.
    assert!(compile_condition(&parse_condition("asked").unwrap(), &r, &n, &other).is_err());
}
