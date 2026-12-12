use super::*;
use crate::testlog::{capture_log, take_logged};

fn fmt(tag: &str, text: &str, passed: &dyn Values) -> String {
    let message = parse_message(text).unwrap();
    let mut out = String::new();
    message.format(
        &LanguageRules::new(tag),
        passed,
        &NoValues,
        &mut out,
        &mut |_, _| {},
    );
    out
}

fn int(i: i64) -> Arg<'static> {
    Arg::Number(Number::Int(i))
}

fn float(f: f64) -> Arg<'static> {
    Arg::Number(Number::Float(f))
}

fn error_at(text: &str) -> MessageError {
    parse_message(text).unwrap_err()
}

// req: ENG-LOC-004
#[test]
fn russian_plurals_pick_cldr_categories() {
    let text = "{count, plural, one {one} few {few} many {many} other {other}}";
    let forms: Vec<String> = [int(1), int(2), int(5), int(21), float(1.5)]
        .into_iter()
        .map(|n| fmt("ru", text, &[("count", n)]))
        .collect();
    assert_eq!(forms, ["one", "few", "many", "one", "other"]);
    // English has two forms: 21 is `other` there.
    assert_eq!(
        fmt(
            "en",
            "{count, plural, one {# arrow} other {# arrows}}",
            &[("count", int(21))]
        ),
        "21 arrows"
    );
    assert_eq!(
        fmt(
            "en",
            "{count, plural, one {# arrow} other {# arrows}}",
            &[("count", int(1))]
        ),
        "1 arrow"
    );
}

// req: ENG-LOC-027
#[test]
fn numbers_use_the_language_separators() {
    let gold = [("gold", float(12345.5))];
    assert_eq!(fmt("en", "{gold} gold", &gold), "12,345.5 gold");
    assert_eq!(fmt("de", "{gold} gold", &gold), "12.345,5 gold");
    // `#` in a plural is formatted the same way.
    let text = "{gold, plural, one {# coin} other {# coins}}";
    assert_eq!(
        fmt("de", text, &[("gold", int(1_000_000))]),
        "1.000.000 coins"
    );
}

// req: ENG-LOC-026
#[test]
fn the_accepted_subset_formats_as_written() {
    let zero = "{count, plural, =0 {no arrows} one {# arrow} other {# arrows}}";
    assert_eq!(fmt("en", zero, &[("count", int(0))]), "no arrows");
    assert_eq!(fmt("en", zero, &[("count", int(2))]), "2 arrows");
    let deep = "{a, select, x {{b, select, x {{c, select, x {{d, select, x {four deep} \
                other {d}}} other {c}}} other {b}}} other {a}}";
    let all_x = [
        ("a", Arg::Text("x")),
        ("b", Arg::Text("x")),
        ("c", Arg::Text("x")),
        ("d", Arg::Text("x")),
    ];
    assert_eq!(fmt("en", deep, &all_x), "four deep");
    assert_eq!(fmt("en", deep, &[("a", Arg::Text("y"))]), "a");
    assert_eq!(fmt("en", "Don't", &NoValues), "Don't");
    assert_eq!(fmt("en", "'{'", &NoValues), "{");
    // More of ICU's apostrophe rule: `''` is one apostrophe, quoting runs to the next lone
    // `'`, and `#` is quoted only in a plural's form.
    assert_eq!(fmt("en", "it''s '{a}' '#'", &NoValues), "it's {a} '#'");
    let quoted = "{n, plural, other {'#' is #}}";
    assert_eq!(fmt("en", quoted, &[("n", int(3))]), "# is 3");
    // A `}` at the top level is text, as in ICU.
    assert_eq!(fmt("en", "a } b", &NoValues), "a } b");
}

// req: ENG-LOC-026
#[test]
fn syntax_outside_the_subset_is_an_error_at_its_position() {
    let e = error_at("Hi {count, plural, one {# arrow}}");
    assert_eq!(e.at, 3, "{e:?}");
    assert!(e.message.contains("`other`"), "{e:?}");
    let five = "{a, select, x {{b, select, x {{c, select, x {{d, select, x {{e, select, \
                x {five} other {e}}} other {d}}} other {c}}} other {b}}} other {a}}";
    let e = error_at(five);
    assert_eq!(e.at, five.find("{e,").unwrap(), "{e:?}");
    let e = error_at("You came {n, selectordinal, one {#st} other {#th}}");
    assert_eq!(e.at, 13, "{e:?}");
    assert!(e.message.contains("selectordinal"), "{e:?}");
    let e = error_at("Count: {count, number}");
    assert_eq!(e.at, 15, "{e:?}");
    let e = error_at("{n, plural, offset:1 other {#}}");
    assert_eq!(e.at, 12, "{e:?}");
    let e = error_at("{n, plural, one {a} lots {b} other {c}}");
    assert_eq!(e.at, 20, "{e:?}");
    let e = error_at("{g, select, f {a} f {b} other {c}}");
    assert_eq!(e.at, 18, "{e:?}");
    let e = error_at("open {name");
    assert_eq!(e.at, 5, "{e:?}");
    let e = error_at("{n, plural, other {unclosed}");
    assert_eq!(e.at, 0, "{e:?}");
    let e = error_at("{}");
    assert_eq!(e.at, 1, "{e:?}");
}

