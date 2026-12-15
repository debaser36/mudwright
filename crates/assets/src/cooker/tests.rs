use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::archive::ZipEntry;
use crate::kinds::{AddsTo, CookOutput};

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-cooker-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A test kind of text files: `ref <reference>` lines are references, `sub <name>` lines
/// sub-assets, `note <name>` lines sub-assets of the `test_note` kind, `warn <text>` lines warnings, `bin <file>` lines other files read; the cooked bytes are the text with the
/// other files appended, cut to `max_size` bytes.
fn kinds() -> KindRegistry {
    let mut kinds = KindRegistry::new();
    kinds.register(kinds_texture());
    kinds.register(AssetKind {
        name: "test_note".to_owned(),
        extensions: Vec::new(),
        cook_version: 1,
        settings: BTreeMap::new(),
        cook: Box::new(|_, _| Err("notes cook only inside other files".to_owned())),
        load: None,
        placeholder: false,
        adds_to: None,
    });
    kinds
}

fn kinds_texture() -> AssetKind {
    let settings: BTreeMap<String, Setting> = [
        ("max_size".to_owned(), toml::Value::Integer(4096)),
        ("normal_map".to_owned(), toml::Value::Boolean(false)),
    ]
    .into_iter()
    .collect();
    AssetKind {
        name: "test_texture".to_owned(),
        extensions: vec!["tex".to_owned()],
        cook_version: 1,
        settings,
        cook: Box::new(|input, read| {
            let text = String::from_utf8_lossy(input.bytes).into_owned();
            let mut bytes = input.bytes.to_vec();
            let mut file = CookedPart {
                sub_asset: None,
                parts: Vec::new(),
                references: Vec::new(),
                kind: None,
            };
            let mut out = CookOutput::default();
            let mut subs = Vec::new();
            for line in text.lines() {
                if let Some(r) = line.strip_prefix("ref ") {
                    file.references
                        .push(AssetRef::parse(r).map_err(|e| e.to_string())?);
                } else if let Some(name) = line.strip_prefix("sub ") {
                    subs.push(CookedPart {
                        sub_asset: Some(name.to_owned()),
                        parts: vec![name.as_bytes().to_vec()],
                        references: Vec::new(),
                        kind: None,
                    });
                } else if let Some(name) = line.strip_prefix("note ") {
                    subs.push(CookedPart {
                        sub_asset: Some(name.to_owned()),
                        parts: vec![name.as_bytes().to_vec()],
                        references: Vec::new(),
                        kind: Some(name.split('.').nth(1).unwrap_or("test_note").to_owned()),
                    });
                } else if let Some(warning) = line.strip_prefix("warn ") {
                    out.warnings.push(warning.to_owned());
                } else if let Some(other) = line.strip_prefix("bin ") {
                    let p = PathBuf::from(other);
                    bytes.extend(read(&p).ok_or("missing .bin file")?);
                    out.other_files.push(p);
                }
            }
            let max = input.settings["max_size"].as_integer().unwrap_or(4096) as usize;
            bytes.truncate(max);
            if input.settings["normal_map"].as_bool() == Some(true) {
                bytes.extend_from_slice(b"[normal map]");
            }
            file.parts.push(bytes);
            out.assets.push(file);
            out.assets.extend(subs);
            Ok(out)
        }),
        load: None,
        placeholder: true,
        adds_to: None,
    }
}

fn base(report: &CookReport, path: &str) -> Vec<u8> {
    report.results[&LogicalPath::new(path).unwrap()].assets[0].parts[0].clone()
}

