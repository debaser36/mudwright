//! Footsteps end to end: a character walks over scenery, terrain, a door, and shallow water,
//! and step 6 plays the `footstep` entry's sound event for what each foot steps on.

use std::f32::consts::TAU;
use std::sync::Arc;

use mudwright_assets::{AssetRef, CookedAsset};
use mudwright_audio::{Audio, Listener, MixConfig, Mixer, SoundData, SoundSource};
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Schedule, ScheduleBuilder, Transform, add_transform_propagation};
use mudwright_physics::{
    CollisionAsset, HeightMatrix, Layer as BodyLayer, Layers, MovementIntent, PhysicsWorld, Pose,
    Shape,
};
use mudwright_render::{Skeleton, Socket};

use super::*;
use crate::animation::system_tests::clip;
use crate::animation::tests::humanoid;
use crate::animation::{
    AnimatedSkeleton, Animation, Animator, ClipEvent, ClipSet, CueClip, Layer, Priority, Request,
    register_animation,
};
use crate::bounds::Aabb;
use crate::ids::placed_id;
use crate::models::ModelAsset;
use crate::physics::scenery_tests::{model, pump, tick};
use crate::physics::{load_body_collision, register_physics};
use crate::place::BoundsSource;
use crate::sound_event::define_sound_events;
use crate::sounds::{SoundPlace, SoundQueue, Sounds};
use crate::surface_sound::layer_surfaces;
use crate::testkit::{Fixture, validate_content};

const TICK: f32 = 1.0 / 60.0;
/// The walking speed, in m/s.
const WALK: f32 = 1.4;

/// Three sound events heard up to 30 m, and the `footstep` entry playing `step_wood` on wood,
/// `step_grass` on grass, `step_water` in water, and `step_default` elsewhere.
const STEPS: &str = r#"
[[sound_event]]
id = "step_wood"
sounds = [{ sound = "audio/wood.wav" }]
spatial = { min = 1, max = 30 }

[[sound_event]]
id = "step_grass"
sounds = [{ sound = "audio/grass.wav" }]
spatial = { min = 1, max = 30 }

[[sound_event]]
id = "step_water"
sounds = [{ sound = "audio/water.wav" }]
spatial = { min = 1, max = 30 }

[[sound_event]]
id = "step_default"
sounds = [{ sound = "audio/default.wav" }]
spatial = { min = 1, max = 30 }

[[surface_sound]]
id = "footstep"
surfaces = { wood = "step_wood", grass = "step_grass", water = "step_water" }
default = "step_default"
"#;

/// The bounds of the test models, all of which have collision.
struct Lane;

impl BoundsSource for Lane {
    fn asset(&self, path: &str) -> Option<Aabb> {
        match path {
            "models/plank" | "models/flagstone" => Some(Aabb::new(
                Vec3::new(-4.0, 0.0, -2.0),
                Vec3::new(4.0, 0.02, 2.0),
            )),
            "models/slab" => Some(Aabb::new(
                Vec3::new(-20.0, -0.2, -20.0),
                Vec3::new(20.0, 0.0, 20.0),
            )),
            "models/trapdoor" => Some(Aabb::new(Vec3::ZERO, Vec3::new(2.0, 0.04, 1.0))),
            _ => None,
        }
    }
    fn entry(&self, _: &str) -> Option<Aabb> {
        None
    }
    fn has_collision(&self, path: &str) -> bool {
        path.starts_with("models/")
    }
}

/// A model whose collision is a box from `min` to `max`, tagged `surface`.
fn boxed(path: &str, min: Vec3, max: Vec3, surface: Option<&str>) -> [CookedAsset; 2] {
    let asset = CollisionAsset {
        parts: vec![(
            Pose::at((min + max) * 0.5),
            Shape::Box {
                half_extents: (max - min) * 0.5,
            },
        )],
        hull: None,
        surface: surface.map(Arc::from),
    };
    model(path, asset.encode())
}

/// The content's sound events in an audio front, the listener at the origin, each sound a
/// mono second.
fn audio(f: &Fixture) -> (Audio, Mixer) {
    let (mut audio, mixer) = Audio::open(MixConfig::default());
    let mut sound = |_: &str| {
        let data = SoundData::new(48_000, 1, vec![4_000; 48_000]).unwrap();
        Some(SoundSource::from(Arc::new(data)))
    };
    define_sound_events(&mut audio, f.all.values(), &mut sound);
    audio.set_listener(Listener::default());
    (audio, mixer)
}

