//! The player-attack system in a world with physics and animation: the matching attack of the
//! wielded weapon or the character entry, drawing and stowing, the buffered press, cooldowns,
//! ammo, and aiming.

use std::sync::Arc;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::World;
use mudwright_physics::PhysicsWorld;
use mudwright_platform::{ActionRegistry, ActionValue, ButtonState, InputSnapshot, ValueType};

use super::super::attack::tests::{Arena, PLAYER, arena_built, block};
use super::{AIM_DISTANCE, AimCamera, AttackActions, register_player_attack};
use crate::animation::{Animator, Layer};
use crate::combat::{Attacking, CombatSettings, HitEvent, Projectile};
use crate::physics::TickInput;

const WEAPONS: &str = r#"
[[item]]
id = "saber"
name = "Saber"
mesh = "items/saber"
slots = ["weapon"]
attacks = ["slash", "thrust"]
hit_shape = { shape = "capsule", size = [0.02, 1.0], offset = [0.0, 0.9, 0.0] }

[[attack]]
id = "chop"
cue = "slash"
hit_mode = "swept"
input = "primary"
cooldown = 1.0

[[item]]
id = "axe"
name = "Axe"
mesh = "items/axe"
slots = ["weapon"]
attacks = ["chop"]
hit_shape = { shape = "capsule", size = [0.02, 1.0], offset = [0.0, 0.9, 0.0] }

[[item]]
id = "blowpipe"
name = "Blowpipe"
mesh = "items/blowpipe"
slots = ["weapon"]
attacks = ["dart_shot"]

[[item]]
id = "rod"
name = "Rod"
mesh = "items/rod"
slots = ["weapon"]
attacks = ["cooling"]

[[character]]
id = "hero"
name = "Hero"
body = "bodies/dummy"
attacks = ["punch"]
"#;

/// The buttons of one tick: presses of attack, alternate attack, and draw, and aim held.
#[derive(Clone, Copy, Default)]
struct Keys {
    attack: bool,
    alt: bool,
    aim: bool,
    draw: bool,
}

const ATTACK: Keys = Keys {
    attack: true,
    alt: false,
    aim: false,
    draw: false,
};
const ALT: Keys = Keys { alt: true, ..NONE };
const NONE: Keys = Keys {
    attack: false,
    alt: false,
    aim: false,
    draw: false,
};

/// The arena with the player-attack system, the player playing `hero`.
struct Pad {
    a: Arena,
    registry: ActionRegistry,
    actions: AttackActions,
}

pub(crate) fn actions() -> (ActionRegistry, AttackActions) {
    let mut r = ActionRegistry::new();
    let set = r.add_set("combat");
    let mut button = |name| r.add_action(set, name, ValueType::Button, false);
    let actions = AttackActions {
        attack: button("attack"),
        attack_alt: button("attack_alt"),
        aim: button("aim"),
        draw: button("draw"),
    };
    (r, actions)
}

/// The arena with `scene` built on its floor.
fn pad(scene: impl FnOnce(&mut PhysicsWorld)) -> Pad {
    let (registry, actions) = actions();
    let mut a = arena_built(
        WEAPONS,
        &[],
        (false, scene),
        None,
        CombatSettings::default(),
        move |_, b| register_player_attack(b, actions),
    );
    let defs = a.s.f.streaming.definitions().with_player("hero");
    a.s.f.streaming.set_definitions(Arc::new(defs));
    Pad {
        a,
        registry,
        actions,
    }
}

pub(crate) fn button(press: bool, down: bool) -> ActionValue {
    ActionValue::Button(ButtonState {
        down: down || press,
        presses: u32::from(press),
        ..ButtonState::default()
    })
}

impl Pad {
    /// One tick with `keys`; the input rests afterward.
    fn tick(&mut self, keys: Keys) {
        let mut input = InputSnapshot::at_rest(&self.registry);
        input.set(self.actions.attack, button(keys.attack, false));
        input.set(self.actions.attack_alt, button(keys.alt, false));
        input.set(self.actions.aim, button(false, keys.aim));
        input.set(self.actions.draw, button(keys.draw, false));
        self.a.s.f.world.insert_resource(TickInput(input));
        self.a.s.tick();
        let rest = InputSnapshot::at_rest(&self.registry);
        self.a.s.f.world.insert_resource(TickInput(rest));
    }

    /// The player's attack in progress.
    fn attack(&self) -> Option<String> {
        let p = self.a.player;
        self.a
            .s
            .f
            .world
            .get::<Attacking>(p)
            .map(|a| a.attack.clone())
    }