// req: ENG-ASSET-009
#[test]
fn every_caller_produces_identical_bytes() {
    let src = Dir::new();
    src.write("textures/wood.tex", "wood grain\nsub Detail\n");
    src.write("models/crate.tex", "crate\nref textures/wood\n");
    let kinds = kinds();
    // Cook mode: no cache.
    let cook_mode = Cooker::new(&kinds, &src.0).cook_all();
    assert!(cook_mode.errors.is_empty(), "{:?}", cook_mode.errors);
    // On-demand cooking: a cold cache, then results read back from it.
    let cache = Dir::new();
    Cooker::new(&kinds, &src.0).with_cache(&cache.0).cook_all();
    let cached = Cooker::new(&kinds, &src.0).with_cache(&cache.0).cook_all();
    assert_eq!(cached.cooked, 0);
    // Mod cooking: the same sources as a mod root with its own cache.
    let mod_cache = Dir::new();
    let modded = Cooker::new(&kinds, &src.0)
        .with_cache(&mod_cache.0)
        .cook_all();
    // The bytes each caller would ship are identical.
    let bytes = |report: &CookReport, name: &str| {
        let out = Dir::new();
        let assets: Vec<CookedAsset> = report
            .results
            .values()
            .flat_map(|r| r.assets.iter().cloned())
            .collect();
        write_package(&out.0.join(name), &assets).unwrap();
        std::fs::read(out.0.join(name)).unwrap()
    };
    let shipped = bytes(&cook_mode, "a.pak");
    assert_eq!(shipped, bytes(&cached, "b.pak"));
    assert_eq!(shipped, bytes(&modded, "c.pak"));
}

// req: ENG-ASSET-010, ENG-ASSET-011, ENG-ASSET-012
#[test]
fn the_cache_cooks_only_what_changed_and_can_be_deleted() {
    let src = Dir::new();
    for i in 0..5 {
        src.write(&format!("textures/t{i}.tex"), &format!("texture {i}"));
    }
    let cache = Dir::new();
    let kinds = kinds();
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    // An empty cache cooks every asset on demand.
    let first = cooker.cook_all();
    assert_eq!((first.cooked, first.errors.len()), (5, 0));
    // A second run with no change cooks nothing; changing one file cooks one.
    assert_eq!(cooker.cook_all().cooked, 0);
    src.write("textures/t2.tex", "texture 2, changed");
    let third = cooker.cook_all();
    assert_eq!(third.cooked, 1);
    // Deleting the cache changes nothing but the work done.
    std::fs::remove_dir_all(&cache.0).unwrap();
    let fourth = cooker.cook_all();
    assert_eq!(fourth.cooked, 5);
    assert_eq!(fourth.results, third.results);
}

// req: ENG-ASSET-033, ENG-ASSET-034
#[test]
fn import_rules_resolve_from_the_root_down() {
    let src = Dir::new();
    let text = "x".repeat(3000);
    src.write("plain/t.tex", &text);
    src.write("a/b/c/t.tex", &text);
    let kinds = kinds();
    // No rules: the kind's defaults.
    let r = Cooker::new(&kinds, &src.0).cook_all();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    assert_eq!(base(&r, "plain/t").len(), 3000);
    // A root rule caps textures two directories down.
    src.write(
        "import-rules.toml",
        "[[rule]]\nfiles = \"*.tex\"\nmax_size = 1024\n",
    );
    let r = Cooker::new(&kinds, &src.0).cook_all();
    assert_eq!(base(&r, "a/b/c/t").len(), 1024);
    // A closer rule overrides it.
    src.write(
        "a/b/c/import-rules.toml",
        "[[rule]]\nfiles = \"t.*\"\nmax_size = 512\n",
    );
    let r = Cooker::new(&kinds, &src.0).cook_all();
    assert_eq!(base(&r, "a/b/c/t").len(), 512);
    // A later rule in the same file overrides the earlier one, in what it names only.
    src.write(
        "a/b/c/import-rules.toml",
        "[[rule]]\nfiles = \"t.*\"\nmax_size = 512\n\n[[rule]]\nfiles = \"*.tex\"\nmax_size = 256\n",
    );
    let r = Cooker::new(&kinds, &src.0).cook_all();
    assert_eq!(base(&r, "a/b/c/t").len(), 256);
    assert_eq!(base(&r, "plain/t").len(), 1024);
}

