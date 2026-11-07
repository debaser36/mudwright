//! The hierarchy, the transform components, and transform propagation (ENG-CORE, Hierarchy).
//! A frame is simulated as the frame sequence runs it: per tick the previous-transform copy
//! and the three per-tick phases, then the render-extract phase.

use std::cell::RefCell;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Mutex, Once};

use log::{Level, Log, Metadata, Record};
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{
    Children, Context, Entity, Parent, Phase, PreviousTransform, Schedule, ScheduleBuilder,
    TRANSFORM_PROPAGATION, TRANSFORM_PROPAGATION_LATE, Teleported, Transform, World,
    WorldTransform, add_transform_propagation,
};

fn world() -> World {
    let mut w = World::new();
    w.end_startup();
    w
}

fn at(x: f32) -> Transform {
    Transform::from_translation(Vec3::new(x, 0.0, 0.0))
}

fn world_x(w: &World, e: Entity) -> f32 {
    w.get::<WorldTransform>(e).unwrap().get().translation.x
}

/// Spawns an entity with a `Transform`, attached to `parent` if given.
fn spawn_at(w: &mut World, x: f32, parent: Option<Entity>) -> Entity {
    let e = w.spawn();
    w.insert(e, at(x));
    if let Some(p) = parent {
        w.attach(e, p);
    }
    e
}

fn panic_message(f: impl FnOnce()) -> String {
    let err = catch_unwind(AssertUnwindSafe(f)).expect_err("expected a panic");
    err.downcast_ref::<String>()
        .cloned()
        .or_else(|| err.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default()
}

/// A world with the engine's propagation systems and optional test systems.
struct Sim {
    s: Schedule,
    w: World,
}

impl Sim {
    fn new(extra: impl FnOnce(&mut ScheduleBuilder)) -> Self {
        let mut w = world();
        let mut b = ScheduleBuilder::new();
        add_transform_propagation(&mut b);
        extra(&mut b);
        let s = b.build(&mut w);
        Self { s, w }
    }

    /// One tick: the previous-transform copy, `during` (as a tick system would), and the
    /// per-tick phases.
    fn tick(&mut self, during: impl FnOnce(&mut World)) {
        self.w.copy_previous_transforms();
        self.s.run_phase(&mut self.w, Phase::PreTick);
        during(&mut self.w);
        self.s.run_phase(&mut self.w, Phase::Tick);
        self.s.run_phase(&mut self.w, Phase::PostTick);
    }

    fn extract(&mut self) {
        self.s.run_phase(&mut self.w, Phase::RenderExtract);
    }

    /// A frame of one tick that does nothing.
    fn frame(&mut self) {
        self.tick(|_| {});
        self.extract();
    }
}

// req: ENG-CORE-017
#[test]
fn despawning_an_entity_despawns_its_descendants() {
    let mut w = world();
    let root = spawn_at(&mut w, 0.0, None);
    let mids: Vec<Entity> = (0..3).map(|_| spawn_at(&mut w, 1.0, Some(root))).collect();
    let leaves: Vec<Entity> = mids
        .iter()
        .flat_map(|&m| {
            [
                spawn_at(&mut w, 1.0, Some(m)),
                spawn_at(&mut w, 1.0, Some(m)),
            ]
        })
        .collect();
    assert_eq!(w.entity_count(), 10);
    let kept = leaves[0];
    w.detach(kept);
    w.despawn(root);
    assert!(!w.is_alive(root) && mids.iter().all(|&m| !w.is_alive(m)));
    assert!(leaves[1..].iter().all(|&l| !w.is_alive(l)));
    assert!(w.is_alive(kept));
    assert_eq!(w.parent(kept), None);
    assert_eq!(w.entity_count(), 1);
}

// req: ENG-CORE-017
#[test]
fn a_chain_of_100_000_propagates_teleports_and_despawns() {
    const N: usize = 100_000;
    let start = std::time::Instant::now();
    let chain: Rc<RefCell<Vec<Entity>>> = Rc::default();
    let out = chain.clone();
    let mut sim = Sim::new(|b| {
        b.add(
            Phase::Tick,
            "chain_builder",
            move |w: &mut World, ctx: &mut Context<'_>| {
                if !out.borrow().is_empty() {
                    return;
                }
                let mut commands = ctx.commands(w);
                let mut above: Option<Entity> = None;
                for _ in 0..N {
                    let e = commands.spawn();
                    commands.insert(e, at(1.0));
                    if let Some(p) = above {
                        commands.attach(e, p);
                    }
                    above = Some(e);
                    out.borrow_mut().push(e);
                }
            },
        );
    });
    sim.frame();
    let chain = chain.borrow().clone();
    assert_eq!(sim.w.entity_count(), N);
    assert!((world_x(&sim.w, chain[N - 1]) - N as f32).abs() < 1.0);
    sim.tick(|w| w.teleport(chain[0], at(-5.0)));
    assert!(sim.w.has::<Teleported>(chain[N - 1]));
    assert!((world_x(&sim.w, chain[N - 1]) - (N as f32 - 6.0)).abs() < 1.0);
    sim.w.despawn(chain[0]);
    assert_eq!(sim.w.entity_count(), 0);
    // The Accept's bound is for the reference machine; any slower machine meeting it is fine.
    assert!(
        start.elapsed() < std::time::Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}

/// A logger that keeps the warnings.
/// Each warning with the thread that logged it, so a test counts only its own.
struct Warnings(Mutex<Vec<(std::thread::ThreadId, String)>>);

static WARNINGS: Warnings = Warnings(Mutex::new(Vec::new()));

impl Log for Warnings {
    fn enabled(&self, m: &Metadata<'_>) -> bool {
        m.level() <= Level::Warn
    }

    fn log(&self, r: &Record<'_>) {
        if r.level() <= Level::Warn {
            let thread = std::thread::current().id();
            self.0.lock().unwrap().push((thread, r.args().to_string()));
        }
    }

    fn flush(&self) {}
}

/// The warnings this thread logged.
fn warnings() -> Vec<String> {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        log::set_logger(&WARNINGS).unwrap();
        log::set_max_level(log::LevelFilter::Warn);
    });
    let me = std::thread::current().id();
    WARNINGS
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|(t, _)| *t == me)
        .map(|(_, w)| w.clone())
        .collect()
}

