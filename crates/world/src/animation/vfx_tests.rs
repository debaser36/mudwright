//! Tests of visual effects (ENG-ANIM, Visual effects).

use std::sync::Arc;

use mudwright_content::RunValue;
use mudwright_core::BudgetRow;
use mudwright_core::math::{Quat, Vec3, Vec4};
use mudwright_ecs::{
    Entity, Phase, Schedule, ScheduleBuilder, Transform, World, add_transform_propagation,
};
use mudwright_render::{GraphicsSettings, InteriorVolume, Prepared, Scene};

use super::*;
use crate::npc::tests::Sim;
use crate::testkit::{place, within_budget};

const RAIN: Vec4 = Vec4::new(0.0, 0.0, 1.0, 1.0);
const FIRE: Vec4 = Vec4::new(1.0, 0.0, 0.0, 1.0);

/// A world with transform propagation and visual effects, run frame by frame.
struct Fx {
    w: World,
    s: Schedule,
}

impl Fx {
    fn new() -> Self {
        let mut w = World::new();
        let mut b = ScheduleBuilder::new();
        add_transform_propagation(&mut b);
        register_visual_effects(&mut w, &mut b);
        w.end_startup();
        let s = b.build(&mut w);
        w.resource_mut::<Scene>().interpolation = 1.0;
        Self { w, s }
    }

    fn play(&mut self, effect: &str, def: &VisualEffect, place: EffectPlace) -> EffectId {
        let def = Arc::new(def.clone());
        self.w
            .resource_mut::<VisualEffects>()
            .play(effect, def, place)
    }

    fn entity(&mut self, at: Vec3) -> Entity {
        let e = self.w.spawn();
        self.w.insert(e, Transform::from_translation(at));
        e
    }

    fn move_to(&mut self, e: Entity, at: Vec3) {
        self.w.insert(e, Transform::from_translation(at));
    }

    /// One frame of `seconds`: what it submitted to render.
    fn frame(&mut self, seconds: f32) -> Prepared {
        self.w.copy_previous_transforms();
        self.w.resource_mut::<Scene>().frame_seconds = seconds;
        self.s.run_phase(&mut self.w, Phase::RenderExtract);
        self.w
            .resource_mut::<Scene>()
            .prepare(1.0, &GraphicsSettings::default())
    }

    fn live(&self, id: EffectId) -> usize {
        self.w
            .resource::<VisualEffects>()
            .live_particles(id)
            .unwrap_or(0)
    }
}

fn point(position: Vec3) -> EffectPlace {
    EffectPlace::Point {
        position,
        rotation: Quat::IDENTITY,
    }
}

/// The positions drawn this frame in a color.
fn drawn(p: &Prepared, color: Vec4) -> Vec<Vec3> {
    p.particles
        .iter()
        .flat_map(|b| &b.particles)
        .filter(|q| q.color == color)
        .map(|q| q.position)
        .collect()
}

/// Rain falling from a box around its origin, 30 m wide and 20 m high.
fn rain() -> VisualEffect {
    VisualEffect {
        looping: true,
        emitters: vec![Emitter {
            rate: 3_000.0,
            lifetime: 1.5,
            speed: 8.0,
            direction: Vec3::NEG_Y,
            gravity: 1.0,
            color: vec![RAIN],
            spawn_box: Vec3::new(30.0, 20.0, 30.0),
            ..Emitter::default()
        }],
        ..VisualEffect::default()
    }
}

/// A fire whose particles rise slowly around its origin.
fn fire(rate: f32) -> VisualEffect {
    VisualEffect {
        looping: true,
        emitters: vec![Emitter {
            rate,
            lifetime: 1.0,
            speed: 0.5,
            spread: 20.0,
            color: vec![FIRE],
            ..Emitter::default()
        }],
        ..VisualEffect::default()
    }
}

/// A looping emitter shooting along X.
fn emitter(rate: f32, lifetime: f32, speed: f32) -> VisualEffect {
    VisualEffect {
        looping: true,
        emitters: vec![Emitter {
            rate,
            lifetime,
            speed,
            direction: Vec3::X,
            ..Emitter::default()
        }],
        ..VisualEffect::default()
    }
}