// req: ENG-ASSET-035
#[test]
fn an_unknown_setting_is_invalid_naming_the_file_and_line() {
    let src = Dir::new();
    src.write("t.tex", "texture");
    src.write(
        "textures/import-rules.toml",
        "[[rule]]\nfiles = \"*.tex\"\nmax_size = 64\nnormal_mpa = true\n",
    );
    let r = Cooker::new(&kinds(), &src.0).cook_all();
    assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
    assert!(
        r.errors[0].starts_with("textures/import-rules.toml:4:")
            && r.errors[0].contains("normal_mpa"),
        "{}",
        r.errors[0]
    );
}

// req: ENG-ASSET-036
#[test]
fn changing_a_rule_recooks_only_the_files_whose_settings_change() {
    let src = Dir::new();
    for i in 0..97 {
        src.write(&format!("pack/t{i:03}.tex"), &"y".repeat(2000));
    }
    for name in ["hero_a", "hero_b", "hero_c"] {
        src.write(&format!("pack/{name}.tex"), &"y".repeat(2000));
    }
    let rule = |max: u32| format!("[[rule]]\nfiles = \"hero_?.tex\"\nmax_size = {max}\n");
    src.write("pack/import-rules.toml", &rule(1500));
    let cache = Dir::new();
    let kinds = kinds();
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    assert_eq!(cooker.cook_all().cooked, 100);
    // The rule matches 3 of the 100 textures; changing it re-cooks those 3.
    src.write("pack/import-rules.toml", &rule(1400));
    let r = cooker.cook_all();
    assert_eq!(r.cooked, 3);
    assert_eq!(base(&r, "pack/hero_b").len(), 1400);
    // A rule that matches no file is only a warning.
    src.write(
        "pack/import-rules.toml",
        &(rule(1400) + "\n[[rule]]\nfiles = \"villain_*.tex\"\nmax_size = 64\n"),
    );
    let r = cooker.cook_all();
    assert_eq!(
        (r.cooked, r.errors.len(), r.warnings.len()),
        (0, 0, 1),
        "{:?}",
        r.warnings
    );
}

// req: ENG-ASSET-040
#[test]
fn any_changed_input_cooks_again() {
    let src = Dir::new();
    src.write("models/orc.tex", "orc\nbin models/orc.bin\n");
    src.write("models/orc.bin", "vertices v1");
    let cache = Dir::new();
    let kinds = kinds();
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    assert_eq!(cooker.cook_all().cooked, 1);
    assert_eq!(cooker.cook_all().cooked, 0);
    // Another file the cook read.
    src.write("models/orc.bin", "vertices v2");
    let r = cooker.cook_all();
    assert_eq!(r.cooked, 1);
    assert!(base(&r, "models/orc").ends_with(b"vertices v2"));
    // Its resolved settings.
    src.write(
        "import-rules.toml",
        "[[rule]]\nfiles = \"*.tex\"\nnormal_map = true\n",
    );
    assert_eq!(cooker.cook_all().cooked, 1);
    // The kind's cook version.
    let mut bumped = KindRegistry::new();
    bumped.register(AssetKind {
        cook_version: 2,
        ..kinds_texture()
    });
    let newer = Cooker::new(&bumped, &src.0).with_cache(&cache.0);
    assert_eq!(newer.cook_all().cooked, 1);
    // The format version, through a test hook.
    let other = Cooker::new(&kinds, &src.0)
        .with_cache(&cache.0)
        .with_format_version(FORMAT_VERSION + 1);
    assert_eq!(other.cook_all().cooked, 1);
}

// req: ENG-ASSET-041
#[test]
fn reference_checks_run_on_cached_results() {
    let src = Dir::new();
    src.write("textures/wood.tex", "wood");
    src.write("models/crate.tex", "crate\nref textures/wood\n");
    let cache = Dir::new();
    let kinds = kinds();
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    assert!(cooker.cook_all().errors.is_empty());
    // Deleting the referenced asset; the referring one is unchanged and cached.
    std::fs::remove_file(src.0.join("textures/wood.tex")).unwrap();
    let r = cooker.cook_all();
    assert_eq!(r.cooked, 0);
    assert_eq!(r.errors.len(), 1, "{:?}", r.errors);
    assert!(r.errors[0].contains("models/crate.tex") && r.errors[0].contains("textures/wood"));
}

