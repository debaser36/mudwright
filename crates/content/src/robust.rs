//! Robustness against malformed input (ENG-DATA-021): seeded random and deeply nested
//! input through the TOML path and the condition and effect parser. Every run of the test
//! suite runs a short pass; `MUDWRIGHT_FUZZ_SECONDS` makes it run for that long.

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use crate::condition::{parse_condition, parse_effect};
    use crate::parse::parse_file;
    use crate::schema::{ContentKind, Field, FieldType, KindRegistry, Schema};

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            items[(self.next() % items.len() as u64) as usize]
        }
    }

    const CONDITION_PARTS: [&str; 30] = [
        "a",
        "b.c",
        "x#y",
        "f(",
        ")",
        "(",
        ",",
        "and",
        "or",
        "not",
        "any",
        "all",
        "count",
        "in",
        ":",
        "==",
        "<",
        ">=",
        "+",
        "-",
        "1",
        "2.5",
        "\"p/q-1\"",
        "true",
        "*",
        "9223372036854775808",
        "\"",
        "é",
        " ",
        "=",
    ];
    const TOML_PARTS: [&str; 22] = [
        "[[item]]\n",
        "id = ",
        "\"a\"",
        "'b'",
        "value = ",
        "1",
        "inf",
        "{ ",
        " }",
        "[",
        "]",
        ",",
        "\n",
        "\"\"\"",
        "\\u00e4",
        "x.y = ",
        "=",
        "#c\n",
        "nan",
        "steps = [{ id = \"s\" }]\n",
        "\u{feff}",
        "\r\n",
    ];

    fn kinds() -> KindRegistry {
        let mut kinds = KindRegistry::new();
        kinds.register(ContentKind {
            name: "item".to_owned(),
            schema: Schema::new(vec![
                Field::optional("value", FieldType::Int),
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

    // req: ENG-DATA-021
    #[test]
    fn malformed_input_never_panics() {
        let seconds = std::env::var("MUDWRIGHT_FUZZ_SECONDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let kinds = kinds();
        let mut rng = Rng(0x00c0_ffee);
        // Deep nesting: far past the limit, without a stack overflow.
        let deep = format!("{}a{}", "(".repeat(100_000), ")".repeat(100_000));
        assert!(parse_condition(&deep).is_err());
        assert!(parse_condition(&"not ".repeat(100_000)).is_err());
        assert!(parse_effect(&format!("f({}", "g(".repeat(100_000))).is_err());
        // Long operator chains: bounded by the token limit, so no tree is deep.
        assert!(parse_condition(&vec!["a"; 100_000].join(" and ")).is_err());
        assert!(parse_effect(&format!("x = {}", vec!["1"; 100_000].join(" + "))).is_err());
        assert!(parse_condition(&vec!["a"; 512].join(" or ")).is_ok());
        let deep_toml = format!(
            "[[item]]\nid = \"a\"\nv = {}1{}\n",
            "[".repeat(2_000),
            "]".repeat(2_000)
        );
        let _ = parse_file("deep.toml", &deep_toml, &kinds);
        let mut rounds = 0u64;
        loop {
            for _ in 0..2_000 {
                let len = (rng.next() % 40) as usize;
                let text: String = (0..len)
                    .map(|_| rng.pick(&CONDITION_PARTS))
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = parse_condition(&text);
                let _ = parse_effect(&text);
                let len = (rng.next() % 30) as usize;
                let toml: String = (0..len).map(|_| rng.pick(&TOML_PARTS)).collect();
                let _ = parse_file("fuzz.toml", &toml, &kinds);
                rounds += 1;
            }
            if Instant::now() >= deadline {
                break;
            }
        }
        assert!(rounds >= 2_000);
    }
}
