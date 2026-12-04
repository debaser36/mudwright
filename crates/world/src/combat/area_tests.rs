//! Area hits in a world with physics and animation: who a sphere hits, the event it sends, a
//! ground slam at its clip event, a fireball's impact, the attacker, and one event per target.

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::Transform;

use super::super::attack::tests::{Arena, Clips, PLAYER, Recorded, arena, block};
use super::super::projectile::launch;
use super::super::swept::tests::{STEP, armed, flat, forward, level, swing_with};
use super::{Area, area_hits};
use crate::access::lend;
use crate::combat::{HitEvent, HitTarget};
use crate::physics::Physics;

impl Arena {
    /// The events of an area hit of `radius` at `center`, the player's.
    fn area_at(&mut self, center: Vec3, radius: f32) -> Vec<HitEvent> {
        let attacker = self.player;
        lend(&mut self.s.f.world, &mut self.s.f.streaming, |w| {
            let physics = w.resource::<Physics>();
            let area = Area {
                center,
                radius,
                attacker,
                hits_attacker: false,
                skip: &[],
            };
            let like = HitEvent {
                attacker: PLAYER,
                target: HitTarget::Terrain,
                attack: None,
                projectile: None,
                weapon: None,
                point: center,
                direction: Vec3::Y,
                body_part: None,
                area_distance: None,
            };
            area_hits(w, &physics, &area, &like)
        })
    }

    /// Launches a projectile of `entry` from the player, released by `shoot`.
    fn fire(&mut self, entry: &str, from: Vec3, velocity: Vec3) {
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

    /// Runs the player's `attack` to its end; the hits, with the tick that sent each.
    fn run(&mut self, attack: &str) -> Vec<(u64, HitEvent)> {
        let p = self.player;
        self.s.f.world.resource_mut::<Recorded>().0.clear();
        self.start(p, attack).unwrap();
        for _ in 0..60 {
            self.s.tick();
            if self.window(p).is_none() {
                break;
            }
        }
        assert!(self.window(p).is_none(), "the attack ended");
        self.s.f.world.resource::<Recorded>().0.clone()
    }
}

fn entity(h: &HitEvent) -> u64 {
    match h.target {
        HitTarget::Entity(id) => id,
        ref other => panic!("not an entity: {other:?}"),
    }
}

// req: ENG-CMB-014
#[test]
fn a_4_m_area_hits_the_npcs_at_2_m_and_4_2_m_but_not_at_4_4_m_or_behind_a_wall() {
    let mut a = arena(
        &[
            ("near", Vec3::new(0.0, 0.0, -2.0)),
            ("edge", Vec3::new(4.2, 0.0, 0.0)),
            ("out", Vec3::new(0.0, 0.0, 4.4)),
            ("walled", Vec3::new(-2.0, 0.0, 0.0)),
        ],
        |p| {
            block(p, Vec3::new(-1.1, 0.0, -0.5), Vec3::new(-1.0, 3.0, 0.5));
        },
    );
    let near = a.dummy("near");
    // The center at the height of the dummies' centers: their capsules are 1.8 m high.
    let center = Vec3::new(0.0, a.feet(near).y + 0.9, 0.0);
    let hits = a.area_at(center, 4.0);
    let mut got: Vec<u64> = hits.iter().map(entity).collect();
    got.sort_unstable();
    let mut want = vec![a.id(near), a.id(a.dummy("edge"))];
    want.sort_unstable();
    assert_eq!(got, want, "{hits:?}");
}

// req: ENG-CMB-037
#[test]
fn an_area_hits_event_gives_the_nearest_point_its_direction_band_and_distance() {
    let mut a = arena(&[("d", Vec3::new(5.0, 0.0, -5.0))], |_| {});
    let d = a.dummy("d");
    let feet = a.feet(d);
    // 2 m in front of the dummy at chest height, then above its head; its capsule's radius
    // is 0.3 m and its axis runs from 0.3 m to 1.5 m up.
    for (height, part) in [(1.3, "body"), (2.5, "head")] {
        let center = feet + Vec3::new(0.0, height, 2.0);
        let axis = feet + Vec3::new(0.0, f32::clamp(height, 0.3, 1.5), 0.0);
        let want = axis + (center - axis).normalize() * 0.3;
        let hits = a.area_at(center, 4.0);
        assert_eq!(hits.len(), 1, "{hits:?}");
        let h = &hits[0];
        assert_eq!(h.target, HitTarget::Entity(a.id(d)));
        assert!(h.point.distance(want) < 0.01, "{} vs {want}", h.point);
        let angle = h.direction.angle_between(want - center).to_degrees();
        assert!(angle < 1.0, "{angle}°");
        assert_eq!(h.body_part.as_deref(), Some(part));
        let distance = h.area_distance.unwrap();
        let expected = center.distance(want);
        assert!(
            (distance - expected).abs() < 0.01,
            "{distance} vs {expected}"
        );
        if part == "body" {
            assert!((distance - 1.7).abs() < 0.01, "{distance}");
        }
    }
}

// req: ENG-CMB-073
#[test]
fn a_ground_slam_hits_in_the_tick_its_cue_sends_impact_and_in_no_other() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -2.0))], |_| {});
    let p = a.player;
    let d = a.id(a.dummy("d"));
    a.s.f.world.resource_mut::<Clips>().0.clear();
    let hits = a.run("slam");
    let impacts: Vec<u64> =
        a.s.f
            .world
            .resource::<Clips>()
            .0
            .iter()
            .filter(|(_, c)| c.entity == p && &*c.event == "impact")
            .map(|(t, _)| *t)
            .collect();
    assert_eq!(impacts.len(), 1, "the cue sends `impact` once");
    let ticks: Vec<u64> = hits.iter().map(|(t, _)| *t).collect();
    assert_eq!(ticks, impacts, "{hits:?}");
    assert_eq!(entity(&hits[0].1), d);
    assert_eq!(hits[0].1.attack.as_deref(), Some("slam"));
    assert!(hits[0].1.area_distance.is_some());
}