// req: ENG-ANIM-017
#[test]
fn rain_on_open_terrain_draws_no_particle_below_it_while_a_fire_below_keeps_its_own() {
    let mut fx = Fx::new();
    let terrain = Arc::new(mudwright_terrain::testkit::shaped(65, 1.0, |c, r| {
        3.0 + (c as f32 / 5.0).sin() * 1.5 + (r as f32 / 7.0).cos()
    }));
    let height = |p: Vec3| {
        let (gx, gz) = (
            (p.x - terrain.origin[0]) / terrain.spacing,
            (p.z - terrain.origin[1]) / terrain.spacing,
        );
        terrain.ground_height(gx, gz)
    };
    let middle = Vec3::new(terrain.origin[0] + 32.0, 0.0, terrain.origin[1] + 32.0);
    let camera = middle + Vec3::Y * (height(middle) + 1.7);
    {
        let mut scene = fx.w.resource_mut::<Scene>();
        scene.terrain = Some(Arc::clone(&terrain));
        scene.camera.position = camera;
    }
    fx.play("rain", &rain(), EffectPlace::Camera);
    // A fire in a cellar, 3 m below the ground.
    let cellar = middle + Vec3::new(5.0, 0.0, 5.0);
    let cellar = cellar + Vec3::Y * (height(cellar) - 3.0);
    fx.play("fire", &fire(50.0), point(cellar));
    let (mut rain_drawn, mut fire_below) = (0, 0);
    for _ in 0..600 {
        let p = fx.frame(1.0 / 60.0);
        for q in drawn(&p, RAIN) {
            assert!(q.y >= height(q) - 1.0e-4, "rain at {q} below {}", height(q));
            rain_drawn += 1;
        }
        fire_below += drawn(&p, FIRE)
            .into_iter()
            .filter(|q| q.y < height(*q))
            .count();
    }
    assert!(rain_drawn > 100_000, "{rain_drawn}");
    assert!(fire_below > 10_000, "{fire_below}");
}

// req: ENG-ANIM-017
#[test]
fn once_the_grid_is_released_particles_meet_the_ground_of_the_height_field() {
    use mudwright_physics::HeightMatrix;
    let t = mudwright_terrain::testkit::shaped(65, 1.0, |c, r| {
        (c as f32 / 4.0).sin() * 2.0 + r as f32 * 0.05
    });
    let matrix = HeightMatrix::new(&t);
    for block in matrix.blocks() {
        block.expand(&t, &matrix);
    }
    let field = matrix.finish(&t).unwrap();
    let (grid, field) = (vfx::Ground::Grid(&t), vfx::Ground::Field(&field));
    let mut random = crate::random::SimRandom::seeded(3);
    for _ in 0..500 {
        let p = Vec3::new(
            t.origin[0] + random.range(0.0, 64.0),
            0.0,
            t.origin[1] + random.range(0.0, 64.0),
        );
        let (a, b) = (grid.height(p).unwrap(), field.height(p).unwrap());
        assert!((a - b).abs() < 1.0e-3, "{p}: {a} and {b}");
    }
}

// req: ENG-ANIM-025
#[test]
fn rain_draws_no_particle_inside_an_interior_volume_while_a_fire_inside_keeps_its_own() {
    let mut fx = Fx::new();
    let house = InteriorVolume {
        position: Vec3::new(0.0, 2.0, 0.0),
        rotation: Quat::from_rotation_y(0.4),
        size: Vec3::new(8.0, 4.0, 10.0),
        ambient_color: Vec3::ONE,
        ambient_intensity: 1.0,
        exposure_bias: 0.0,
        directional_off: true,
        entry: Arc::from("house"),
        index: 0,
    };
    {
        let mut scene = fx.w.resource_mut::<Scene>();
        scene.add_volume(house.clone());
        scene.camera.position = Vec3::new(1.0, 1.7, 0.5);
    }
    fx.play("rain", &rain(), EffectPlace::Camera);
    fx.play("fire", &fire(50.0), point(Vec3::new(-2.0, 0.5, 2.0)));
    let (mut outside, mut fire_inside) = (0, 0);
    for _ in 0..600 {
        let p = fx.frame(1.0 / 60.0);
        for q in drawn(&p, RAIN) {
            assert!(!house.contains(q), "rain inside at {q}");
            outside += 1;
        }
        fire_inside += drawn(&p, FIRE)
            .into_iter()
            .filter(|q| house.contains(*q))
            .count();
    }
    assert!(outside > 100_000, "{outside}");
    assert!(fire_inside > 10_000, "{fire_inside}");
}

