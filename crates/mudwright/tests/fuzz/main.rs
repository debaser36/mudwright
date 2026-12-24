//! Fuzz targets for what a mod hands the engine (ENG-MOD-024): the archive reader, the message
//! parser, and the cook function of every engine asset kind, each a test of its own, so
//! `cargo nextest list -p mudwright --test fuzz` lists them. Each test runs a short seeded pass
//! in every gate; `just fuzz` runs each for longer. A cook that succeeds also loads: its parts
//! go through their kind's load function. The targets for the TOML path, the dialogue syntax,
//! and conditions and effects (ENG-DATA-021) are in `parsers`.
//!
//! A binary of its own, so the counting allocator sees only these targets.

mod harness;
mod parsers;
mod seeds;

use std::path::Path;

use harness::{
    Input, Rng, fuzz, mutate_bytes, mutate_input, mutate_json, mutate_settings, mutate_toml,
};
use mudwright::engine_asset_kinds;
use mudwright_assets::archive::{Archive, MAX_FILE_SIZE};
use mudwright_assets::{Blocks, CookInput, KindRegistry};
use mudwright_content::mods::MANIFEST;
use mudwright_content::parse_message;
use mudwright_platform::CountingAllocator;

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// The asset kinds with a target here: every engine kind (checked below).
const KIND_TARGETS: [&str; 8] = [
    "texture",
    "mesh",
    "material",
    "sound",
    "collision",
    "terrain",
    "animation_clip",
    "font",
];

fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::new();
    mudwright::register_engine_asset_kinds(&mut kinds);
    kinds
}

/// Strings worth inserting into a glTF document or a terrain source.
const JSON_TOKENS: [&str; 10] = ["{", "}", "[", "]", ",", "\"", ":", "null", "1e999", "-1"];
const TOML_TOKENS: [&str; 10] = [
    "[[layer]]\n",
    "=",
    "\"",
    "[",
    "]",
    "\n",
    "-1",
    "1e999",
    "nan",
    "weight_images = [\"t/w0\", \"t/w0\"]\n",
];
const MESSAGE_TOKENS: [&str; 12] = [
    "{", "}", "'", "#", ",", " plural,", " select,", " other ", "offset:", "=0", "{n}", "{{",
];

/// Cooks `input` with `cook_kind`'s cook function and loads every cooked part whose kind is
/// `load_kind` (or every part, without one) through that kind's load function. Returns
/// whether the cook succeeded.
fn cook_and_load(
    kinds: &KindRegistry,
    cook_kind: &str,
    load_kind: Option<&str>,
    input: &Input,
) -> bool {
    let Some(kind) = kinds.by_name(cook_kind) else {
        panic!("no asset kind `{cook_kind}`");
    };
    let read = |path: &Path| {
        input
            .files
            .iter()
            .find(|(name, _)| Path::new(name) == path)
            .map(|(_, bytes)| bytes.clone())
    };
    let cook_input = CookInput {
        bytes: input.bytes(),
        file: Path::new(&input.files[0].0),
        settings: &input.settings,
    };
    let Ok(output) = (kind.cook)(&cook_input, &read) else {
        return false;
    };
    for asset in output.assets {
        let part_kind = asset.kind.as_deref().unwrap_or(cook_kind);
        if load_kind.is_some_and(|k| k != part_kind) {
            continue;
        }
        let Some(load) = kinds.by_name(part_kind).and_then(|k| k.load.clone()) else {
            continue;
        };
        for (i, part) in asset.parts.into_iter().enumerate() {
            // A load may fail, as an invalid animation's clip does by design; it must not
            // crash.
            let _ = load(i, Blocks::from(part));
        }
    }
    true
}

/// Seeds with the kind's import settings at their defaults.
fn with_defaults(kinds: &KindRegistry, kind: &str, mut seeds: Vec<Input>) -> Vec<Input> {
    let settings = kinds
        .by_name(kind)
        .map(|k| k.settings.clone())
        .unwrap_or_default();
    for seed in &mut seeds {
        seed.settings = settings.clone();
    }
    seeds
}

/// A glTF mutation: JSON-aware on a `.gltf` file's document half the time, within `within`
/// where given, and bytes otherwise.
fn mutate_gltf(rng: &mut Rng, seeds: &[Input], within: Option<&str>) -> Input {
    let mut input = rng.pick(seeds).clone();
    let json = input.files[0].0.ends_with(".gltf");
    let doc = serde_json::from_slice::<serde_json::Value>(input.bytes()).ok();
    match doc {
        Some(mut doc) if json && rng.one_in(2) => {
            mutate_json(rng, &mut doc, within);
            input.files[0].1 = doc.to_string().into_bytes();
            mutate_settings(rng, &mut input);
            input
        }
        _ => mutate_input(rng, seeds, &JSON_TOKENS),
    }
}