// req: ENG-CMB-039
#[test]
fn a_ground_slam_hits_its_attacker_only_with_hits_attacker() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -2.0))], |_| {});
    let d = a.id(a.dummy("d"));
    let hits = a.run("slam");
    let targets: Vec<u64> = hits.iter().map(|(_, h)| entity(h)).collect();
    assert_eq!(targets, vec![d], "never the attacker");
    a.s.ticks(30);
    let hits = a.run("slam_self");
    let mut targets: Vec<u64> = hits.iter().map(|(_, h)| entity(h)).collect();
    targets.sort_unstable();
    assert_eq!(targets, vec![PLAYER, d]);
    let own = hits.iter().find(|(_, h)| entity(h) == PLAYER).unwrap();
    // Its center, the bottom point of the attacker's capsule, lies on it.
    assert!(own.1.area_distance.unwrap() < 0.01, "{:?}", own.1);
}

// req: ENG-CMB-038
#[test]
fn a_fireballs_direct_target_gets_only_the_direct_hit_and_its_neighbor_an_area_hit() {
    let mut a = arena(
        &[
            ("first", Vec3::new(0.0, 0.0, -5.0)),
            ("second", Vec3::new(1.0, 0.0, -5.0)),
        ],
        |_| {},
    );
    let (first, second) = (a.id(a.dummy("first")), a.id(a.dummy("second")));
    let y = a.feet(a.player).y + 1.0;
    a.fire(
        "fireball",
        Vec3::new(0.0, y, -1.0),
        Vec3::new(0.0, 0.0, -30.0),
    );
    a.s.ticks(30);
    let hits = a.hits();
    let of = |id: u64| -> Vec<&HitEvent> { hits.iter().filter(|h| entity(h) == id).collect() };
    assert_eq!(of(first).len(), 1, "{hits:?}");
    assert_eq!(of(first)[0].area_distance, None, "a direct hit");
    assert_eq!(of(second).len(), 1, "{hits:?}");
    assert!(of(second)[0].area_distance.is_some(), "an area hit");
    assert_eq!(of(second)[0].projectile.as_deref(), Some("fireball"));
    assert_eq!(hits.len(), 2, "{hits:?}");
}