// req: ENG-ASSET-042
#[test]
fn a_dependency_cycle_is_invalid_naming_both() {
    let src = Dir::new();
    src.write("a/one.tex", "one\nref a/two\n");
    src.write("a/two.tex", "two\nref a/one\n");
    let r = Cooker::new(&kinds(), &src.0).cook_all();
    let cycles: Vec<&String> = r.errors.iter().filter(|e| e.contains("cycle")).collect();
    assert_eq!(cycles.len(), 1, "{:?}", r.errors);
    assert!(cycles[0].contains("a/one") && cycles[0].contains("a/two"));
}

// req: ENG-ASSET-054
#[test]
fn sub_asset_names_are_normalized() {
    let src = Dir::new();
    src.write("models/orc.tex", "orc\nsub Armature|Idle\n");
    src.write("npcs/guard.tex", "guard\nref models/orc#armature_idle\n");
    let r = Cooker::new(&kinds(), &src.0).cook_all();
    assert!(r.errors.is_empty(), "{:?}", r.errors);
    let orc = &r.results[&LogicalPath::new("models/orc").unwrap()];
    assert!(
        orc.assets
            .iter()
            .any(|a| a.name == "models/orc#armature_idle"
                && a.id == AssetId::of("models/orc#armature_idle"))
    );
}

// req: ENG-ASSET-055
#[test]
fn import_rules_apply_only_within_their_content_root() {
    let shipped = Dir::new();
    let modded = Dir::new();
    shipped.write("textures/wood.tex", &"w".repeat(2000));
    shipped.write(
        "import-rules.toml",
        "[[rule]]\nfiles = \"*.tex\"\nmax_size = 100\n",
    );
    modded.write("textures/wood.tex", &"m".repeat(2000));
    modded.write("textures/stone.tex", &"s".repeat(2000));
    modded.write(
        "textures/import-rules.toml",
        "[[rule]]\nfiles = \"*.tex\"\nmax_size = 50\n",
    );
    let kinds = kinds();
    let base_report = Cooker::new(&kinds, &shipped.0).cook_all();
    let mod_report = Cooker::new(&kinds, &modded.0).cook_all();
    // The shipped rule caps only shipped files, the mod's rule only the mod's.
    assert_eq!(base(&base_report, "textures/wood").len(), 100);
    assert_eq!(base(&mod_report, "textures/wood").len(), 50);
    assert_eq!(base(&mod_report, "textures/stone").len(), 50);
}

// req: ENG-ASSET-057
#[test]
fn cook_mode_never_reads_the_cache() {
    let src = Dir::new();
    for i in 0..5 {
        src.write(&format!("textures/t{i}.tex"), &format!("texture {i}"));
    }
    let kinds = kinds();
    let out = Dir::new();
    Cooker::cook_mode(&kinds, &src.0, &out.0.join("clean.pak")).unwrap();
    // A cook cache filled with altered results for every asset.
    let cache = Dir::new();
    Cooker::new(&kinds, &src.0).with_cache(&cache.0).cook_all();
    for entry in std::fs::read_dir(cache.0.join("cook")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "pak") {
            // Each cached result altered under its own asset's name.
            let name = Package::open(&path)
                .unwrap()
                .entries()
                .next()
                .unwrap()
                .name
                .clone();
            let altered = CookedAsset {
                id: AssetId::of(&name),
                name: name.clone(),
                kind: crate::package::KindId::of("test_texture"),
                parts: vec![b"altered".to_vec()],
                dependencies: Vec::new(),
                sub_assets: Vec::new(),
                file_level: true,
            };
            write_package(&path, &[altered]).unwrap();
        }
    }
    assert_eq!(
        Cooker::new(&kinds, &src.0)
            .with_cache(&cache.0)
            .cook_all()
            .cooked,
        0,
        "the altered cache is used by the cached cooker"
    );
    Cooker::cook_mode(&kinds, &src.0, &out.0.join("again.pak")).unwrap();
    assert_eq!(
        std::fs::read(out.0.join("clean.pak")).unwrap(),
        std::fs::read(out.0.join("again.pak")).unwrap()
    );
}

