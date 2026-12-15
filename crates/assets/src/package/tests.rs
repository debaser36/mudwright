use std::sync::atomic::AtomicU32;

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-packages-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const TEXTURE: &str = "texture";
const SOUND: &str = "sound";

/// Bytes that compress only a little, from a seed.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn asset(name: &str, kind: &str, bytes: Vec<u8>) -> CookedAsset {
    CookedAsset {
        id: AssetId::of(name),
        name: name.to_owned(),
        kind: KindId::of(kind),
        parts: vec![bytes],
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: !name.contains('#'),
    }
}

// req: ENG-ASSET-006
#[test]
fn one_asset_is_read_without_the_others() {
    let dir = Dir::new();
    let path = dir.file("base.pak");
    let mut assets: Vec<CookedAsset> = (0..999)
        .map(|i| asset(&format!("small/a{i}"), TEXTURE, noise(i, 4096)))
        .collect();
    assets.push(asset("big/one", TEXTURE, noise(7, 1 << 20)));
    write_package(&path, &assets).unwrap();
    let package = Package::open(&path).unwrap();
    let toc = package.bytes_read();
    let entry = package.entry(AssetId::of("big/one")).unwrap().clone();
    let bytes = package.read_part(&entry, 0).unwrap();
    assert_eq!(bytes, noise(7, 1 << 20));
    assert_eq!(package.bytes_read(), toc + entry.parts[0].stored_size());
    // The table of contents itself is far smaller than the package.
    assert!(toc < std::fs::metadata(&path).unwrap().len() / 10);
}

// req: ENG-ASSET-007
#[test]
fn an_asset_two_areas_share_is_stored_once() {
    let dir = Dir::new();
    let shared = asset("textures/shared", TEXTURE, noise(1, 200_000));
    let area_a = [
        asset("area_a/rock", TEXTURE, noise(2, 1000)),
        shared.clone(),
    ];
    let area_b = [
        asset("area_b/tree", TEXTURE, noise(3, 1000)),
        shared.clone(),
    ];
    let both: Vec<CookedAsset> = area_a.iter().chain(&area_b).cloned().collect();
    let without: Vec<CookedAsset> = both
        .iter()
        .filter(|a| a.name != "textures/shared")
        .cloned()
        .collect();
    write_package(&dir.file("both.pak"), &both).unwrap();
    write_package(&dir.file("without.pak"), &without).unwrap();
    let p = Package::open(&dir.file("both.pak")).unwrap();
    assert_eq!(
        p.entries().filter(|e| e.name == "textures/shared").count(),
        1
    );
    let stored = p.entry(shared.id).unwrap().parts[0].stored_size();
    let size = |n: &str| std::fs::metadata(dir.file(n)).unwrap().len();
    // One copy of the texture, plus its table-of-contents entry.
    let growth = size("both.pak") - size("without.pak");
    assert!(
        growth >= stored && growth < stored + 200,
        "{growth} vs {stored}"
    );
}

// req: ENG-ASSET-008, ENG-ASSET-030
#[test]
fn later_packages_override_earlier_ones_and_hide_replaced_files_sub_assets() {
    let dir = Dir::new();
    let mut orc = asset("models/orc", "model", noise(10, 100));
    let idle = asset("models/orc#idle", "animation", noise(11, 5000));
    let walk = asset("models/orc#walk", "animation", noise(12, 5000));
    orc.sub_assets = vec![idle.id, walk.id];
    let base = vec![
        asset("textures/wood", TEXTURE, noise(1, 100)),
        asset("textures/stone", TEXTURE, noise(2, 100)),
        orc.clone(),
        idle.clone(),
        walk.clone(),
    ];
    write_package(&dir.file("base.pak"), &base).unwrap();

    // Loading one sub-asset reads only its own bytes.
    let package = Package::open(&dir.file("base.pak")).unwrap();
    let before = package.bytes_read();
    let e = package.entry(idle.id).unwrap().clone();
    assert_eq!(package.read_part(&e, 0).unwrap(), noise(11, 5000));
    assert_eq!(package.bytes_read() - before, e.parts[0].stored_size());

    // A mod that replaces one texture, and `models/orc` without `idle`.
    let mut orc2 = asset("models/orc", "model", noise(20, 100));
    let walk2 = asset("models/orc#walk", "animation", noise(21, 5000));
    orc2.sub_assets = vec![walk2.id];
    let modded = vec![
        asset("textures/wood", TEXTURE, noise(30, 100)),
        orc2,
        walk2,
        // A sound with a shipped texture's logical path.
        asset("textures/stone", SOUND, noise(31, 100)),
    ];
    write_package(&dir.file("mod.pak"), &modded).unwrap();

    let mut stack = PackageStack::new();
    assert!(
        stack
            .push(Package::open(&dir.file("base.pak")).unwrap())
            .is_empty()
    );
    let read = |stack: &PackageStack, name: &str| {
        let (e, p) = stack.find(AssetId::of(name))?;
        Some(p.read_part(&e.clone(), 0).unwrap())
    };
    assert_eq!(read(&stack, "textures/wood"), Some(noise(1, 100)));
    let reports = stack.push(Package::open(&dir.file("mod.pak")).unwrap());
    assert_eq!(read(&stack, "textures/wood"), Some(noise(30, 100)));
    assert_eq!(read(&stack, "models/orc#walk"), Some(noise(21, 5000)));
    // The replaced file's `idle` is hidden: it fails as an asset that doesn't exist.
    assert_eq!(read(&stack, "models/orc#idle"), None);
    // The sound is reported naming both, and the texture still loads.
    assert_eq!(reports.len(), 1);
    let text = reports[0].to_string();
    assert!(
        text.contains("mod.pak") && text.contains("base.pak") && text.contains("textures/stone"),
        "{text}"
    );
    assert_eq!(read(&stack, "textures/stone"), Some(noise(2, 100)));
}