/// Fuzzes the cook of `kind` over `seeds` with byte mutations and `tokens`.
fn fuzz_cook(kind: &str, seeds: Vec<Input>, tokens: &[&str]) {
    let kinds = kinds();
    let seeds = with_defaults(&kinds, kind, seeds);
    fuzz(
        kind,
        &seeds,
        |rng, seeds| mutate_input(rng, seeds, tokens),
        |input| cook_and_load(&kinds, kind, None, input),
    );
}

/// Fuzzes a kind that cooks from glTF files: `cook_kind`'s cook, loading `load_kind`'s parts,
/// with JSON-aware mutations within `within` where given.
fn fuzz_gltf(target: &str, cook_kind: &str, load_kind: Option<&str>, within: Option<&str>) {
    let kinds = kinds();
    let seeds = with_defaults(&kinds, cook_kind, seeds::gltf());
    fuzz(
        target,
        &seeds,
        |rng, seeds| mutate_gltf(rng, seeds, within),
        |input| cook_and_load(&kinds, cook_kind, load_kind, input),
    );
}

// req: ENG-MOD-024
#[test]
fn targets_cover_every_engine_asset_kind() {
    let mut engine: Vec<String> = engine_asset_kinds().into_iter().map(|k| k.name).collect();
    let mut targets: Vec<String> = KIND_TARGETS.iter().map(|&k| k.to_owned()).collect();
    engine.sort();
    targets.sort();
    assert_eq!(
        targets, engine,
        "every engine asset kind has one fuzz target"
    );
}

// req: ENG-MOD-024
#[test]
fn fuzz_archive_reader() {
    let dir = std::env::temp_dir().join(format!("mudwright-fuzz-zip-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("m.zip");
    fuzz(
        "archive",
        &seeds::archive(),
        |rng, seeds| {
            mutate_input(
                rng,
                seeds,
                &["PK\x03\x04", "PK\x01\x02", "PK\x05\x06", "/", "../"],
            )
        },
        |input| {
            std::fs::write(&file, input.bytes()).unwrap();
            let Ok(archive) = Archive::open(&file) else {
                return false;
            };
            let names: Vec<String> = archive.files().map(str::to_owned).collect();
            let _ = archive.root(MANIFEST);
            for name in names {
                let _ = archive.size(&name);
                let _ = archive.read(&name, MAX_FILE_SIZE);
            }
            true
        },
    );
    let _ = std::fs::remove_dir_all(&dir);
}

// req: ENG-MOD-024
#[test]
fn fuzz_message_parser() {
    fuzz(
        "message",
        &seeds::message(),
        |rng, seeds| mutate_input(rng, seeds, &MESSAGE_TOKENS),
        |input| parse_message(&String::from_utf8_lossy(input.bytes())).is_ok(),
    );
}

// req: ENG-MOD-024
#[test]
fn fuzz_texture() {
    fuzz_cook(
        "texture",
        seeds::png(),
        &["IHDR", "IDAT", "IEND", "PLTE", "tRNS"],
    );
}

// req: ENG-MOD-024
#[test]
fn fuzz_mesh() {
    fuzz_gltf("mesh", "mesh", None, None);
}

// req: ENG-MOD-024
#[test]
fn fuzz_material() {
    // Materials cook as sub-assets of the glTF files that define them.
    fuzz_gltf("material", "mesh", Some("material"), Some("materials"));
}

// req: ENG-MOD-024
#[test]
fn fuzz_sound() {
    fuzz_cook(
        "sound",
        seeds::sound(),
        &["RIFF", "WAVE", "fmt ", "data", "OggS", "fLaC"],
    );
}

// req: ENG-MOD-024
#[test]
fn fuzz_collision() {
    fuzz_gltf("collision", "collision", None, None);
}

// req: ENG-MOD-024
#[test]
fn fuzz_terrain() {
    let kinds = kinds();
    let seeds = with_defaults(&kinds, "terrain", seeds::terrain());
    fuzz(
        "terrain",
        &seeds,
        |rng, seeds| {
            // The source's values half the time, and bytes of the source or its images
            // otherwise.
            let mut input = rng.pick(seeds).clone();
            match mutate_toml(rng, input.bytes()) {
                Some(source) if rng.one_in(2) => input.files[0].1 = source,
                _ => input = mutate_input(rng, seeds, &TOML_TOKENS),
            }
            input
        },
        |input| cook_and_load(&kinds, "terrain", None, input),
    );
}

// req: ENG-MOD-024
#[test]
fn fuzz_animation_clip() {
    fuzz_gltf("animation_clip", "animation_clip", None, Some("animations"));
}

// req: ENG-MOD-024
#[test]
fn fuzz_font() {
    let kinds = kinds();
    let seeds = seeds::font();
    fuzz(
        "font",
        &seeds,
        |rng, seeds| {
            // Small changes to a large file: one mutation round, so most fonts still parse.
            let mut input = seeds[0].clone();
            mutate_bytes(
                rng,
                &mut input.files[0].1,
                &[],
                &["glyf", "cmap", "head", "loca"],
            );
            input
        },
        |input| cook_and_load(&kinds, "font", None, input),
    );
}
