use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use mudwright_assets::{
    AssetId, AssetRef, Assets, CookedAsset, KindId, KindRegistry, OwningHandle, Package,
    PackageStack, Priority, step2, write_package,
};
use mudwright_core::WorkerPool;

use super::*;
use crate::residency::wanted_level;
use crate::scene::Scene;
use crate::texture::{
    TEXTURE_KIND, TextureFormat, base_level, level_count, level_side, texture_kind,
};

const FPS: f64 = 60.0;
const FOV: f32 = std::f32::consts::FRAC_PI_3;

struct Dir(PathBuf);

impl Dir {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "mudwright-render-stream-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Bytes that don't compress, so the package's I/O counter sees their full size.
fn noise(seed: &mut u64, n: usize) -> Vec<u8> {
    (0..n)
        .map(|_| {
            *seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (*seed >> 56) as u8
        })
        .collect()
}

/// A cooked `side`×`side` BC7 texture: its base part, then one detail part per finer level.
fn texture_asset(name: &str, side: u32, seed: &mut u64) -> CookedAsset {
    let format = TextureFormat::Bc7;
    let base = base_level(side, side);
    let level = |l: u8, seed: &mut u64| {
        let s = level_side(side, l);
        noise(seed, format.level_bytes(s, s))
    };
    let data = TextureData {
        format,
        width: side,
        height: side,
        base,
        levels: (base..level_count(side, side))
            .map(|l| level(l, seed))
            .collect(),
    };
    let mut parts = vec![data.encode()];
    for l in (0..base).rev() {
        let s = level_side(side, l);
        let detail = TextureLevel {
            level: l,
            format,
            width: s,
            height: s,
            bytes: level(l, seed),
        };
        parts.push(detail.encode());
    }
    CookedAsset {
        id: AssetId::of(name),
        name: name.to_owned(),
        kind: KindId::of(TEXTURE_KIND),
        parts,
        dependencies: Vec::new(),
        sub_assets: Vec::new(),
        file_level: true,
    }
}

/// Stands in for the GPU: records each texture's finest uploaded level, and fails the next
/// upload on request.
#[derive(Default)]
struct FakeUploads {
    fail_next: bool,
    finest: HashMap<TextureHandle, u8>,
}

impl TextureUploads for FakeUploads {
    fn upload(&mut self, h: TextureHandle, data: &TextureData, details: &[&TextureLevel]) -> bool {
        if std::mem::take(&mut self.fail_next) {
            return false;
        }
        self.finest
            .insert(h, details.first().map_or(data.base, |d| d.level));
        true
    }

    fn other_memory(&self) -> u64 {
        0
    }
}

/// A row of textures 1 m apart ahead of the camera, streamed from a package.
struct Row {
    _dir: Dir,
    pool: WorkerPool<Assets>,
    assets: Assets,
    stack: Arc<PackageStack>,
    _handles: Vec<OwningHandle>,
    stream: TextureStream,
    textures: Vec<(TextureHandle, Arc<TextureData>)>,
    density: f32,
    frame: u32,
    warnings: Vec<String>,
}

impl Row {
    fn new(count: usize, side: u32, density: f32) -> Self {
        let dir = Dir::new();
        let path = dir.0.join("textures.pak");
        let mut seed = 11;
        let names: Vec<String> = (0..count).map(|i| format!("tex/row{i}")).collect();
        let cooked: Vec<_> = names
            .iter()
            .map(|n| texture_asset(n, side, &mut seed))
            .collect();
        write_package(&path, &cooked).unwrap();
        let mut stack = PackageStack::new();
        stack.push(Package::open(&path).unwrap());
        let stack = Arc::new(stack);
        let mut kinds = KindRegistry::new();
        kinds.register(texture_kind());
        let mut assets = Assets::new(Arc::new(kinds), stack.clone());
        let handles: Vec<_> = names
            .iter()
            .map(|n| assets.request(&AssetRef::parse(n).unwrap(), Priority::Urgent))
            .collect();
        let mut row = Self {
            _dir: dir,
            pool: WorkerPool::with_logical_cores(4),
            assets,
            stack,
            _handles: Vec::new(),
            stream: TextureStream::new(u64::MAX),
            textures: Vec::new(),
            density,
            frame: 0,
            warnings: Vec::new(),
        };
        row.settle();
        let mut scene = Scene::new();
        for h in &handles {
            let data = row
                .assets
                .value(h.id())
                .unwrap()
                .downcast::<TextureData>()
                .unwrap();
            let t = scene.add_texture(data.info());
            row.stream.track(&mut row.assets, t, h.id(), data.clone());
            row.textures.push((t, data));
        }
        row._handles = handles;
        row
    }

    /// Runs the assets crate until every read and load has finished.
    fn settle(&mut self) {
        loop {
            step2(&mut self.pool, &mut self.assets);
            if self.pool.pending() == 0 {
                step2(&mut self.pool, &mut self.assets);
                if self.pool.pending() == 0 {
                    return;
                }
            }
            self.pool.wait_for_results(1);
        }
    }

    fn now(&self) -> f64 {
        f64::from(self.frame) / FPS
    }

    /// One frame with the camera `z` meters along the row; the parts it wishes for are read
    /// before the next frame.
    fn step(&mut self, z: f32, uploads: &mut impl TextureUploads) {
        for (i, &(h, _)) in self.textures.iter().enumerate() {
            let d = 2.0 + i as f32 - z;
            let level = wanted_level(d, FOV, 1080, 1.0, self.density);
            self.stream.want(h, level, d);
        }
        let now = self.now();
        self.stream.update(now, &mut self.assets, uploads);
        self.warnings.extend(self.stream.take_warnings());
        self.settle();
        self.frame += 1;
    }