// req: ENG-CORE-018
#[test]
fn a_cyclic_reparent_panics_directly_and_is_skipped_buffered() {
    let mut w = world();
    let grandparent = spawn_at(&mut w, 0.0, None);
    let parent = spawn_at(&mut w, 0.0, Some(grandparent));
    let child = spawn_at(&mut w, 0.0, Some(parent));
    let msg = panic_message(|| w.attach(grandparent, child));
    assert!(msg.contains(&format!("{grandparent:?}")), "{msg}");
    assert!(msg.contains(&format!("{child:?}")), "{msg}");

    let mut w = world();
    let grandparent = spawn_at(&mut w, 0.0, None);
    let parent = spawn_at(&mut w, 0.0, Some(grandparent));
    let child = spawn_at(&mut w, 0.0, Some(parent));
    let unrelated = spawn_at(&mut w, 0.0, None);
    let before = warnings().len();
    let mut b = ScheduleBuilder::new();
    b.add(
        Phase::Tick,
        "reparenter",
        move |w: &mut World, ctx: &mut Context<'_>| {
            let mut commands = ctx.commands(w);
            commands.attach(grandparent, child);
            commands.attach(unrelated, child);
        },
    );
    b.build(&mut w).run_phase(&mut w, Phase::Tick);
    let new = warnings()[before..].to_vec();
    assert_eq!(new.len(), 1, "{new:?}");
    assert!(new[0].contains(&format!("{grandparent:?}")) && new[0].contains(&format!("{child:?}")));
    assert_eq!(w.parent(grandparent), None, "skipped");
    assert_eq!(
        w.parent(unrelated),
        Some(child),
        "the unrelated one succeeds"
    );
}

/// SplitMix64: a small seeded generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }

    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
}

/// The hierarchy the operations should produce, kept independently of the world.
#[derive(Default)]
struct Model {
    alive: Vec<Entity>,
    parent: HashMap<Entity, Entity>,
    children: HashMap<Entity, Vec<Entity>>,
}

impl Model {
    fn is_ancestor_or_self(&self, a: Entity, mut e: Entity) -> bool {
        loop {
            if e == a {
                return true;
            }
            match self.parent.get(&e) {
                Some(&p) => e = p,
                None => return false,
            }
        }
    }