    /// The ticks of `keys` scripted by tick number for `n` ticks, with the player's attack
    /// after each.
    fn run(&mut self, n: usize, keys: impl Fn(usize) -> Keys) -> Vec<Option<String>> {
        (0..n)
            .map(|t| {
                self.tick(keys(t));
                self.attack()
            })
            .collect()
    }

    fn wielded(&self, item: u64) -> bool {
        self.a.s.f.streaming.is_wielded(&self.a.s.f.world, item)
    }
}

/// The ticks in which an attack started: those with one after a tick without.
fn starts(log: &[Option<String>]) -> Vec<(usize, String)> {
    log.iter()
        .enumerate()
        .filter(|&(t, a)| a.is_some() && (t == 0 || log[t - 1].is_none()))
        .map(|(t, a)| (t, a.clone().unwrap_or_default()))
        .collect()
}

// req: ENG-CMB-030
#[test]
fn attack_and_alternate_attack_start_the_wielded_weapons_matching_attacks() {
    let mut p = pad(|_| {});
    p.a.wield("saber");
    p.tick(ATTACK);
    assert_eq!(p.attack().as_deref(), Some("slash"));
    p.a.s.ticks(30);
    assert_eq!(p.attack(), None);
    p.tick(ALT);
    assert_eq!(p.attack().as_deref(), Some("thrust"));
}

// req: ENG-CMB-030
#[test]
fn with_nothing_wielded_attack_starts_the_attack_of_the_character_entry() {
    let mut p = pad(|_| {});
    p.tick(ATTACK);
    assert_eq!(p.attack().as_deref(), Some("punch"));
    p.a.s.ticks(40);
    // The character entry has no alternate attack.
    p.tick(ALT);
    assert_eq!(p.attack(), None);
}

// req: ENG-CMB-030
#[test]
fn attack_with_the_weapon_stowed_draws_it_first_and_draw_stows_it() {
    let mut p = pad(|_| {});
    let saber = p.a.equip_on(PLAYER, "saber", "weapon");
    assert!(!p.wielded(saber));
    p.tick(ATTACK);
    assert!(p.wielded(saber));
    assert_eq!(p.attack(), None, "drawing doesn't attack");
    p.tick(ATTACK);
    assert_eq!(p.attack().as_deref(), Some("slash"));
    p.a.s.ticks(30);
    p.tick(Keys { draw: true, ..NONE });
    assert!(!p.wielded(saber));
    p.tick(Keys { draw: true, ..NONE });
    assert!(p.wielded(saber));
}

// req: ENG-CMB-054
#[test]
fn three_presses_during_a_slash_start_exactly_one_more_in_the_tick_after_it_ends() {
    let mut p = pad(|_| {});
    p.a.wield("saber");
    let log = p.run(90, |t| match t {
        0 | 3 | 6 | 9 => ATTACK,
        _ => NONE,
    });
    let started = starts(&log);
    assert_eq!(started.len(), 2, "{log:?}");
    assert_eq!(started[0], (0, "slash".to_owned()));
    let end = (1..log.len()).find(|&t| log[t].is_none()).unwrap();
    assert!(end > 9, "the presses came during the slash");
    assert_eq!(started[1], (end + 1, "slash".to_owned()));
}

// req: ENG-CMB-054
#[test]
fn attack_then_alternate_attack_during_a_slash_starts_the_alternate_attack() {
    let mut p = pad(|_| {});
    p.a.wield("saber");
    let log = p.run(60, |t| match t {
        0 | 3 => ATTACK,
        6 => ALT,
        _ => NONE,
    });
    let started = starts(&log);
    assert_eq!(started.len(), 2, "{log:?}");
    assert_eq!(started[1].1, "thrust");
}

// req: ENG-CMB-054
#[test]
fn a_buffered_attack_still_on_cooldown_when_the_attack_ends_is_discarded() {
    let mut p = pad(|_| {});
    p.a.wield("axe");
    // A 0.25 s chop with a 1 s cooldown, pressed again during it; nothing starts once the
    // cooldown has passed either.
    let log = p.run(150, |t| match t {
        0 | 5 => ATTACK,
        _ => NONE,
    });
    assert_eq!(starts(&log), vec![(0, "chop".to_owned())], "{log:?}");
}

// req: ENG-CMB-080
#[test]
fn the_player_pressing_attack_every_tick_starts_a_cooling_attack_again_after_its_cooldown() {
    let mut p = pad(|_| {});
    p.a.wield("rod");
    let log = p.run(200, |_| ATTACK);
    let started = starts(&log);
    assert_eq!(started.first(), Some(&(0, "cooling".to_owned())));
    let again = started[1].0;
    assert!((119..=121).contains(&again), "again after {again} ticks");
}

