use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};

use crate::{
    BodyDesc, BodyId, BodyKind, HeightField, Layer, LayerMask, Layers, Owner, PhysicsWorld, Pose,
    QueryFilter, Shape,
};

const TICK: f32 = 1.0 / 60.0;

fn world() -> PhysicsWorld {
    PhysicsWorld::new(Layers::new(), TICK)
}

fn boxed(h: Vec3) -> Shape {
    Shape::Box { half_extents: h }
}

/// The convex hull of a box's corners: how a cooked loose object's shape arrives.
fn hull_box(h: Vec3) -> Shape {
    let mut points = Vec::new();
    for x in [-h.x, h.x] {
        for y in [-h.y, h.y] {
            for z in [-h.z, h.z] {
                points.push(Vec3::new(x, y, z));
            }
        }
    }
    Shape::ConvexHull { points }
}

fn scenery(area: &str, item: u32, asset: &str) -> Owner {
    Owner::Scenery {
        area: Arc::from(area),
        item,
        asset: AssetId::of(asset),
    }
}

fn add(
    w: &mut PhysicsWorld,
    kind: BodyKind,
    at: Vec3,
    shape: Shape,
    layer: Layer,
    owner: Owner,
) -> BodyId {
    w.add_body(BodyDesc::new(kind, Pose::at(at), shape, layer, owner))
        .unwrap()
}

/// A floor of scenery: a 40 m square, 0.2 m thick, its top at `top`.
fn floor(w: &mut PhysicsWorld, top: f32) -> BodyId {
    add(
        w,
        BodyKind::Static,
        Vec3::new(0.0, top - 0.1, 0.0),
        boxed(Vec3::new(20.0, 0.1, 20.0)),
        Layer::WORLD,
        scenery("test", 0, "floor.glb"),
    )
}

/// A 65 × 65 m terrain with 1 m spacing whose corner is at `corner`, rising 0.1 m per meter
/// along X: its height at region X is `corner.y + 0.1 × (x − corner.x)`.
fn sloped_terrain(w: &mut PhysicsWorld, corner: Vec3) -> BodyId {
    let n = 65;
    let heights = (0..n * n).map(|i| 0.1 * (i % n) as f32).collect();
    let field = HeightField {
        columns: n,
        rows: n,
        spacing: 1.0,
        heights,
    };
    add(
        w,
        BodyKind::Static,
        corner,
        Shape::HeightField(field),
        Layer::WORLD,
        Owner::Terrain,
    )
}

fn run(w: &mut PhysicsWorld, ticks: usize) {
    for _ in 0..ticks {
        w.step();
    }
}

fn close(a: Vec3, b: Vec3, tolerance: f32) -> bool {
    (a - b).length() <= tolerance
}

// req: ENG-PHYS-007
#[test]
fn ray_hits_name_the_door_entity_the_rock_and_the_terrain_within_1_mm() {
    let mut w = world();
    let corner = Vec3::new(-32.0, -5.0, -32.0);
    sloped_terrain(&mut w, corner);
    let door_entity = 0x0000_0001_0000_0007;
    let door = add(
        &mut w,
        BodyKind::Kinematic,
        Vec3::new(0.0, 1.0, 5.0),
        boxed(Vec3::new(0.5, 1.0, 0.05)),
        Layer::WORLD,
        Owner::Entity(door_entity),
    );
    // A rock: a cube hull at scale 2, turned 30° about Y.
    let rock_center = Vec3::new(-6.0, 4.0, 0.0);
    let turn = Quat::from_rotation_y(30f32.to_radians());
    let rock = w
        .add_body(BodyDesc {
            scale: 2.0,
            ..BodyDesc::new(
                BodyKind::Static,
                Pose {
                    position: rock_center,
                    rotation: turn,
                },
                hull_box(Vec3::splat(0.5)),
                Layer::WORLD,
                scenery("rock_field", 12, "rocks/rock_a.glb"),
            )
        })
        .unwrap();
    w.step();
    let all = QueryFilter::layers(LayerMask::ALL);

    let hit = w
        .cast_ray(Vec3::new(0.2, 1.2, 0.0), Vec3::Z, 100.0, all)
        .unwrap();
    assert_eq!((hit.body, &hit.owner), (door, &Owner::Entity(door_entity)));
    assert!(close(hit.point, Vec3::new(0.2, 1.2, 4.95), 1e-3), "{hit:?}");
    assert!(close(hit.normal, Vec3::NEG_Z, 1e-3));

    // The entry face's outward normal is the turned −X axis; its plane lies 1 m (0.5 × 2)
    // from the rock's center.
    let origin = Vec3::new(-16.0, 4.2, 0.0);
    let n = turn * Vec3::NEG_X;
    let t = (1.0 - n.dot(origin - rock_center)) / n.dot(Vec3::X);
    let hit = w.cast_ray(origin, Vec3::X, 100.0, all).unwrap();
    assert_eq!(hit.body, rock);
    assert_eq!(hit.owner, scenery("rock_field", 12, "rocks/rock_a.glb"));
    assert!(close(hit.point, origin + Vec3::X * t, 1e-3), "{hit:?}");
    assert!(close(hit.normal, n, 1e-3));

    let (x, z) = (5.3, -7.7);
    let hit = w
        .cast_ray(Vec3::new(x, 10.0, z), Vec3::NEG_Y, 100.0, all)
        .unwrap();
    assert_eq!(hit.owner, Owner::Terrain);
    let ground = Vec3::new(x, corner.y + 0.1 * (x - corner.x), z);
    assert!(close(hit.point, ground, 1e-3), "{hit:?} vs {ground}");
    assert!(close(
        hit.normal,
        Vec3::new(-0.1, 1.0, 0.0).normalize(),
        1e-3
    ));
}

