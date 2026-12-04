//! Projectiles in a world with physics and animation: their release from a bow's socket, their
//! flight, what they hit and leave, their longest flight time, hot reload, and saves.

use std::sync::Arc;

use log::Level;
use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform};
use mudwright_physics::{BodyDesc, BodyKind, Layer as BodyLayer, Owner, PhysicsWorld, Pose, Shape};
use mudwright_render::{Bone, Skeleton, Socket};

use super::super::attack::tests::{Arena, PLAYER, TICK, arena, arena_from};
use super::{Projectile, launch};
use crate::access::lend;
use crate::animation::AnimatedSkeleton;
use crate::combat::{Combat, HitEvent, HitTarget, start_attack};
use crate::items::Carrier;
use crate::physics::Physics;
use crate::state::{capture, decode_body, encode_body, schema_of};
use crate::stream::Persistent;
use crate::testkit::logs;

/// The bow socket, relative to the feet: inside the capsule, whose radius is 0.3 m.
const BOW: Vec3 = Vec3::new(0.0, 1.2, -0.1);
/// The scenery item index of a test wall.
const WALL: u32 = 7;

/// A skeleton of one bone at the feet with the bow socket on it.
fn skeleton() -> Skeleton {
    Skeleton {
        mesh: Arc::from("humanoid.glb"),
        bones: vec![Bone {
            name: "root".to_owned(),
            parent: None,
            translation: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            scale: Vec3::ONE,
            inverse_bind: Default::default(),
        }]
        .into(),
        sockets: vec![Socket {
            name: "bow".to_owned(),
            bone: "root".to_owned(),
            translation: BOW,
            rotation: Quat::IDENTITY,
        }]
        .into(),
    }
}

/// A static box of the world layer, scenery item [`WALL`].
fn wall(w: &mut PhysicsWorld, min: Vec3, max: Vec3) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: WALL,
        asset: AssetId::of("wall.glb"),
    };
    let shape = Shape::Box {
        half_extents: (max - min) * 0.5,
    };
    let desc = BodyDesc::new(
        BodyKind::Static,
        Pose::at((min + max) * 0.5),
        shape,
        BodyLayer::WORLD,
        owner,
    );
    w.add_body(desc).unwrap();
}

/// A deterministic generator of numbers in [0, 1).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
}

impl Arena {
    /// Gives `e` the bow skeleton.
    pub(crate) fn bowman(&mut self, e: Entity) {
        self.s.f.world.insert(e, AnimatedSkeleton(skeleton()));
    }

    /// Where `e`'s bow socket is.
    fn socket(&self, e: Entity) -> Vec3 {
        let t = *self.s.f.world.get::<Transform>(e).unwrap();
        t.translation + t.rotation * BOW
    }

    pub(crate) fn aim(&mut self, e: Entity, attack: &str, aim: Vec3) {
        lend(&mut self.s.f.world, &mut self.s.f.streaming, |w| {
            start_attack(w, e, attack, Some(aim))
        })
        .unwrap();
    }

    /// The projectiles in flight, with their positions.
    fn flying(&self) -> Vec<(Projectile, Vec3)> {
        self.s
            .f
            .world
            .query::<(&Projectile, &Transform)>()
            .map(|(p, t)| (p.clone(), t.translation))
            .collect()
    }

    /// Launches a projectile of `entry` from the player, released by `shoot`.
    pub(crate) fn launch(&mut self, entry: &str, from: Vec3, velocity: Vec3) {
        let def = self
            .s
            .f
            .streaming
            .definitions()
            .combat()
            .projectile(entry)
            .cloned()
            .unwrap();
        let p = self.player;
        launch(
            &mut self.s.f.world,
            (p, PLAYER),
            "shoot",
            &def,
            None,
            from,
            velocity,
        );
    }

    /// How many of `item` the carrier with persistent ID `carrier` carries.
    fn count(&self, carrier: u64, item: &str) -> u32 {
        let s = &self.s.f.streaming;
        s.stacks_in_order(&self.s.f.world, carrier, item)
            .into_iter()
            .map(|id| s.count_of(&self.s.f.world, id))
            .sum()
    }

    pub(crate) fn give(&mut self, carrier: u64, item: &str, count: i64) {
        let mut next = 700;
        let mut ids = || {
            next += 1;
            next
        };
        self.s
            .f
            .streaming
            .give(&mut self.s.f.world, &mut ids, carrier, item, count)
            .unwrap();
    }

    /// Runs `e`'s attack in progress to its end.
    pub(crate) fn finish(&mut self, e: Entity) {
        for _ in 0..30 {
            if self.window(e).is_none() {
                return;
            }
            self.s.tick();
        }
        panic!("the attack didn't end");
    }
}

