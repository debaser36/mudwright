use std::sync::atomic::{AtomicU32, Ordering};

use super::*;
use crate::kinds::{AssetKind, CookOutput, CookedPart};
use crate::loader::{AssetState, LoadGroup, Value, step2};
use crate::package::KindId;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-dev-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        // Make the change visible to the size-and-time stamp even within one clock tick.
        let later = SystemTime::now()
            + std::time::Duration::from_secs(
                std::fs::read(&path).map(|b| b.len() as u64).unwrap_or(0) % 7 + 1,
            );
        let _ = std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|f| f.set_modified(later));
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A texture kind with a placeholder whose load function rejects text starting `BAD`, as a
/// truncated file would fail.
fn kinds() -> Arc<KindRegistry> {
    let mut kinds = KindRegistry::new();
    kinds.register(AssetKind {
        name: "texture".to_owned(),
        extensions: vec!["tex".to_owned()],
        cook_version: 1,
        settings: Default::default(),
        cook: Box::new(|input, _| {
            if input.bytes.starts_with(b"CORRUPT") {
                return Err("the source can't be decoded".to_owned());
            }
            let text = String::from_utf8_lossy(input.bytes).into_owned();
            let references = text
                .lines()
                .filter_map(|l| l.strip_prefix("ref "))
                .filter_map(|r| AssetRef::parse(r).ok())
                .collect();
            Ok(CookOutput {
                assets: vec![CookedPart {
                    sub_asset: None,
                    parts: vec![input.bytes.to_vec()],
                    references,
                    kind: None,
                }],
                other_files: Vec::new(),
                warnings: Vec::new(),
            })
        }),
        load: Some(Arc::new(|_, bytes: crate::Blocks| {
            let bytes = bytes.into_vec();
            if bytes.starts_with(b"BAD") {
                Err("the texture is truncated".to_owned())
            } else {
                Ok(Arc::new(bytes) as Value)
            }
        })),
        placeholder: true,
        adds_to: None,
    });
    Arc::new(kinds)
}

struct Dev {
    src: Dir,
    _cache: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
}

fn dev(files: &[(&str, &str)]) -> Dev {
    let src = Dir::new();
    for (f, t) in files {
        src.write(f, t);
    }
    let cache = Dir::new();
    let pool = WorkerPool::with_logical_cores(5);
    let assets = Assets::with_sources(
        kinds(),
        Arc::new(PackageStack::new()),
        &src.0,
        &cache.0,
        pool.workers(),
    );
    Dev {
        src,
        _cache: cache,
        pool,
        assets,
    }
}

impl Dev {
    fn settle(&mut self) {
        for _ in 0..10_000 {
            step2(&mut self.pool, &mut self.assets);
            if self.pool.pending() == 0 {
                step2(&mut self.pool, &mut self.assets);
                if self.pool.pending() == 0 {
                    return;
                }
            }
            self.pool.wait_for_results(1);
        }
        panic!("didn't settle");
    }
    fn value(&self, name: &str) -> Option<Vec<u8>> {
        self.assets
            .value(AssetId::of(name))
            .and_then(|v| v.downcast_ref::<Vec<u8>>().cloned())
    }
}

fn r(name: &str) -> AssetRef {
    AssetRef::parse(name).unwrap()
}

// req: ENG-ASSET-025
#[test]
fn an_asset_being_cooked_isnt_ready_until_it_is() {
    let mut d = dev(&[("textures/wood.tex", "wood")]);
    let group = LoadGroup::request(&mut d.assets, &[r("textures/wood")], Priority::Urgent);
    // Cooking counts as loading: the group waits.
    assert_eq!(group.progress(&d.assets), (0, 1));
    assert_eq!(
        d.assets.state(AssetId::of("textures/wood")),
        AssetState::Loading
    );
    d.settle();
    assert_eq!(group.progress(&d.assets), (1, 1));
    assert_eq!(d.value("textures/wood").as_deref(), Some(&b"wood"[..]));
    assert_eq!(d.assets.cooked_count(), 1);
}

// req: ENG-ASSET-049
#[test]
fn cook_jobs_use_at_most_half_the_workers() {
    let files: Vec<(String, String)> = (0..20)
        .map(|i| (format!("t/a{i}.tex"), format!("texture {i}")))
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(f, t)| (f.as_str(), t.as_str()))
        .collect();
    let mut d = dev(&refs);
    assert_eq!(d.pool.workers(), 4);
    let list: Vec<AssetRef> = (0..20).map(|i| r(&format!("t/a{i}"))).collect();
    let group = LoadGroup::request(&mut d.assets, &list, Priority::Urgent);
    d.settle();
    assert_eq!(group.progress(&d.assets), (20, 20));
    assert_eq!(d.assets.peak_cooks(), 2);
}