// req: ENG-ASSET-023
#[test]
fn corrupt_stored_data_is_caught_before_decompression() {
    let dir = Dir::new();
    let path = dir.file("base.pak");
    write_package(&path, &[asset("textures/wood", TEXTURE, noise(1, 50_000))]).unwrap();
    let package = Package::open(&path).unwrap();
    let entry = package.entry(AssetId::of("textures/wood")).unwrap().clone();
    let block = entry.parts[0].blocks[0];
    drop(package);
    // Change one byte of the stored data.
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[block.offset as usize + block.stored as usize / 2] ^= 0x40;
    std::fs::write(&path, bytes).unwrap();
    let package = Package::open(&path).unwrap();
    let error = package.read_block(&entry, &block).unwrap_err();
    assert!(matches!(error, PackageError::Corrupt { .. }));
    assert!(
        error
            .to_string()
            .contains("checksum error in the asset `textures/wood`")
    );
}

#[test]
fn a_damaged_table_of_contents_or_another_version_is_reported() {
    let dir = Dir::new();
    let path = dir.file("base.pak");
    write_package(&path, &[asset("textures/wood", TEXTURE, noise(1, 500))]).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        Package::open(&path),
        Err(PackageError::Damaged { .. })
    ));
    bytes[last] ^= 1;
    bytes[4] = 99;
    std::fs::write(&path, &bytes).unwrap();
    let e = Package::open(&path).unwrap_err();
    assert!(e.to_string().contains("format version 99"), "{e}");
}

#[test]
fn large_parts_split_into_blocks_of_at_most_1_mib_and_writing_is_deterministic() {
    let dir = Dir::new();
    let assets = [asset("big/two", TEXTURE, noise(3, 2_500_000))];
    write_package(&dir.file("a.pak"), &assets).unwrap();
    write_package(&dir.file("b.pak"), &assets).unwrap();
    assert_eq!(
        std::fs::read(dir.file("a.pak")).unwrap(),
        std::fs::read(dir.file("b.pak")).unwrap()
    );
    let p = Package::open(&dir.file("a.pak")).unwrap();
    let e = p.entry(AssetId::of("big/two")).unwrap();
    assert_eq!(e.parts[0].blocks.len(), 3);
    assert!(
        e.parts[0]
            .blocks
            .iter()
            .all(|b| b.raw as usize <= BLOCK_SIZE)
    );
    assert_eq!(p.read_part(&e.clone(), 0).unwrap(), noise(3, 2_500_000));
}

// req: ENG-ASSET-050, ENG-LOOP-048
#[test]
fn required_packages_are_fatal_when_missing_or_damaged_and_optional_ones_are_skipped() {
    use mudwright_core::Classify;
    let dir = Dir::new();
    let shipped = |name: &str, required| ShippedPackage {
        name: name.to_owned(),
        required,
    };
    write_package(
        &dir.file("base.pak"),
        &[asset("textures/wood", TEXTURE, noise(1, 100))],
    )
    .unwrap();
    write_package(
        &dir.file("voice_de.pak"),
        &[asset("voice/hello", SOUND, noise(2, 100))],
    )
    .unwrap();
    let list = [shipped("base.pak", true), shipped("voice_de.pak", false)];
    let (stack, _) = open_shipped(&dir.0, &list).unwrap();
    assert!(stack.find(AssetId::of("voice/hello")).is_some());

    // A missing optional package is skipped.
    let list = [shipped("base.pak", true), shipped("voice_fr.pak", false)];
    assert!(open_shipped(&dir.0, &list).is_ok());
    // A damaged optional package is skipped too.
    let mut bytes = std::fs::read(dir.file("voice_de.pak")).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(dir.file("voice_de.pak"), &bytes).unwrap();
    let list = [shipped("base.pak", true), shipped("voice_de.pak", false)];
    let (stack, _) = open_shipped(&dir.0, &list).unwrap();
    assert!(stack.find(AssetId::of("voice/hello")).is_none());

    // A missing required package, and one with a damaged header, are fatal, naming it.
    for (name, damage) in [("gone.pak", false), ("base.pak", true)] {
        if damage {
            let mut bytes = std::fs::read(dir.file(name)).unwrap();
            bytes[0] = b'X';
            std::fs::write(dir.file(name), &bytes).unwrap();
        }
        let error = open_shipped(&dir.0, &[shipped(name, true)]).unwrap_err();
        assert!(error.is_fatal());
        assert!(error.to_string().contains(name), "{error}");
    }
}

