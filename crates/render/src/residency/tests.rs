use super::*;

const FPS: f64 = 60.0;
const FOV: f32 = std::f32::consts::FRAC_PI_3;

/// A 2048×2048 BC7 texture: detail levels of 4 MiB, 1 MiB, 256 KiB, and 64 KiB.
fn tex2k() -> TextureInfo {
    TextureInfo::from_size(2048, 2048, 8)
}

fn detail(info: &TextureInfo) -> u64 {
    info.detail_from(0)
}

/// Loads every requested level at once, as if the assets crate answered within the frame.
fn deliver(r: &mut Residency, plan: &Plan, now: f64) {
    for &(h, level) in &plan.requests {
        r.arrived(h, level, now);
    }
}

/// The detail bytes the textures want before coarsening.
fn wanted_bytes(r: &Residency) -> u64 {
    r.textures
        .iter()
        .map(|(_, t)| t.info.detail_from(t.want))
        .sum()
}

/// A seeded generator for scene layouts.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

#[test]
fn levels_and_base_part() {
    let info = tex2k();
    assert_eq!(info.levels.len(), 12);
    assert_eq!(info.base, 4);
    assert_eq!(info.levels[0], 4 * MIB);
    assert_eq!(detail(&info), 4 * MIB + MIB + 256 * 1024 + 64 * 1024);
    let small = TextureInfo::from_size(64, 32, 8);
    assert_eq!(small.base, 0);
    assert_eq!(small.detail_from(0), 0);
}

#[test]
fn budget_is_dedicated_memory_minus_other_applications_and_reserve() {
    // The reference card: 4 GiB, so a 3.5 GiB limit and a 3.2 GiB budget.
    assert_eq!(vram_budget(4096 * MIB, None), 3284 * MIB);
    assert_eq!(vram_budget(4096 * MIB, Some(1536 * MIB)), 1536 * MIB);
    assert_eq!(vram_budget(8192 * MIB, Some(9000 * MIB)), 7380 * MIB);
    assert_eq!(vram_budget(512 * MIB, None), 0);
}

#[test]
fn lower_render_scale_wants_the_same_level_as_full_scale() {
    for d in [1.0, 4.0, 16.0, 64.0] {
        let full = wanted_level(d, FOV, 1080, 1.0, 512.0);
        assert_eq!(wanted_level(d, FOV, 1080, 0.5, 512.0), full);
        assert!(wanted_level(d * 4.0, FOV, 1080, 1.0, 512.0) >= full);
    }
}

// req: ENG-REN-016
#[test]
fn a_quad_filling_the_screen_at_1080p_wants_and_requests_the_top_level() {
    // A 2 m quad with a 2048×2048 texture that fills the 1080p screen's height.
    let distance = 1.0 / (FOV * 0.5).tan();
    let level = wanted_level(distance, FOV, 1080, 1.0, 1024.0);
    assert_eq!(level, 0);

    let mut r = Residency::new(vram_budget(4096 * MIB, None));
    let h = r.add_texture(tex2k());
    r.want(h, level, distance);
    let plan = r.update(0.0);
    assert_eq!(plan.requests, vec![(h, 3), (h, 2), (h, 1), (h, 0)]);
    deliver(&mut r, &plan, 1.0 / FPS);
    assert_eq!(r.loaded(h), Some(0));
}

// req: ENG-REN-066
#[test]
fn over_budget_coarsens_the_farthest_textures_first() {
    let info = tex2k();
    let base: u64 = info.base_bytes() * 10;
    // Exceeds the pool by one top level of each of the 3 farthest textures.
    let pool = detail(&info) * 10 - 3 * info.levels[0];
    let mut r = Residency::new(base + pool);
    let hs: Vec<_> = (1..=10u8).map(|_| r.add_texture(info.clone())).collect();
    let mut t = 0.0;
    for _ in 0..120 {
        for (i, &h) in hs.iter().enumerate() {
            r.want(h, 0, 10.0 * (i + 1) as f32);
        }
        let plan = r.update(t);
        deliver(&mut r, &plan, t);
        assert!(r.stats().texture_memory <= r.pool());
        t += 1.0 / FPS;
    }
    for (i, &h) in hs.iter().enumerate() {
        let level = if i >= 7 { 1 } else { 0 };
        assert_eq!(r.wanted(h), Some(level), "texture {i}");
        assert_eq!(r.loaded(h), Some(level), "texture {i}");
    }
    assert_eq!(r.stats().coarsened, 3);
}