// req: ENG-ASSET-058
#[test]
fn rules_that_set_different_settings_both_apply() {
    let src = Dir::new();
    src.write("textures/brick_n.tex", &"b".repeat(2000));
    src.write(
        "import-rules.toml",
        "[[rule]]\nfiles = \"*.tex\"\nmax_size = 512\n",
    );
    src.write(
        "textures/import-rules.toml",
        "[[rule]]\nfiles = \"*_n.tex\"\nnormal_map = true\n",
    );
    let r = Cooker::new(&kinds(), &src.0).cook_all();
    let bytes = base(&r, "textures/brick_n");
    assert_eq!(bytes.len(), 512 + b"[normal map]".len());
    assert!(bytes.ends_with(b"[normal map]"));
}

#[test]
fn cook_warnings_name_the_file_and_survive_the_cache() {
    let src = Dir::new();
    src.write(
        "models/odd.tex",
        "odd\nwarn node `Box` has a scale that isn't uniform\n",
    );
    let cache = Dir::new();
    let kinds = kinds();
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    let expected = vec!["models/odd.tex: node `Box` has a scale that isn't uniform".to_owned()];
    let first = cooker.cook_all();
    assert_eq!(first.warnings, expected);
    let cached = cooker.cook_all();
    assert_eq!(cached.cooked, 0);
    assert_eq!(cached.warnings, expected);
}

// A glTF file's materials are sub-assets of the material kind (ENG-REN, Asset kinds).
#[test]
fn a_sub_asset_can_have_another_kind() {
    let src = Dir::new();
    src.write("models/crate.tex", "crate\nsub Lid\nnote Label\n");
    src.write("models/bad.tex", "bad\nnote label.no_such_kind\n");
    let kinds = kinds();
    let report = Cooker::new(&kinds, &src.0).cook_all();
    let crate_ = &report.results[&LogicalPath::new("models/crate").unwrap()];
    let kind_of = |name: &str| {
        crate_
            .assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.kind)
            .unwrap()
    };
    let texture = kinds.by_name("test_texture").unwrap().id();
    assert_eq!(kind_of("models/crate"), texture);
    assert_eq!(kind_of("models/crate#lid"), texture);
    assert_eq!(
        kind_of("models/crate#label"),
        kinds.by_name("test_note").unwrap().id()
    );
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.contains("models/bad.tex") && e.contains("no_such_kind")),
        "{:?}",
        report.errors
    );
}

/// A kind that adds an `outline` sub-asset to `tex` files: their text in upper case, with
/// its own setting.
fn outline_kind(version: u32) -> AssetKind {
    AssetKind {
        name: "test_outline".to_owned(),
        extensions: Vec::new(),
        cook_version: version,
        settings: [("outline_width".to_owned(), toml::Value::Integer(2))]
            .into_iter()
            .collect(),
        cook: Box::new(|input, _| {
            let width = input.settings["outline_width"].as_integer().unwrap_or(0);
            let text = String::from_utf8_lossy(input.bytes).to_uppercase();
            Ok(CookOutput {
                assets: vec![CookedPart {
                    sub_asset: None,
                    parts: vec![format!("{text} {width}").into_bytes()],
                    references: Vec::new(),
                    kind: None,
                }],
                other_files: Vec::new(),
                warnings: vec!["outlined".to_owned()],
            })
        }),
        load: None,
        placeholder: false,
        adds_to: Some(AddsTo {
            extensions: vec!["tex".to_owned()],
            sub_asset: Some("outline".to_owned()),
        }),
    }
}