// req: ENG-ANIM-018
#[test]
fn a_trail_covers_its_last_length_of_the_tip_without_gaps_at_30_and_144_fps() {
    for fps in [30.0f32, 144.0] {
        let mut fx = Fx::new();
        let tip = fx.entity(Vec3::ZERO);
        let sword = VisualEffect {
            looping: true,
            trail: Some(Trail {
                length: 0.2,
                width: 0.05,
                color: vec![Vec4::ONE, Vec4::ZERO],
                material: None,
            }),
            ..VisualEffect::default()
        };
        let place = EffectPlace::Entity {
            entity: tip,
            socket: None,
        };
        fx.play("swing", &sword, place);
        let dt = 1.0 / fps;
        let step = 20.0 * dt;
        let mut last = None;
        for n in 0..fps as usize {
            let x = step * n as f32;
            fx.move_to(tip, Vec3::new(x, 1.0, 0.0));
            last = Some((x, fx.frame(dt)));
        }
        let (x, p) = last.unwrap();
        assert_eq!(p.ribbons.len(), 1);
        let strip = &p.ribbons[0].strips[0];
        let head = strip[0].position;
        let tail = strip.last().unwrap().position;
        assert!(
            (head - Vec3::new(x, 1.0, 0.0)).length() < 1.0e-3,
            "{fps}: {head}"
        );
        let oldest = x - 20.0 * 0.2;
        assert!(
            (tail.x - oldest).abs() <= step + 1.0e-3,
            "{fps}: tail {tail} for {oldest}"
        );
        for pair in strip.windows(2) {
            let gap = pair[0].position.distance(pair[1].position);
            assert!(gap <= step + 1.0e-3, "{fps}: a gap of {gap}");
        }
    }
}

// req: ENG-ANIM-040
#[test]
fn effects_beyond_their_draw_distance_dont_simulate_and_play_once_nearer() {
    let mut fx = Fx::new();
    let fire = fire(50.0);
    let around = |r: f32, k: usize| {
        let a = k as f32 / 50.0 * std::f32::consts::TAU;
        Vec3::new(a.cos() * r, 0.0, a.sin() * r)
    };
    let fires: Vec<(Entity, EffectId)> = (0..50)
        .map(|k| {
            let e = fx.entity(around(100.0, k));
            let id = fx.play(
                "fire",
                &fire,
                EffectPlace::Entity {
                    entity: e,
                    socket: None,
                },
            );
            (e, id)
        })
        .collect();
    fx.frame(1.0 / 60.0);
    let _ = fx.s.take_row_times().count();
    const FRAMES: u32 = 200;
    for _ in 0..FRAMES {
        let p = fx.frame(1.0 / 60.0);
        assert!(p.particles.is_empty());
    }
    let vfx: std::time::Duration =
        fx.s.take_row_times()
            .filter(|(row, _)| *row == BudgetRow::Vfx)
            .map(|(_, t)| t)
            .sum();
    within_budget(
        "50 effects beyond their draw distance, per frame",
        vfx / FRAMES,
        std::time::Duration::from_micros(10),
    );
    for (k, &(e, _)) in fires.iter().enumerate() {
        fx.move_to(e, around(20.0, k));
    }
    let mut p = fx.frame(1.0 / 60.0);
    for _ in 0..30 {
        p = fx.frame(1.0 / 60.0);
    }
    assert!(fires.iter().all(|&(_, id)| fx.live(id) > 0));
    assert!(drawn(&p, FIRE).len() >= 50);
    // One-shots don't resume: one beyond its draw distance is discarded, at its start or later.
    let sparks = VisualEffect {
        looping: false,
        duration: 10.0,
        ..fire.clone()
    };
    let far = fx.play("sparks", &sparks, point(around(100.0, 0)));
    let (e, _) = fires[0];
    let on = EffectPlace::Entity {
        entity: e,
        socket: None,
    };
    let carried = fx.play("sparks", &sparks, on);
    fx.frame(1.0 / 60.0);
    let effects = fx.w.resource::<VisualEffects>();
    assert!(!effects.is_playing(far) && effects.is_playing(carried));
    drop(effects);
    fx.move_to(e, around(100.0, 0));
    fx.frame(1.0 / 60.0);
    assert!(!fx.w.resource::<VisualEffects>().is_playing(carried));
}