#[test]
fn a_header_that_points_out_of_the_file_is_damaged() {
    let dir = Dir::new();
    let path = dir.file("base.pak");
    write_package(&path, &[asset("textures/wood", TEXTURE, noise(1, 500))]).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    // A table-of-contents length of about a terabyte.
    bytes[16..24].copy_from_slice(&(1u64 << 40).to_le_bytes());
    std::fs::write(&path, &bytes).unwrap();
    assert!(matches!(
        Package::open(&path),
        Err(PackageError::Damaged { .. })
    ));
}

// req: ENG-MOD-014
#[test]
fn two_mods_providing_one_path_conflict_naming_it_and_the_later_mod_wins() {
    let dir = Dir::new();
    let write = |name: &str, assets: &[CookedAsset]| {
        write_package(&dir.file(name), assets).unwrap();
        Package::open(&dir.file(name)).unwrap()
    };
    let game = write(
        "game.pak",
        &[
            asset("textures/wall", TEXTURE, noise(1, 100)),
            asset("textures/floor", TEXTURE, noise(2, 100)),
        ],
    );
    let a = write(
        "a.pak",
        &[
            asset("textures/wall", TEXTURE, noise(3, 100)),
            asset("textures/a_only", TEXTURE, noise(4, 100)),
        ],
    );
    let b = write(
        "b.pak",
        &[
            asset("textures/wall", TEXTURE, noise(5, 100)),
            // Replacing a game asset that no other mod provides isn't a conflict.
            asset("textures/floor", TEXTURE, noise(6, 100)),
        ],
    );
    let conflicts = asset_conflicts(&[("mod_a", &a), ("mod_b", &b)]);
    assert_eq!(
        conflicts,
        vec![AssetConflict {
            path: "textures/wall".to_owned(),
            earlier: "mod_a".to_owned(),
            later: "mod_b".to_owned(),
        }]
    );
    let text = conflicts[0].to_string();
    assert!(
        text.contains("textures/wall") && text.contains("mod_a") && text.contains("mod_b"),
        "{text}"
    );
    // The later mod's texture is used.
    let mut stack = PackageStack::new();
    for p in [game, a, b] {
        assert!(stack.push(p).is_empty());
    }
    let (e, p) = stack.find(AssetId::of("textures/wall")).unwrap();
    assert_eq!(p.read_part(&e.clone(), 0).unwrap(), noise(5, 100));
    // Three mods providing one path give two conflicts, each with the most recent earlier.
    let c = write("c.pak", &[asset("textures/wall", TEXTURE, noise(7, 100))]);
    let a = Package::open(&dir.file("a.pak")).unwrap();
    let b = Package::open(&dir.file("b.pak")).unwrap();
    let three = asset_conflicts(&[("mod_a", &a), ("mod_b", &b), ("mod_c", &c)]);
    let pairs: Vec<(&str, &str)> = three
        .iter()
        .map(|c| (c.earlier.as_str(), c.later.as_str()))
        .collect();
    assert_eq!(pairs, [("mod_a", "mod_b"), ("mod_b", "mod_c")]);
}

#[test]
fn a_sub_asset_moved_under_another_file_stays_when_its_old_file_is_replaced() {
    let dir = Dir::new();
    let mut f = asset("models/f", "model", noise(1, 10));
    let s = asset("models/f#s", "animation", noise(2, 10));
    f.sub_assets = vec![s.id];
    write_package(&dir.file("0.pak"), &[f.clone(), s.clone()]).unwrap();
    // A package holding `s` alone keeps it after a later package replaces `f` without it.
    write_package(
        &dir.file("1.pak"),
        &[asset("models/f#s", "animation", noise(3, 10))],
    )
    .unwrap();
    let mut f2 = asset("models/f", "model", noise(4, 10));
    f2.sub_assets = Vec::new();
    write_package(&dir.file("2.pak"), &[f2]).unwrap();
    let mut stack = PackageStack::new();
    for n in ["0.pak", "1.pak", "2.pak"] {
        stack.push(Package::open(&dir.file(n)).unwrap());
    }
    let (e, p) = stack.find(s.id).unwrap();
    assert_eq!(p.read_part(&e.clone(), 0).unwrap(), noise(3, 10));
}