/// The cues requested on the player's base layer.
fn requested(world: &World, p: mudwright_ecs::Entity) -> Vec<String> {
    world
        .get::<Animator>(p)
        .unwrap()
        .requested(Layer::Base)
        .iter()
        .map(|(c, _)| c.to_string())
        .collect()
}

// req: ENG-CMB-040
#[test]
fn the_player_pressing_attack_with_a_bow_and_no_arrows_starts_no_cue_and_removes_nothing() {
    let mut p = pad(|_| {});
    p.a.wield("longbow");
    let player = p.a.player;
    let carried = p.a.s.f.streaming.carried_items(PLAYER);
    for _ in 0..30 {
        p.tick(ATTACK);
        assert_eq!(p.attack(), None);
        assert!(!requested(&p.a.s.f.world, player).contains(&"shoot".to_owned()));
    }
    assert!(p.a.hits().is_empty());
    assert_eq!(p.a.s.f.streaming.carried_items(PLAYER), carried);
    // A bow that also allows a dart attack starts the first available attack, the dart.
    p.a.s.f.streaming.stow(&mut p.a.s.f.world, carried[0]);
    p.a.wield("bow");
    p.tick(ATTACK);
    assert_eq!(p.attack().as_deref(), Some("dart_shot"));
}

/// The camera at `at`, looking toward `target`.
fn camera(at: Vec3, target: Vec3) -> AimCamera {
    AimCamera {
        position: at,
        rotation: Quat::from_rotation_arc(Vec3::NEG_Z, (target - at).normalize()),
    }
}

/// The darts in flight, with their positions and velocities.
fn darts(p: &Pad) -> Vec<(Vec3, Vec3)> {
    p.a.s
        .f
        .world
        .query::<(&Projectile, &mudwright_ecs::Transform)>()
        .map(|(d, t)| (t.translation, d.velocity))
        .collect()
}

// req: ENG-CMB-053
#[test]
fn aiming_at_a_wall_30_m_away_a_dart_hits_within_5_cm_of_the_aim_point() {
    let mut p = pad(|w| {
        block(
            w,
            Vec3::new(-10.0, 0.0, -31.0),
            Vec3::new(10.0, 10.0, -30.0),
        )
    });
    p.a.wield("blowpipe");
    // A camera behind the player, whose ray passes through the player's capsule.
    let target = Vec3::new(2.0, 3.0, -30.0);
    let cam = camera(Vec3::new(0.1, 1.5, 1.0), target);
    p.a.s.f.world.insert_resource(cam);
    p.tick(Keys {
        aim: true,
        ..ATTACK
    });
    assert_eq!(p.attack().as_deref(), Some("dart_shot"));
    p.a.s.ticks(40);
    let hits: Vec<HitEvent> = p.a.hits();
    assert_eq!(hits.len(), 1, "{hits:?}");
    let off = hits[0].point.distance(target);
    assert!(
        off < 0.05,
        "{off} m from the aim point: {:?}",
        hits[0].point
    );
}

// req: ENG-CMB-053
#[test]
fn aiming_at_the_sky_a_dart_flies_toward_the_point_500_m_along_the_camera_ray() {
    let mut p = pad(|_| {});
    p.a.wield("blowpipe");
    let at = Vec3::new(0.5, 1.8, 2.5);
    let ray = Vec3::new(0.2, 0.3, -1.0).normalize();
    p.a.s.f.world.insert_resource(camera(at, at + ray));
    let aim = at + ray * AIM_DISTANCE;
    p.tick(Keys {
        aim: true,
        ..ATTACK
    });
    p.a.s.ticks(8);
    let flying = darts(&p);
    assert_eq!(flying.len(), 1);
    let (from, velocity) = flying[0];
    let angle = velocity.angle_between(aim - from).to_degrees();
    assert!(angle < 0.1, "{angle}° from the 500 m point");
    // Without aiming, it flies straight ahead of the player.
    let mut p = pad(|_| {});
    p.a.wield("blowpipe");
    p.a.s.f.world.insert_resource(camera(at, at + ray));
    p.tick(ATTACK);
    p.a.s.ticks(8);
    let (_, ahead) = darts(&p)[0];
    let angle = ahead.angle_between(Vec3::NEG_Z).to_degrees();
    assert!(angle < 0.1, "{angle}° from straight ahead");
}
