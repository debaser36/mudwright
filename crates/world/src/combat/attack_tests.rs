//! Attacks in a world with physics and animation: hit windows from clip events, what a volume
//! hits, the hit event, the end of an attack, cooldowns, ammo, and missing clip events.

use std::sync::Arc;

use log::Level;
use mudwright_assets::AssetId;
use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Phase, ScheduleBuilder, Transform, World};
use mudwright_physics::{
    BodyDesc, BodyKind, HeightMatrix, Layer as BodyLayer, Layers, Owner, PhysicsWorld, Pose, Shape,
};

use super::*;
use crate::access::lend;
use crate::animation::{
    Clip, ClipEvent, ClipEventSent, ClipSet, CueClip, PLAYBACK, Priority, Request,
    register_animation,
};
use crate::combat::{ATTACK_CUES, CombatSettings, register_combat};
use crate::ids::placed_id;
use crate::items::Carrier;
use crate::npc::Engaged;
use crate::npc::tests::Sim;
use crate::physics::register_physics;
use crate::state::{WorldState, install};
use crate::testkit::{logs, place};

pub(crate) const TICK: f32 = 1.0 / 60.0;
pub(crate) const PLAYER: u64 = 1;

const CONTENT: &str = r#"[[slot]]
id = "weapon"
name = "Weapon"
stowed_socket = "hip"
wielded_socket = "hand"

[[attack]]
id = "bash"
cue = "bash"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }

[[attack]]
id = "dud"
cue = "dud"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }

[[attack]]
id = "hug"
cue = "jab"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.45], offset = [0.0, 0.9, 0.0] }

[[attack]]
id = "jab_165"
cue = "jab"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.05], offset = [0.0, 1.65, -1.0] }

[[attack]]
id = "jab_150"
cue = "jab"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.05], offset = [0.0, 1.5, -1.0] }

[[attack]]
id = "jab_100"
cue = "jab"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.05], offset = [0.0, 1.0, -1.0] }

[[attack]]
id = "cooling"
cue = "jab"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.05], offset = [0.0, 1.0, -1.0] }
cooldown = 2.0
input = "primary"

[[attack]]
id = "slash"
cue = "slash"
hit_mode = "swept"
input = "primary"

[[attack]]
id = "volley"
cue = "bash"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }
ammo = "arrow"

[[attack]]
id = "shoot"
cue = "shoot"
hit_mode = "projectile"
projectile = "arrow_shot"
socket = "bow"
ammo = "arrow"
input = "primary"

[[attack]]
id = "flare_shot"
cue = "shoot"
hit_mode = "projectile"
projectile = "flare"
socket = "bow"

[[attack]]
id = "pebble_shot"
cue = "shoot"
hit_mode = "projectile"
projectile = "pebble"
socket = "bow"

[[attack]]
id = "dart_shot"
cue = "shoot"
hit_mode = "projectile"
projectile = "dart"
socket = "bow"
input = "primary"

[[attack]]
id = "misfire"
cue = "dud"
hit_mode = "projectile"
projectile = "arrow_shot"
socket = "bow"

[[attack]]
id = "slam"
cue = "slam"
hit_mode = "none"
area = 3.0
area_event = "impact"

[[attack]]
id = "slam_self"
cue = "slam"
hit_mode = "none"
area = 3.0
area_event = "impact"
hits_attacker = true

[[attack]]
id = "cleave"
cue = "slash"
hit_mode = "swept"
area = 3.0
area_event = "hit_end"

[[projectile]]
id = "fireball"
speed = 30.0
gravity_scale = 0.0
radius = 0.1
impact_area = 3.0

[[projectile]]
id = "arrow_shot"
speed = 50.0
leaves = "arrow"

[[projectile]]
id = "drag_shot"
speed = 50.0
drag = 0.5

[[projectile]]
id = "dart"
speed = 100.0
gravity_scale = 0.0

[[projectile]]
id = "flare"
speed = 30.0
gravity_scale = 0.0
flight_time = 2.0

[[projectile]]
id = "pebble"
speed = 20.0
flight_time = 0.5

[[item]]
id = "arrow"
name = "Arrow"
mesh = "items/arrow"

[[item]]
id = "spear"
name = "Spear"
mesh = "items/spear"
slots = ["weapon"]
attacks = ["bash"]
reach = 1.5

