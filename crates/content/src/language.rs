//! A language's CLDR data for messages: its plural categories and its decimal and grouping
//! separators (ENG-LOC, Languages and Message syntax), from ICU4X's bundled CLDR data.

use std::fmt::Write as _;

use fixed_decimal::{Decimal, FloatPrecision};
use icu_decimal::DecimalFormatter;
use icu_decimal::options::DecimalFormatterOptions;
use icu_locale_core::Locale;
use icu_plurals::provider::{Baked, PluralsCardinalV1};
use icu_plurals::{PluralCategory as IcuCategory, PluralRules};
use icu_provider::prelude::*;

/// A CLDR plural category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PluralCategory {
    Zero,
    One,
    Two,
    Few,
    Many,
    Other,
}

impl PluralCategory {
    /// Every category, in CLDR's order.
    pub const ALL: [Self; 6] = [
        Self::Zero,
        Self::One,
        Self::Two,
        Self::Few,
        Self::Many,
        Self::Other,
    ];

    /// The category's CLDR keyword, such as `few`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Zero => "zero",
            Self::One => "one",
            Self::Two => "two",
            Self::Few => "few",
            Self::Many => "many",
            Self::Other => "other",
        }
    }

    /// The category a CLDR keyword names.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.name() == name)
    }

    fn from_icu(c: IcuCategory) -> Self {
        match c {
            IcuCategory::Zero => Self::Zero,
            IcuCategory::One => Self::One,
            IcuCategory::Two => Self::Two,
            IcuCategory::Few => Self::Few,
            IcuCategory::Many => Self::Many,
            IcuCategory::Other => Self::Other,
        }
    }
}

/// The languages whose CLDR plural rule is `other` alone (CLDR's `plurals.xml`). ICU4X's
/// bundled data stores them as the root's rule, so this list tells them apart from tags CLDR
/// has no rules for, which get a warning.
const OTHER_ONLY: [&str; 34] = [
    "bm", "bo", "dz", "hnj", "id", "ig", "ii", "in", "ja", "jbo", "jv", "jw", "kde", "kea", "km",
    "ko", "lkt", "lo", "ms", "my", "nqo", "osa", "sah", "ses", "sg", "su", "th", "to", "tpi", "vi",
    "wo", "yo", "yue", "zh",
];

/// A number that a message shows or a plural selects by.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    Int(i64),
    Float(f64),
}

impl Number {
    /// The number as a float, for exact plural matches such as `=0`.
    pub fn as_f64(self) -> f64 {
        match self {
            // Exact matches compare as floats; an integer beyond 2^53 rounds, which no exact
            // match in a message names.
            Self::Int(i) => i as f64,
            Self::Float(f) => f,
        }
    }

    /// The decimal the number shows as, which a plural's category also comes from, so the
    /// form always agrees with the digits shown. `None` for a float that isn't finite.
    fn decimal(self) -> Option<Decimal> {
        match self {
            Self::Int(i) => Some(Decimal::from(i)),
            Self::Float(f) => Decimal::try_from_f64(f, FloatPrecision::RoundTrip).ok(),
        }
    }
}

/// The CLDR rules of one language: plural categories and number symbols.
pub struct LanguageRules {
    tag: String,
    plurals: Option<PluralRules>,
    decimal: Option<DecimalFormatter>,
    /// Whether the language writes the integers 0 to 999 in ASCII digits as Rust does, so
    /// formatting them skips the decimal formatter (ENG-LOC, Budget).
    ascii_small: bool,
}

impl std::fmt::Debug for LanguageRules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanguageRules")
            .field("tag", &self.tag)
            .finish_non_exhaustive()
    }
}

impl LanguageRules {
    /// The rules for a BCP 47 tag. A tag CLDR has no plural rules for uses the single
    /// category `other`, with one warning (ENG-LOC, Languages).
    pub fn new(tag: &str) -> Self {
        Self::load(tag, true)
    }