#[test]
fn a_kind_adds_its_sub_asset_to_another_kinds_files_and_joins_their_cache_key() {
    let src = Dir::new();
    src.write("models/crate.tex", "crate\nsub Lid\n");
    src.write("models/clash.tex", "clash\nsub Outline\n");
    let cache = Dir::new();
    let mut kinds = kinds();
    kinds.register(outline_kind(1));
    let outline = kinds.by_name("test_outline").unwrap().id();
    // Before any cook, the sub-asset's name tells its kind, and with it the placeholder.
    assert_eq!(
        kinds.of_asset("tex", Some("outline")).unwrap().id(),
        outline
    );
    assert_eq!(
        kinds.of_asset("tex", Some("lid")).unwrap().name,
        "test_texture"
    );
    assert_eq!(kinds.of_asset("tex", None).unwrap().name, "test_texture");

    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    let report = cooker.cook_all();
    let crate_ = &report.results[&LogicalPath::new("models/crate").unwrap()];
    let added = crate_
        .assets
        .iter()
        .find(|a| a.name == "models/crate#outline")
        .unwrap();
    assert_eq!(added.kind, outline);
    assert_eq!(added.parts, vec![b"CRATE\nSUB LID\n 2".to_vec()]);
    assert!(crate_.assets[0].sub_assets.contains(&added.id));
    assert!(crate_.warnings.iter().any(|w| w.ends_with("outlined")));
    // A sub-asset of the file's own with the same name is a clash.
    assert!(
        report
            .errors
            .iter()
            .any(|e| e.contains("models/clash.tex") && e.contains("outline")),
        "{:?}",
        report.errors
    );
    // The adding kind's cook version is part of the cache key.
    assert_eq!(cooker.cook_all().cooked, 0);
    let mut bumped = KindRegistry::new();
    bumped.register(kinds_texture());
    bumped.register(outline_kind(2));
    let rerun = Cooker::new(&bumped, &src.0).with_cache(&cache.0).cook_all();
    assert_eq!(rerun.cooked, 1);
}

/// A kind that adds a sub-asset to `tex` files for each `frame <name>` line, holding the
/// name in upper case; a `frame` line without a name gives a part without one.
fn frames_kind() -> AssetKind {
    AssetKind {
        name: "test_frames".to_owned(),
        extensions: Vec::new(),
        cook_version: 1,
        settings: BTreeMap::new(),
        cook: Box::new(|input, _| {
            let text = String::from_utf8_lossy(input.bytes);
            let assets = text
                .lines()
                .filter_map(|l| l.strip_prefix("frame"))
                .map(|name| CookedPart {
                    sub_asset: (!name.trim().is_empty()).then(|| name.trim().to_owned()),
                    parts: vec![name.trim().to_uppercase().into_bytes()],
                    references: Vec::new(),
                    kind: None,
                })
                .collect();
            Ok(CookOutput {
                assets,
                ..CookOutput::default()
            })
        }),
        load: None,
        placeholder: true,
        adds_to: Some(AddsTo {
            extensions: vec!["tex".to_owned()],
            sub_asset: None,
        }),
    }
}