/// The point where a projectile released at `from` with `velocity` first reaches the height
/// `ground`, by integrating as Projectiles says, in double precision.
fn predicted(from: Vec3, velocity: Vec3, gravity_scale: f64, drag: f64, ground: f64) -> Vec3 {
    let dt = f64::from(TICK);
    let mut p = [f64::from(from.x), f64::from(from.y), f64::from(from.z)];
    let mut v = [
        f64::from(velocity.x),
        f64::from(velocity.y),
        f64::from(velocity.z),
    ];
    for _ in 0..10_000 {
        v[1] -= 9.81 * gravity_scale * dt;
        for c in &mut v {
            *c *= 1.0 - drag * dt;
        }
        let next = [p[0] + v[0] * dt, p[1] + v[1] * dt, p[2] + v[2] * dt];
        if next[1] <= ground {
            let t = (p[1] - ground) / (p[1] - next[1]);
            let at = |i: usize| (p[i] + (next[i] - p[i]) * t) as f32;
            return Vec3::new(at(0), ground as f32, at(2));
        }
        p = next;
    }
    panic!("it never lands");
}

// req: ENG-CMB-041
#[test]
fn a_bow_attack_uses_one_of_10_arrows_and_releases_at_the_socket_in_the_release_tick() {
    let mut a = arena(&[], |_| {});
    let p = a.player;
    a.bowman(p);
    a.give(PLAYER, "arrow", 10);
    a.s.tick();
    let socket = a.socket(p);
    a.aim(p, "shoot", socket + Vec3::new(0.0, 0.0, -20.0));
    let mut released = None;
    for k in 1..=10 {
        a.s.tick();
        // Outside a tick, the counter is already the next one.
        let now = a.s.f.world.tick() - 1;
        let sent =
            a.s.f
                .world
                .resource::<super::super::attack::tests::Clips>()
                .0
                .iter()
                .any(|(t, c)| *t == now && c.entity == p && &*c.event == "release");
        let flying = a.flying();
        if sent {
            assert_eq!(flying.len(), 1, "one arrow in tick {k}");
            let d = flying[0].1.distance(socket);
            assert!(d < 0.01, "{d} m from the socket");
            released = Some(k);
            break;
        }
        assert!(
            flying.is_empty(),
            "nothing flies before `release`, tick {k}"
        );
    }
    assert_eq!(released, Some(4), "`release` is 3.5 ticks into the cue");
    a.finish(p);
    assert_eq!(a.count(PLAYER, "arrow"), 9);
}

// req: ENG-CMB-010
#[test]
fn projectiles_launched_horizontally_at_50_m_s_land_within_1_cm_of_the_integrated_point() {
    for (entry, drag) in [("arrow_shot", 0.0), ("drag_shot", 0.5)] {
        let mut a = arena(&[], |_| {});
        let from = Vec3::new(0.0, 1.2, 0.0);
        let velocity = Vec3::new(0.0, 0.0, -50.0);
        a.launch(entry, from, velocity);
        a.s.ticks(60);
        let hits = a.hits();
        assert_eq!(hits.len(), 1, "{entry}: {hits:?}");
        let want = predicted(from, velocity, 1.0, drag, 0.0);
        let d = hits[0].point.distance(want);
        assert!(d < 0.01, "{entry}: {} is {d} m from {want}", hits[0].point);
        assert!(want.z < -15.0, "it flew: {want}");
        assert!(a.flying().is_empty());
    }
}

// req: ENG-CMB-009
#[test]
fn a_thousand_darts_at_100_m_s_and_up_to_80_degrees_all_hit_a_5_cm_wall() {
    let mut a = arena(&[], |p| {
        wall(
            p,
            Vec3::new(-28.0, 0.0, -10.05),
            Vec3::new(28.0, 40.0, -10.0),
        );
    });
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..1000 {
        let theta = rng.next() * 80f32.to_radians();
        let phi = rng.next() * std::f32::consts::TAU;
        let direction = Vec3::new(
            theta.sin() * phi.cos(),
            theta.sin() * phi.sin(),
            -theta.cos(),
        );
        let from = Vec3::new(rng.next() * 4.0 - 2.0, 15.0, -8.0);
        a.launch("dart", from, direction * 100.0);
    }
    a.s.ticks(12);
    let hits = a.hits();
    assert_eq!(hits.len(), 1000);
    for h in &hits {
        assert!(
            matches!(h.target, HitTarget::Scenery { item: WALL, .. }),
            "{h:?}"
        );
        assert!((-10.06..=-9.99).contains(&h.point.z), "{h:?}");
    }
    assert!(a.flying().is_empty());
}

