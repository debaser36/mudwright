use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::Vec3;
use mudwright_ecs::{Phase, Schedule, ScheduleBuilder, Transform, World};
use mudwright_physics::{BodyKind, CollisionAsset, Layers, MovementIntent, Pose, Shape};

use super::*;
use crate::access::lend;
use crate::ids::placed_id;
use crate::npc::{FullySimulated, Npc};
use crate::physics::{Player, register_physics};
use crate::state::{WorldState, capture, decode_body, encode_body, install, schema_of};
use crate::testkit::*;

const TICK: f32 = 1.0 / 60.0;
const PLAYER: u64 = 1;

/// A 1 × 0.4 × 1 m crate resting at `x`, a lift at the origin of the far corner, and nothing
/// else, in the area `yard`.
fn yard(crate_at: Vec3, lift_at: Vec3) -> String {
    let at = |p: Vec3| format!("[{}, {}, {}]", p.x, p.y, p.z);
    let entities = [
        format!(
            "{{ id = \"crate\", position = {}, components = {{ dynamic_body = {{}} }} }}",
            at(crate_at)
        ),
        format!(
            "{{ id = \"lift\", position = {}, components = {{ moving_platform = {{ crush = false }} }} }}",
            at(lift_at)
        ),
    ];
    place("yard", 0.0, "", &entities.join(", "), "tex/shared")
}

fn collision(path: &str, kind: BodyKind, half_extents: Vec3) -> BodyCollision {
    let asset = CollisionAsset {
        parts: vec![(Pose::IDENTITY, Shape::Box { half_extents })],
        hull: None,
        surface: None,
    };
    BodyCollision {
        asset: AssetId::of(path),
        parts: asset.parts_for(kind).into(),
        surface: None,
    }
}

/// A static floor whose top is at height 0, 60 m across.
fn floor(w: &mut PhysicsWorld) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("floor.glb"),
    };
    let shape = Shape::Box {
        half_extents: Vec3::new(30.0, 0.1, 30.0),
    };
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        Pose::at(Vec3::new(0.0, -0.1, 0.0)),
        shape,
        Layer::WORLD,
        owner,
    ))
    .unwrap();
}

/// How fast the test code lifts each moving platform, in m/s.
struct LiftSpeed(f32);

/// The test code that moves platforms: before P1, it sets each one's target a tick's rise
/// above where it is.
fn lift(world: &mut World) {
    let speed = world.resource::<LiftSpeed>().0;
    let lifts: Vec<Entity> = world
        .query::<(Entity, &MovingPlatform)>()
        .map(|(e, _)| e)
        .collect();
    for e in lifts {
        if let Some(mut t) = world.get_mut::<Transform>(e) {
            t.translation.y += speed * TICK;
        }
    }
}

/// The crushed events the test code saw.
#[derive(Default)]
struct Crushes(Vec<PlatformCrushed>);

/// A world with the yard, physics over a floor, and the test code moving the lift; with
/// `state`, loaded from that save.
struct Sim {
    f: Fixture,
    schedule: Schedule,
}

impl Sim {
    fn new(content: &str, lift_speed: f32) -> Self {
        Self::build(content, lift_speed, None)
    }

    fn build(content: &str, lift_speed: f32, state: Option<&WorldState>) -> Self {
        let mut b = ScheduleBuilder::new();
        let mut f = Fixture::new_with(content, |w| {
            w.insert_resource(LiftSpeed(lift_speed));
            b.add(Phase::Tick, "lift", |world, _| lift(world));
            let mut p = PhysicsWorld::new(Layers::new(), TICK);
            floor(&mut p);
            register_physics(w, &mut b, p);
            w.insert_resource(Crushes::default());
            b.add(Phase::Tick, "crushes", |world, cx| {
                let seen: Vec<PlatformCrushed> = cx.read_events(world).iter().copied().collect();
                world.resource_mut::<Crushes>().0.extend(seen);
            });
        });
        let schedule = b.build(&mut f.world);
        if let Some(state) = state {
            let table = f.tables["vale"].clone();
            let warnings = install(state, &mut f.world, &mut f.streaming, &table);
            assert!(warnings.is_empty(), "{warnings:?}");
        }
        f.update(0.0);
        f.settle();
        let mut s = Self { f, schedule };
        let (crate_, lift) = (s.placed("crate"), s.placed("lift"));
        let half = Vec3::new(0.5, 0.2, 0.5);
        s.f.world.insert(
            crate_,
            collision("models/crate#collision", BodyKind::Dynamic, half),
        );
        let deck = Vec3::new(1.0, 0.1, 1.0);
        s.f.world.insert(
            lift,
            collision("models/lift#collision", BodyKind::Kinematic, deck),
        );
        s
    }