[[item]]
id = "bow"
name = "Bow"
mesh = "items/bow"
slots = ["weapon"]
attacks = ["shoot", "dart_shot"]

[[item]]
id = "staff"
name = "Staff"
mesh = "items/staff"
slots = ["weapon"]
attacks = ["bash"]
reach = 1.0

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
slots = ["weapon"]
attacks = ["slash", "cleave"]
hit_shape = { shape = "capsule", size = [0.02, 1.0], offset = [0.0, 0.9, 0.0] }

[[item]]
id = "dagger"
name = "Dagger"
mesh = "items/dagger"
slots = ["weapon"]
attacks = ["slash"]
hit_shape = { shape = "capsule", size = [0.05, 0.6], offset = [0.0, 0.3, 0.0] }

[[attack]]
id = "punch"
cue = "bash"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }
range = [0.0, 1.0]
input = "primary"

[[attack]]
id = "thrust"
cue = "jab"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.05], offset = [0.0, 1.0, -1.0] }
range = [1.0, 3.0]
cooldown = 5.0
input = "alternate"

[[attack]]
id = "lunge"
cue = "jab"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.05], offset = [0.0, 1.0, -1.0] }
range = [3.0, 5.0]

[[item]]
id = "pike"
name = "Pike"
mesh = "items/pike"
slots = ["weapon"]
attacks = ["thrust", "lunge"]

[[item]]
id = "longbow"
name = "Longbow"
mesh = "items/longbow"
slots = ["weapon"]
attacks = ["shoot"]

[[combat_style]]
id = "eager"
aggression = 1.0
reaction_time = 0.5
memory_time = 10.0
search_time = 10.0

[[character]]
id = "brute"
name = "Brute"
body = "bodies/dummy"
attacks = ["punch"]
combat_style = "eager"

[[combat_style]]
id = "brawler"
reaction_time = 0.5
memory_time = 10.0
search_time = 10.0

[[character]]
id = "dummy"
name = "Dummy"
body = "bodies/dummy"
body_parts = [{ name = "body", from = 0.0 }, { name = "head", from = 0.85 }]
combat_style = "brawler"
sight_distance = 20.0

"#;

/// The hit events sent, with the tick that sent them.
#[derive(Default)]
pub(crate) struct Recorded(pub(crate) Vec<(u64, HitEvent)>);

/// The clip events sent, with the tick that sent them.
#[derive(Default)]
pub(crate) struct Clips(pub(crate) Vec<(u64, ClipEventSent)>);

/// An entity whose base layer a test game's system staggers in the next tick, after
/// [`ATTACK_CUES`] and before playback.
#[derive(Default)]
pub(crate) struct Stagger(pub(crate) Option<Entity>);

fn clip(name: &str, length: f32) -> Arc<Clip> {
    Arc::new(Clip {
        name: format!("anims.glb#{name}").into(),
        length,
        tracks: Vec::new(),
    })
}

/// A cue that plays once, with clip events at times given in ticks.
fn once(name: &str, length: f32, events: &[(&str, f32)]) -> CueClip {
    CueClip {
        events: events
            .iter()
            .map(|&(n, ticks)| ClipEvent {
                name: n.into(),
                time: ticks * TICK,
            })
            .collect(),
        ..CueClip::once(clip(name, length))
    }
}

/// `bash`: 0.5 s, its window from 6.5 to 17.5 ticks in, so 12 ticks; `jab`: 0.1 s, its window
/// from 0.5 to 4.5 ticks in; `slash`: 0.25 s, its window from 2.5 to 10.5 ticks in, so its
/// ticks 3 to 11; `shoot`: 0.1 s, its `release` 3.5 ticks in; `slam`: 0.3 s, its `impact` 6.5
/// ticks in; `dud`, without events; and `stagger`.
fn set() -> ClipSet {
    ClipSet::new("fighter", "humanoid.glb")
        .with("idle", CueClip::looping(clip("idle", 1.0)))
        .with(
            "bash",
            once("bash", 0.5, &[("hit_start", 6.5), ("hit_end", 17.5)]),
        )
        .with(
            "jab",
            once("jab", 0.1, &[("hit_start", 0.5), ("hit_end", 4.5)]),
        )
        .with("dud", once("dud", 0.2, &[]))
        .with("shoot", once("shoot", 0.1, &[("release", 3.5)]))
        .with("slam", once("slam", 0.3, &[("impact", 6.5)]))
        .with(
            "slash",
            once("slash", 0.25, &[("hit_start", 2.5), ("hit_end", 10.5)]),
        )
        .with("stagger", once("stagger", 0.5, &[]))
}