    /// The same, logging the warning only if `warn`.
    pub(crate) fn load(tag: &str, warn: bool) -> Self {
        let Ok(locale) = tag.parse::<Locale>() else {
            if warn {
                log::warn!(
                    "the language tag `{tag}` isn't valid BCP 47; its plurals use `other` only"
                );
            }
            return Self {
                tag: tag.to_owned(),
                plurals: None,
                decimal: DecimalFormatter::try_new(
                    Locale::UNKNOWN.into(),
                    DecimalFormatterOptions::default(),
                )
                .ok(),
                ascii_small: false,
            }
            .with_small_check();
        };
        if warn && !has_cldr_rules(&locale) {
            log::warn!(
                "CLDR has no plural rules for the language `{tag}`; its plurals use `other` only"
            );
        }
        let plurals = PluralRules::try_new_cardinal((&locale).into()).ok();
        let decimal =
            DecimalFormatter::try_new((&locale).into(), DecimalFormatterOptions::default()).ok();
        Self {
            tag: tag.to_owned(),
            plurals,
            decimal,
            ascii_small: false,
        }
        .with_small_check()
    }

    /// Checks whether the decimal formatter writes small integers as Rust does: each digit,
    /// and 999, the largest, as no language groups digits below 1,000.
    fn with_small_check(mut self) -> Self {
        let mut out = String::new();
        self.ascii_small = (0..10).chain([999]).all(|i| {
            out.clear();
            self.write_number_slow(Number::Int(i), &mut out) && out == i.to_string()
        });
        self
    }

    /// The language's BCP 47 tag.
    pub fn tag(&self) -> &str {
        &self.tag
    }

    /// The plural categories the language has, in CLDR's order.
    pub fn categories(&self) -> Vec<PluralCategory> {
        let mut out: Vec<PluralCategory> = match &self.plurals {
            Some(rules) => rules.categories().map(PluralCategory::from_icu).collect(),
            None => vec![PluralCategory::Other],
        };
        out.sort();
        out
    }

    /// The plural category of a number. A float that isn't finite is `other`.
    pub fn category(&self, n: Number) -> PluralCategory {
        match (&self.plurals, n.decimal()) {
            (Some(rules), Some(d)) => PluralCategory::from_icu(rules.category_for(&d)),
            _ => PluralCategory::Other,
        }
    }

    /// Writes a number with the language's decimal and grouping separators. Returns false,
    /// writing nothing, for a float that isn't finite.
    pub fn write_number(&self, n: Number, out: &mut String) -> bool {
        match n {
            Number::Int(i) if self.ascii_small && (0..1000).contains(&i) => {
                // Up to 3 digits, without the formatting machinery.
                let digits = [i / 100, i / 10 % 10, i % 10].map(|d| char::from(b'0' + d as u8));
                let skip = if i >= 100 {
                    0
                } else if i >= 10 {
                    1
                } else {
                    2
                };
                out.extend(&digits[skip..]);
                true
            }
            _ => self.write_number_slow(n, out),
        }
    }

    fn write_number_slow(&self, n: Number, out: &mut String) -> bool {
        let Some(d) = n.decimal() else {
            return false;
        };
        match &self.decimal {
            Some(f) => {
                let _ = write!(out, "{}", f.format(&d));
            }
            None => {
                let _ = write!(out, "{d}");
            }
        }
        true
    }
}

/// Whether CLDR has plural rules for a locale's language: ICU4X's data has them, or under
/// the root's rule, CLDR lists the language among those with `other` alone.
fn has_cldr_rules(locale: &Locale) -> bool {
    let data_locale = DataLocale::from(locale);
    let request = DataRequest {
        id: DataIdentifierBorrowed::for_locale(&data_locale),
        ..Default::default()
    };
    let response: Result<DataResponse<PluralsCardinalV1>, _> = Baked.load(request);
    match response {
        Ok(r) => match r.metadata.locale {
            Some(resolved) if resolved.is_unknown() => {
                OTHER_ONLY.contains(&locale.id.language.as_str())
            }
            _ => true,
        },
        Err(_) => false,
    }
}

/// The engine's content kind whose entries declare the languages a content root offers
/// (ENG-LOC, Languages).
pub const LANGUAGE_KIND: &str = "language";

/// The `language` kind: a BCP 47 tag, and the language's name in itself.
pub fn language_kind() -> crate::schema::ContentKind {
    use crate::schema::{ContentKind, Field, FieldType, Schema};
    ContentKind {
        name: LANGUAGE_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required("tag", FieldType::Text),
            Field::required("name", FieldType::Text),
        ]),
        cook_version: 1,
        check: None,
    }
}

#[cfg(test)]
mod tests;