/// The humanoid clip set: `idle`, and a looping 1 s `walk` whose thighs swing, which sends
/// `foot_left` a quarter into its cycle and `foot_right` three quarters in.
fn walking() -> ClipSet {
    let idle = clip("idle", 1.0, &["pelvis"], |_, _| (Quat::IDENTITY, None));
    let gait = clip("walk", 1.0, &["pelvis", "thigh_l", "thigh_r"], |bone, u| {
        let swing = 0.5 * (u * TAU).sin();
        match bone {
            "pelvis" => (Quat::IDENTITY, Some(Vec3::new(0.0, 0.848, 0.0))),
            "thigh_l" => (Quat::from_rotation_x(swing), None),
            _ => (Quat::from_rotation_x(-swing), None),
        }
    });
    let mut walk = CueClip::looping(gait);
    walk.events = [("foot_left", 0.25), ("foot_right", 0.75)]
        .map(|(name, time)| ClipEvent {
            name: name.into(),
            time,
        })
        .to_vec();
    ClipSet::new("humanoid", "humanoid.glb")
        .with("idle", CueClip::looping(idle))
        .with("walk", walk)
}

/// The 1.6 m humanoid skeleton; with `feet`, with sockets at both feet, a little ahead of
/// them.
fn skeleton(feet: bool) -> Skeleton {
    let socket = |side: &str| Socket {
        name: format!("foot_{side}"),
        bone: format!("foot_{side}"),
        translation: Vec3::new(0.0, -0.04, 0.06),
        rotation: Quat::IDENTITY,
    };
    let sockets = if feet {
        vec![socket("l"), socket("r")]
    } else {
        Vec::new()
    };
    Skeleton {
        sockets: Arc::from(sockets),
        ..humanoid("humanoid.glb", 1.6)
    }
}

/// The content, with physics over `scene`, animation, and the sound queue; loaded.
fn walkway(
    content: &str,
    extra: Vec<CookedAsset>,
    scene: impl FnOnce(&mut PhysicsWorld),
) -> (Fixture, Schedule) {
    let mut b = ScheduleBuilder::new();
    let mut f = Fixture::physical(
        &format!("{STEPS}{content}"),
        |w| {
            let mut p = PhysicsWorld::new(Layers::new(), TICK);
            scene(&mut p);
            register_physics(w, &mut b, p);
            register_animation(w, &mut b);
            add_transform_propagation(&mut b);
            w.insert_resource(SoundQueue::default());
        },
        extra,
        &Lane,
    );
    let schedule = b.build(&mut f.world);
    f.update(0.0);
    f.settle();
    pump(&mut f);
    f.world
        .resource_mut::<Animation>()
        .insert_clip_set(walking());
    (f, schedule)
}

/// The player at `at`, walking along +X on `skeleton`.
fn walker(f: &mut Fixture, at: Vec3, skeleton: Skeleton) -> Entity {
    let p = f
        .streaming
        .spawn_player(&mut f.world, 1, Transform::from_translation(at));
    f.world.insert(p, Animator::new("humanoid"));
    f.world.insert(p, AnimatedSkeleton(skeleton));
    p
}

/// One frame: step 2's collision loads, a tick of walking, then step 6 with the audio flush
/// and 1/60 s of mixing. Returns the footsteps played, with the walker's position.
fn stride(
    f: &mut Fixture,
    schedule: &mut Schedule,
    sounds: &mut Sounds,
    (audio, mixer): &mut (Audio, Mixer),
    p: Entity,
) -> (Vec<(Arc<str>, Vec3)>, Vec3) {
    load_body_collision(&mut f.world, &f.streaming, &mut f.assets);
    pump(f);
    f.world
        .get_mut::<Animator>(p)
        .unwrap()
        .request(Layer::Base, Request::cue("walk", Priority::HIGH));
    f.world.insert(
        p,
        MovementIntent {
            velocity: Vec3::X * WALK,
            ..MovementIntent::default()
        },
    );
    f.world.copy_previous_transforms();
    tick(f, schedule);
    sounds.update(&f.world, 1.0, audio);
    audio.flush(f64::from(TICK));
    mixer.mix(&mut [0.0; 1_600]);
    let played = sounds
        .played()
        .iter()
        .map(|play| match play.place {
            SoundPlace::At(at) => (Arc::clone(&play.event), at),
            ref other => panic!("a footstep at {other:?}"),
        })
        .collect();
    let at = f.world.get::<Transform>(p).unwrap().translation;
    (played, at)
}

/// The sound events in the order they played, each run of one counted once.
fn runs(events: &[Arc<str>]) -> Vec<&str> {
    let mut runs: Vec<&str> = Vec::new();
    for e in events {
        if runs.last() != Some(&&**e) {
            runs.push(e);
        }
    }
    runs
}