// req: ENG-PHYS-038
#[test]
fn queries_see_only_their_layers_and_never_excluded_entities() {
    let mut w = world();
    let npc_entity = 42;
    // A standing capsule of the default size: 0.3 m radius, 1.8 m tall.
    let npc = add(
        &mut w,
        BodyKind::Kinematic,
        Vec3::new(0.0, 0.9, 0.0),
        Shape::Capsule {
            half_height: 0.6,
            radius: 0.3,
        },
        Layer::CHARACTER,
        Owner::Entity(npc_entity),
    );
    let wall = |w: &mut PhysicsWorld, z: f32, item| {
        add(
            w,
            BodyKind::Static,
            Vec3::new(0.0, 1.5, z),
            boxed(Vec3::new(3.0, 1.5, 0.1)),
            Layer::WORLD,
            scenery("test", item, "wall.glb"),
        )
    };
    let front = wall(&mut w, -2.0, 1);
    let behind = wall(&mut w, 2.0, 2);
    w.step();

    let from_front = Vec3::new(0.0, 1.0, -5.0);
    let characters = QueryFilter::layers(Layer::CHARACTER.mask());
    let hit = w.cast_ray(from_front, Vec3::Z, 100.0, characters).unwrap();
    assert_eq!(hit.body, npc, "the character filter sees through the wall");
    assert!(close(hit.point, Vec3::new(0.0, 1.0, -0.3), 1e-3));
    let solid = QueryFilter::layers(Layer::WORLD.mask() | Layer::CHARACTER);
    assert_eq!(
        w.cast_ray(from_front, Vec3::Z, 100.0, solid).unwrap().body,
        front
    );

    let inside = Vec3::new(0.0, 1.0, 0.0);
    let hit = w.cast_ray(inside, Vec3::Z, 100.0, solid).unwrap();
    assert_eq!((hit.body, hit.distance), (npc, 0.0));
    let excluding = QueryFilter {
        layers: solid.layers,
        exclude: &[npc_entity],
    };
    let hit = w.cast_ray(inside, Vec3::Z, 100.0, excluding).unwrap();
    assert_eq!(hit.body, behind);
    assert!(close(hit.point, Vec3::new(0.0, 1.0, 1.9), 1e-3));

    // Shape casts and overlaps filter the same way.
    let ball = crate::QueryShape::Sphere { radius: 0.1 };
    let start = Pose::at(from_front);
    let hit = w
        .cast_shape(ball, start, Vec3::Z, 100.0, characters)
        .unwrap();
    assert_eq!(hit.body, npc);
    assert!(close(hit.point, Vec3::new(0.0, 1.0, -0.3), 1e-3), "{hit:?}");
    assert!(close(hit.normal, Vec3::NEG_Z, 1e-3));
    assert!((hit.distance - 4.6).abs() < 1e-3);
    assert_eq!(
        w.cast_shape(ball, Pose::at(inside), Vec3::Z, 100.0, excluding)
            .unwrap()
            .body,
        behind
    );
    let big = crate::QueryShape::Sphere { radius: 2.5 };
    let seen: Vec<BodyId> = w
        .overlap(big, Pose::at(inside), excluding)
        .into_iter()
        .map(|(b, _)| b)
        .collect();
    assert_eq!(seen.len(), 2);
    assert!(seen.contains(&front) && seen.contains(&behind));
    assert!(
        w.overlap(big, Pose::at(inside), QueryFilter::layers(LayerMask::NONE))
            .is_empty()
    );
}