// req: ENG-CMB-075
#[test]
fn with_nothing_hostile_a_fireballs_area_hits_two_bystanders() {
    let mut a = arena(
        &[
            ("left", Vec3::new(-1.5, 0.0, -7.0)),
            ("right", Vec3::new(1.5, 0.0, -7.0)),
        ],
        |p| {
            block(p, Vec3::new(-3.0, 0.0, -8.1), Vec3::new(3.0, 3.0, -8.0));
        },
    );
    let y = a.feet(a.player).y + 1.0;
    a.fire(
        "fireball",
        Vec3::new(0.0, y, -1.0),
        Vec3::new(0.0, 0.0, -30.0),
    );
    a.s.ticks(30);
    let hits = a.hits();
    assert_eq!(hits.len(), 3, "{hits:?}");
    assert!(
        matches!(hits[0].target, HitTarget::Scenery { .. }),
        "{hits:?}"
    );
    let mut area: Vec<u64> = hits[1..].iter().map(entity).collect();
    area.sort_unstable();
    let mut want = vec![a.id(a.dummy("left")), a.id(a.dummy("right"))];
    want.sort_unstable();
    assert_eq!(area, want);
    assert!(hits[1..].iter().all(|h| h.area_distance.is_some()));
}

// req: ENG-CMB-079
#[test]
fn a_swept_attacks_direct_target_gets_no_event_from_its_area_at_hit_end() {
    let mut a = arena(
        &[
            ("struck", Vec3::new(8.0, 0.0, 0.0)),
            ("beside", Vec3::new(2.0, 0.0, 0.0)),
        ],
        |_| {},
    );
    armed(&mut a, "sword");
    let struck = a.dummy("struck");
    let origin = flat(a.feet(a.player));
    // Where the blade passes between ticks 5 and 6 of the swing; the swing never turns to +X,
    // where the other dummy stands, out of the blade's reach but within the area's 3 m.
    let c = origin + forward(level(5) + 0.5 * STEP) * 1.2;
    a.put(struck, c.x, c.y);
    let hits = swing_with(&mut a, "cleave", |k| Quat::from_rotation_y(level(k)));
    let (struck, beside) = (a.id(struck), a.id(a.dummy("beside")));
    let of = |id: u64| -> Vec<(usize, &HitEvent)> {
        hits.iter()
            .filter(|(_, h)| entity(h) == id)
            .map(|(t, h)| (*t, h))
            .collect()
    };
    assert_eq!(of(struck).len(), 1, "{hits:?}");
    assert_eq!(of(struck)[0].1.area_distance, None, "the direct hit");
    assert_eq!(of(beside).len(), 1, "{hits:?}");
    assert!(of(beside)[0].1.area_distance.is_some(), "an area hit");
    assert_eq!(
        of(beside)[0].0,
        11,
        "at `hit_end`, in tick 11 of the attack"
    );
    assert_eq!(hits.len(), 2);
}

// req: ENG-CMB-078
#[test]
fn a_hundred_darts_at_an_inert_npc_pass_through_it_and_hit_the_wall_behind() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -5.0))], |p| {
        block(p, Vec3::new(-3.0, 0.0, -8.1), Vec3::new(3.0, 3.0, -8.0));
    });
    let d = a.dummy("d");
    let feet = a.feet(d);
    // A dart at the live dummy's body hits it.
    a.fire(
        "dart",
        Vec3::new(0.0, feet.y + 1.0, -1.0),
        Vec3::new(0.0, 0.0, -100.0),
    );
    a.s.ticks(10);
    assert_eq!(a.targets(), vec![a.id(d)]);
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    a.s.f.world.insert(d, crate::npc::Inert {});
    a.s.tick();
    assert!(a.s.f.world.resource::<Physics>().capsule(d).is_none());
    // Through the capsule's cylinder, 0.3 m in radius, from 0.3 m to 1.5 m up.
    for i in 0..100 {
        let x = -0.25 + 0.5 * (i % 10) as f32 / 9.0;
        let y = feet.y + 0.3 + 1.2 * (i / 10) as f32 / 9.0;
        a.fire("dart", Vec3::new(x, y, -1.0), Vec3::new(0.0, 0.0, -100.0));
    }
    a.s.ticks(10);
    let hits = a.hits();
    assert_eq!(hits.len(), 100);
    for h in &hits {
        assert!(matches!(h.target, HitTarget::Scenery { .. }), "{h:?}");
        assert!((-8.01..=-7.99).contains(&h.point.z), "{h:?}");
    }
    assert!(a.s.f.world.get::<Transform>(d).is_some(), "the NPC stays");
}