// req: ENG-AUD-027
#[test]
fn walking_over_wood_grass_and_an_untagged_asset_plays_their_footsteps_in_turn() {
    // Flat terrain at height 0 whose one layer is grass, with a plank tagged `wood` from
    // x -12 to -4 and an untagged flagstone from 4 to 12 on it, their tops 2 cm up.
    let mut grass = mudwright_terrain::testkit::shaped(65, 1.0, |_, _| 0.0);
    grass.layers[0].surface = Some("grass".to_owned());
    let top = Vec3::new(4.0, 0.02, 2.0);
    let mut extra = boxed(
        "models/plank",
        -top * Vec3::new(1.0, 0.0, 1.0),
        top,
        Some("wood"),
    )
    .to_vec();
    extra.extend(boxed(
        "models/flagstone",
        -top * Vec3::new(1.0, 0.0, 1.0),
        top,
        None,
    ));
    let content = "[[place]]\nid = \"lane\"\nregion = \"vale\"\nload_distance = 100\nscenery = [{ position = [-8, 0, 0], asset = \"models/plank\" }, { position = [8, 0, 0], asset = \"models/flagstone\" }]\nentities = []\n";
    let field_of = grass.clone();
    let (mut f, mut schedule) = walkway(content, extra, |p| {
        let matrix = HeightMatrix::new(&field_of);
        for block in matrix.blocks() {
            block.expand(&field_of, &matrix);
        }
        let field = matrix.finish(&field_of).unwrap();
        p.add_terrain(field, Arc::new(field_of.layer_map()), BodyLayer::WORLD)
            .unwrap();
    });
    // As the terrain's insertion notes them (ENG-TER, Collision).
    f.world.resource_mut::<Physics>().terrain_surfaces = layer_surfaces(&grass);
    let p = walker(&mut f, Vec3::new(-10.0, 0.03, 0.0), skeleton(true));
    let mut sounds = Sounds::new();
    sounds.define_surface_sounds(f.all.values());
    let mut out = audio(&f);

    let mut played = Vec::new();
    while f.world.get::<Transform>(p).unwrap().translation.x < 10.0 {
        let (steps, at) = stride(&mut f, &mut schedule, &mut sounds, &mut out, p);
        assert!(played.len() < 100, "the walk never reaches 10 m: {at}");
        for (event, step) in steps {
            // Each plays on the ground under a foot, beside the character's origin.
            let (want, height) = match step.x {
                x if (-12.0..-4.0).contains(&x) => ("step_wood", 0.02),
                x if (4.0..12.0).contains(&x) => ("step_default", 0.02),
                _ => ("step_grass", 0.0),
            };
            assert_eq!(&*event, want, "a step at {step}");
            assert!((step.y - height).abs() < 0.005, "a step at {step}");
            let beside = Vec3::new(step.x - at.x, 0.0, step.z - at.z).length();
            assert!((0.03..0.5).contains(&beside), "{step} from {at}");
            played.push(event);
        }
    }
    assert_eq!(runs(&played), ["step_wood", "step_grass", "step_default"]);
    assert!(played.len() >= 20, "two steps a second: {}", played.len());
}

/// A floor slab whose top is at height 0; a puddle from x 2 to 6 whose water stands 30 cm
/// deep in a 1 m box; and a trapdoor at x 7.5, a door entity whose collision, tagged `wood`, is
/// a plank from x 7.5 to 9.5 and z -1 to 1 lying 4 cm high.
fn yard() -> (String, Vec<CookedAsset>) {
    let puddle = "{ id = \"puddle\", position = [4, 0, 0], components = { water = { shape = \"box\", size = [4, 1, 4], surface = 0.3 } } }";
    let door = "{ id = \"trapdoor\", position = [7.5, 0, 0], components = { door = { state = \"closed\", locked = false, opening_center = [1, 0, 0], opening_size = [2, 0.1, 2], open_rotation = [0.70710677, 0, 0, 0.70710677] } } }";
    let content = format!(
        "[[place]]\nid = \"yard\"\nregion = \"vale\"\nload_distance = 100\nscenery = [{{ position = [0, 0, 0], asset = \"models/slab\" }}]\nentities = [{puddle}, {door}]\n"
    );
    let mut extra = boxed(
        "models/slab",
        Vec3::new(-20.0, -0.2, -20.0),
        Vec3::new(20.0, 0.0, 20.0),
        None,
    )
    .to_vec();
    extra.extend(boxed(
        "models/trapdoor",
        Vec3::new(0.0, 0.0, -1.0),
        Vec3::new(2.0, 0.04, 1.0),
        Some("wood"),
    ));
    (content, extra)
}

