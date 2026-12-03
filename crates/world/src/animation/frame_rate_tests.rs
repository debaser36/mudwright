//! Playback depends on ticks only: 20 NPCs doing an activity with variations, drawn at 30 fps,
//! 60 fps, and uncapped, play the same cues at the same times and weights after 3600 ticks;
//! and 50 of them animate within the tick's 1.3 ms.

use mudwright_core::math::Vec3;
use mudwright_core::serial::{Serial, Value};
use mudwright_ecs::add_transform_propagation;
use mudwright_physics::{Layers, PhysicsWorld};
use mudwright_render::{GraphicsSettings, MeshInfo, Scene, Sphere};

use super::activity_tests::{npc, phase, set};
use super::rate::rate_of;
use super::system_tests::{SKIN, TICK, floor};
use super::tests::humanoid;
use super::*;
use crate::extract::{Model, add_extract_systems};
use crate::npc::tests::Sim;
use crate::physics::register_physics;
use crate::testkit::place;

const SWEEPERS: usize = 20;
/// Steps of 1/240 s per tick.
const TICK_STEPS: u32 = 4;

const SWEEP: &str = r#"[[activity]]
id = "sweep"
loop = "sweep"
variations = [{ cue = "scratch" }, { cue = "stretch", weight = 2 }]
variation_interval = [1, 4]

[[character]]
id = "sweeper"
name = "Sweeper"
body = "bodies/sweeper"

[[character.plans]]
id = "normal"
periods = [{ at = "00:00", role = "spot", activity = "sweep" }]
"#;

/// Where the `i`th sweeper sweeps: five abreast in rows 8 m behind the camera to 28 m in front
/// of it, so the rows nearest the camera are evaluated every tick and the farthest every 2nd
/// tick while in view.
fn spot(i: usize) -> Vec3 {
    Vec3::new(
        -8.0 + 4.0 * (i % 5) as f32,
        0.0,
        8.0 - 12.0 * (i / 5) as f32,
    )
}

/// The inn with 20 sweepers at their spots, the player among them, so all are fully simulated,
/// and a scene a renderer draws, with each sweeper drawn.
fn sweepers() -> Sim {
    let spots: Vec<Vec3> = (0..SWEEPERS).map(spot).collect();
    sweepers_at(&spots)
}

/// As [`sweepers`], with a sweeper at each of `spots`.
fn sweepers_at(spots: &[Vec3]) -> Sim {
    let mut entities = Vec::new();
    for (i, &p) in spots.iter().enumerate() {
        entities.push(format!(
            "{{ id = \"spot{i}\", position = [{}, 0, {}], rotation = [0, 180, 0] }}",
            p.x, p.z
        ));
        entities.push(format!(
            "{{ id = \"s{i}\", position = [{}, 0, {}], defines = \"sweeper\", roles = {{ spot = \"spot{i}\" }} }}",
            p.x, p.z
        ));
    }
    let content = format!(
        "{SWEEP}{}",
        place(
            "inn",
            0.0,
            "load_distance = 50\n",
            &entities.join(", "),
            "tex/other"
        )
    );
    let mut s = Sim::with_assets(
        &content,
        |w, b| {
            let mut p = PhysicsWorld::new(Layers::new(), TICK);
            floor(&mut p);
            register_physics(w, b, p);
            register_animation(w, b);
            add_transform_propagation(b);
            add_extract_systems(b);
        },
        Some(Vec::new()),
    );
    s.f.world.resource_mut::<Animation>().insert_clip_set(set());
    s.set_time(12, 0);
    s.f.update(0.0);
    s.f.settle();
    s.player(Vec3::new(2.0, SKIN, -10.0));
    let mesh = {
        let mut scene = s.f.world.resource_mut::<Scene>();
        scene.rendered = true;
        scene.add_mesh(MeshInfo {
            bounds: Sphere {
                center: Vec3::Y,
                radius: 1.0,
            },
            levels: 1,
            parts: 1,
            uv_density: 1.0,
        })
    };
    for i in 0..spots.len() {
        let e = npc(&s, &format!("s{i}"));
        s.f.world.insert(e, Animator::new("patron"));
        s.f.world
            .insert(e, AnimatedSkeleton(humanoid("humanoid.glb", 1.6)));
        s.f.world.insert(
            e,
            Model {
                skinned: true,
                ..Model::new(mesh)
            },
        );
    }
    s
}

/// What a run left: each sweeper's saved animator, position, and pose update rate after 3600
/// ticks, and the number of variations played.
struct Run {
    animators: Vec<Value>,
    positions: Vec<Vec3>,
    rates: Vec<Option<UpdateRate>>,
    variations: usize,
}