#[test]
fn a_kind_that_names_its_sub_assets_adds_each_of_them_to_another_kinds_files() {
    let src = Dir::new();
    src.write("models/orc.tex", "orc\nframe Idle\nframe Armature|Walk\n");
    src.write("models/plain.tex", "plain\n");
    src.write("models/clash.tex", "clash\nsub idle\nframe Idle\n");
    src.write("models/unnamed.tex", "unnamed\nframe\n");
    let mut kinds = kinds();
    kinds.register(frames_kind());
    // Before the cook, a named sub-asset's kind isn't known: the file's kind stands for it.
    assert_eq!(
        kinds.of_asset("tex", Some("idle")).unwrap().name,
        "test_texture"
    );
    let report = Cooker::new(&kinds, &src.0).cook_all();
    let frames = kinds.by_name("test_frames").unwrap().id();
    let orc = &report.results[&LogicalPath::new("models/orc").unwrap()];
    for (name, bytes) in [
        ("models/orc#idle", "IDLE"),
        ("models/orc#armature_walk", "ARMATURE|WALK"),
    ] {
        let a = orc.assets.iter().find(|a| a.name == name).unwrap();
        assert_eq!(a.kind, frames, "{name}");
        assert_eq!(a.parts, vec![bytes.as_bytes().to_vec()]);
        assert!(orc.assets[0].sub_assets.contains(&a.id), "{name}");
    }
    // A file it names none in cooks as before.
    let plain = &report.results[&LogicalPath::new("models/plain").unwrap()];
    assert_eq!(plain.assets.len(), 1);
    // A name the file's own kind uses too is a clash, and a part without a name fails.
    for (file, says) in [
        ("models/clash.tex", "idle"),
        ("models/unnamed.tex", "without a sub-asset name"),
    ] {
        assert!(
            report
                .errors
                .iter()
                .any(|e| e.contains(file) && e.contains(says)),
            "{file}: {:?}",
            report.errors
        );
    }
}

/// A small mod: rules, a file another one reads, a sub-asset, a reference, and a file of no
/// asset kind.
const MOD_FILES: [(&str, &str); 6] = [
    (
        "mod.toml",
        "id = \"stone\"\nname = \"Stone\"\nversion = \"1\"\n",
    ),
    (
        "import-rules.toml",
        "[[rule]]\nfiles = \"*.tex\"\nmax_size = 64\n",
    ),
    (
        "textures/wood.tex",
        "wood grain\nsub Detail\nbin data/wood.bin\n",
    ),
    ("data/wood.bin", "wood bytes"),
    ("models/crate.tex", "crate\nref textures/wood\n"),
    ("notes/readme.txt", "not cooked"),
];

// req: ENG-MOD-001
#[test]
fn a_mod_as_a_folder_and_as_an_archive_cooks_to_identical_packages() {
    let kinds = kinds();
    let folder = Dir::new();
    for (name, text) in MOD_FILES {
        folder.write(name, text);
    }
    let out = Dir::new();
    let from_folder = Cooker::new(&kinds, &folder.0)
        .cook_into(&out.0.join("folder.pak"))
        .unwrap();
    assert!(from_folder.errors.is_empty(), "{:?}", from_folder.errors);
    assert_eq!(from_folder.results.len(), 2);
    let expected = std::fs::read(out.0.join("folder.pak")).unwrap();
    // As archives: the files at the root, and inside one top-level directory beside the
    // `__MACOSX` directory a Mac adds; each with and without a cook cache.
    let zips = Dir::new();
    for (zip, prefix) in [("flat.zip", ""), ("nested.zip", "stone/")] {
        let mut entries: Vec<ZipEntry> = MOD_FILES
            .iter()
            .map(|(name, text)| ZipEntry::deflated(&format!("{prefix}{name}"), text.as_bytes()))
            .collect();
        entries.push(ZipEntry::stored("__MACOSX/textures/._wood.tex", b"junk"));
        std::fs::write(zips.0.join(zip), crate::archive::write_zip(&entries)).unwrap();
        let archive = std::sync::Arc::new(crate::Archive::open(&zips.0.join(zip)).unwrap());
        let root = archive.root("mod.toml").unwrap();
        assert_eq!(root, prefix);
        let cache = Dir::new();
        for cached in [false, true] {
            let mut cooker = Cooker::of(&kinds, SourceRoot::archive(archive.clone(), &root));
            if cached {
                cooker = cooker.with_cache(&cache.0);
            }
            let package = out.0.join(format!("{zip}-{cached}.pak"));
            let report = cooker.cook_into(&package).unwrap();
            assert!(report.errors.is_empty(), "{zip}: {:?}", report.errors);
            assert_eq!(std::fs::read(&package).unwrap(), expected, "{zip}");
        }
    }
}