pub(crate) fn block(w: &mut PhysicsWorld, min: Vec3, max: Vec3) {
    let owner = Owner::Scenery {
        area: Arc::from("test"),
        item: 0,
        asset: AssetId::of("block.glb"),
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

/// A flat 64 m terrain at height 0 around the origin.
fn flat_terrain(w: &mut PhysicsWorld) {
    let t = mudwright_terrain::testkit::shaped(65, 1.0, |_, _| 0.0);
    let matrix = HeightMatrix::new(&t);
    for block in matrix.blocks() {
        block.expand(&t, &matrix);
    }
    let field = matrix.finish(&t).unwrap();
    w.add_terrain(field, Arc::new(t.layer_map()), BodyLayer::WORLD)
        .unwrap();
}

pub(crate) struct Arena {
    pub(crate) s: Sim,
    pub(crate) player: Entity,
    /// The content it was built from.
    pub(crate) content: String,
    /// How many item IDs [`Arena::wield_on`] has handed out.
    given: u64,
}

/// The yard with test dummies placed at `dummies`, the scenery `scene` builds on a floor, and
/// the player at the origin facing -Z, playing [`set`]; after 10 ticks, so everything rests
/// and the dummies are fully simulated.
pub(crate) fn arena(dummies: &[(&str, Vec3)], scene: impl FnOnce(&mut PhysicsWorld)) -> Arena {
    arena_on(dummies, false, scene)
}

/// [`arena`], on a flat terrain at height 0 instead of a floor, with `terrain`.
pub(crate) fn arena_on(
    dummies: &[(&str, Vec3)],
    terrain: bool,
    scene: impl FnOnce(&mut PhysicsWorld),
) -> Arena {
    arena_from(dummies, terrain, scene, None)
}

/// [`arena_on`], loaded from `state` when given: the save's player and dummies instead of new
/// ones, with no tick run yet.
pub(crate) fn arena_from(
    dummies: &[(&str, Vec3)],
    terrain: bool,
    scene: impl FnOnce(&mut PhysicsWorld),
    state: Option<&WorldState>,
) -> Arena {
    let cast: Vec<(&str, &str, Vec3)> = dummies.iter().map(|&(id, p)| (id, "dummy", p)).collect();
    arena_cast(&cast, terrain, scene, state, CombatSettings::default())
}

/// [`arena_from`], with each of `cast` placed from its character entry, and `settings`.
pub(crate) fn arena_cast(
    cast: &[(&str, &str, Vec3)],
    terrain: bool,
    scene: impl FnOnce(&mut PhysicsWorld),
    state: Option<&WorldState>,
    settings: CombatSettings,
) -> Arena {
    let entities: Vec<String> = cast
        .iter()
        .map(|&(id, character, p)| placed_as(id, character, p, ""))
        .collect();
    arena_with("", &entities, terrain, scene, state, settings)
}

/// The yard's entity `id` at `p` from the character entry `character`, with the further
/// fields `more`, such as `, roles = { … }`.
pub(crate) fn placed_as(id: &str, character: &str, p: Vec3, more: &str) -> String {
    format!(
        "{{ id = \"{id}\", position = [{}, 0, {}], defines = \"{character}\"{more} }}",
        p.x, p.z
    )
}

/// [`arena_cast`], with the content `extra` and the yard's `entities` as written.
pub(crate) fn arena_with(
    extra: &str,
    entities: &[String],
    terrain: bool,
    scene: impl FnOnce(&mut PhysicsWorld),
    state: Option<&WorldState>,
    settings: CombatSettings,
) -> Arena {
    arena_built(
        extra,
        entities,
        (terrain, scene),
        state,
        settings,
        |_, _| {},
    )
}

/// [`arena_with`], with the further systems `systems` registers after combat's.
pub(crate) fn arena_built(
    extra: &str,
    entities: &[String],
    (terrain, scene): (bool, impl FnOnce(&mut PhysicsWorld)),
    state: Option<&WorldState>,
    settings: CombatSettings,
    systems: impl FnOnce(&mut World, &mut ScheduleBuilder),
) -> Arena {
    let ground = move |p: &mut PhysicsWorld| {
        if terrain {
            flat_terrain(p);
        } else {
            block(p, Vec3::new(-30.0, -0.2, -30.0), Vec3::new(30.0, 0.0, 30.0));
        }
        scene(p);
    };
    let yard = Yard {
        state,
        settings,
        rendered: false,
        origin: 0.0,
    };
    arena_in(extra, entities, ground, yard, systems)
}

/// The yard with the content `extra` and `entities`, over render's asset kinds and scene, so
/// render-extract can draw it: its only ground is what `scene` builds, and `systems` registers
/// further systems after combat's.
pub(crate) fn arena_drawn(
    extra: &str,
    entities: &[String],
    scene: impl FnOnce(&mut PhysicsWorld),
    systems: impl FnOnce(&mut World, &mut ScheduleBuilder),
) -> Arena {
    let yard = Yard {
        state: None,
        settings: CombatSettings::default(),
        rendered: true,
        origin: 0.0,
    };
    arena_in(extra, entities, scene, yard, systems)
}

/// [`arena_built`] around the point `origin` m along X instead of the origin: the yard's place,
/// and the player there; its only ground is what `scene` builds. The test gives `entities`
/// their positions there.
pub(crate) fn arena_at(
    origin: f32,
    entities: &[String],
    scene: impl FnOnce(&mut PhysicsWorld),
    systems: impl FnOnce(&mut World, &mut ScheduleBuilder),
) -> Arena {
    let yard = Yard {
        state: None,
        settings: CombatSettings::default(),
        rendered: false,
        origin,
    };
    arena_in("", entities, scene, yard, systems)
}

/// How a yard is set up: the save it loads, if any, combat's settings, whether it has
/// render's asset kinds and scene, and how far along X it lies.
struct Yard<'a> {
    state: Option<&'a WorldState>,
    settings: CombatSettings,
    rendered: bool,
    origin: f32,
}

/// The yard on the scenery `scene` builds, as [`Yard`] says.
fn arena_in(
    extra: &str,
    entities: &[String],
    scene: impl FnOnce(&mut PhysicsWorld),
    Yard {
        state,
        settings,
        rendered,
        origin,
    }: Yard<'_>,
    systems: impl FnOnce(&mut World, &mut ScheduleBuilder),
) -> Arena {
    let content = format!(
        "{CONTENT}{extra}{}",
        place(
            "yard",
            origin,
            "load_distance = 50\n",
            &entities.join(", "),
            "tex/other"
        )
    );
    let build = |w: &mut World, b: &mut ScheduleBuilder| {
        let mut p = PhysicsWorld::new(Layers::new(), TICK);
        scene(&mut p);
        register_physics(w, b, p);
        register_animation(w, b);
        register_combat(w, b, settings);
        systems(w, b);
        w.insert_resource(Recorded::default());
        w.insert_resource(Clips::default());
        w.insert_resource(Stagger::default());
        b.add(Phase::PostTick, "record_clips", |world, cx| {
            let tick = world.tick();
            let sent: Vec<(u64, ClipEventSent)> = cx
                .read_events::<ClipEventSent>(world)
                .iter()
                .map(|e| (tick, e.clone()))
                .collect();
            world.resource_mut::<Clips>().0.extend(sent);
        });
        b.add(Phase::PostTick, "record_hits", |world, cx| {
            let tick = world.tick();
            let sent: Vec<(u64, HitEvent)> = cx
                .read_events::<HitEvent>(world)
                .iter()
                .map(|e| (tick, e.clone()))
                .collect();
            world.resource_mut::<Recorded>().0.extend(sent);
        });
        b.add(Phase::Tick, "test_stagger", |world, _| {
            if let Some(e) = world.resource_mut::<Stagger>().0.take()
                && let Some(mut a) = world.get_mut::<Animator>(e)
            {
                a.request(Layer::Base, Request::cue("stagger", Priority::HIGH));
            }
        })
        .after(ATTACK_CUES)
        .before(PLAYBACK);
    };
    let mut s = Sim::packaged(&content, build, Vec::new(), rendered);
    if let Some(state) = state {
        let table = s.f.tables["vale"].clone();
        let warnings = install(state, &mut s.f.world, &mut s.f.streaming, &table);
        assert!(warnings.is_empty(), "{warnings:?}");
    }
    s.f.update(origin);
    s.f.settle();
    s.f.streaming.set_counter(1_000_000);
    let player = match state {
        Some(_) => s.f.streaming.player_entity().unwrap(),
        None => s.player(Vec3::new(origin, 0.0, 0.0)),
    };
    s.f.world.insert(player, Carrier {});
    if !s.f.world.has::<Animator>(player) {
        s.f.world.insert(player, Animator::new("fighter"));
    }
    s.f.world.resource_mut::<Animation>().insert_clip_set(set());
    let mut a = Arena {
        s,
        player,
        content,
        given: 0,
    };
    if state.is_none() {
        a.s.ticks(10);
    }
    a
}

impl Arena {
    pub(crate) fn dummy(&self, name: &str) -> Entity {
        self.s.live(placed_id("yard", name))
    }

    pub(crate) fn id(&self, e: Entity) -> u64 {
        self.s.f.world.get::<Persistent>(e).unwrap().0
    }

    /// Gives a dummy an animator, so it can attack.
    pub(crate) fn arm(&mut self, e: Entity) {
        self.s.f.world.insert(e, Animator::new("fighter"));
    }

    pub(crate) fn feet(&self, e: Entity) -> Vec3 {
        self.s.f.world.get::<Transform>(e).unwrap().translation
    }

    /// Moves `e` to `x`, `z`, at the height it rests at.
    pub(crate) fn put(&mut self, e: Entity, x: f32, z: f32) {
        let mut t = self.s.f.world.get_mut::<Transform>(e).unwrap();
        t.translation = Vec3::new(x, t.translation.y, z);
    }

    pub(crate) fn start(&mut self, e: Entity, attack: &str) -> Result<(), StartError> {
        lend(&mut self.s.f.world, &mut self.s.f.streaming, |w| {
            start_attack(w, e, attack, None)
        })
    }

    pub(crate) fn window(&self, e: Entity) -> Option<Window> {
        self.s.f.world.get::<Attacking>(e).map(|a| a.window())
    }

    pub(crate) fn hits(&self) -> Vec<HitEvent> {
        let recorded = self.s.f.world.resource::<Recorded>();
        recorded.0.iter().map(|(_, h)| h.clone()).collect()
    }

    /// The persistent IDs of the entities hit.
    pub(crate) fn targets(&self) -> Vec<u64> {
        self.hits()
            .iter()
            .filter_map(|h| match h.target {
                HitTarget::Entity(id) => Some(id),
                _ => None,
            })
            .collect()
    }

    /// Gives the player one `item`, equips it, and wields it, returning its persistent ID.
    pub(crate) fn wield(&mut self, item: &str) -> u64 {
        self.wield_on(PLAYER, item)
    }

    /// Gives `owner` one `item`, equips it, and wields it, returning its persistent ID.
    pub(crate) fn wield_on(&mut self, owner: u64, item: &str) -> u64 {
        let id = self.equip_on(owner, item, "weapon");
        self.s.f.streaming.wield(&mut self.s.f.world, id).unwrap();
        id
    }

    /// Gives `owner` one `item` and equips it in `slot`, returning its persistent ID.
    pub(crate) fn equip_on(&mut self, owner: u64, item: &str, slot: &str) -> u64 {
        let e = self.s.live(owner);
        if !self.s.f.world.has::<Carrier>(e) {
            self.s.f.world.insert(e, Carrier {});
        }
        let mut next = 500 + self.given;
        let mut ids = || {
            next += 1;
            next
        };
        let id = self
            .s
            .f
            .streaming
            .give(&mut self.s.f.world, &mut ids, owner, item, 1)
            .unwrap()[0];
        self.given = id - 500;
        self.s
            .f
            .streaming
            .equip(&mut self.s.f.world, id, slot)
            .unwrap();
        id
    }
}

/// The ticks after an attack's start, counted from 1, in which its window opened and closed.
pub(crate) fn window_ticks(a: &mut Arena, attacker: Entity, attack: &str) -> (usize, usize) {
    a.start(attacker, attack).unwrap();
    let (mut open, mut closed) = (None, None);
    for tick in 1..=60 {
        a.s.tick();
        match a.window(attacker) {
            Some(Window::Open) if open.is_none() => open = Some(tick),
            Some(Window::Closed) if closed.is_none() => closed = Some(tick),
            None => break,
            _ => {}
        }
    }
    (open.unwrap(), closed.unwrap())
}

pub(crate) const PARK: f32 = 8.0;

// req: ENG-CMB-003
#[test]
fn a_target_inside_the_volume_for_all_12_ticks_of_the_window_is_hit_once() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let p = a.player;
    let (open, closed) = window_ticks(&mut a, p, "bash");
    assert_eq!(closed - open + 1, 12, "the window spans 12 ticks");
    let d = a.id(a.dummy("d"));
    assert_eq!(a.targets(), vec![d]);
}