    fn unlink(&mut self, e: Entity) {
        if let Some(p) = self.parent.remove(&e) {
            let list = self.children.get_mut(&p).unwrap();
            list.retain(|&c| c != e);
        }
    }

    /// Applies an attach; returns false if it would form a cycle.
    fn attach(&mut self, c: Entity, p: Entity) -> bool {
        if self.parent.get(&c) == Some(&p) {
            return true;
        }
        if self.is_ancestor_or_self(c, p) {
            return false;
        }
        self.unlink(c);
        self.parent.insert(c, p);
        self.children.entry(p).or_default().push(c);
        true
    }

    fn despawn(&mut self, e: Entity) {
        self.unlink(e);
        let mut stack = vec![e];
        while let Some(x) = stack.pop() {
            self.alive.retain(|&a| a != x);
            self.parent.remove(&x);
            stack.extend(self.children.remove(&x).unwrap_or_default());
        }
    }
}

// req: ENG-CORE-035
#[test]
fn parent_and_children_always_agree() {
    let mut rng = Rng(35);
    let mut w = world();
    let mut model = Model::default();
    let batch: Rc<RefCell<Vec<(u8, usize, usize)>>> = Rc::default();
    let picks = batch.clone();
    let mut b = ScheduleBuilder::new();
    // Each buffered op picks entities from the model's list as it stood at recording.
    let model = Rc::new(RefCell::new(std::mem::take(&mut model)));
    let m = model.clone();
    b.add(
        Phase::Tick,
        "buffered_ops",
        move |w: &mut World, ctx: &mut Context<'_>| {
            let mut commands = ctx.commands(w);
            let mut m = m.borrow_mut();
            for (op, i, j) in picks.borrow_mut().drain(..) {
                let n = m.alive.len();
                if op == 0 || n < 2 {
                    let e = commands.spawn();
                    m.alive.push(e);
                    continue;
                }
                let (c, p) = (m.alive[i % n], m.alive[j % n]);
                match op {
                    1 => {
                        commands.despawn(c);
                        m.despawn(c);
                    }
                    2 => {
                        commands.attach(c, p);
                        m.attach(c, p);
                    }
                    _ => {
                        commands.detach(c);
                        m.unlink(c);
                    }
                }
            }
        },
    );
    let mut s = b.build(&mut w);

    for round in 0..100 {
        if round % 2 == 0 {
            // 100 direct operations.
            for _ in 0..100 {
                let mut m = model.borrow_mut();
                let n = m.alive.len();
                let op = rng.below(10);
                if op < 3 || n < 2 {
                    let e = w.spawn();
                    m.alive.push(e);
                    continue;
                }
                let (c, p) = (m.alive[rng.below(n)], m.alive[rng.below(n)]);
                match op {
                    3 => {
                        w.despawn(c);
                        m.despawn(c);
                    }
                    4..=7 => {
                        if !m.is_ancestor_or_self(c, p) || m.parent.get(&c) == Some(&p) {
                            w.attach(c, p);
                            m.attach(c, p);
                        }
                    }
                    _ => {
                        w.detach(c);
                        m.unlink(c);
                    }
                }
            }
        } else {
            // 100 buffered operations, flushed at the end of the phase.
            let mut picks = batch.borrow_mut();
            for _ in 0..100 {
                let op = match rng.below(10) {
                    0..=2 => 0,
                    3 => 1,
                    4..=7 => 2,
                    _ => 3,
                };
                picks.push((op, rng.below(1 << 20), rng.below(1 << 20)));
            }
            drop(picks);
            s.run_phase(&mut w, Phase::Tick);
        }

        let m = model.borrow();
        assert_eq!(w.entity_count(), m.alive.len());
        for &e in &m.alive {
            assert!(w.is_alive(e));
            assert_eq!(w.parent(e), m.parent.get(&e).copied(), "parent of {e:?}");
            let expected = m.children.get(&e).cloned().unwrap_or_default();
            assert_eq!(
                w.children(e),
                expected,
                "children of {e:?}, in attach order"
            );
            if let Some(p) = w.parent(e) {
                assert!(w.children(p).contains(&e));
            }
            for c in w.children(e) {
                assert!(w.is_alive(c));
                assert_eq!(w.parent(c), Some(e));
            }
        }
    }
}