// req: ENG-CMB-011
#[test]
fn an_npc_shooting_100_pebbles_in_random_directions_from_inside_its_capsule_never_hits_itself() {
    let mut a = arena(&[("archer", Vec3::new(0.0, 0.0, -6.0))], |_| {});
    let archer = a.dummy("archer");
    a.arm(archer);
    a.bowman(archer);
    let id = a.id(archer);
    a.s.ticks(2);
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for _ in 0..100 {
        let z = rng.next() * 2.0 - 1.0;
        let phi = rng.next() * std::f32::consts::TAU;
        let r = (1.0 - z * z).sqrt();
        let direction = Vec3::new(r * phi.cos(), z, r * phi.sin());
        let socket = a.socket(archer);
        a.aim(archer, "pebble_shot", socket + direction * 10.0);
        a.finish(archer);
    }
    a.s.ticks(40);
    assert_eq!(a.s.f.world.resource::<Combat>().released, 100);
    assert!(a.flying().is_empty());
    let hits = a.hits();
    assert!(!hits.is_empty(), "the pebbles shot downward hit the floor");
    assert!(
        !hits.iter().any(|h| h.target == HitTarget::Entity(id)),
        "{hits:?}"
    );
}

// req: ENG-CMB-012
#[test]
fn an_arrow_that_hits_an_npc_leaves_exactly_one_arrow_carried_by_it() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -5.0))], |_| {});
    let p = a.player;
    let d = a.dummy("d");
    let id = a.id(d);
    a.s.f.world.insert(d, Carrier {});
    a.bowman(p);
    a.give(PLAYER, "arrow", 1);
    a.s.tick();
    let target = a.feet(d) + Vec3::Y * 0.9;
    a.aim(p, "shoot", target);
    a.finish(p);
    a.s.ticks(30);
    assert_eq!(a.targets(), vec![id]);
    assert_eq!(a.count(id, "arrow"), 1);
    assert_eq!(a.count(PLAYER, "arrow"), 0);
}

// req: ENG-CMB-058
#[test]
fn an_arrow_that_hits_a_wall_leaves_one_arrow_loose_within_half_a_meter_of_the_hit() {
    let mut a = arena(&[], |p| {
        wall(p, Vec3::new(-5.0, 0.0, -6.05), Vec3::new(5.0, 5.0, -6.0));
    });
    let p = a.player;
    a.bowman(p);
    a.give(PLAYER, "arrow", 1);
    a.s.tick();
    let socket = a.socket(p);
    a.aim(p, "shoot", socket + Vec3::new(0.0, 0.0, -20.0));
    for _ in 0..30 {
        a.s.tick();
        if !a.hits().is_empty() {
            break;
        }
    }
    let hits = a.hits();
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(matches!(
        hits[0].target,
        HitTarget::Scenery { item: WALL, .. }
    ));
    let s = &a.s.f.streaming;
    let loose: Vec<Vec3> =
        a.s.f
            .world
            .query::<(&Persistent, &Transform)>()
            .filter(|(id, _)| {
                s.item_entry(id.0).as_deref() == Some("arrow") && s.carrier_of(id.0).is_none()
            })
            .map(|(_, t)| t.translation)
            .collect();
    assert_eq!(loose.len(), 1, "{loose:?}");
    let d = loose[0].distance(hits[0].point);
    assert!(d < 0.5, "{} is {d} m from the hit", loose[0]);
}

// req: ENG-CMB-013
#[test]
fn a_flare_with_a_2_s_flight_time_despawns_in_tick_120_after_its_release_without_a_hit() {
    let mut a = arena(&[], |_| {});
    let p = a.player;
    a.bowman(p);
    a.s.tick();
    let socket = a.socket(p);
    a.aim(p, "flare_shot", socket + Vec3::new(0.0, 100.0, -100.0));
    let mut release = None;
    for k in 1..=200 {
        a.s.tick();
        let flying = !a.flying().is_empty();
        match release {
            None if flying => release = Some(k),
            Some(r) if !flying => {
                assert_eq!(k - r, 120, "it despawns in tick 120 after its release");
                break;
            }
            _ => {}
        }
    }
    assert!(release.is_some() && a.flying().is_empty());
    assert!(a.hits().is_empty(), "{:?}", a.hits());
}