// req: ENG-CMB-004
#[test]
fn a_volume_hits_only_from_the_tick_of_hit_start_through_the_tick_of_hit_end() {
    let names = ["before", "start", "end", "after"];
    let parked: Vec<(&str, Vec3)> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (*n, Vec3::new(PARK + 2.0 * i as f32, 0.0, 0.0)))
        .collect();
    let mut a = arena(&parked, |_| {});
    let p = a.player;
    let (open, closed) = window_ticks(&mut a, p, "bash");
    a.s.ticks(5);
    // Each target stands in the volume in one tick of the attack only.
    let inside = [open - 1, open, closed, closed + 1];
    let targets: Vec<Entity> = names.iter().map(|n| a.dummy(n)).collect();
    a.start(p, "bash").unwrap();
    for tick in 1..=32 {
        for (i, &t) in targets.iter().enumerate() {
            if inside[i] == tick {
                a.put(t, 0.0, -1.5);
            } else {
                a.put(t, PARK + 2.0 * i as f32, 0.0);
            }
        }
        a.s.tick();
    }
    let hit = a.targets();
    let want = vec![a.id(targets[1]), a.id(targets[2])];
    assert_eq!(hit, want, "only the targets at hit_start and hit_end");
}

// req: ENG-CMB-005
#[test]
fn a_volume_doesnt_hit_through_a_wall() {
    let run = |wall: bool| {
        let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.7))], |p| {
            if wall {
                block(p, Vec3::new(-2.0, 0.0, -1.1), Vec3::new(2.0, 2.5, -0.9));
            }
        });
        let p = a.player;
        window_ticks(&mut a, p, "bash");
        a.targets().len()
    };
    assert_eq!(run(true), 0, "behind a 0.2 m wall");
    assert_eq!(run(false), 1, "without the wall");
}