// req: ENG-CORE-036
#[test]
fn inserting_or_removing_hierarchy_components_directly_panics() {
    let mut w = world();
    let parent = w.spawn();
    let child = w.spawn();
    let other = w.spawn();
    w.attach(child, parent);
    let copied = *w.get::<Parent>(child).unwrap();
    let msg = panic_message(|| {
        w.insert(other, copied);
    });
    assert!(msg.contains("`parent`"), "{msg}");
    assert_eq!(w.parent(other), None);

    let mut b = ScheduleBuilder::new();
    b.add(
        Phase::Tick,
        "remover",
        move |w: &mut World, ctx: &mut Context<'_>| {
            ctx.commands(w).remove::<Children>(parent);
        },
    );
    let mut s = b.build(&mut w);
    let msg = panic_message(|| s.run_phase(&mut w, Phase::Tick));
    assert!(msg.contains("`children`"), "{msg}");
    assert_eq!(w.children(parent), [child], "nothing was flushed");
}

/// The entities among `es` that carry the teleported mark.
fn marked(w: &World, es: &[Entity]) -> Vec<bool> {
    es.iter().map(|&e| w.has::<Teleported>(e)).collect()
}

/// A three-level hierarchy, root first.
fn three_levels(w: &mut World) -> Vec<Entity> {
    let root = spawn_at(w, 0.0, None);
    let mid = spawn_at(w, 1.0, Some(root));
    let leaf = spawn_at(w, 1.0, Some(mid));
    vec![root, mid, leaf]
}

// req: ENG-CORE-042
#[test]
fn the_teleported_mark_lasts_until_the_next_previous_transform_copy() {
    type Op = Box<dyn Fn(&mut World, &[Entity])>;
    // Each case: the setup's entities, the operation, and which entities it should mark.
    let cases: Vec<(&str, Op)> = vec![
        (
            "spawn with a transform",
            Box::new(|w, es| {
                w.insert(es[0], at(1.0));
            }),
        ),
        (
            "first transform on an existing entity",
            Box::new(|w, es| {
                w.insert(es[1], at(2.0));
            }),
        ),
        ("attach", Box::new(|w, es| w.attach(es[2], es[5]))),
        ("re-parent", Box::new(|w, es| w.attach(es[2], es[6]))),
        ("teleport", Box::new(|w, es| w.teleport(es[2], at(9.0)))),
    ];
    for in_tick in [true, false] {
        for (name, op) in &cases {
            let mut sim = Sim::new(|_| {});
            let w = &mut sim.w;
            // 0: spawned bare, 1: existing bare, 2..=4: a hierarchy, 5 and 6: parents.
            let a = w.spawn();
            let b = w.spawn();
            let h = three_levels(w);
            let p = spawn_at(w, 5.0, None);
            let q = spawn_at(w, 7.0, None);
            let es = vec![a, b, h[0], h[1], h[2], p, q];
            if *name == "re-parent" {
                w.attach(h[0], p);
            }
            sim.frame();
            assert_eq!(
                marked(&sim.w, &es),
                [false; 7],
                "{name}: cleared by the copy"
            );
            let expected = match *name {
                "spawn with a transform" => [true, false, false, false, false, false, false],
                "first transform on an existing entity" => {
                    [false, true, false, false, false, false, false]
                }
                _ => [false, false, true, true, true, false, false],
            };
            if in_tick {
                sim.tick(|w| op(w, &es));
                sim.extract();
                assert_eq!(marked(&sim.w, &es), expected, "{name} in a tick");
            } else {
                op(&mut sim.w, &es);
                for _ in 0..3 {
                    sim.extract();
                    assert_eq!(marked(&sim.w, &es), expected, "{name} without ticks");
                }
            }
            sim.frame();
            assert_eq!(
                marked(&sim.w, &es),
                [false; 7],
                "{name}: cleared by the next copy"
            );
        }
    }

    // Writing `Transform` directly and spawning without one mark nothing.
    let mut sim = Sim::new(|_| {});
    let e = spawn_at(&mut sim.w, 0.0, None);
    sim.frame();
    sim.w.get_mut::<Transform>(e).unwrap().translation.x = 50.0;
    let bare = sim.w.spawn();
    sim.extract();
    assert_eq!(marked(&sim.w, &[e, bare]), [false, false]);

    // A middle entity without a `Transform` passes the mark on without carrying it.
    let mut sim = Sim::new(|_| {});
    let w = &mut sim.w;
    let root = spawn_at(w, 0.0, None);
    let mid = w.spawn();
    w.attach(mid, root);
    let leaf = spawn_at(w, 1.0, Some(mid));
    sim.frame();
    sim.w.teleport(root, at(3.0));
    assert_eq!(marked(&sim.w, &[root, mid, leaf]), [true, false, true]);
    sim.frame();
    sim.w.detach(mid);
    assert_eq!(marked(&sim.w, &[root, mid, leaf]), [false, false, true]);
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-4
}

