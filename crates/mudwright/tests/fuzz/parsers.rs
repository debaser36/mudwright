//! Fuzz targets for the parsers of data content (ENG-DATA-021): the TOML path, the dialogue
//! syntax, and conditions and effects, with the engine's content kinds. CI runs each for an
//! hour every night (`.github/workflows/fuzz.yml`).

use std::sync::Arc;

use mudwright_content::{KindRegistry, parse_condition, parse_effect, parse_source};
use mudwright_world::{NoBounds, register_world_kinds};

use crate::harness::{
    Input, Rng, fuzz, mutate_input, mutate_lines, mutate_toml, random_tokens, repeat_token,
};
use crate::seeds;

const CONTENT_TOKENS: [&str; 26] = [
    "[[place]]\n",
    "[[dialogue]]\n",
    "[[condition]]\n",
    "[a.b]\n",
    "id = ",
    "when = ",
    "patch = true\n",
    "\"a\"",
    "'''",
    "\"\"\"",
    "[",
    "]",
    "{ a = ",
    " }",
    ",",
    "=",
    ".",
    "\n",
    "\r\n",
    "#",
    "\\u00e4",
    "\u{feff}",
    "-9223372036854775808",
    "1e999",
    "nan",
    "1979-05-27T07:32:00Z",
];
const DIALOGUE_TOKENS: [&str; 27] = [
    "dialogue ",
    " replace",
    "var a = ",
    "topic t for smith\n",
    "node n\n",
    "when ",
    "menu \"",
    "order ",
    "with ",
    " as ",
    "repeatable\n",
    "shown\n",
    "choice \"",
    "if ",
    "else\n",
    "do ",
    "-> ",
    "speaker: ",
    ":",
    "\"",
    "\\",
    "#line:",
    "//",
    "\n",
    "\n  ",
    "\n\t",
    "é",
];
const CONDITION_TOKENS: [&str; 32] = [
    "a",
    "b.c",
    "x#y",
    "f(",
    ")",
    "(",
    ",",
    " and ",
    " or ",
    " not ",
    " any ",
    " all ",
    " count ",
    " in ",
    ":",
    "==",
    "!=",
    "<",
    ">=",
    "+",
    "-",
    "*",
    "1",
    "2.5",
    "\"p/q-1\"",
    "true",
    "9223372036854775808",
    "\"",
    "é",
    " ",
    "=",
    "+=",
];

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    kinds
}

/// A mutation of a text format: its bytes, its lines, a long run of one token, or a file of
/// nothing but tokens.
fn mutate_text(rng: &mut Rng, seeds: &[Input], tokens: &[&str]) -> Input {
    match rng.below(16) {
        0 => repeat_token(rng, seeds, tokens),
        1 | 2 => random_tokens(rng, seeds, tokens),
        3..=8 => mutate_lines(rng, seeds),
        _ => mutate_input(rng, seeds, tokens),
    }
}

/// Parses the input as the content file its name says; whether it has no errors.
fn parse(kinds: &KindRegistry, input: &Input) -> bool {
    let text = String::from_utf8_lossy(input.bytes());
    parse_source(&input.files[0].0, &text, kinds)
        .errors
        .is_empty()
}

// req: ENG-DATA-021
#[test]
fn fuzz_toml() {
    let kinds = kinds();
    fuzz(
        "toml",
        &seeds::content(),
        |rng, seeds| {
            let mut input = rng.pick(seeds).clone();
            match mutate_toml(rng, input.bytes()) {
                // The values of a valid file, so more changes reach the kinds' checks.
                Some(text) if rng.one_in(3) => input.files[0].1 = text,
                _ => input = mutate_text(rng, seeds, &CONTENT_TOKENS),
            }
            input
        },
        |input| parse(&kinds, input),
    );
}

// req: ENG-DATA-021
#[test]
fn fuzz_dialogue() {
    let kinds = kinds();
    fuzz(
        "dialogue",
        &seeds::dialogue(),
        |rng, seeds| {
            if !rng.one_in(64) {
                return mutate_text(rng, seeds, &DIALOGUE_TOKENS);
            }
            // Blocks nested up to 4,096 deep.
            let mut text = "dialogue deep\nnode n\n".to_owned();
            for level in 1..=1usize << rng.below(13) {
                text.push_str(&" ".repeat(level));
                text.push_str(rng.pick(&["if a\n", "choice \"b\" #line:aaaaaa\n"]));
            }
            Input::file("deep.dlg", text.into_bytes())
        },
        |input| parse(&kinds, input),
    );
}

// req: ENG-DATA-021
#[test]
fn fuzz_condition_and_effect() {
    fuzz(
        "condition",
        &seeds::condition(),
        |rng, seeds| mutate_text(rng, seeds, &CONDITION_TOKENS),
        |input| {
            let text = String::from_utf8_lossy(input.bytes());
            let condition = parse_condition(&text).is_ok();
            parse_effect(&text).is_ok() || condition
        },
    );
}