// req: ENG-ANIM-049
#[test]
fn an_instance_keeps_to_4096_particles_and_a_frame_to_60000_nearest_first() {
    let spray = emitter(10_000.0, 2.0, 0.0);
    let mut fx = Fx::new();
    let one = fx.play("spray", &spray, point(Vec3::new(5.0, 0.0, 0.0)));
    for _ in 0..600 {
        fx.frame(1.0 / 60.0);
        assert!(fx.live(one) <= INSTANCE_PARTICLES);
    }
    assert_eq!(fx.live(one), INSTANCE_PARTICLES);

    let mut fx = Fx::new();
    // Twenty instances from 2 m to 40 m away, requested farthest first.
    let ids: Vec<EffectId> = (0..20)
        .rev()
        .map(|k| {
            fx.play(
                "spray",
                &spray,
                point(Vec3::new(2.0 + 2.0 * k as f32, 0.0, 0.0)),
            )
        })
        .collect();
    let nearest = ids[19];
    for frame in 0..600 {
        let p = fx.frame(1.0 / 60.0);
        let total: usize = p.particles.iter().map(|b| b.particles.len()).sum();
        assert!(total <= FRAME_PARTICLES, "{frame}: {total}");
        let live: usize = ids.iter().map(|id| fx.live(*id)).sum();
        assert!(live <= FRAME_PARTICLES, "{frame}: {live} live");
        if frame >= 150 {
            assert_eq!(fx.live(nearest), INSTANCE_PARTICLES, "frame {frame}");
        }
    }
}

// req: ENG-ANIM-026
#[test]
fn simulating_ten_combat_effects_of_1000_particles_takes_at_most_0_5_ms_a_frame() {
    // The benchmark scene's fight with 10 NPCs, each with an effect of 1,000 live particles
    // moving and falling with drag, from 2 m to 20 m away: a heavy fight, since a hit's sparks
    // or a torch's flame are a few hundred.
    let spray = VisualEffect {
        emitters: vec![Emitter {
            gravity: 1.0,
            drag: 0.5,
            spread: 30.0,
            size: vec![0.05, 0.1],
            color: vec![Vec4::ONE, Vec4::new(1.0, 0.5, 0.0, 0.0)],
            ..emitter(500.0, 2.0, 3.0).emitters[0].clone()
        }],
        ..emitter(500.0, 2.0, 3.0)
    };
    let mut fx = Fx::new();
    let ids: Vec<EffectId> = (0..10)
        .map(|k| {
            let at = Vec3::new(2.0 + 2.0 * k as f32, 0.0, 0.0);
            fx.play("spray", &spray, point(at))
        })
        .collect();
    for _ in 0..150 {
        fx.frame(1.0 / 60.0);
    }
    let live: usize = ids.iter().map(|id| fx.live(*id)).sum();
    assert!(live >= 9_500, "{live} live");
    // The fastest of 10 batches of 20 frames, so a batch a shared CI runner preempts doesn't
    // count.
    let frames = 20;
    let simulation = (0..10)
        .map(|_| {
            let _ = fx.s.take_row_times().count();
            for _ in 0..frames {
                fx.frame(1.0 / 60.0);
            }
            let vfx: std::time::Duration =
                fx.s.take_row_times()
                    .filter(|(row, _)| *row == BudgetRow::Vfx)
                    .map(|(_, t)| t)
                    .sum();
            vfx / frames
        })
        .min()
        .unwrap();
    within_budget(
        "simulating 10 effects of 1,000 particles, per frame",
        simulation,
        std::time::Duration::from_micros(500),
    );
}