    fn bytes_read(&self) -> u64 {
        self.stack.package(0).unwrap().bytes_read()
    }
}

#[test]
fn arrived_levels_are_uploaded_and_released_ones_given_back() {
    let mut row = Row::new(4, 1024, 512.0);
    let mut gpu = FakeUploads::default();
    for _ in 0..30 {
        row.step(0.0, &mut gpu);
    }
    // The nearest texture, 2 m away, wants level 0; the stream uploads it with all levels.
    let (near, _) = row.textures[0];
    assert_eq!(row.stream.uploaded(near), Some(0));
    assert_eq!(gpu.finest[&near], 0);
    // Far away, after 2 s unwanted, a full pool releases the finer levels.
    let s = row.stream.stats();
    row.stream.set_vram_budget(s.counted - s.texture_memory);
    for _ in 0..30 {
        row.step(-1000.0, &mut gpu);
    }
    assert_eq!(row.stream.uploaded(near), Some(row.textures[0].1.base));
    assert_eq!(row.stream.stats().texture_memory, 0);
    assert!(row.assets.detail(AssetId::of("tex/row0"), 1).is_none());
}

// req: ENG-REN-071
#[test]
fn a_camera_hovering_at_the_pool_limit_reads_little() {
    // 32 textures of 1024×1024 BC7 (1.3 MiB of detail parts each), 1 m apart.
    let mut row = Row::new(32, 1024, 128.0);
    let mut gpu = FakeUploads::default();
    for _ in 0..2 * 60 {
        row.step(0.0, &mut gpu);
    }
    // The budget sits 3 % of the wanted detail below what the scene wants.
    let s = row.stream.stats();
    assert!(s.texture_memory > 20 << 20, "{}", s.texture_memory);
    row.stream
        .set_vram_budget(s.counted - s.texture_memory * 3 / 100);
    let start = row.frame;
    let mut after_5s = 0;
    for frame in 0..60 * 60 {
        // Back and forth by 1 m every second.
        let z = if (frame / 60) % 2 == 0 { 0.0 } else { 1.0 };
        row.step(z, &mut gpu);
        let s = row.stream.stats();
        assert!(s.texture_memory <= s.pool, "frame {}", row.frame - start);
        if frame == 5 * 60 {
            after_5s = row.bytes_read();
        }
    }
    let read = row.bytes_read() - after_5s;
    assert!(read < 5_000_000, "{read} bytes read after the first 5 s");
    assert!(
        row.stream.stats().coarsened > 0,
        "the scene sits at the pool's limit"
    );
}

// req: ENG-REN-042
#[test]
fn a_failed_detail_upload_lowers_the_budget_to_the_count() {
    let mut row = Row::new(16, 512, 256.0);
    let mut gpu = FakeUploads::default();
    let z = |frame: u32| -12.0 + frame as f32 / FPS as f32 * 0.5;
    for _ in 0..2 * 60 {
        row.step(z(row.frame), &mut gpu);
    }
    gpu.fail_next = true;
    while gpu.fail_next {
        row.step(z(row.frame), &mut gpu);
        assert!(row.frame < 20 * 60, "no detail level arrived");
    }
    let budget = row.stream.stats().vram_budget;
    assert_eq!(budget, row.stream.stats().counted);
    for _ in 0..60 * 60 {
        row.step(z(row.frame), &mut gpu);
        let s = row.stream.stats();
        assert_eq!(s.vram_budget, budget);
        assert!(s.texture_memory <= s.pool);
    }
    assert!(
        row.stream.stats().coarsened > 0,
        "the camera wants more than the new pool"
    );
    assert_eq!(row.warnings.len(), 1, "{:?}", row.warnings);
    assert!(
        row.warnings[0].contains("VRAM budget"),
        "{}",
        row.warnings[0]
    );
}

// req: ENG-REN-042
#[test]
#[ignore = "device: GPU"]
fn a_failed_gpu_allocation_for_a_detail_part_lowers_the_budget() {
    let mut gpu = crate::testing::gpu();
    let mut passes = Passes::new(&mut gpu);
    let mut row = Row::new(8, 512, 256.0);
    for (h, data) in &row.textures {
        passes.upload_texture(&mut gpu, *h, data);
    }
    let z = |frame: u32| -6.0 + frame as f32 / FPS as f32 * 0.5;
    for _ in 0..2 * 60 {
        let mut uploads = GpuUploads {
            gpu: &mut gpu,
            passes: &mut passes,
        };
        row.step(z(row.frame), &mut uploads);
    }
    let (near, data) = row.textures[0].clone();
    assert!(row.stream.uploaded(near).unwrap() < data.base);
    gpu.fail_next_texture_allocation();
    while row.stream.stats().vram_budget == u64::MAX {
        let mut uploads = GpuUploads {
            gpu: &mut gpu,
            passes: &mut passes,
        };
        row.step(z(row.frame), &mut uploads);
        assert!(row.frame < 20 * 60, "no detail level arrived");
    }
    let budget = row.stream.stats().vram_budget;
    assert_eq!(budget, row.stream.stats().counted);
    for _ in 0..60 * 60 {
        let mut uploads = GpuUploads {
            gpu: &mut gpu,
            passes: &mut passes,
        };
        row.step(z(row.frame), &mut uploads);
        let s = row.stream.stats();
        assert_eq!(s.vram_budget, budget);
        assert!(s.texture_memory <= s.pool);
    }
    // The run goes on: no GPU failure, and the texture keeps its detail.
    assert_eq!(gpu.failure(), None);
    assert!(row.stream.uploaded(near).unwrap() < data.base);
    assert_eq!(row.warnings.len(), 1, "{:?}", row.warnings);
    crate::testing::assert_no_gpu_errors(&gpu);
}
