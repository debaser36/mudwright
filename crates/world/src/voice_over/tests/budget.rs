//! Step 6's budget (ENG-AUD, Budget), in a scene that stands in for the benchmark scene until
//! it exists: a voiced conversation, 50 NPCs walking around the player with footsteps, 10 of
//! them swinging and hitting, 30 looping and 10 interval scenery emitters, music and an
//! ambience bed, and the occlusion rays of every world sound against walls.

use super::*;
use mudwright_ecs::Entity;

use crate::music::{AMBIENCE_BED_KIND, MUSIC_TRACK_KIND, tracks};
use crate::sounds::{SoundPlace, SoundPlay};
use crate::testkit::within_budget;

/// The frames measured, after the scene has settled.
const FRAMES: usize = 600;
/// The NPCs besides the smith, on a grid around the player.
const NPCS: usize = 49;
/// The NPCs that swing and hit, every [`SWING`] ticks each, staggered.
const FIGHTERS: usize = 10;
const SWING: usize = 45;
/// Ticks between two footsteps of one walker, staggered over the walkers.
const STRIDE: usize = 24;

/// The scene's sound events, music, bed, and emitters, besides [`STEPS`].
fn scene() -> String {
    let mut scenery = Vec::new();
    for i in 0..30 {
        let (angle, radius) = (i as f32 * 0.21, 6.0 + (i % 5) as f32 * 5.0);
        let (x, z) = (angle.cos() * radius, angle.sin() * radius);
        scenery.push(format!(
            "{{ position = [{x}, 0, {z}], sound = {{ event = \"stream\" }} }}"
        ));
    }
    for i in 0..10 {
        let angle = i as f32 * 0.63;
        let (x, z) = (angle.cos() * 8.0, angle.sin() * 8.0);
        scenery.push(format!(
            "{{ position = [{x}, 3, {z}], sound = {{ event = \"bird\", mode = \"interval\", interval = [1, 3] }} }}"
        ));
    }
    format!(
        r#"{STEPS}
[[sound_event]]
id = "swing"
sounds = [{{ sound = "audio/swing.wav" }}]
spatial = {{ min = 1, max = 30 }}

[[sound_event]]
id = "hit"
sounds = [{{ sound = "audio/hit.wav" }}]
spatial = {{ min = 1, max = 30 }}

[[sound_event]]
id = "stream"
sounds = [{{ sound = "audio/stream.wav" }}]
bus = "ambience"
spatial = {{ min = 2, max = 20 }}

[[sound_event]]
id = "bird"
sounds = [{{ sound = "audio/bird.wav" }}]
bus = "ambience"
spatial = {{ min = 2, max = 20 }}

[[music_track]]
id = "exploration"
sound = "music/exploration.ogg"

[[music_track]]
id = "tension"
sound = "music/tension.ogg"
priority = 10
condition = "vars.world.asked"

[[ambience_bed]]
id = "outdoor"
sound = "ambience/wind.ogg"

[[place]]
id = "glade"
region = "vale"
scenery = [{}]
"#,
        scenery.join(", ")
    )
}

/// The NPCs, each starting with `, `, on a 7 by 7 grid 4 m apart around the player.
fn npcs() -> String {
    (0..NPCS)
        .map(|i| {
            let (x, z) = ((i % 7) as f32 * 4.0 - 12.0, (i / 7) as f32 * 4.0 - 12.5);
            format!(", {{ id = \"n{i}\", position = [{x}, 0, {z}], defines = \"guard\" }}")
        })
        .collect()
}

/// The ground, and four walls 9 m from the player across the diagonals, which occlude what
/// lies behind them.
fn physics() -> Physics {
    let mut physics = Physics::new(PhysicsWorld::new(Layers::new(), DT as f32));
    let mut add = |at: Vec3, half_extents: Vec3| {
        let shape = Shape::Box { half_extents };
        let desc = BodyDesc::new(
            BodyKind::Static,
            Pose::at(at),
            shape,
            Layer::WORLD,
            Owner::Entity(0),
        );
        physics.world.add_body(desc).unwrap();
    };
    add(Vec3::new(0.0, -0.1, 0.0), Vec3::new(40.0, 0.1, 40.0));
    for (x, z) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
        add(Vec3::new(x * 6.4, 2.0, z * 6.4), Vec3::new(3.0, 2.0, 3.0));
    }
    physics
}

/// One tick's sounds: each walker's footstep in its turn, and each fighter's swing and the
/// hit 10 ticks later. Returns how many it queued.
fn queue(kit: &Kit, walkers: &[Entity], tick: usize) -> usize {
    let mut queue = kit.s.f.world.resource_mut::<SoundQueue>();
    let mut queued = 0;
    for (i, &entity) in walkers.iter().enumerate() {
        if tick % STRIDE == i % STRIDE {
            queued += 1;
            queue.push_step(Footstep {
                entity,
                socket: None,
                entry: Arc::from(FOOTSTEP_ENTRY),
            });
        }
    }
    for (i, &entity) in walkers[..FIGHTERS].iter().enumerate() {
        let event = match (tick + i * 4) % SWING {
            0 => "swing",
            10 => "hit",
            _ => continue,
        };
        queued += 1;
        queue.push(SoundPlay {
            event: Arc::from(event),
            place: SoundPlace::Entity {
                entity,
                socket: None,
            },
        });
    }
    queued
}

