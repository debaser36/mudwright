//! A routine NPC walking through a doorway into an in-place interior (ENG-WORLD,
//! Interiors): a room north of z = 0 whose south wall has a 1.6 m doorway with an open door.

use std::sync::Arc;

use mudwright_assets::AssetId;
use mudwright_physics::{
    BodyDesc, BodyKind, Layer, LayerMask, Layers, NavAgent, Owner, PhysicsWorld, Pose, QueryFilter,
    Shape, TileCoord,
};

use super::*;
use crate::physics::{NavTarget, Physics, register_physics};

/// The doorway's sides: a gap in the south wall from x = 0 to x = 1.6.
const DOORWAY: (f32, f32) = (0.0, 1.6);
/// The guard's post, outside, south of the doorway.
const POST: Vec3 = Vec3::new(0.8, 0.0, -5.0);
/// Its bed, inside the room.
const BED: Vec3 = Vec3::new(0.8, 0.0, 4.0);
/// Where the player watches from: outside, in line with the doorway.
const WATCHER: Vec3 = Vec3::new(0.8, 0.0, -9.0);
/// The default capsule's radius.
const RADIUS: f32 = 0.3;

fn block(w: &mut PhysicsWorld, item: u32, min: Vec3, max: Vec3) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item,
        asset: AssetId::of("room.glb"),
    };
    let shape = Shape::Box {
        half_extents: (max - min) * 0.5,
    };
    let at = Pose::at((min + max) * 0.5);
    w.add_body(BodyDesc::new(
        BodyKind::Static,
        at,
        shape,
        Layer::WORLD,
        owner,
    ))
    .unwrap();
}

/// A floor, and a room 6 m deep with 3 m walls, whose south wall has the doorway.
fn room(w: &mut PhysicsWorld) {
    block(
        w,
        0,
        Vec3::new(-30.0, -0.2, -30.0),
        Vec3::new(30.0, 0.0, 30.0),
    );
    let (x0, x1) = DOORWAY;
    block(w, 1, Vec3::new(-2.2, 0.0, -0.1), Vec3::new(x0, 3.0, 0.1));
    block(w, 2, Vec3::new(x1, 0.0, -0.1), Vec3::new(3.8, 3.0, 0.1));
    block(w, 3, Vec3::new(-2.2, 0.0, 6.0), Vec3::new(3.8, 3.0, 6.2));
    block(w, 4, Vec3::new(-2.4, 0.0, -0.1), Vec3::new(-2.2, 3.0, 6.2));
    block(w, 5, Vec3::new(3.8, 0.0, -0.1), Vec3::new(4.0, 3.0, 6.2));
}

/// The guard, walking at a pace of 2 m/s, its post and bed, and the open door in the doorway.
fn content() -> String {
    let door = "{ id = \"door\", position = [0, 0, 0], components = { door = { state = \"open\", locked = false, opening_center = [0.8, 1, 0], opening_size = [1.6, 2, 0.2], open_rotation = [0, 0.70710677, 0, 0.70710677] } } }";
    let entities = format!(
        "{{ id = \"bed\", position = [{}, 0, {}] }}, {{ id = \"post\", position = [{}, 0, {}] }}, {door}, {{ id = \"g\", position = [{}, 0, {}], defines = \"guard\", roles = {{ post = \"post\", bed = \"bed\" }} }}",
        BED.x, BED.z, POST.x, POST.z, POST.x, POST.z
    );
    let guard = GUARD.replace(
        "body = \"bodies/guard\"\n",
        "body = \"bodies/guard\"\npace = 2.0\n",
    );
    format!(
        "{guard}{}",
        place("yard", 0.0, "load_distance = 50\n", &entities, "tex/other")
    )
}

/// Whether nothing solid lies between the watcher's eyes and the guard's chest.
fn seen(s: &Sim, guard: Vec3) -> bool {
    let eye = WATCHER + Vec3::Y * 1.6;
    let chest = guard + Vec3::Y * 1.2;
    let to = chest - eye;
    let filter = QueryFilter::layers(LayerMask::of(&[Layer::WORLD]));
    s.f.world
        .resource::<Physics>()
        .world
        .cast_ray(eye, to.normalize(), to.length(), filter)
        .is_none()
}

// req: ENG-WORLD-014
#[test]
fn a_routine_npc_walks_through_a_doorway_into_an_interior_without_a_teleport() {
    let mut s = Sim::with(&content(), |w, b| {
        let mut p = PhysicsWorld::new(Layers::new(), 1.0 / 60.0);
        room(&mut p);
        register_physics(w, b, p);
    });
    // A minute before bedtime, the guard stands at its post.
    s.set_time(21, 59);
    s.f.update(0.0);
    s.f.settle();
    let id = placed_id("yard", "g");
    let e = s.live(id);
    s.f.world.remove::<Teleported>(e);
    s.player(WATCHER);
    // A tick gives the navmesh the room, then the tiles around it are built, as frame step 2
    // would before the next tick.
    s.tick();
    {
        let mut p = s.f.world.resource_mut::<Physics>();
        for (x, z) in [(-1, -1), (-1, 0), (0, -1), (0, 0)] {
            let input = p.world.tile_input(TileCoord { x, z }, NavAgent::default());
            p.world.insert_tile(input.build().unwrap()).unwrap();
        }
    }
    s.ticks(30);
    assert!(s.f.world.has::<FullySimulated>(e));
    // At its marker, its activity holds it, not the crowd.
    assert_eq!(s.f.world.get::<NavTarget>(e).map(|t| t.0), None);
    assert!(s.at(id).distance(POST) < 0.5, "{}", s.at(id));
    // At 22:00 the routine hands the crowd the bed, and the guard walks in through the door.
    s.set_time(22, 0);
    let mut last = s.at(id);
    let mut through = false;
    let mut fastest = 0.0f32;
    for _ in 0..20 * 60 {
        s.tick();
        let p = s.at(id);
        assert!(
            !s.f.world.has::<Teleported>(e),
            "marked as teleported at {p}"
        );
        assert!(p.distance(last) < 0.1, "a step from {last} to {p}");
        assert!(seen(&s, p), "out of sight at {p}");
        if p.z.abs() < 0.1 + RADIUS {
            assert!(p.x > DOORWAY.0 && p.x < DOORWAY.1, "in the wall at {p}");
            through = true;
        }
        fastest = fastest.max(p.distance(last));
        last = p;
        let state = s.f.world.get::<RoutineState>(e).unwrap().clone();
        if state.at_rest {
            assert_eq!(state.activity.as_deref(), Some("sleep"));
            break;
        }
    }
    assert!(through, "never crossed the doorway");
    // Its capsule walks at the routine's pace, not the default 1.4 m/s.
    let speed = fastest * 60.0;
    assert!((1.9..2.05).contains(&speed), "at most {speed} m/s");
    // Within reach of the bed, it left navigation for its activity.
    s.tick();
    assert_eq!(s.f.world.resource::<Physics>().nav_state(e), None);
    assert!(s.at(id).distance(BED) < 0.5, "{}", s.at(id));
    assert_eq!(s.f.world.get::<NavTarget>(e).map(|t| t.0), None);
}