// req: ENG-ASSET-037
#[test]
fn a_changed_source_of_a_loaded_asset_reaches_the_running_game() {
    let mut d = dev(&[("textures/wood.tex", "wood v1")]);
    let handle = d.assets.request(&r("textures/wood"), Priority::Urgent);
    d.settle();
    d.src.write("textures/wood.tex", "wood v2, changed");
    d.assets.check_sources();
    d.settle();
    assert_eq!(
        d.value("textures/wood").as_deref(),
        Some(&b"wood v2, changed"[..])
    );
    // Only the subsystem that owns its kind takes it.
    assert!(d.assets.take_reloaded(&[KindId::of("mesh")]).is_empty());
    assert_eq!(
        d.assets.take_reloaded(&[KindId::of("texture")]),
        [handle.id()]
    );
    assert!(d.assets.take_reloaded(&[KindId::of("texture")]).is_empty());
    // The handle held before the change is still the asset's.
    assert!(d.assets.is_loaded(handle.id()));
}

// req: ENG-ASSET-038
#[test]
fn a_changed_asset_that_fails_keeps_the_previous_version() {
    let mut d = dev(&[("textures/wood.tex", "wood v1")]);
    let _h = d.assets.request(&r("textures/wood"), Priority::Urgent);
    d.settle();
    d.src.write("textures/wood.tex", "BAD, truncated");
    d.assets.check_sources();
    d.settle();
    assert_eq!(d.value("textures/wood").as_deref(), Some(&b"wood v1"[..]));
    assert!(d.assets.take_reloaded(&[KindId::of("texture")]).is_empty());
    // A valid version then reloads.
    d.src.write("textures/wood.tex", "wood v3, fixed");
    d.assets.check_sources();
    d.settle();
    assert_eq!(
        d.value("textures/wood").as_deref(),
        Some(&b"wood v3, fixed"[..])
    );
}

// req: ENG-ASSET-048
#[test]
fn a_changed_source_of_a_failed_asset_retries_it() {
    let mut d = dev(&[("textures/wood.tex", "BAD, truncated")]);
    let handle = d.assets.request(&r("textures/wood"), Priority::Urgent);
    d.settle();
    // On its placeholder.
    assert_eq!(d.assets.state(handle.id()), AssetState::Ready);
    assert!(d.value("textures/wood").is_none());
    d.src.write("textures/wood.tex", "wood, valid");
    d.assets.check_sources();
    d.settle();
    assert_eq!(
        d.value("textures/wood").as_deref(),
        Some(&b"wood, valid"[..])
    );
    // Its subsystem learns of it as of a reload, to replace the placeholder.
    assert_eq!(
        d.assets.take_reloaded(&[KindId::of("texture")]),
        [handle.id()]
    );
}

// req: ENG-ASSET-017, ENG-ASSET-010
#[test]
fn a_dependency_is_cooked_on_demand_and_its_dependent_waits_for_it() {
    let big = "w".repeat(3_000_000);
    let mut d = dev(&[
        ("models/crate.tex", "crate\nref textures/wood\n"),
        ("textures/wood.tex", big.as_str()),
    ]);
    let crate_id = AssetId::of("models/crate");
    let _h = d.assets.request(&r("models/crate"), Priority::Urgent);
    // Run frames until the crate's own value is loaded: the texture may still be cooking.
    for _ in 0..10_000 {
        step2(&mut d.pool, &mut d.assets);
        if d.assets.value(crate_id).is_some() {
            break;
        }
        if d.pool.pending() > 0 {
            d.pool.wait_for_results(1);
        }
    }
    let wood = AssetId::of("textures/wood");
    if d.assets.value(wood).is_none() {
        assert_eq!(d.assets.state(crate_id), AssetState::Loading);
    }
    d.settle();
    assert!(
        d.assets.is_loaded(wood),
        "the dependency was cooked and loaded"
    );
    assert_eq!(d.assets.state(crate_id), AssetState::Ready);
    assert_eq!(d.assets.cooked_count(), 2);
}

// req: ENG-ASSET-021
#[test]
fn an_asset_that_fails_to_cook_uses_its_placeholder() {
    let mut d = dev(&[
        ("textures/wood.tex", "CORRUPT, truncated"),
        ("models/crate.tex", "crate\nref textures/wood\n"),
    ]);
    let h = d.assets.request(&r("models/crate"), Priority::Urgent);
    d.settle();
    // The texture is on its placeholder, so the crate that depends on it is ready.
    assert_eq!(
        d.assets.state(AssetId::of("textures/wood")),
        AssetState::Ready
    );
    assert!(d.value("textures/wood").is_none());
    assert_eq!(d.assets.state(h.id()), AssetState::Ready);
}