// req: ENG-CMB-008
#[test]
fn a_hit_names_the_band_of_its_height_on_the_capsule() {
    for (attack, height, band) in [
        ("jab_165", 1.65, "head"),
        ("jab_150", 1.5, "body"),
        ("jab_100", 1.0, "body"),
    ] {
        let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.0))], |_| {});
        let p = a.player;
        let d = a.dummy("d");
        assert!(
            (a.feet(d).y - a.feet(p).y).abs() < 1.0e-3,
            "both rest on the floor: {} {}",
            a.feet(d).y,
            a.feet(p).y
        );
        window_ticks(&mut a, p, attack);
        let hits = a.hits();
        assert_eq!(hits.len(), 1, "{attack}");
        let at = hits[0].point.y - a.feet(d).y;
        assert!((at - height).abs() < 0.01, "{attack}: hit at {at} m");
        assert_eq!(hits[0].body_part.as_deref(), Some(band), "{attack}");
    }
}

// req: ENG-CMB-072
#[test]
fn a_weapons_reach_scales_its_volume() {
    let run = |weapon: &str| {
        let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -2.9))], |_| {});
        a.wield(weapon);
        let p = a.player;
        window_ticks(&mut a, p, "bash");
        a.targets().len()
    };
    assert_eq!(run("spear"), 1, "reach 1.5: the box reaches 3 m");
    assert_eq!(run("staff"), 0, "reach 1: the box reaches 2 m");
}

