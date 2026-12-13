use super::*;
use crate::testlog::{capture_log, take_logged};

#[test]
fn languages_have_their_cldr_categories() {
    use PluralCategory::{Few, Many, One, Other};
    assert_eq!(
        LanguageRules::new("ru").categories(),
        [One, Few, Many, Other]
    );
    assert_eq!(LanguageRules::new("en").categories(), [One, Other]);
    assert_eq!(LanguageRules::new("de-AT").categories(), [One, Other]);
    assert_eq!(LanguageRules::new("ja").categories(), [Other]);
}

#[test]
fn a_tag_without_cldr_rules_uses_other_with_one_warning() {
    capture_log();
    for tag in ["ja", "zh-Hant", "de-AT", "pt-PT"] {
        let _ = LanguageRules::new(tag);
    }
    assert_eq!(take_logged(), []);
    let rules = LanguageRules::new("tlh");
    assert_eq!(rules.categories(), [PluralCategory::Other]);
    assert_eq!(rules.category(Number::Int(1)), PluralCategory::Other);
    let logged = take_logged();
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert!(logged[0].1.contains("`tlh`"), "{logged:?}");
}

#[test]
fn numbers_round_trip_and_reject_non_finite() {
    let en = LanguageRules::new("en");
    let mut out = String::new();
    assert!(en.write_number(Number::Float(0.1 + 0.2), &mut out));
    assert_eq!(out, "0.30000000000000004");
    out.clear();
    assert!(en.write_number(Number::Int(-1234), &mut out));
    assert_eq!(out, "-1,234");
    assert!(!en.write_number(Number::Float(f64::INFINITY), &mut String::new()));
    // A float with no fraction shows, and selects, as an integer.
    assert_eq!(en.category(Number::Float(1.0)), PluralCategory::One);
}

#[test]
fn small_integers_write_as_the_decimal_formatter_writes_them() {
    // Formatting skips the decimal formatter for the integers 0 to 999 where it writes them
    // in ASCII digits; elsewhere, and in languages with other digits, it doesn't.
    for tag in [
        "en", "de", "fr", "ar", "ar-EG", "fa", "hi", "bn", "mr", "th", "tlh",
    ] {
        let rules = LanguageRules::new(tag);
        for i in (0..1_100).chain([-1, -999, 12_345]) {
            let (mut fast, mut slow) = (String::new(), String::new());
            assert!(rules.write_number(Number::Int(i), &mut fast));
            assert!(rules.write_number_slow(Number::Int(i), &mut slow));
            assert_eq!(fast, slow, "{tag}: {i}");
        }
    }
    assert!(LanguageRules::new("en").ascii_small);
}