// req: ENG-MOD-018
#[test]
fn reordering_mods_cooks_no_asset_and_a_changed_texture_cooks_alone() {
    let kinds = kinds();
    let (a, b) = (Dir::new(), Dir::new());
    for (dir, name) in [(&a, "a"), (&b, "b")] {
        // Both replace one game texture, with their own bytes.
        dir.write("textures/wall.tex", &format!("wall from {name}"));
        for i in 0..3 {
            dir.write(&format!("textures/{name}{i}.tex"), &format!("{name} {i}"));
        }
    }
    let cache = Dir::new();
    let out = Dir::new();
    let cook = |order: &[(&Dir, &str)]| -> Vec<usize> {
        order
            .iter()
            .map(|(dir, id)| {
                Cooker::new(&kinds, &dir.0)
                    .with_cache(&cache.0)
                    .with_namespace(id)
                    .cook_into(&out.0.join(format!("{id}.pak")))
                    .unwrap()
                    .cooked
            })
            .collect()
    };
    assert_eq!(cook(&[(&a, "a"), (&b, "b")]), [4, 4]);
    // Swapping the order cooks nothing, though both provide `textures/wall`.
    assert_eq!(cook(&[(&b, "b"), (&a, "a")]), [0, 0]);
    // Changing one texture of A cooks only that texture.
    a.write("textures/a1.tex", "a 1, changed");
    assert_eq!(cook(&[(&a, "a"), (&b, "b")]), [1, 0]);
}

#[test]
fn identical_files_at_two_paths_keep_their_own_names_through_the_cache() {
    let kinds = kinds();
    let src = Dir::new();
    src.write("textures/one.tex", "same bytes");
    src.write("textures/two.tex", "same bytes");
    let cache = Dir::new();
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    let fresh = cooker.cook_all();
    let cached = cooker.cook_all();
    assert_eq!(cached.cooked, 0);
    assert_eq!(cached.results, fresh.results);
    for name in ["textures/one", "textures/two"] {
        let r = &cached.results[&LogicalPath::new(name).unwrap()];
        assert_eq!(r.assets[0].name, name);
    }
}

#[test]
fn a_file_changed_back_takes_its_earlier_result_from_the_cache() {
    let kinds = kinds();
    let src = Dir::new();
    let cache = Dir::new();
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    let mut progress = Vec::new();
    for (text, cooked) in [("one", 1), ("two", 1), ("one", 0), ("three", 1), ("two", 0)] {
        src.write("textures/wall.tex", text);
        let report =
            cooker.cook_all_with(&mut |done, total| progress.push((done, total)), &|| false);
        assert_eq!(report.cooked, cooked, "{text}");
        let r = &report.results[&LogicalPath::new("textures/wall").unwrap()];
        assert_eq!(r.assets[0].parts, [text.as_bytes()]);
    }
    assert_eq!(progress[..2], [(0, 1), (1, 1)]);
}

// req: ENG-MOD-021, ENG-LOOP-052
#[test]
fn a_stopped_cook_writes_no_package_and_the_next_cook_continues_from_the_cache() {
    let kinds = kinds();
    let src = Dir::new();
    let cache = Dir::new();
    let out = Dir::new();
    for i in 0..10 {
        src.write(&format!("textures/t{i}.tex"), &format!("texture {i}"));
    }
    let package = out.0.join("mod.pak");
    let cooker = Cooker::new(&kinds, &src.0).with_cache(&cache.0);
    let done = std::cell::Cell::new(0);
    let stopped = cooker
        .cook_into_with(&package, &mut |d, _| done.set(d), &|| done.get() == 4)
        .unwrap();
    assert!(stopped.stopped);
    assert_eq!(stopped.cooked, 4);
    assert!(!package.exists(), "a stopped cook writes no package");
    let rest = cooker.cook_into(&package).unwrap();
    assert!(!rest.stopped);
    assert_eq!(rest.cooked, 6, "only the files not cooked before");
    assert!(package.is_file());
}