    fn tick(&mut self) {
        let schedule = &mut self.schedule;
        lend(&mut self.f.world, &mut self.f.streaming, |w| {
            for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
                schedule.run_phase(w, phase);
            }
        });
    }

    fn ticks(&mut self, n: usize) {
        for _ in 0..n {
            self.tick();
        }
    }

    fn placed(&self, name: &str) -> Entity {
        self.f.streaming.entities[&placed_id("yard", name)]
    }

    fn player(&mut self, at: Vec3) -> Entity {
        let t = Transform::from_translation(at);
        self.f.streaming.spawn_player(&mut self.f.world, PLAYER, t)
    }

    fn the_player(&self) -> Entity {
        self.f
            .world
            .query::<(Entity, &Player)>()
            .map(|(e, _)| e)
            .next()
            .unwrap()
    }

    fn at(&self, e: Entity) -> Vec3 {
        self.f.world.get::<Transform>(e).unwrap().translation
    }

    fn physics(&self) -> impl std::ops::Deref<Target = Physics> + '_ {
        self.f.world.resource::<Physics>()
    }

    /// The crushed events since the last call.
    fn crushed(&mut self) -> Vec<PlatformCrushed> {
        std::mem::take(&mut self.f.world.resource_mut::<Crushes>().0)
    }

    /// Saves the world, and loads the save into a new world of `content`.
    fn round_trip(&self, content: &str) -> Self {
        let schema = schema_of(&self.f.world);
        let state = capture(&self.f.world, &self.f.streaming, "vale", PLAYER + 1);
        let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
        let speed = self.f.world.resource::<LiftSpeed>().0;
        Self::build(content, speed, Some(&decoded))
    }
}

// req: ENG-PHYS-034
#[test]
fn a_loaded_save_continues_a_sliding_crate_and_a_jump_within_1_cm() {
    let content = yard(Vec3::new(-10.0, 0.2, 0.0), Vec3::new(20.0, 0.0, 20.0));
    let mut s = Sim::new(&content, 0.0);
    let player = s.player(Vec3::new(0.0, 0.0, -5.0));
    s.tick();
    // The crate slides along x, and the player jumps.
    let crate_ = s.placed("crate");
    let body = s.physics().loose_body(crate_).unwrap();
    s.f.world.resource_mut::<Physics>().world.set_velocity(
        body,
        Vec3::new(6.0, 0.0, 0.0),
        Vec3::ZERO,
    );
    let jump = MovementIntent {
        jump: true,
        ..MovementIntent::default()
    };
    s.f.world.insert(player, jump);
    s.ticks(8);
    let motion = s.f.world.get::<CharacterMotion>(player).unwrap().clone();
    assert_eq!(motion.mode(), MovementMode::Falling, "mid-jump");
    assert!(motion.vertical_speed > 1.0, "{motion:?}");
    let v = *s.f.world.get::<Velocity>(crate_).unwrap();
    assert!(v.linear.x > 4.0 && v.angular.length() < 1.0e-3, "{v:?}");
    let mut loaded = s.round_trip(&content);
    s.ticks(30);
    loaded.ticks(30);
    let (crate_l, player_l) = (loaded.placed("crate"), loaded.the_player());
    let (want, got) = (s.at(crate_), loaded.at(crate_l));
    assert!(want.x > -10.0 + 2.0, "the crate slid: {want}");
    assert!(
        got.distance(want) < 0.01,
        "crate at {got}, {want} without the load"
    );
    let (want, got) = (s.at(player), loaded.at(player_l));
    assert!(want.y > 0.2, "the player is still in the air: {want}");
    assert!(
        got.distance(want) < 0.01,
        "player at {got}, {want} without the load"
    );
}

// req: ENG-PHYS-034
#[test]
fn a_loose_object_s_velocity_goes_when_it_sleeps_and_a_capsule_s_motion_when_it_goes() {
    let content = yard(Vec3::new(0.0, 0.2, 0.0), Vec3::new(20.0, 0.0, 20.0));
    let mut s = Sim::new(&content, 0.0);
    let crate_ = s.placed("crate");
    s.ticks(2);
    assert!(s.f.world.has::<Velocity>(crate_), "awake at first");
    s.ticks(600);
    let body = s.physics().loose_body(crate_).unwrap();
    assert_eq!(s.physics().world.is_sleeping(body), Some(true));
    assert!(
        !s.f.world.has::<Velocity>(crate_),
        "asleep: nothing to save"
    );
    // An NPC that leaves full simulation keeps no motion for its next capsule.
    let npc = s.f.world.spawn();
    s.f.world.insert(npc, crate::stream::Persistent(77));
    s.f.world
        .insert(npc, Transform::from_translation(Vec3::new(3.0, 2.0, 3.0)));
    s.f.world.insert(npc, Npc);
    s.f.world.insert(npc, FullySimulated);
    s.ticks(3);
    let motion = s.f.world.get::<CharacterMotion>(npc).unwrap().clone();
    assert_eq!(motion.mode(), MovementMode::Falling);
    s.f.world.remove::<FullySimulated>(npc);
    s.tick();
    assert!(!s.f.world.has::<CharacterMotion>(npc));
}