// req: ENG-CMB-002
#[test]
fn a_volume_hits_event_gives_the_nearest_point_the_direction_and_who_hit_what() {
    let mut a = arena(&[("d", Vec3::new(0.8, 0.0, -2.0))], |_| {});
    let spear = a.wield("spear");
    let p = a.player;
    let d = a.dummy("d");
    window_ticks(&mut a, p, "bash");
    let hits = a.hits();
    assert_eq!(hits.len(), 1);
    let h = &hits[0];
    assert_eq!(h.attacker, PLAYER);
    assert_eq!(h.target, HitTarget::Entity(a.id(d)));
    assert_eq!(h.attack.as_deref(), Some("bash"));
    assert_eq!(h.projectile, None);
    assert_eq!(h.weapon, Some(spear));
    assert_eq!(h.body_part.as_deref(), Some("body"));
    assert_eq!(h.area_distance, None);
    // The volume's center, at the spear's reach of 1.5, and the point of the dummy's capsule,
    // radius 0.3 and height 1.8, nearest it.
    let (pf, df) = (a.feet(p), a.feet(d));
    let center = pf + Vec3::new(0.0, 0.9, -1.5);
    let axis_y = center.y.clamp(df.y + 0.3, df.y + 1.5);
    let axis = Vec3::new(df.x, axis_y, df.z);
    let want = axis + (center - axis).normalize() * 0.3;
    assert!(h.point.distance(want) < 0.01, "{} vs {want}", h.point);
    let toward = Vec3::new(df.x - pf.x, 0.0, df.z - pf.z).normalize();
    let angle = h.direction.angle_between(toward).to_degrees();
    assert!(angle < 1.0, "{angle}°");
}