// req: ENG-CORE-044
#[test]
fn detach_keeps_the_world_transform_and_attach_the_local_one() {
    let mut sim = Sim::new(|_| {});
    let parent = spawn_at(&mut sim.w, 10.0, None);
    let child = spawn_at(&mut sim.w, 2.0, Some(parent));
    sim.frame();
    assert!(close(world_x(&sim.w, child), 12.0));
    sim.w.detach(child);
    sim.frame();
    assert!(close(world_x(&sim.w, child), 12.0));
    assert!(close(
        sim.w.get::<Transform>(child).unwrap().translation.x,
        12.0
    ));

    // Attached to a parent 5 m from the origin, it composes with the new parent's.
    let other = spawn_at(&mut sim.w, 5.0, None);
    sim.w.attach(child, other);
    sim.frame();
    assert!(close(world_x(&sim.w, child), 17.0));

    // A parent that moves 3 m in the tick in which its child is detached, before propagation.
    sim.tick(|w| {
        w.get_mut::<Transform>(other).unwrap().translation.x += 3.0;
        w.detach(child);
    });
    assert!(close(world_x(&sim.w, child), 20.0));

    // Detaching a child without a `Transform` moves its descendants by the parent's 10 m.
    let mid = sim.w.spawn();
    sim.w.attach(mid, parent);
    let below = spawn_at(&mut sim.w, 1.0, Some(mid));
    sim.frame();
    assert!(close(world_x(&sim.w, below), 11.0));
    sim.w.detach(mid);
    assert!(sim.w.has::<Teleported>(below));
    sim.extract();
    assert!(close(world_x(&sim.w, below), 1.0));
}

// req: ENG-CORE-057
#[test]
fn inserting_transform_brings_its_world_and_previous_transforms() {
    let mut w = world();
    let parent = spawn_at(&mut w, 10.0, None);
    let child = w.spawn();
    w.attach(child, parent);
    w.insert(child, at(1.0));
    assert!(close(world_x(&w, child), 11.0));
    let previous = w.get::<PreviousTransform>(child).unwrap().get();
    assert!(close(previous.translation.x, 11.0));
    w.copy_previous_transforms();
    w.insert(child, at(2.0));
    assert!(!w.has::<Teleported>(child), "a second insert marks nothing");
    assert_eq!(*w.get::<Transform>(child).unwrap(), at(2.0));
    w.remove::<Transform>(child);
    assert!(!w.has::<WorldTransform>(child) && !w.has::<PreviousTransform>(child));
}

/// Hand-written f64 transforms, independent of the engine's math.
#[derive(Clone, Copy)]
struct F64 {
    t: [f64; 3],
    q: [f64; 4], // x, y, z, w
    s: f64,
}

impl F64 {
    fn of(t: &Transform) -> Self {
        let q = t.rotation;
        Self {
            t: [
                t.translation.x as f64,
                t.translation.y as f64,
                t.translation.z as f64,
            ],
            q: [q.x as f64, q.y as f64, q.z as f64, q.w as f64],
            s: t.scale as f64,
        }
    }

    fn qmul(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
        let [ax, ay, az, aw] = a;
        let [bx, by, bz, bw] = b;
        [
            aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz,
        ]
    }

    fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
        let p = Self::qmul(
            Self::qmul(q, [v[0], v[1], v[2], 0.0]),
            [-q[0], -q[1], -q[2], q[3]],
        );
        [p[0], p[1], p[2]]
    }

    /// The rotation angle between two quaternions, robust near zero: 2·atan2(|v|, |w|) of
    /// the relative rotation, after normalizing both.
    fn angle_between(a: [f64; 4], b: [f64; 4]) -> f64 {
        let norm = |q: [f64; 4]| {
            let n = q.iter().map(|x| x * x).sum::<f64>().sqrt();
            q.map(|x| x / n)
        };
        let (a, b) = (norm(a), norm(b));
        let d = Self::qmul([-a[0], -a[1], -a[2], a[3]], b);
        let v = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
        2.0 * v.atan2(d[3].abs())
    }

    fn compose(&self, c: &Self) -> Self {
        let r = Self::rotate(self.q, [c.t[0] * self.s, c.t[1] * self.s, c.t[2] * self.s]);
        Self {
            t: [self.t[0] + r[0], self.t[1] + r[1], self.t[2] + r[2]],
            q: Self::qmul(self.q, c.q),
            s: self.s * c.s,
        }
    }
}