/// Ticks the sweepers 3600 times, with frames of `frames` steps of 1/240 s in turn: each frame
/// runs the ticks its time adds up to, then render-extract at the frame's interpolation factor
/// and the frame's preparation, which reports what it drew.
fn run(frames: &[u32]) -> Run {
    let mut s = sweepers();
    let all: Vec<_> = (0..SWEEPERS).map(|i| npc(&s, &format!("s{i}"))).collect();
    let (mut ticks, mut carry, mut variations) = (0, 0, 0);
    for k in 0.. {
        let steps = frames[k % frames.len()];
        carry += steps;
        while carry >= TICK_STEPS && ticks < 3600 {
            carry -= TICK_STEPS;
            ticks += 1;
            let before: Vec<_> = all.iter().map(|&e| phase(&s, e)).collect();
            s.tick();
            variations += all
                .iter()
                .zip(before)
                .filter(|&(&e, b)| {
                    phase(&s, e) == Some(ActivityPhase::Variation)
                        && b != Some(ActivityPhase::Variation)
                })
                .count();
        }
        if ticks == 3600 {
            break;
        }
        s.f.world.resource_mut::<Scene>().interpolation = carry as f32 / TICK_STEPS as f32;
        s.frame(steps as f32 / 240.0);
        s.f.world
            .resource_mut::<Scene>()
            .prepare(16.0 / 9.0, &GraphicsSettings::default());
    }
    Run {
        animators: all
            .iter()
            .map(|&e| s.f.world.get::<Animator>(e).unwrap().to_value())
            .collect(),
        positions: all
            .iter()
            .map(|&e| {
                s.f.world
                    .get::<mudwright_ecs::Transform>(e)
                    .unwrap()
                    .translation
            })
            .collect(),
        rates: all.iter().map(|&e| rate_of(&s.f.world, e)).collect(),
        variations,
    }
}

// req: ENG-ANIM-012
#[test]
fn twenty_npcs_play_the_same_cues_times_and_weights_at_30_fps_60_fps_and_uncapped() {
    // 30 fps: two ticks a frame. 60 fps: one. Uncapped: frames of 240, 120, and 80 fps.
    let capped_30 = run(&[8]);
    let capped_60 = run(&[4]);
    let uncapped = run(&[1, 2, 1, 3, 1, 1, 2]);
    // Every sweeper plays a variation every few seconds: about 12 in the 60 s of each run.
    assert!(
        capped_60.variations > SWEEPERS * 10,
        "{}",
        capped_60.variations
    );
    // The rows near the camera are evaluated every tick, and the farthest, in view by what the
    // frames reported, every 2nd tick.
    for run in [&capped_30, &capped_60, &uncapped] {
        assert_eq!(run.rates[0], Some(UpdateRate::EveryTick));
        assert_eq!(run.rates[SWEEPERS - 1], Some(UpdateRate::Every(2)));
    }
    for (other, what) in [(&capped_30, "30 fps"), (&uncapped, "uncapped")] {
        assert_eq!(other.variations, capped_60.variations, "{what}");
        for i in 0..SWEEPERS {
            assert_eq!(
                other.animators[i], capped_60.animators[i],
                "sweeper {i} at {what}"
            );
            assert_eq!(
                other.positions[i], capped_60.positions[i],
                "sweeper {i} at {what}"
            );
        }
    }
}

/// One tick, and a frame of 1/60 s drawn.
fn tick_and_draw(s: &mut Sim) {
    s.tick();
    s.f.world.resource_mut::<Scene>().interpolation = 0.0;
    s.frame(1.0 / 60.0);
    s.f.world
        .resource_mut::<Scene>()
        .prepare(16.0 / 9.0, &GraphicsSettings::default());
}

// req: ENG-ANIM-021
#[test]
fn fifty_sweeping_npcs_animate_within_1_3_ms_a_tick() {
    // The benchmark scene's 50 fully simulated NPCs: ten abreast in five rows around the
    // player, drawn, each with its activity's loop and variations.
    let spots: Vec<Vec3> = (0..50)
        .map(|i| {
            Vec3::new(
                -18.0 + 4.0 * (i % 10) as f32,
                0.0,
                8.0 - 8.0 * (i / 10) as f32,
            )
        })
        .collect();
    let mut s = sweepers_at(&spots);
    let all: Vec<_> = (0..spots.len())
        .map(|i| npc(&s, &format!("s{i}")))
        .collect();
    for _ in 0..60 {
        tick_and_draw(&mut s);
    }
    assert!(all.iter().all(|&e| phase(&s, e).is_some()));
    // The fastest of 10 batches of 20 ticks, so a batch a shared CI runner preempts doesn't
    // count.
    let ticks = 20;
    let animation = (0..10)
        .map(|_| {
            let _ = s.row_time(mudwright_core::BudgetRow::Animation);
            for _ in 0..ticks {
                tick_and_draw(&mut s);
            }
            s.row_time(mudwright_core::BudgetRow::Animation) / ticks
        })
        .min()
        .unwrap();
    crate::testkit::within_budget(
        "animating 50 NPCs, per tick",
        animation,
        std::time::Duration::from_micros(1300),
    );
}