// req: ENG-CMB-076
#[test]
fn a_volume_that_starts_inside_the_attackers_capsule_never_hits_it() {
    let mut a = arena(&[("d", Vec3::new(0.65, 0.0, 0.0))], |_| {});
    let p = a.player;
    for i in 0..100 {
        let yaw = (i as f32 * 3.6).to_radians();
        a.s.f.world.get_mut::<Transform>(p).unwrap().rotation = Quat::from_rotation_y(yaw);
        window_ticks(&mut a, p, "hug");
    }
    let targets = a.targets();
    assert_eq!(targets.len(), 100, "each attack hits the dummy beside it");
    assert!(!targets.contains(&PLAYER));
}

// req: ENG-CMB-075
#[test]
fn with_nothing_hostile_the_players_swing_hits_an_npc_standing_in_it() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let p = a.player;
    window_ticks(&mut a, p, "bash");
    let d = a.id(a.dummy("d"));
    assert_eq!(a.targets(), vec![d]);
}

// req: ENG-CMB-001
#[test]
fn a_hit_sends_one_event_and_changes_none_of_the_targets_components() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let p = a.player;
    let d = a.dummy("d");
    let (open, _) = window_ticks(&mut a, p, "bash");
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    a.s.ticks(30);
    a.start(p, "bash").unwrap();
    a.s.ticks(open - 1);
    let before = a.s.f.world.serialize_entity(d);
    a.s.tick();
    assert_eq!(a.hits().len(), 1, "the window's first tick hits it");
    assert_eq!(a.s.f.world.serialize_entity(d), before);
    assert!(!a.s.f.world.has::<Engaged>(d));
}

// req: ENG-CMB-042
#[test]
fn a_replaced_cue_ends_the_attack_and_its_window() {
    let mut a = arena(
        &[
            ("attacker", Vec3::new(0.0, 0.0, 6.0)),
            ("first", Vec3::new(0.0, 0.0, 4.5)),
            ("second", Vec3::new(PARK, 0.0, 6.0)),
        ],
        |_| {},
    );
    let attacker = a.dummy("attacker");
    a.arm(attacker);
    let (open, _) = window_ticks(&mut a, attacker, "bash");
    let first = a.id(a.dummy("first"));
    assert_eq!(a.targets(), vec![first], "it hits in its window");
    a.s.f.world.resource_mut::<Recorded>().0.clear();
    a.s.ticks(30);
    a.start(attacker, "bash").unwrap();
    a.s.ticks(open + 2);
    assert_eq!(a.window(attacker), Some(Window::Open));
    let first_hits = a.targets();
    // A test game's stagger replaces the cue in the middle of the window; a target then in
    // the volume is never hit.
    a.s.f.world.resource_mut::<Stagger>().0 = Some(attacker);
    let second = a.dummy("second");
    a.put(second, -0.6, 4.6);
    a.s.tick();
    assert_eq!(a.window(attacker), None, "the attack ended");
    a.s.ticks(30);
    assert_eq!(a.targets(), first_hits);
    assert!(!a.targets().contains(&a.id(second)));
}

