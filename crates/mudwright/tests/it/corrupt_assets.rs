//! Corrupt stored data of every engine asset kind is caught before its load function runs
//! (ENG-ASSET, Failure handling).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use mudwright::engine_asset_kinds;
use mudwright_assets::{
    AssetId, AssetRef, AssetState, Assets, CookedAsset, KindRegistry, Package, PackageStack,
    Priority, step2, write_package,
};
use mudwright_core::WorkerPool;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Bytes that don't compress away, so the stored block is as large as the part.
fn noise(len: usize) -> Vec<u8> {
    let mut x: u32 = 0x9e37_79b9;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

// req: ENG-ASSET-023
#[test]
fn a_changed_byte_of_every_kind_fails_its_checksum_naming_the_asset_and_isnt_loaded() {
    let dir = Dir(std::env::temp_dir().join(format!("mudwright-corrupt-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).unwrap();
    // Every engine kind, its load function counting its calls.
    let loads = Arc::new(AtomicUsize::new(0));
    let mut kinds = KindRegistry::new();
    let mut names = Vec::new();
    for mut kind in engine_asset_kinds() {
        let inner = kind
            .load
            .take()
            .expect("every engine kind has a load function");
        let loads = loads.clone();
        kind.load = Some(Arc::new(move |part, bytes| {
            loads.fetch_add(1, Ordering::Relaxed);
            inner(part, bytes)
        }));
        names.push((
            format!("corrupt/{}", kind.name),
            kind.id(),
            kind.placeholder,
        ));
        kinds.register(kind);
    }
    assert_eq!(
        names.len(),
        8,
        "texture, mesh, material, sound, collision, terrain, clip, font"
    );
    let assets: Vec<CookedAsset> = names
        .iter()
        .map(|(name, kind, _)| CookedAsset {
            id: AssetId::of(name),
            name: name.clone(),
            kind: *kind,
            parts: vec![noise(20_000)],
            dependencies: Vec::new(),
            sub_assets: Vec::new(),
            file_level: true,
        })
        .collect();
    let path = dir.0.join("base.pak");
    write_package(&path, &assets).unwrap();
    // Change one byte of each asset's stored data.
    let package = Package::open(&path).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    for (name, _, _) in &names {
        let block = package.entry(AssetId::of(name)).unwrap().parts[0].blocks[0];
        bytes[block.offset as usize + block.stored as usize / 2] ^= 0x40;
    }
    drop(package);
    std::fs::write(&path, bytes).unwrap();

    let mut stack = PackageStack::new();
    stack.push(Package::open(&path).unwrap());
    let mut assets = Assets::new(Arc::new(kinds), Arc::new(stack));
    let mut pool = WorkerPool::with_logical_cores(4);
    let _handles: Vec<_> = names
        .iter()
        .map(|(name, _, _)| assets.request(&AssetRef::parse(name).unwrap(), Priority::Urgent))
        .collect();
    let mut settled = false;
    for _ in 0..10_000 {
        step2(&mut pool, &mut assets);
        if pool.pending() == 0 {
            step2(&mut pool, &mut assets);
            if pool.pending() == 0 {
                settled = true;
                break;
            }
        }
        pool.wait_for_results(1);
    }
    assert!(settled, "loading didn't settle");

    for (name, _, placeholder) in &names {
        let id = AssetId::of(name);
        let error = assets.error(id).unwrap_or_default();
        assert!(
            error.contains(&format!("checksum error in the asset `{name}`")),
            "{name}: {error}"
        );
        assert!(assets.value(id).is_none(), "{name} has no value");
        // A kind with a placeholder counts as ready; one without fails (ENG-ASSET-021).
        let state = assets.state(id);
        if *placeholder {
            assert_eq!(state, AssetState::Ready, "{name}");
        } else {
            assert!(matches!(state, AssetState::Failed(_)), "{name}: {state:?}");
        }
    }
    assert_eq!(
        loads.load(Ordering::Relaxed),
        0,
        "no load function was called"
    );
}