// req: ENG-CMB-002
#[test]
fn a_dart_s_hit_names_its_attack_projectile_and_bow_at_the_contact_point_along_its_velocity() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -5.0))], |_| {});
    let p = a.player;
    let d = a.dummy("d");
    let id = a.id(d);
    a.bowman(p);
    a.s.tick();
    let mut next = 600;
    let mut ids = || {
        next += 1;
        next
    };
    let bow =
        a.s.f
            .streaming
            .give(&mut a.s.f.world, &mut ids, PLAYER, "bow", 1)
            .unwrap()[0];
    a.s.f
        .streaming
        .equip(&mut a.s.f.world, bow, "weapon")
        .unwrap();
    a.s.f.streaming.wield(&mut a.s.f.world, bow).unwrap();
    let socket = a.socket(p);
    a.aim(p, "dart_shot", socket + Vec3::new(0.0, 0.0, -20.0));
    a.finish(p);
    a.s.ticks(10);
    let hits = a.hits();
    assert_eq!(hits.len(), 1, "{hits:?}");
    let h: &HitEvent = &hits[0];
    assert_eq!(h.attacker, PLAYER);
    assert_eq!(h.target, HitTarget::Entity(id));
    assert_eq!(h.attack.as_deref(), Some("dart_shot"));
    assert_eq!(h.projectile.as_deref(), Some("dart"));
    assert_eq!(h.weapon, Some(bow));
    // The rule in Hits: the cast's contact point, where the level ray meets the capsule's
    // side, and the velocity at contact, straight along -Z for a dart without gravity.
    let feet = a.feet(d);
    let (radius, height) = {
        let physics = a.s.f.world.resource::<Physics>();
        let body = physics.capsule(d).unwrap();
        physics.world.capsule_size(body).unwrap()
    };
    let want = Vec3::new(feet.x, socket.y, feet.z + radius);
    let off = h.point.distance(want);
    assert!(off < 0.01, "{} is {off} m from {want}", h.point);
    let angle = h.direction.angle_between(Vec3::NEG_Z).to_degrees();
    assert!(angle < 1.0, "{angle}°");
    let part = if (socket.y - feet.y) / height >= 0.85 {
        "head"
    } else {
        "body"
    };
    assert_eq!(h.body_part.as_deref(), Some(part));
    assert_eq!(h.area_distance, None);
}

// req: ENG-CMB-034
#[test]
fn a_projectile_attack_whose_cue_lacks_release_releases_nothing_and_warns_once() {
    logs::start();
    let mut a = arena(&[], |_| {});
    let p = a.player;
    a.bowman(p);
    a.s.tick();
    for _ in 0..3 {
        let socket = a.socket(p);
        a.aim(p, "misfire", socket + Vec3::new(0.0, 0.0, -20.0));
        a.finish(p);
        assert!(a.flying().is_empty());
    }
    assert_eq!(a.s.f.world.resource::<Combat>().released, 0);
    let warnings: Vec<String> = logs::at(Level::Warn)
        .into_iter()
        .filter(|w| w.contains("release"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("fighter") && warnings[0].contains("\"dud\""),
        "{}",
        warnings[0]
    );
}

// req: ENG-CMB-056
#[test]
fn an_arrow_in_flight_keeps_its_vertical_speed_from_the_tick_after_its_gravity_scale_goes_to_0() {
    let mut a = arena(&[], |_| {});
    a.launch(
        "arrow_shot",
        Vec3::new(0.0, 1.2, 0.0),
        Vec3::new(0.0, 20.0, -20.0),
    );
    let speed = |a: &Arena| a.flying()[0].0.velocity.y;
    a.s.ticks(5);
    let before = speed(&a);
    a.s.tick();
    assert!(
        speed(&a) < before - 0.1,
        "gravity slows it before the change"
    );
    let edited = a.content.replace(
        "id = \"arrow_shot\"\nspeed = 50.0\n",
        "id = \"arrow_shot\"\nspeed = 50.0\ngravity_scale = 0.0\n",
    );
    assert_ne!(edited, a.content);
    a.s.reload(&edited);
    let held = speed(&a);
    let mut y = a.flying()[0].1.y;
    for k in 1..=10 {
        a.s.tick();
        assert_eq!(speed(&a), held, "tick {k} after the change");
        let now = a.flying()[0].1.y;
        assert!(((now - y) - held * TICK).abs() < 1.0e-4, "tick {k}");
        y = now;
    }
}

// req: ENG-CMB-027
#[test]
fn a_save_with_5_projectiles_in_flight_loads_without_them_and_they_never_hit() {
    let scene = |p: &mut PhysicsWorld| {
        wall(p, Vec3::new(-5.0, 0.0, -20.05), Vec3::new(5.0, 5.0, -20.0));
    };
    let mut a = arena(&[], scene);
    for i in 0..5 {
        let from = Vec3::new(i as f32 - 2.0, 1.2, 0.0);
        a.launch("dart", from, Vec3::new(0.0, 0.0, -100.0));
    }
    a.s.tick();
    assert_eq!(a.flying().len(), 5);
    let schema = schema_of(&a.s.f.world);
    let state = capture(&a.s.f.world, &a.s.f.streaming, "vale", 0);
    let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
    let mut loaded = arena_from(&[], false, scene, Some(&decoded));
    assert!(loaded.flying().is_empty());
    loaded.s.ticks(60);
    assert!(loaded.hits().is_empty(), "{:?}", loaded.hits());
    // Unsaved, the same darts hit the wall.
    a.s.ticks(60);
    assert_eq!(a.hits().len(), 5);
}