// req: ENG-PHYS-039
#[test]
fn a_game_layer_listing_only_world_meets_terrain_and_scenery_but_no_character_or_loose_object() {
    let mut layers = Layers::new();
    let ghost = layers.register("ghost", &[Layer::WORLD]).unwrap();
    let mut w = PhysicsWorld::new(layers, TICK);
    floor(&mut w, 0.0);
    // Terrain beside the floor, its corner at x = 30, flat at y = 0 from there on.
    let field = HeightField {
        columns: 11,
        rows: 11,
        spacing: 1.0,
        heights: vec![0.0; 121],
    };
    add(
        &mut w,
        BodyKind::Static,
        Vec3::new(30.0, 0.0, -5.0),
        Shape::HeightField(field),
        Layer::WORLD,
        Owner::Terrain,
    );
    let npc = add(
        &mut w,
        BodyKind::Kinematic,
        Vec3::new(0.0, 0.9, 0.0),
        Shape::Capsule {
            half_height: 0.6,
            radius: 0.3,
        },
        Layer::CHARACTER,
        Owner::Entity(1),
    );
    let crate_on_terrain = add(
        &mut w,
        BodyKind::Dynamic,
        Vec3::new(35.0, 0.25, 0.0),
        hull_box(Vec3::splat(0.25)),
        Layer::LOOSE_OBJECT,
        Owner::Entity(2),
    );
    let h = Vec3::splat(0.1);
    let over_npc = add(
        &mut w,
        BodyKind::Dynamic,
        Vec3::new(0.0, 3.0, 0.0),
        hull_box(h),
        ghost,
        Owner::Entity(3),
    );
    let over_crate = add(
        &mut w,
        BodyKind::Dynamic,
        Vec3::new(35.0, 3.0, 0.0),
        hull_box(h),
        ghost,
        Owner::Entity(4),
    );
    run(&mut w, 180);

    // Both fell through what they met on the way and rest on the floor and the terrain.
    for ghost_body in [over_npc, over_crate] {
        let y = w.pose(ghost_body).unwrap().position.y;
        assert!((y - 0.1).abs() < 0.01, "a ghost box rests at {y}");
        assert!(w.is_sleeping(ghost_body).unwrap());
    }
    assert!(close(
        w.pose(npc).unwrap().position,
        Vec3::new(0.0, 0.9, 0.0),
        1e-6
    ));
    let crate_pos = w.pose(crate_on_terrain).unwrap().position;
    assert!(
        close(crate_pos, Vec3::new(35.0, 0.25, 0.0), 0.01),
        "{crate_pos}"
    );
}

/// A box volume on a sensor layer, `half` its half extents.
fn volume(w: &mut PhysicsWorld, at: Vec3, half: Vec3, layer: Layer, entity: u64) -> BodyId {
    add(
        w,
        BodyKind::Static,
        at,
        boxed(half),
        layer,
        Owner::Entity(entity),
    )
}

// req: ENG-PHYS-006
#[test]
fn a_loose_object_falls_through_a_trigger_and_a_water_body_onto_the_floor() {
    let mut w = world();
    floor(&mut w, 0.0);
    let trigger = volume(
        &mut w,
        Vec3::new(0.0, 4.0, 0.0),
        Vec3::splat(1.0),
        Layer::TRIGGER,
        10,
    );
    let water = volume(
        &mut w,
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::splat(1.0),
        Layer::WATER,
        11,
    );
    let item = add(
        &mut w,
        BodyKind::Dynamic,
        Vec3::new(0.0, 6.0, 0.0),
        hull_box(Vec3::splat(0.1)),
        Layer::LOOSE_OBJECT,
        Owner::Entity(1),
    );
    let (mut in_trigger, mut in_water) = (false, false);
    for _ in 0..240 {
        w.step();
        in_trigger |= w.detected(trigger).iter().any(|(b, _)| *b == item);
        in_water |= w.detected(water).iter().any(|(b, _)| *b == item);
    }
    assert!(in_trigger && in_water, "it passed through both volumes");
    let y = w.pose(item).unwrap().position.y;
    assert!((y - 0.1).abs() < 0.01, "it rests on the floor at {y}");
}