/// Keeps the conversation with the smith going: the player hears the topic again whenever it
/// ends.
fn converse(kit: &mut Kit) {
    match shown(&kit.s.f.world) {
        Shown::Menu(items, _) => match items.iter().position(|(t, _)| t == "Speak") {
            Some(speak) => pick_choice(&kit.s.f.world, speak),
            None => request_end(&kit.s.f.world),
        },
        Shown::Nothing => kit
            .s
            .effect("start_conversation", vec![RunValue::Entity(smith())]),
        _ => {}
    }
}

// req: ENG-AUD-039
#[test]
fn step_6_of_a_busy_scene_stays_within_0_3_ms_at_the_99th_percentile() {
    let mut kit = Kit::with_content(
        REPEATED,
        &[("vvvvv1", wav(1.5, LEVEL)), ("vvvvv2", wav(0.7, -LEVEL))],
        &npcs(),
        &scene(),
    );
    for _ in 0..10 {
        kit.s.f.update(0.0);
        kit.s.f.settle();
    }
    assert!(kit.s.f.streaming.is_loaded("glade"));
    let short = SoundSource::from(Arc::new(
        SoundData::new(RATE, 1, vec![4_000; 14_400]).unwrap(),
    ));
    define_sound_events(&mut kit.audio, kit.s.f.all.values(), &mut |_| {
        Some(short.clone())
    });
    kit.track = Some(SoundSource::from(Arc::new(
        SoundData::new(RATE, 2, vec![2_000; 4 * RATE as usize]).unwrap(),
    )));
    let mut world_audio = WorldAudio::new();
    world_audio
        .sounds
        .define_surface_sounds(kit.s.f.all.values());
    world_audio
        .music
        .set_tracks(tracks(kit.s.f.all.values(), MUSIC_TRACK_KIND));
    world_audio
        .beds
        .set_tracks(tracks(kit.s.f.all.values(), AMBIENCE_BED_KIND));
    kit.world_audio = Some(world_audio);
    kit.listening = Some(Listening::new());
    kit.s.f.world.insert_resource(physics());
    kit.s.f.world.insert_resource(SoundQueue::default());
    let mut walkers: Vec<Entity> = (0..NPCS)
        .map(|i| kit.s.live(placed_id("home", &format!("n{i}"))))
        .collect();
    walkers.extend([kit.s.live(smith()), kit.s.live(1)]);

    // The scene settles: the conversation starts, the emitters and the music come in.
    for tick in 0..120 {
        converse(&mut kit);
        queue(&kit, &walkers, tick);
        kit.frame(DT);
    }
    kit.step6_times.clear();
    let played_before = kit.steps_played;
    let rays_before = kit.listening.as_ref().unwrap().rays();
    let (mut queued, mut most_voices, mut voiced_frames) = (0, 0, 0);
    for tick in 120..120 + FRAMES {
        converse(&mut kit);
        queued += queue(&kit, &walkers, tick);
        kit.frame(DT);
        most_voices = most_voices.max(kit.audio.live_voices());
        voiced_frames += usize::from(!kit.vo.playing().is_empty());
    }

    // The scene did its work: every footstep, swing, and hit played, the emitters in range
    // loop, music and the bed play, a line's clip played most of the time, and the rays
    // tested each world sound about 10 times a second.
    let wa = kit.world_audio.as_ref().unwrap();
    assert!(queued > (NPCS + 2) * FRAMES / STRIDE);
    assert_eq!(kit.steps_played - played_before, queued);
    assert!(wa.emitters.voices().len() >= 15, "emitters in range loop");
    assert!(wa.music.current().is_some() && wa.beds.current().is_some());
    assert!(
        voiced_frames >= FRAMES / 2,
        "lines played in {voiced_frames}"
    );
    assert!(most_voices >= 40, "at most {most_voices} voices were live");
    let rays = kit.listening.as_ref().unwrap().rays() - rays_before;
    assert!(rays >= 10 * FRAMES as u64, "{rays} occlusion rays");

    let mut times = kit.step6_times.clone();
    assert_eq!(times.len(), FRAMES);
    times.sort();
    let p99 = times[(FRAMES * 99).div_ceil(100) - 1];
    let mean = times.iter().sum::<Duration>() / FRAMES as u32;
    eprintln!("step 6: mean {mean:?}, most {:?}", times[FRAMES - 1]);
    within_budget(
        "step 6 at the 99th percentile",
        p99,
        Duration::from_micros(300),
    );
}
