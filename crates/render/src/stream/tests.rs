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
use mudwright_core::math::{Affine3A, Quat, Vec3};

use crate::material::Material;
use crate::residency::{MIB, WANT_FRAMES, wanted_level};
use crate::scene::{MeshInfo, MeshInstance, Scene};
use crate::settings::GraphicsSettings;
use crate::texture::{
    TEXTURE_KIND, TextureFormat, base_level, level_count, level_side, texture_kind,
};
use crate::view::Sphere;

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

/// A cooked `side`×`side` BC7 texture whose levels hold the bytes `fill` gives for each size:
/// its base part, then one detail part per finer level.
fn texture_asset(name: &str, side: u32, fill: &mut impl FnMut(usize) -> Vec<u8>) -> CookedAsset {
    let format = TextureFormat::Bc7;
    let base = base_level(side, side);
    let mut level = |l: u8| {
        let s = level_side(side, l);
        fill(format.level_bytes(s, s))
    };
    let data = TextureData {
        format,
        width: side,
        height: side,
        base,
        levels: (base..level_count(side, side)).map(&mut level).collect(),
    };
    let mut parts = vec![data.encode()];
    for l in (0..base).rev() {
        let s = level_side(side, l);
        let detail = TextureLevel {
            level: l,
            format,
            width: s,
            height: s,
            bytes: level(l),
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
    /// The scene that holds the textures.
    scene: Scene,
    density: f32,
    frame: u32,
    warnings: Vec<String>,
}

impl Row {
    fn new(count: usize, side: u32, density: f32) -> Self {
        let mut seed = 11;
        Self::with_levels(count, side, density, &mut |n| noise(&mut seed, n))
    }

    /// As [`Self::new`], with each level holding the bytes `fill` gives for its size.
    fn with_levels(
        count: usize,
        side: u32,
        density: f32,
        fill: &mut impl FnMut(usize) -> Vec<u8>,
    ) -> Self {
        let dir = Dir::new();
        let path = dir.0.join("textures.pak");
        let names: Vec<String> = (0..count).map(|i| format!("tex/row{i}")).collect();
        let cooked: Vec<_> = names.iter().map(|n| texture_asset(n, side, fill)).collect();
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
            scene: Scene::new(),
            density,
            frame: 0,
            warnings: Vec::new(),
        };
        row.settle();
        for h in &handles {
            let data = row
                .assets
                .value(h.id())
                .unwrap()
                .downcast::<TextureData>()
                .unwrap();
            let t = row.scene.add_texture(data.info());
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

/// One frame of [`Row::step`] on the GPU, which finishes the frames before it, so the
/// textures they used are destroyed.
fn gpu_frame(row: &mut Row, gpu: &mut Gpu, passes: &mut Passes, z: f32) {
    gpu.begin_frame();
    row.step(z, &mut GpuUploads { gpu, passes });
    gpu.submit_frame(Vec::new());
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
        let at = z(row.frame);
        gpu_frame(&mut row, &mut gpu, &mut passes, at);
    }
    let (near, data) = row.textures[0].clone();
    assert!(row.stream.uploaded(near).unwrap() < data.base);
    gpu.fail_next_texture_allocation();
    while row.stream.stats().vram_budget == u64::MAX {
        let at = z(row.frame);
        gpu_frame(&mut row, &mut gpu, &mut passes, at);
        assert!(row.frame < 20 * 60, "no detail level arrived");
    }
    let budget = row.stream.stats().vram_budget;
    assert_eq!(budget, row.stream.stats().counted);
    for _ in 0..60 * 60 {
        let at = z(row.frame);
        gpu_frame(&mut row, &mut gpu, &mut passes, at);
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

impl Row {
    /// Adds a 2 m quad at `at` that draws texture `i` of the row, its texture coordinates
    /// spanning it once.
    fn quad(&mut self, i: usize, at: Vec3) {
        self.quad_sized(i, at, 2.0, 0.5, None);
    }

    /// Adds a quad with sides of `size` meters at `at` that draws texture `i` of the row, with
    /// `uv_density` texture coordinate units per meter, drawn up to `max_draw_distance`.
    fn quad_sized(
        &mut self,
        i: usize,
        at: Vec3,
        size: f32,
        uv_density: f32,
        max_draw_distance: Option<f32>,
    ) {
        let mesh = self.scene.add_mesh(MeshInfo {
            bounds: Sphere {
                center: Vec3::ZERO,
                radius: size / 2f32.sqrt(),
            },
            levels: 1,
            parts: 1,
            uv_density,
        });
        let mut material = Material::default();
        material.textures.base_color = Some(self.textures[i].0);
        let material = self.scene.add_material(material);
        self.scene.add_instance(MeshInstance {
            mesh,
            transform: Affine3A::from_translation(at),
            max_draw_distance,
            casts_shadows: false,
            skinned: false,
            wears: None,
            hidden: Arc::from([]),
            materials: Arc::from([material]),
        });
    }

    /// One 1080p frame whose wants are the scene's estimates; returns the frame's time.
    fn view_frame(&mut self, uploads: &mut impl TextureUploads) -> f64 {
        let settings = GraphicsSettings::default();
        let prepared = self.scene.prepare(16.0 / 9.0, &settings);
        self.scene.estimate_wants(&prepared, 1080, &settings);
        self.stream.take_wants(&mut self.scene);
        let now = self.now();
        self.stream.update(now, &mut self.assets, uploads);
        self.warnings.extend(self.stream.take_warnings());
        self.settle();
        self.frame += 1;
        let s = self.stream.stats();
        assert!(s.texture_memory <= s.pool, "at {now} s");
        now
    }
}

// req: ENG-REN-016, ENG-REN-063
#[test]
fn the_view_decides_wanted_levels_and_turning_away_leaves_the_base_part_wanted() {
    let mut row = Row::new(2, 1024, 0.0);
    let (a, data) = row.textures[0].clone();
    let b = row.textures[1].0;
    let info = data.info();
    let detail: u64 = info.levels[..usize::from(info.base)].iter().sum();
    // Room for the detail levels of one texture and a half, besides the room the stream
    // keeps for one old copy of a texture.
    let copy = info.base_bytes() + detail;
    row.stream
        .set_vram_budget(2 * info.base_bytes() + detail * 3 / 2 + copy);
    row.quad(0, Vec3::new(0.0, 0.0, -3.0));
    row.quad(1, Vec3::new(0.0, 0.0, 3.0));
    let mut gpu = FakeUploads::default();

    // Looking at a: its top level is wanted, requested, and loaded.
    let mut now = 0.0;
    while row.stream.uploaded(a) != Some(0) {
        now = row.view_frame(&mut gpu);
        assert!(now < 1.0, "a's top level wasn't loaded within 1 s");
    }
    assert_eq!(row.stream.wanted(a), Some(0));
    assert_eq!(row.stream.wanted(b), Some(info.base), "b is out of view");
    assert_eq!(gpu.finest[&a], 0);

    // Turned to the sky: 2 s after a's last want, its wanted level is its base part.
    row.scene.camera.rotation = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let turned = now + 1.0 / FPS;
    while now < turned + 2.5 {
        now = row.view_frame(&mut gpu);
        if now < turned + 2.0 - WANT_FRAMES as f64 / FPS {
            assert_eq!(row.stream.wanted(a), Some(0), "at {now} s");
        } else if now >= turned + 2.0 {
            assert_eq!(row.stream.wanted(a), Some(info.base), "at {now} s");
        }
    }
    // The pool has room, so its finer levels stay loaded.
    assert_eq!(row.stream.uploaded(a), Some(0));
    while now < 6.0 {
        now = row.view_frame(&mut gpu);
    }
    assert_eq!(row.stream.uploaded(a), Some(0));

    // Turned to b, which needs the room: a's finest level is released for b's.
    row.scene.camera.rotation = Quat::from_rotation_y(std::f32::consts::PI);
    let start = now;
    while row.stream.uploaded(b) != Some(0) {
        now = row.view_frame(&mut gpu);
        assert!(now < start + 1.0, "b's top level wasn't loaded within 1 s");
    }
    assert_eq!(row.stream.uploaded(a), Some(1));
    assert_eq!(gpu.finest[&a], 1);
    assert!(row.warnings.is_empty(), "{:?}", row.warnings);
}

// req: ENG-REN-017
#[test]
#[ignore = "device: GPU"]
fn textures_streamed_from_the_view_stay_within_the_budget_per_render_count() {
    // 128 textures of 4096×4096 on 8 m quads in a field of 16 by 8, 10 m apart: 2.7 GiB of
    // detail levels, each wanting its top level wherever it is seen from 80 m up.
    let mut row = Row::with_levels(128, 4096, 0.0, &mut |n| vec![0x5a; n]);
    for i in 0..128 {
        let at = Vec3::new((i % 16) as f32 * 10.0, 0.0, (i / 16) as f32 * 10.0);
        row.quad_sized(i, at, 8.0, 12.0 / 4096.0, Some(1000.0));
    }
    let mut gpu = crate::testing::gpu();
    let mut passes = Passes::new(&mut gpu);
    for (h, data) in &row.textures {
        passes.upload_texture(&mut gpu, *h, data);
    }
    let budget = 1024 * MIB;
    row.stream.set_vram_budget(budget);
    row.scene.camera.rotation = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    let mut most = 0;
    let mut least_wanted = u64::MAX;
    // 60 s looking down from 80 m, circling the field's middle at 20 m once: at least 2 GiB
    // of textures is in view in every frame.
    for frame in 0..60 * 60 {
        let a = frame as f32 / (60.0 * 60.0) * std::f32::consts::TAU;
        row.scene.camera.position = Vec3::new(75.0 + 20.0 * a.cos(), 80.0, 35.0 + 20.0 * a.sin());
        gpu.begin_frame();
        row.view_frame(&mut GpuUploads {
            gpu: &mut gpu,
            passes: &mut passes,
        });
        gpu.submit_frame(Vec::new());
        if frame >= WANT_FRAMES {
            least_wanted = least_wanted.min(row.stream.residency.wanted_bytes());
        }
        let counted = gpu.memory().total();
        assert!(
            counted <= budget,
            "frame {frame}: {} MiB counted",
            counted / MIB
        );
        most = most.max(counted);
    }
    assert!(
        least_wanted >= 2048 * MIB,
        "{} MiB wanted",
        least_wanted / MIB
    );
    // The pool was full: textures were coarsened, and the count came close to the budget.
    assert!(row.stream.stats().coarsened > 0);
    assert!(most > budget / 10 * 9, "at most {} MiB", most / MIB);
    assert_eq!(gpu.failure(), None);
    crate::testing::assert_no_gpu_errors(&gpu);
}