// req: ENG-PHYS-084
#[test]
fn trigger_and_water_volumes_detect_characters_and_loose_objects_but_not_a_door() {
    let mut w = world();
    floor(&mut w, 0.0);
    let trigger = volume(
        &mut w,
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::new(1.0, 1.0, 1.0),
        Layer::TRIGGER,
        10,
    );
    let water = volume(
        &mut w,
        Vec3::new(6.0, 0.5, 0.0),
        Vec3::new(1.0, 0.5, 1.0),
        Layer::WATER,
        11,
    );
    // A door hinged at z = -1.2 between the volumes, 2.4 m wide, sweeping through both.
    let hinge = Vec3::new(3.0, 1.0, 0.0);
    let door = add(
        &mut w,
        BodyKind::Kinematic,
        hinge,
        boxed(Vec3::new(2.4, 1.0, 0.05)),
        Layer::WORLD,
        Owner::Entity(20),
    );
    for tick in 0..=120 {
        let angle = std::f32::consts::PI * tick as f32 / 120.0;
        let rotation = Quat::from_rotation_y(angle);
        w.move_kinematic(
            door,
            Pose {
                position: hinge,
                rotation,
            },
        );
        w.step();
        for sensor in [trigger, water] {
            assert!(
                w.detected(sensor).iter().all(|(b, _)| *b != door),
                "tick {tick}"
            );
        }
    }
    // The door really passes through both volumes during its swing.
    let door_overlaps = |w: &PhysicsWorld, at: Vec3, half: Vec3| {
        let shape = crate::QueryShape::Box { half_extents: half };
        w.overlap(
            shape,
            Pose::at(at),
            QueryFilter::layers(Layer::WORLD.mask()),
        )
        .iter()
        .any(|(b, _)| *b == door)
    };
    w.set_pose(door, Pose::at(hinge));
    w.step();
    assert!(door_overlaps(
        &w,
        Vec3::new(0.0, 1.0, 0.0),
        Vec3::splat(1.0)
    ));
    assert!(door_overlaps(
        &w,
        Vec3::new(6.0, 0.5, 0.0),
        Vec3::new(1.0, 0.5, 1.0)
    ));

    // A character walks into each, and a loose object drops into each.
    let capsule = Shape::Capsule {
        half_height: 0.6,
        radius: 0.3,
    };
    let npc = add(
        &mut w,
        BodyKind::Kinematic,
        Vec3::new(-4.0, 0.9, 3.0),
        capsule,
        Layer::CHARACTER,
        Owner::Entity(30),
    );
    let item = add(
        &mut w,
        BodyKind::Dynamic,
        Vec3::new(6.0, 3.0, 0.0),
        hull_box(Vec3::splat(0.1)),
        Layer::LOOSE_OBJECT,
        Owner::Entity(31),
    );
    let crate_ = add(
        &mut w,
        BodyKind::Dynamic,
        Vec3::new(0.0, 4.0, 0.5),
        hull_box(Vec3::splat(0.1)),
        Layer::LOOSE_OBJECT,
        Owner::Entity(32),
    );
    let (mut seen_trigger, mut seen_water) = (Vec::new(), Vec::new());
    for tick in 1..=300 {
        // 1.4 m/s toward the trigger's center, then on to the water's.
        let t = tick as f32 * TICK * 1.4;
        let path = Vec3::new(-4.0, 0.9, 3.0) + Vec3::new(t.min(5.0), 0.0, -t.min(3.0));
        let pos = if t <= 5.0 {
            path
        } else {
            Vec3::new((t + 1.0).min(6.0), 0.9, 0.0)
        };
        w.move_kinematic(npc, Pose::at(pos));
        w.step();
        seen_trigger.extend(w.detected(trigger).into_iter().map(|(b, _)| b));
        seen_water.extend(w.detected(water).into_iter().map(|(b, _)| b));
    }
    for (seen, wanted) in [(&seen_trigger, [npc, crate_]), (&seen_water, [npc, item])] {
        for body in wanted {
            assert!(seen.contains(&body), "{body:?} not detected");
        }
        assert!(!seen.contains(&door));
    }
}