#[test]
fn coarsening_is_undone_only_with_room_to_spare() {
    let info = tex2k();
    let pool = detail(&info) * 10 - 3 * info.levels[0];
    let mut r = Residency::new(info.base_bytes() * 10 + pool);
    let hs: Vec<_> = (0..10).map(|_| r.add_texture(info.clone())).collect();
    let frame = |r: &mut Residency, t: f64| {
        for (i, &h) in hs.iter().enumerate() {
            r.want(h, 0, 10.0 * (i + 1) as f32);
        }
        r.update(t)
    };
    frame(&mut r, 0.0);
    assert_eq!(r.stats().coarsened, 3);
    // Room for one top level, but not for it plus 5 % of the pool: nothing refines.
    r.set_other_memory(0);
    r.budget += info.levels[0];
    frame(&mut r, 0.1);
    assert_eq!(r.stats().coarsened, 3);
    r.budget += pool / 10;
    frame(&mut r, 0.2);
    assert_eq!(r.stats().coarsened, 2);
    assert_eq!(
        r.wanted(hs[7]),
        Some(0),
        "the nearest coarsened texture refines first"
    );
}

// req: ENG-REN-063
#[test]
fn an_unwanted_texture_keeps_only_its_base_part_wanted_after_2_s() {
    let info = tex2k();
    // Room for the detail of one texture and a half.
    let mut r = Residency::new(2 * info.base_bytes() + detail(&info) * 3 / 2);
    let a = r.add_texture(info.clone());
    let b = r.add_texture(info.clone());
    let mut t = 0.0;
    let frame = |r: &mut Residency, want: &[TextureHandle], t: &mut f64| {
        for &h in want {
            r.want(h, 0, 2.0);
        }
        let plan = r.update(*t);
        deliver(r, &plan, *t);
        *t += 1.0 / FPS;
        plan
    };
    while t < 1.0 {
        frame(&mut r, &[a], &mut t);
    }
    assert_eq!(r.loaded(a), Some(0));
    let turned = t;
    while t < turned + 1.95 {
        frame(&mut r, &[], &mut t);
        assert_eq!(r.wanted(a), Some(0));
    }
    while t < turned + 2.0 + 1.0 / FPS {
        frame(&mut r, &[], &mut t);
    }
    assert_eq!(r.wanted(a), Some(info.base));
    // The pool has room: its levels stay loaded.
    assert_eq!(r.loaded(a), Some(0));

    // Once b needs the room and a's levels are past their minimum stay, they're released.
    while t < 6.0 {
        frame(&mut r, &[], &mut t);
    }
    let plan = frame(&mut r, &[b], &mut t);
    assert!(plan.releases.contains(&(a, 0)));
    assert_eq!(r.loaded(b), Some(0));
    assert!(r.stats().texture_memory <= r.pool());
}

#[test]
fn a_young_level_is_not_released_for_room() {
    let info = tex2k();
    let mut r = Residency::new(2 * info.base_bytes() + detail(&info) * 3 / 2);
    let a = r.add_texture(info.clone());
    let b = r.add_texture(info.clone());
    let mut t = 0.0;
    while t < 3.0 {
        r.want(if t < 0.5 { a } else { b }, 0, 2.0);
        let plan = r.update(t);
        deliver(&mut r, &plan, t);
        t += 1.0 / FPS;
    }
    // a went unwanted at 0.5 s, but its levels arrived at 0 s: b waits for its top level.
    assert_eq!(r.loaded(a), Some(0));
    assert_eq!(r.loaded(b), Some(1));
    while t < 5.1 {
        r.want(b, 0, 2.0);
        let plan = r.update(t);
        deliver(&mut r, &plan, t);
        t += 1.0 / FPS;
    }
    assert_eq!(r.loaded(b), Some(0));
}

#[test]
fn an_empty_pool_warns_once_and_base_parts_still_count() {
    let info = tex2k();
    let mut r = Residency::new(info.base_bytes());
    let a = r.add_texture(info.clone());
    r.add_texture(info.clone());
    r.want(a, 0, 1.0);
    let plan = r.update(0.0);
    assert_eq!(plan.warnings.len(), 1);
    assert!(plan.requests.is_empty());
    assert_eq!(r.stats().pool, 0);
    assert_eq!(r.stats().counted, 2 * info.base_bytes());
    r.want(a, 0, 1.0);
    assert!(r.update(0.1).warnings.is_empty());
}

/// A camera flight over 100 textures of 4096×4096 scattered over 300 m: requests arrive in
/// order, at most 8 a frame, 3 frames after they were first requested.
struct Flight {
    r: Residency,
    textures: Vec<(TextureHandle, f32, f32)>,
    in_flight: Vec<((TextureHandle, u8), u32)>,
    frame: u32,
    /// Fails the next arrival's allocation, as the test hook does.
    fail_next: bool,
    /// The memory counted when the allocation failed.
    counted_at_failure: Option<u64>,
}

impl Flight {
    fn new(budget: u64) -> Self {
        let mut r = Residency::new(budget);
        r.set_other_memory(200 * MIB);
        let mut rng = Lcg(7);
        let textures = (0..100)
            .map(|_| {
                let h = r.add_texture(TextureInfo::from_size(4096, 4096, 8));
                (h, rng.next() * 300.0, rng.next() * 300.0)
            })
            .collect();
        Self {
            r,
            textures,
            in_flight: Vec::new(),
            frame: 0,
            fail_next: false,
            counted_at_failure: None,
        }
    }