// req: ENG-CORE-019
#[test]
fn a_world_transform_is_the_composition_of_its_ancestors() {
    let mut rng = Rng(19);
    let random = |rng: &mut Rng| {
        let axis = Vec3::new(
            rng.range(-1.0, 1.0) as f32,
            rng.range(-1.0, 1.0) as f32,
            rng.range(-1.0, 1.0) as f32,
        )
        .normalize_or(Vec3::X);
        Transform {
            translation: Vec3::new(
                rng.range(-10.0, 10.0) as f32,
                rng.range(-10.0, 10.0) as f32,
                rng.range(-10.0, 10.0) as f32,
            ),
            rotation: Quat::from_axis_angle(axis, rng.range(-3.1, 3.1) as f32),
            scale: rng.range(0.8, 1.25) as f32,
        }
    };
    let mut sim = Sim::new(|_| {});
    // 1,000 entities, 5 levels: 8 roots, each level 5 times wider than the last until 1,000.
    let mut levels: Vec<Vec<Entity>> =
        vec![(0..8).map(|_| spawn_at(&mut sim.w, 0.0, None)).collect()];
    let mut count = 8;
    for depth in 1..5 {
        let mut level = Vec::new();
        let width = [0, 40, 100, 250, 602][depth];
        for i in 0..width {
            let parent = levels[depth - 1][i % levels[depth - 1].len()];
            level.push(spawn_at(&mut sim.w, 0.0, Some(parent)));
        }
        count += width;
        levels.push(level);
    }
    assert_eq!(count, 1_000);
    sim.frame();
    let all: Vec<Entity> = levels.concat();
    let locals: Vec<Transform> = all.iter().map(|_| random(&mut rng)).collect();
    sim.tick(|w| {
        for (&e, t) in all.iter().zip(&locals) {
            *w.get_mut::<Transform>(e).unwrap() = *t;
        }
    });

    for &e in &all {
        let mut chain = vec![e];
        while let Some(p) = sim.w.parent(*chain.last().unwrap()) {
            chain.push(p);
        }
        let expected = chain.iter().rev().fold(
            F64 {
                t: [0.0; 3],
                q: [0.0, 0.0, 0.0, 1.0],
                s: 1.0,
            },
            |acc, &x| acc.compose(&F64::of(&sim.w.get::<Transform>(x).unwrap())),
        );
        let got = F64::of(&sim.w.get::<WorldTransform>(e).unwrap().get());
        let distance = (0..3)
            .map(|i| (got.t[i] - expected.t[i]).powi(2))
            .sum::<f64>()
            .sqrt();
        assert!(distance < 1e-4, "{e:?} is {distance} m off");
        let angle = F64::angle_between(got.q, expected.q);
        assert!(angle < 1e-4, "{e:?} is {angle} rad off");
        assert!(
            (got.s / expected.s - 1.0).abs() < 1e-5,
            "{e:?}'s scale is off"
        );
    }
}

// req: ENG-CORE-029
#[test]
fn render_extract_sees_changes_made_without_ticks() {
    let seen: Rc<RefCell<Vec<f32>>> = Rc::default();
    let target: Rc<RefCell<Option<Entity>>> = Rc::default();
    let (out, which) = (seen.clone(), target.clone());
    let mut sim = Sim::new(|b| {
        b.add(
            Phase::RenderExtract,
            "extract",
            move |w: &mut World, _: &mut Context<'_>| {
                if let Some(e) = *which.borrow() {
                    out.borrow_mut().push(world_x(w, e));
                }
            },
        )
        .after(TRANSFORM_PROPAGATION_LATE);
    });
    let e = spawn_at(&mut sim.w, 1.0, None);
    let far = spawn_at(&mut sim.w, 10.0, None);
    *target.borrow_mut() = Some(e);
    sim.frame();
    // Paused: a UI command re-parents the entity; the same frame extracts.
    sim.w.attach(e, far);
    sim.extract();
    assert!(close(*seen.borrow().last().unwrap(), 11.0));
}