// req: ENG-LOC-020
#[test]
fn a_missing_value_shows_its_placeholder_and_logs_once() {
    capture_log();
    let message = parse_message("You have {count} arrows").unwrap();
    let mut formatter = MessageFormatter::new(LanguageRules::new("en"));
    for _ in 0..60 {
        let shown = formatter.format("text.arrows", &message, &NoValues, &NoValues);
        assert_eq!(shown, "You have {count} arrows");
    }
    let logged = take_logged();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].0, log::Level::Error);
    assert!(
        logged[0].1.contains("`text.arrows`") && logged[0].1.contains("`count`"),
        "{logged:?}"
    );
    // A plural without its value takes `other`, with the placeholder for `#`.
    let plural = parse_message("{count, plural, one {# arrow} other {# arrows}}").unwrap();
    let shown = formatter.format("text.quiver", &plural, &NoValues, &NoValues);
    assert_eq!(shown, "{count} arrows");
    assert_eq!(take_logged().len(), 1);
}

// req: ENG-LOC-005
#[test]
fn a_translation_may_select_on_a_global_its_source_lacks() {
    let english = parse_message("You found the key.").unwrap();
    let russian =
        parse_message("{player_gender, select, feminine {Ты нашла ключ.} other {Ты нашёл ключ.}}")
            .unwrap();
    assert!(english.names().is_empty());
    assert_eq!(russian.names(), [("player_gender", 1)]);
    let en = LanguageRules::new("en");
    let ru = LanguageRules::new("ru");
    let show = |message: &Message, rules: &LanguageRules, gender: &str| {
        let globals = [("player_gender", Arg::Text(gender))];
        let mut out = String::new();
        message.format(rules, &NoValues, &globals, &mut out, &mut |_, _| {});
        out
    };
    assert_eq!(show(&russian, &ru, "masculine"), "Ты нашёл ключ.");
    assert_eq!(show(&russian, &ru, "feminine"), "Ты нашла ключ.");
    assert_eq!(show(&english, &en, "masculine"), "You found the key.");
    assert_eq!(show(&english, &en, "feminine"), "You found the key.");
}

#[test]
fn passed_values_come_before_globals() {
    let message = parse_message("{who}").unwrap();
    let mut out = String::new();
    message.format(
        &LanguageRules::new("en"),
        &[("who", Arg::Text("passed"))],
        &[("who", Arg::Text("global"))],
        &mut out,
        &mut |_, _| {},
    );
    assert_eq!(out, "passed");
}

#[test]
fn names_and_categories_report_their_positions() {
    let text = "{n, plural, one {{g, select, other {{x}}}} few {#} other {}}";
    let message = parse_message(text).unwrap();
    let at = |s: &str| text.find(s).unwrap();
    assert_eq!(
        message.names(),
        [("n", 1), ("g", at("g,")), ("x", at("x}"))]
    );
    assert_eq!(
        message.plural_categories(),
        [
            (PluralCategory::One, at("one")),
            (PluralCategory::Few, at("few")),
            (PluralCategory::Other, at("other {}"))
        ]
    );
}

#[test]
fn wrong_values_are_reported() {
    let rules = LanguageRules::new("en");
    let mut problems = Vec::new();
    let mut out = String::new();
    let message = parse_message("{n, plural, other {# x}} {f}").unwrap();
    message.format(
        &rules,
        &[("n", Arg::Text("three")), ("f", float(f64::NAN))],
        &NoValues,
        &mut out,
        &mut |name, p| problems.push((name.to_owned(), p)),
    );
    assert_eq!(out, "{n} x {f}");
    assert_eq!(
        problems,
        [
            ("n".to_owned(), ValueProblem::NotANumber),
            ("f".to_owned(), ValueProblem::NotFinite)
        ]
    );
}