// req: ENG-PHYS-072
#[test]
fn a_loaded_save_has_a_lift_moving_at_2_m_s_at_the_same_transform_and_velocity() {
    let content = yard(Vec3::new(-10.0, 0.2, 0.0), Vec3::new(5.0, 0.0, 5.0));
    let mut s = Sim::new(&content, 2.0);
    let lift = s.placed("lift");
    // Halfway up a 10 m shaft.
    s.ticks(150);
    let saved = *s.f.world.get::<Transform>(lift).unwrap();
    assert!((saved.translation.y - 5.0).abs() < 1.0e-3, "{saved:?}");
    let v = *s.f.world.get::<Velocity>(lift).unwrap();
    assert!(
        (v.linear - Vec3::new(0.0, 2.0, 0.0)).length() < 1.0e-3,
        "{v:?}"
    );
    let mut l = s.round_trip(&content);
    let lift = l.placed("lift");
    let t = *l.f.world.get::<Transform>(lift).unwrap();
    assert!(t.translation.distance(saved.translation) < 0.001, "{t:?}");
    assert!(t.rotation.angle_between(saved.rotation) < 1.0e-4);
    assert_eq!(*l.f.world.get::<Velocity>(lift).unwrap(), v);
    // Its body is made in the first tick, at the target the test code set from there, and
    // moves on at 2 m/s.
    l.ticks(2);
    let body = l.physics().platform_body(lift).unwrap();
    let pose = l.physics().world.pose(body).unwrap();
    let next = saved.translation + Vec3::Y * (2.0 * 2.0 * TICK);
    assert!(pose.position.distance(next) < 0.001, "{pose:?}");
    assert_eq!(l.at(lift), pose.position);
    let v = *l.f.world.get::<Velocity>(lift).unwrap();
    assert!(
        (v.linear - Vec3::new(0.0, 2.0, 0.0)).length() < 1.0e-3,
        "{v:?}"
    );
}

// req: ENG-PHYS-078, ENG-PHYS-079
#[test]
fn a_moving_platform_entity_reports_blocked_in_stop_mode_and_crushes_in_crush_mode() {
    let content = yard(Vec3::new(5.0, 0.2, 5.0), Vec3::new(5.0, 1.5, 5.0));
    // The lift's deck is 0.1 m thick around its position: it descends onto the crate.
    let mut s = Sim::new(&content, -4.0);
    let lift = s.placed("lift");
    s.ticks(30);
    assert!(s.physics().platform_blocked(lift), "it stops at the crate");
    let bottom = s.at(lift).y;
    assert!((bottom - 0.5).abs() < 0.05, "on the crate's top: {bottom}");
    // In crush mode it goes down to its target and pins the crate.
    s.f.world.get_mut::<MovingPlatform>(lift).unwrap().crush = true;
    s.crushed();
    s.ticks(5);
    assert!(!s.physics().platform_blocked(lift));
    let crushed = s.crushed();
    let pinned = s.placed("crate");
    assert_eq!(
        crushed,
        [PlatformCrushed {
            platform: lift,
            pinned
        }]
    );
}

// req: ENG-PHYS-033
#[test]
fn two_runs_of_the_same_ticks_give_identical_transforms_and_velocities() {
    let content = yard(Vec3::new(0.0, 3.0, 0.0), Vec3::new(4.0, 0.0, 0.0));
    let run = || {
        let mut s = Sim::new(&content, 1.0);
        let player = s.player(Vec3::new(-3.0, 0.0, 0.0));
        let mut npcs = Vec::new();
        for (id, x) in [(40, 3.0), (41, -0.5)] {
            let e = s.f.world.spawn();
            s.f.world.insert(e, crate::stream::Persistent(id));
            s.f.world
                .insert(e, Transform::from_translation(Vec3::new(x, 0.0, 2.0)));
            s.f.world.insert(e, Npc);
            s.f.world.insert(e, FullySimulated);
            let toward = Vec3::new(if x > 0.0 { -3.0 } else { 3.0 }, 0.0, 0.0);
            s.f.world.insert(
                e,
                MovementIntent {
                    velocity: toward,
                    ..MovementIntent::default()
                },
            );
            npcs.push(e);
        }
        let (crate_, lift) = (s.placed("crate"), s.placed("lift"));
        let mut trace = Vec::new();
        for tick in 0..300 {
            let walk = MovementIntent {
                velocity: Vec3::new(4.0, 0.0, 0.0),
                jump: tick % 50 == 0,
                ..MovementIntent::default()
            };
            s.f.world.insert(player, walk);
            s.tick();
            for e in [player, npcs[0], npcs[1], crate_, lift] {
                let t = *s.f.world.get::<Transform>(e).unwrap();
                let v = s.f.world.get::<Velocity>(e).map(|v| *v);
                let m = s.f.world.get::<CharacterMotion>(e).map(|m| m.clone());
                trace.push(format!("{t:?} {v:?} {m:?}"));
            }
        }
        trace
    };
    let (a, b) = (run(), run());
    assert_eq!(a.len(), b.len());
    for (i, (a, b)) in a.iter().zip(&b).enumerate() {
        assert_eq!(a, b, "tick {}, entity {}", i / 5, i % 5);
    }
    // Something moved: the crate fell, the lift rose, the characters met.
    assert_ne!(a[0], a[a.len() - 5]);
}