    fn step(&mut self) -> Plan {
        let t = f64::from(self.frame) / FPS;
        // A circle of 100 m radius around the scene's middle, once a minute.
        let a = t as f32 * std::f32::consts::TAU / 60.0;
        let (cx, cz) = (150.0 + 100.0 * a.cos(), 150.0 + 100.0 * a.sin());
        for &(h, x, z) in &self.textures {
            let d = ((x - cx).powi(2) + (z - cz).powi(2)).sqrt();
            self.r.want(h, wanted_level(d, FOV, 1080, 1.0, 4.0), d);
        }
        let plan = self.r.update(t);
        self.in_flight
            .retain(|(req, _)| plan.requests.contains(req));
        for &req in &plan.requests {
            if !self.in_flight.iter().any(|(q, _)| *q == req) {
                self.in_flight.push((req, self.frame));
            }
        }
        let frame = self.frame;
        let ready: Vec<_> = self
            .in_flight
            .iter()
            .filter(|(_, at)| frame >= at + 3)
            .map(|&(req, _)| req)
            .take(8)
            .collect();
        for (h, level) in ready {
            self.in_flight.retain(|(q, _)| *q != (h, level));
            if std::mem::take(&mut self.fail_next) {
                self.counted_at_failure = Some(self.r.stats().counted);
                self.r.allocation_failed();
            } else {
                self.r.arrived(h, level, t);
            }
            self.check();
        }
        self.check();
        self.frame += 1;
        plan
    }

    fn check(&self) {
        let s = self.r.stats();
        assert!(
            s.texture_memory <= s.pool,
            "frame {}: {} > {}",
            self.frame,
            s.texture_memory,
            s.pool
        );
    }
}

// req: ENG-REN-017
#[test]
fn texture_memory_stays_within_the_pool_over_a_60_s_flight() {
    let mut f = Flight::new(1024 * MIB);
    f.step();
    assert!(
        wanted_bytes(&f.r) >= 2 * 1024 * MIB,
        "{}",
        wanted_bytes(&f.r) / MIB
    );
    for _ in 0..60 * 60 {
        f.step();
    }
    let s = f.r.stats();
    assert!(s.coarsened > 0);
    assert!(s.texture_memory > s.pool / 10 * 9);
}

// The policy's part of ENG-REN-042; tagged once render's GPU side fails a real allocation
// through the test hook.
#[test]
fn a_failed_detail_allocation_lowers_the_budget_to_the_count() {
    let mut f = Flight::new(1024 * MIB);
    let mut warnings = Vec::new();
    for _ in 0..10 * 60 {
        warnings.extend(f.step().warnings);
    }
    f.fail_next = true;
    for _ in 0..60 * 60 {
        if !f.fail_next {
            break;
        }
        warnings.extend(f.step().warnings);
    }
    assert!(!f.fail_next, "a detail level arrived within 60 s");
    let counted = f.counted_at_failure.unwrap();
    assert_eq!(f.r.stats().vram_budget, counted);
    assert!(counted < 1024 * MIB);
    for _ in 0..60 * 60 {
        warnings.extend(f.step().warnings);
        assert_eq!(f.r.stats().vram_budget, counted);
    }
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

// The policy's part of ENG-REN-071; tagged once render's GPU side requests detail parts
// through the assets crate, whose I/O counter the Accept reads.
#[test]
fn a_camera_hovering_at_the_pool_limit_does_not_restream() {
    let info = tex2k();
    // 80 textures in a row ahead of the camera, 1 m apart.
    let mut r = Residency::new(u64::MAX);
    let hs: Vec<_> = (0..80).map(|_| r.add_texture(info.clone())).collect();
    let wants = |r: &mut Residency, z: f32| {
        for (i, &h) in hs.iter().enumerate() {
            let d = 2.0 + i as f32 - z;
            r.want(h, wanted_level(d, FOV, 1080, 1.0, 32.0), d);
        }
    };
    // The budget sits 3 % below what the scene wants.
    wants(&mut r, 0.0);
    r.update(0.0);
    let base = info.base_bytes() * 80;
    r.budget = base + wanted_bytes(&r) * 97 / 100;
    let mut t = 0.0;
    let mut after_5s = None;
    for frame in 0..60 * 60 {
        // Back and forth by 1 m every second.
        let z = if (frame / 60) % 2 == 0 { 0.0 } else { 1.0 };
        wants(&mut r, z);
        let plan = r.update(t);
        deliver(&mut r, &plan, t);
        assert!(r.stats().texture_memory <= r.pool());
        if frame == 5 * 60 {
            after_5s = Some(r.stats().arrived_bytes);
        }
        t += 1.0 / FPS;
    }
    let read = r.stats().arrived_bytes - after_5s.unwrap();
    assert!(read < 5_000_000, "{read} bytes read after the first 5 s");
    assert!(
        r.stats().coarsened > 0,
        "the scene sits at the pool's limit"
    );
}
