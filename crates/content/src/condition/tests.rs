use super::*;

fn shape(n: &Node) -> String {
    match &n.expr {
        Expr::Bool(b) => b.to_string(),
        Expr::Int(i) => i.to_string(),
        Expr::Float(f) => f.to_string(),
        Expr::Asset(a) => format!("\"{a}\""),
        Expr::Name { parts, sub } => {
            parts.join(".") + &sub.as_ref().map(|s| format!("#{s}")).unwrap_or_default()
        }
        Expr::Call { name, args } => {
            format!(
                "{name}({})",
                args.iter().map(shape).collect::<Vec<_>>().join(", ")
            )
        }
        Expr::Not(a) => format!("(not {})", shape(a)),
        Expr::Neg(a) => format!("(-{})", shape(a)),
        Expr::And(a, b) => format!("({} and {})", shape(a), shape(b)),
        Expr::Or(a, b) => format!("({} or {})", shape(a), shape(b)),
        Expr::Add(a, b) => format!("({} + {})", shape(a), shape(b)),
        Expr::Sub(a, b) => format!("({} - {})", shape(a), shape(b)),
        Expr::Compare(op, a, b) => format!("({} {op:?} {})", shape(a), shape(b)),
        Expr::Quant {
            quantifier,
            bound,
            collection,
            body,
        } => {
            format!(
                "{quantifier:?}({bound} in {}: {})",
                shape(collection),
                shape(body)
            )
        }
    }
}

fn parsed(text: &str) -> String {
    shape(&parse_condition(text).unwrap())
}

// req: ENG-DATA-044
#[test]
fn expressions_parse_with_the_grammars_precedence() {
    assert_eq!(parsed("a or b and c"), "(a or (b and c))");
    assert_eq!(parsed("not a == b"), "(not (a Eq b))");
    assert_eq!(parsed("1 + 2 < 4"), "((1 + 2) Lt 4)");
    assert_eq!(
        parsed("has_item(letter) and quest_at(missing_smith#ask_around) and not asked"),
        "((has_item(letter) and quest_at(missing_smith#ask_around)) and (not asked))"
    );
    assert_eq!(
        parsed("any(n in nearby_npcs(): is_hostile(n))"),
        "Any(n in nearby_npcs(): is_hostile(n))"
    );
    assert_eq!(
        parsed("town.gate.open or -x > 2.5"),
        "(town.gate.open or ((-x) Gt 2.5))"
    );
    let e = parse_condition("a < b < c").unwrap_err();
    assert!(e.message.contains("don't chain"), "{e}");
    assert_eq!(e.at, 6);
}

// req: ENG-DATA-028
#[test]
fn multiplication_division_and_modulo_are_syntax_errors() {
    for (text, at) in [("a * 2 > 1", 2), ("hour() / 2 > 1", 7), ("n % 2 == 0", 2)] {
        let e = parse_condition(text).unwrap_err();
        assert_eq!(e.at, at, "{text}");
        assert!(e.message.contains("no multiplication, division, or modulo"));
    }
}

// req: ENG-DATA-050
#[test]
fn nesting_beyond_32_levels_is_invalid() {
    let nested = |n: usize| format!("{}a{}", "(".repeat(n), ")".repeat(n));
    assert!(parse_condition(&nested(32)).is_ok());
    let e = parse_condition(&nested(33)).unwrap_err();
    assert_eq!(e.at, 32, "the 33rd parenthesis");
    // `not` and unary minus count too.
    assert!(parse_condition(&format!("{}a", "not ".repeat(33))).is_err());
    assert!(parse_condition(&format!("{}1 > 0", "-".repeat(33))).is_err());
}

#[test]
fn effects_are_calls_or_assignments() {
    match parse_effect("give_item(player, letter)").unwrap() {
        Effect::Call(n) => assert_eq!(shape(&n), "give_item(player, letter)"),
        other => panic!("{other:?}"),
    }
    match parse_effect("town.gold = town.gold + 5").unwrap() {
        Effect::Assign { name, value, .. } => {
            assert_eq!(name, ["town", "gold"]);
            assert_eq!(shape(&value), "(town.gold + 5)");
        }
        other => panic!("{other:?}"),
    }
    assert!(parse_effect("a + 1").is_err());
}

#[test]
fn literals_and_keywords() {
    assert!(parse_condition("x == 9223372036854775807").is_ok());
    let e = parse_condition("x == 9223372036854775808").unwrap_err();
    assert!(e.message.contains("64-bit"));
    assert_eq!(parsed("play(\"sfx/door-1\")"), "play(\"sfx/door-1\")");
    assert!(parse_condition("any == 1").is_err());
    assert!(parse_condition("1.5e3 > 0").is_err(), "no exponent");
}