// req: ENG-PHYS-018
#[test]
fn an_item_dropped_1_m_above_a_table_rests_on_it_and_sleeps_within_3_s() {
    let mut w = world();
    floor(&mut w, 0.0);
    let top = 0.8;
    add(
        &mut w,
        BodyKind::Static,
        Vec3::new(0.0, top - 0.025, 0.0),
        boxed(Vec3::new(0.8, 0.025, 0.5)),
        Layer::WORLD,
        scenery("test", 1, "table.glb"),
    );
    // A book-sized item, a little tilted, its lowest point 1 m above the tabletop.
    let half = Vec3::new(0.1, 0.02, 0.07);
    let tilt = Quat::from_rotation_z(0.3) * Quat::from_rotation_x(0.2);
    let lowest = (0..8)
        .map(|i| {
            let s = Vec3::new(
                [-1.0, 1.0][i & 1],
                [-1.0, 1.0][(i >> 1) & 1],
                [-1.0, 1.0][(i >> 2) & 1],
            );
            (tilt * (s * half)).y
        })
        .fold(f32::MAX, f32::min);
    let start = Vec3::new(0.1, top + 1.0 - lowest, -0.05);
    let item = w
        .add_body(BodyDesc::new(
            BodyKind::Dynamic,
            Pose {
                position: start,
                rotation: tilt,
            },
            hull_box(half),
            Layer::LOOSE_OBJECT,
            Owner::Entity(5),
        ))
        .unwrap();
    let mut asleep_at = None;
    for tick in 1..=180 {
        w.step();
        if w.is_sleeping(item).unwrap() {
            asleep_at = Some(tick);
            break;
        }
    }
    assert!(asleep_at.is_some(), "the item sleeps within 180 ticks");
    let p = w.pose(item).unwrap();
    // It rests flat on the tabletop.
    let up = p.rotation * Vec3::Y;
    assert!(up.y.abs() > 0.99, "{up}");
    assert!((p.position.y - (top + half.y)).abs() < 0.01, "{p:?}");
    assert!(p.position.x.abs() < 0.8 && p.position.z.abs() < 0.5);
}

// req: ENG-PHYS-019
#[test]
fn a_5_cm_object_thrown_at_50_m_s_never_passes_a_5_cm_wall() {
    for i in 0..100 {
        let angle = (80.0 * i as f32 / 99.0).to_radians();
        let mut w = world();
        // The wall's faces are at x = ±0.025.
        add(
            &mut w,
            BodyKind::Static,
            Vec3::new(0.0, 0.0, 0.0),
            boxed(Vec3::new(0.025, 20.0, 20.0)),
            Layer::WORLD,
            scenery("test", 0, "wall.glb"),
        );
        let start = Vec3::new(-1.0, 1.0, -angle.tan());
        let object = add(
            &mut w,
            BodyKind::Dynamic,
            start,
            hull_box(Vec3::splat(0.025)),
            Layer::LOOSE_OBJECT,
            Owner::Entity(1),
        );
        w.set_velocity(
            object,
            Vec3::new(angle.cos(), 0.0, angle.sin()) * 50.0,
            Vec3::ZERO,
        );
        for tick in 0..60 {
            w.step();
            let x = w.pose(object).unwrap().position.x;
            assert!(
                x < 0.0,
                "throw {i} at {:.1}° is at x = {x} after tick {tick}",
                angle.to_degrees()
            );
        }
        // It reached the wall: it no longer moves toward it.
        let v = w.linear_velocity(object).unwrap();
        assert!(v.x <= 0.0, "throw {i} never met the wall: {v}");
    }
}

#[test]
fn a_sweep_follows_a_turning_path_and_skips_the_bodies_it_ignores() {
    let mut w = world();
    let post = |w: &mut PhysicsWorld, at: Vec3, item: u32| {
        let desc = BodyDesc::new(
            BodyKind::Static,
            Pose::at(at),
            boxed(Vec3::new(0.1, 1.0, 0.1)),
            Layer::WORLD,
            scenery("yard", item, "post.glb"),
        );
        w.add_body(desc).unwrap()
    };
    // Two posts on a circle of 1 m around the origin, a quarter and a half turn from -Z.
    let first = post(&mut w, Vec3::new(-1.0, 0.0, 0.0), 0);
    let second = post(&mut w, Vec3::new(0.0, 0.0, 1.0), 1);
    // A blade along the radius from 0.5 m to 1.5 m, turning about the origin in 64 legs.
    let blade = crate::QueryShape::Capsule {
        half_height: 0.45,
        radius: 0.05,
    };
    let path: Vec<Pose> = (0..=64)
        .map(|i| {
            let turn = Quat::from_rotation_y(std::f32::consts::PI * i as f32 / 64.0)
                * Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
            Pose {
                position: turn * Vec3::Y,
                rotation: turn,
            }
        })
        .collect();
    let all = QueryFilter::layers(LayerMask::ALL);
    let hit = w.sweep_shape(blade, &path, all, &[]).unwrap();
    assert_eq!(hit.hit.body, first);
    // It touches the first post's side 0.15 m off its center line, about 5° before it.
    assert!((25.0..32.0).contains(&hit.at), "{}", hit.at);
    assert!(hit.local.y.abs() < 0.55, "{:?}", hit.local);
    let hit = w.sweep_shape(blade, &path, all, &[first]).unwrap();
    assert_eq!(hit.hit.body, second);
    assert!(w.sweep_shape(blade, &path, all, &[first, second]).is_none());
    assert!(w.sweep_shape(blade, &path[..20], all, &[]).is_none());
}