// req: ENG-ANIM-053
#[test]
fn a_stalled_frame_advances_effects_by_a_tenth_of_a_second_and_far_emitters_spawn_at_half_rate() {
    let mut fx = Fx::new();
    fx.play("sparks", &emitter(100.0, 30.0, 10.0), point(Vec3::ZERO));
    for _ in 0..30 {
        fx.frame(1.0 / 60.0);
    }
    let before = drawn(&fx.frame(1.0 / 60.0), Vec4::ONE);
    let after = drawn(&fx.frame(1.0), Vec4::ONE);
    assert!(before.len() >= 40);
    for (a, b) in before.iter().zip(&after) {
        assert!(a.distance(*b) <= 10.0 * MAX_STEP + 1.0e-4, "{a} to {b}");
    }

    let mut fx = Fx::new();
    let far = fx.play(
        "sparks",
        &emitter(100.0, 30.0, 0.0),
        point(Vec3::new(40.0, 0.0, 0.0)),
    );
    fx.frame(1.0 / 60.0);
    for _ in 0..600 {
        fx.frame(1.0 / 60.0);
    }
    // 10 s at 40 m: 50 ± 5 per second.
    let spawned = fx.live(far);
    assert!((450..=550).contains(&spawned), "{spawned}");
}

// req: ENG-ANIM-054
#[test]
fn stopping_an_effect_on_an_entity_ends_only_its_looping_instance_of_it() {
    let mut fx = Fx::new();
    let (a, b) = (fx.entity(Vec3::ZERO), fx.entity(Vec3::X));
    let on = |entity| EffectPlace::Entity {
        entity,
        socket: None,
    };
    let fire_a = fx.play("fire", &fire(20.0), on(a));
    let smoke_a = fx.play("smoke", &fire(20.0), on(a));
    let fire_b = fx.play("fire", &fire(20.0), on(b));
    let one_shot = VisualEffect {
        looping: false,
        duration: 5.0,
        ..emitter(10.0, 5.0, 1.0)
    };
    let spark_a = fx.play("fire", &one_shot, on(a));
    fx.frame(1.0 / 60.0);
    fx.w.resource_mut::<VisualEffects>().stop("fire", a);
    fx.frame(1.0 / 60.0);
    let effects = fx.w.resource::<VisualEffects>();
    assert!(!effects.is_playing(fire_a));
    assert!(effects.is_playing(smoke_a) && effects.is_playing(fire_b));
    // A one-shot of the same name isn't looping, and plays on.
    assert!(effects.is_playing(spark_a));
}

const EFFECTS: &str = r#"[[visual_effect]]
id = "fire"
looping = true

[[visual_effect.emitters]]
rate = 20
lifetime = 1
color = [[1, 0, 0, 1]]

[[visual_effect]]
id = "smoke"
looping = true

[[visual_effect.emitters]]
rate = 5
lifetime = 4
speed = 1
"#;

// req: ENG-ANIM-054
#[test]
fn play_and_stop_visual_effect_start_and_stop_effects_on_an_entity_from_content() {
    let content = format!(
        "{EFFECTS}{}",
        place("yard", 0.0, "load_distance = 50\n", "", "tex/other")
    );
    let mut s = Sim::with(&content, |w, b| {
        add_transform_propagation(b);
        register_visual_effects(w, b);
    });
    s.f.update(0.0);
    s.f.settle();
    let p = s.player(Vec3::ZERO);
    let fx = |name: &str| RunValue::Entry(VISUAL_EFFECT_KIND.to_owned(), name.to_owned());
    for name in ["fire", "smoke"] {
        s.effect("play_visual_effect", vec![fx(name), RunValue::Entity(1)]);
    }
    vfx::simulate(&mut s.f.world);
    let playing = |s: &Sim| -> Vec<String> {
        let effects = s.f.world.resource::<VisualEffects>();
        effects
            .playing_on(p)
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(playing(&s), ["fire", "smoke"]);
    s.effect("stop_visual_effect", vec![fx("fire"), RunValue::Entity(1)]);
    vfx::simulate(&mut s.f.world);
    assert_eq!(playing(&s), ["smoke"]);
}