/// The yard, loaded, with the trapdoor's collision asset as its model's.
fn loaded_yard() -> (Fixture, Schedule) {
    let (content, extra) = yard();
    let (mut f, schedule) = walkway(&content, extra, |_| {});
    let door = f.streaming.entities[&placed_id("yard", "trapdoor")];
    let model = AssetRef::parse("models/trapdoor").unwrap();
    f.world.insert(door, ModelAsset(model));
    (f, schedule)
}

// req: ENG-AUD-049
#[test]
fn stepping_into_shallow_water_and_on_a_door_tagged_wood_plays_their_footsteps() {
    let (mut f, mut schedule) = loaded_yard();
    // Without foot sockets, each footstep's ray starts at the character's position.
    let p = walker(&mut f, Vec3::new(0.0, 0.01, 0.0), skeleton(false));
    let mut sounds = Sounds::new();
    sounds.define_surface_sounds(f.all.values());
    let mut out = audio(&f);

    let mut played: Vec<Arc<str>> = Vec::new();
    let mut frames = 0;
    while played.iter().filter(|e| &***e == "step_wood").count() < 2 {
        let (steps, at) = stride(&mut f, &mut schedule, &mut sounds, &mut out, p);
        frames += 1;
        assert!(frames < 1_200, "two steps on the trapdoor never play: {at}");
        for (event, step) in steps {
            let (want, height) = match step.x {
                x if (2.0..6.0).contains(&x) => ("step_water", 0.3),
                x if (7.5..9.5).contains(&x) => ("step_wood", 0.04),
                _ => ("step_default", 0.0),
            };
            assert_eq!(&*event, want, "a step at {step}");
            assert!((step.y - height).abs() < 0.005, "a step at {step}");
            let off = Vec3::new(step.x - at.x, 0.0, step.z - at.z).length();
            assert!(off < 0.05, "at the character's position: {step} from {at}");
            played.push(event);
        }
    }
    assert_eq!(
        runs(&played),
        ["step_default", "step_water", "step_default", "step_wood"]
    );
}

// req: ENG-AUD-027
#[test]
fn a_character_beyond_the_reach_of_the_footstep_entry_plays_no_footsteps() {
    let (mut f, mut schedule) = loaded_yard();
    let p = walker(&mut f, Vec3::new(-10.0, 0.01, 0.0), skeleton(true));
    let mut sounds = Sounds::new();
    sounds.define_surface_sounds(f.all.values());
    let mut out = audio(&f);
    // Its sound events reach 30 m, and the listener stands 40 m away.
    out.0.set_listener(Listener {
        position: Vec3::new(-10.0, 0.0, 40.0),
        ..Listener::default()
    });
    let mut far = 0;
    for _ in 0..120 {
        far += stride(&mut f, &mut schedule, &mut sounds, &mut out, p)
            .0
            .len();
    }
    assert_eq!(far, 0);
    // 20 m away, it is heard.
    out.0.set_listener(Listener {
        position: Vec3::new(-10.0, 0.0, 20.0),
        ..Listener::default()
    });
    let mut near = 0;
    for _ in 0..120 {
        near += stride(&mut f, &mut schedule, &mut sounds, &mut out, p)
            .0
            .len();
    }
    assert!(near >= 3, "{near} footsteps in 2 s");
}

#[test]
fn foot_events_ask_for_footsteps_at_their_feet_and_land_for_a_landing() {
    let e = Entity::from_bits(7);
    let step = |event| Footstep::of_event(e, event);
    let at = |s: Option<Footstep>| s.map(|s| (s.socket, s.entry));
    assert_eq!(
        at(step("foot_left")),
        Some((Some("foot_l".into()), FOOTSTEP_ENTRY.into()))
    );
    assert_eq!(
        at(step("foot_right")),
        Some((Some("foot_r".into()), FOOTSTEP_ENTRY.into()))
    );
    assert_eq!(at(step("land")), Some((None, LANDING_ENTRY.into())));
    assert_eq!(step("swing"), None);
}

#[test]
fn the_footstep_entry_validates_against_its_sound_events() {
    let world = {
        let mut w = mudwright_ecs::World::new();
        crate::stream::register_components(&mut w);
        w.end_startup();
        w
    };
    let (v, _) = validate_content(&world, STEPS, &mudwright_content::LogicRegistry::new());
    assert!(v.errors.is_empty(), "{:?}", v.errors);
}