// req: ENG-CORE-034
#[test]
fn propagation_recomputes_exactly_the_changed_and_their_descendants() {
    let counts: Rc<RefCell<Vec<(&str, usize)>>> = Rc::default();
    let mover: Rc<RefCell<Option<Entity>>> = Rc::default();
    let (post, late, m) = (counts.clone(), counts.clone(), mover.clone());
    let mut sim = Sim::new(|b| {
        b.add(
            Phase::PostTick,
            "post_counter",
            move |w: &mut World, _: &mut Context<'_>| {
                post.borrow_mut().push(("post", w.propagated_last()));
                if let Some(e) = m.borrow_mut().take() {
                    w.get_mut::<Transform>(e).unwrap().translation.y += 1.0;
                }
            },
        )
        .after(TRANSFORM_PROPAGATION);
        b.add(
            Phase::RenderExtract,
            "late_counter",
            move |w: &mut World, _: &mut Context<'_>| {
                late.borrow_mut().push(("late", w.propagated_last()));
            },
        )
        .after(TRANSFORM_PROPAGATION_LATE);
    });
    let w = &mut sim.w;
    // Three changed roots with 10, 15, and 15 descendants; the rest in other trees.
    let tree = |w: &mut World, descendants: usize| {
        let root = spawn_at(w, 1.0, None);
        let mut last = root;
        let mut leaves = Vec::new();
        for i in 0..descendants {
            let parent = if i % 2 == 0 { root } else { last };
            last = spawn_at(w, 1.0, Some(parent));
            leaves.push(last);
        }
        (root, leaves)
    };
    let (a, _) = tree(w, 10);
    let (b, _) = tree(w, 15);
    // c: a middle entity heading a chain of 5, and 9 more children.
    let c = spawn_at(w, 1.0, None);
    let mid = spawn_at(w, 1.0, Some(c));
    let mut last = mid;
    for _ in 0..5 {
        last = spawn_at(w, 1.0, Some(last));
    }
    for _ in 0..9 {
        spawn_at(w, 1.0, Some(c));
    }
    let mut others = Vec::new();
    while w.entity_count() < 1_000 {
        let (_, leaves) = tree(w, 8.min(1_000 - w.entity_count() - 1));
        others.extend(leaves);
    }
    assert_eq!(w.entity_count(), 1_000);
    sim.frame();
    counts.borrow_mut().clear();

    sim.tick(|w| {
        for e in [a, b, c] {
            w.get_mut::<Transform>(e).unwrap().translation.z += 1.0;
        }
    });
    sim.extract();
    assert_eq!(counts.borrow()[..], [("post", 43), ("late", 0)]);

    // Paused: a UI command re-parents one leaf.
    counts.borrow_mut().clear();
    let leaf = *others.last().unwrap();
    sim.w.attach(leaf, a);
    sim.extract();
    assert_eq!(counts.borrow()[..], [("late", 1)]);

    // A post-tick system after the first pass moves one leaf.
    counts.borrow_mut().clear();
    *mover.borrow_mut() = Some(leaf);
    sim.tick(|_| {});
    sim.extract();
    assert_eq!(counts.borrow()[..], [("post", 0), ("late", 1)]);

    // Removing a middle entity's `Transform`: its 5 descendants compose with its parent's.

    assert_eq!(sim.w.children(mid).len(), 1);
    let below: Vec<Entity> = {
        let mut out = Vec::new();
        let mut stack = sim.w.children(mid);
        while let Some(e) = stack.pop() {
            out.push(e);
            stack.extend(sim.w.children(e));
        }
        out
    };
    assert_eq!(below.len(), 5, "c's first descendant heads a chain of 5");
    counts.borrow_mut().clear();
    sim.w.remove::<Transform>(mid);
    sim.extract();
    assert_eq!(counts.borrow()[..], [("late", 5)]);
    let c_world = sim.w.get::<WorldTransform>(c).unwrap().get();
    let first = below[0];
    let expected = c_world.compose(&sim.w.get::<Transform>(first).unwrap());
    let got = sim.w.get::<WorldTransform>(first).unwrap().get();
    assert!((got.translation - expected.translation).length() < 1e-4);
}