// req: ENG-CMB-059
#[test]
fn an_attacker_marked_inert_in_its_window_hits_nothing_more() {
    let mut a = arena(
        &[
            ("attacker", Vec3::new(0.0, 0.0, 6.0)),
            ("second", Vec3::new(PARK, 0.0, 6.0)),
        ],
        |_| {},
    );
    let attacker = a.dummy("attacker");
    a.arm(attacker);
    let (open, _) = window_ticks(&mut a, attacker, "bash");
    a.s.ticks(30);
    a.start(attacker, "bash").unwrap();
    a.s.ticks(open + 2);
    assert_eq!(a.window(attacker), Some(Window::Open));
    a.s.f.world.insert(attacker, crate::npc::Inert {});
    let second = a.dummy("second");
    a.put(second, 0.0, 4.5);
    a.s.tick();
    assert_eq!(a.window(attacker), None, "the attack ended");
    a.s.ticks(30);
    assert!(a.targets().is_empty(), "{:?}", a.hits());
}

// req: ENG-CMB-034
#[test]
fn an_attack_whose_cue_lacks_hit_start_never_hits_and_warns_once() {
    logs::start();
    let mut a = arena(&[("attacker", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let attacker = a.dummy("attacker");
    a.arm(attacker);
    // The dummy faces -Z; turned, its volume holds the player.
    a.s.f.world.get_mut::<Transform>(attacker).unwrap().rotation =
        Quat::from_rotation_y(std::f32::consts::PI);
    a.s.ticks(2);
    for _ in 0..20 {
        a.start(attacker, "dud").unwrap();
        a.s.ticks(14);
        assert!(
            a.window(attacker).is_none(),
            "each attack ends with its cue"
        );
    }
    assert!(a.hits().is_empty(), "{:?}", a.hits());
    let warnings: Vec<String> = logs::at(Level::Warn)
        .into_iter()
        .filter(|w| w.contains("hit_start"))
        .collect();
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(
        warnings[0].contains("fighter") && warnings[0].contains("\"dud\""),
        "{}",
        warnings[0]
    );
    // The same NPC's `bash`, whose cue has the event, hits the player.
    window_ticks(&mut a, attacker, "bash");
    assert_eq!(a.targets(), vec![PLAYER]);
}

// req: ENG-CMB-080
#[test]
fn an_attacks_cooldown_binds_the_player() {
    let mut a = arena(&[], |_| {});
    let p = a.player;
    let mut starts = Vec::new();
    for tick in 0..200usize {
        match a.start(p, "cooling") {
            Ok(()) => starts.push(tick),
            Err(e) => assert_eq!(e, StartError::CoolingDown),
        }
        a.s.tick();
    }
    assert_eq!(starts.first(), Some(&0));
    let again = starts[1];
    assert!((119..=121).contains(&again), "again after {again} ticks");
}

// req: ENG-CMB-040
#[test]
fn an_attack_whose_ammo_the_attacker_lacks_is_unavailable_and_changes_nothing() {
    let mut a = arena(&[("d", Vec3::new(0.0, 0.0, -1.5))], |_| {});
    let p = a.player;
    let before = a.s.f.world.serialize_entity(p);
    let carried = a.s.f.streaming.carried_items(PLAYER);
    assert_eq!(a.start(p, "volley"), Err(StartError::Unavailable));
    assert!(a.window(p).is_none());
    assert_eq!(a.s.f.world.serialize_entity(p), before);
    a.s.ticks(30);
    assert!(a.hits().is_empty());
    assert_eq!(a.s.f.streaming.carried_items(PLAYER), carried);
    let requested = |w: &World| {
        w.get::<Animator>(p)
            .unwrap()
            .requested(Layer::Base)
            .iter()
            .map(|(c, _)| c.to_string())
            .collect::<Vec<_>>()
    };
    assert!(!requested(&a.s.f.world).contains(&"bash".to_owned()));
    // With an arrow, it starts.
    let mut next = 900;
    let mut ids = || {
        next += 1;
        next
    };
    a.s.f
        .streaming
        .give(&mut a.s.f.world, &mut ids, PLAYER, "arrow", 1)
        .unwrap();
    assert_eq!(a.start(p, "volley"), Ok(()));
}
