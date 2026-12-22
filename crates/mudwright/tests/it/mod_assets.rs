//! The cooker's three callers, over one source of every asset kind the engine defines: cook
//! mode, a development build's on-demand cooking, and a release build's mod cook
//! (ENG-ASSET, Cooking). The sources are the fuzz targets' seeds.

#[allow(dead_code)]
#[path = "../fuzz/harness.rs"]
mod harness;
#[allow(dead_code)]
#[path = "../fuzz/seeds.rs"]
mod seeds;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use harness::Input;
use mudwright::register_engine_asset_kinds;
use mudwright_assets::package::FORMAT_VERSION;
use mudwright_assets::{
    AssetId, AssetRef, Assets, Cooker, KindId, KindRegistry, Package, PackageStack, Priority, step2,
};
use mudwright_content::{
    LogicRegistry, MANIFEST, MOD_PACKAGES_DIR, MODS_DIR, ModCookSetup, ModSetup, cook_mod_list,
    find_mods,
};
use mudwright_core::WorkerPool;
use mudwright_terrain::testkit::rgba8;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One source of every engine kind, with the files they name.
fn sources() -> BTreeMap<String, Vec<u8>> {
    let first = |inputs: Vec<Input>| inputs.into_iter().next().unwrap().files;
    let image = rgba8(16, 16, |x, y| [x as u8 * 16, y as u8 * 16, 90, 255]);
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for set in [seeds::gltf(), seeds::png(), seeds::sound()] {
        files.extend(first(set));
    }
    files.extend(first(seeds::terrain()));
    files.extend(first(seeds::font()));
    files.insert("models/stone.png".to_owned(), image.clone());
    for layer in 0..2 {
        for map in ["color", "normal", "orm"] {
            files.insert(format!("t/l{layer}_{map}.png"), image.clone());
        }
    }
    files
}

fn write(root: &Path, files: &BTreeMap<String, Vec<u8>>) {
    for (name, bytes) in files {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

/// An asset as a package holds it: its kind, its dependencies and sub-assets, and each part's
/// stored blocks.
type Stored = (KindId, Vec<AssetId>, Vec<AssetId>, Vec<Vec<Vec<u8>>>);

/// Every asset of a package, by name.
fn stored(path: &Path) -> BTreeMap<String, Stored> {
    let bytes = std::fs::read(path).unwrap();
    let package = Package::open(path).unwrap();
    let blocks = |part: &mudwright_assets::Part| {
        let slice = |b: &mudwright_assets::Block| {
            let start = b.offset as usize;
            bytes[start..start + b.stored as usize].to_vec()
        };
        part.blocks.iter().map(slice).collect()
    };
    let asset = |e: &mudwright_assets::Entry| {
        let parts = e.parts.iter().map(blocks).collect();
        (e.kind, e.dependencies.clone(), e.sub_assets.clone(), parts)
    };
    let entries = package.entries();
    entries.map(|e| (e.name.clone(), asset(e))).collect()
}

// req: ENG-ASSET-009
#[test]
fn cook_mode_the_cook_cache_and_a_cooked_mod_hold_identical_bytes_for_every_engine_kind() {
    let dir = Dir(std::env::temp_dir().join(format!("mudwright-callers-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    let mut kinds = KindRegistry::new();
    register_engine_asset_kinds(&mut kinds);
    let files = sources();
    let game = dir.0.join("content");
    write(&game, &files);

    // Cook mode.
    let shipped = dir.0.join("game.mwpk");
    let report = Cooker::cook_mode(&kinds, &game, &shipped).unwrap();
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let shipped_assets = stored(&shipped);
    let cooked_kinds: Vec<&str> = [
        "texture",
        "mesh",
        "material",
        "sound",
        "collision",
        "terrain",
        "animation_clip",
        "font",
    ]
    .into_iter()
    .filter(|k| shipped_assets.values().any(|a| a.0 == KindId::of(k)))
    .collect();
    assert_eq!(cooked_kinds.len(), 8, "{cooked_kinds:?}");

    // A release build cooks the same files as a mod.
    let user_data = dir.0.join("user");
    let folder = user_data.join(MODS_DIR).join("same");
    write(&folder, &files);
    let manifest = "id = \"same\"\nname = \"Same\"\nversion = \"1\"\n";
    std::fs::write(folder.join(MANIFEST), manifest).unwrap();
    let mut list = find_mods(&ModSetup {
        user_data,
        new_active: true,
        ..ModSetup::default()
    })
    .list;
    let setup = ModCookSetup {
        shipped: &[],
        kinds: &mudwright_content::KindRegistry::with_engine_kinds(),
        logic: &LogicRegistry::new(),
        assets: &kinds,
        game_build: 1,
        cache: dir.0.join("cache"),
        cook_cache: dir.0.join("cache"),
        format_version: FORMAT_VERSION,
    };
    let cook = cook_mod_list(&mut list, &setup, &mut |_, _, _| {});
    let package = setup.cache.join(MOD_PACKAGES_DIR).join("same.mwpk");
    assert_eq!(
        cook.packages,
        std::slice::from_ref(&package),
        "{:?}",
        cook.log
    );
    assert!(
        std::fs::read(&package).unwrap() == std::fs::read(&shipped).unwrap(),
        "the mod's package differs from cook mode's"
    );

    // A development build cooks each on demand into its cook cache.
    #[cfg(debug_assertions)]
    {
        let cache = dir.0.join("dev");
        let kinds = Arc::new(kinds);
        let stack = Arc::new(PackageStack::new());
        let mut pool = WorkerPool::with_logical_cores(4);
        let mut assets = Assets::with_sources(kinds, stack, &game, &cache, 4);
        let names = shipped_assets.keys();
        let _handles: Vec<_> = names
            .map(|n| assets.request(&AssetRef::parse(n).unwrap(), Priority::Urgent))
            .collect();
        step2(&mut pool, &mut assets);
        while pool.pending() > 0 {
            pool.wait_for_results(1);
            step2(&mut pool, &mut assets);
        }
        let mut cached = BTreeMap::new();
        for file in std::fs::read_dir(cache.join("cook")).unwrap().flatten() {
            if file.path().extension().is_some_and(|e| e == "pak") {
                cached.extend(stored(&file.path()));
            }
        }
        let names = |m: &BTreeMap<String, Stored>| m.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&cached), names(&shipped_assets));
        for (name, asset) in &shipped_assets {
            assert!(cached[name] == *asset, "`{name}` differs in the cook cache");
        }
    }
}
