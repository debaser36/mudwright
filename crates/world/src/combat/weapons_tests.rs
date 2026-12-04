//! Weapon choice in the attack tests' yard: wielding on entering Fighting, stowing on returning
//! to Calm, and switching to a weapon whose attack fits.

use std::f32::consts::PI;

use mudwright_core::math::{Quat, Vec3};
use mudwright_ecs::{Entity, Transform};

use crate::combat::attack::tests::{Arena, PLAYER, TICK, arena_with, placed_as};
use crate::combat::{CombatSettings, CombatState, HostilityCheck, combat_state};

/// A second weapon slot, a bow that fits from 5 m to 30 m and a blade that fits up to 2 m, and
/// an archer that switches weapons after 1 s.
const WEAPONS: &str = r#"[[slot]]
id = "sidearm"
name = "Sidearm"
stowed_socket = "back"
wielded_socket = "hand"

[[attack]]
id = "volley_shot"
cue = "shoot"
hit_mode = "projectile"
projectile = "dart"
socket = "bow"
range = [5.0, 30.0]

[[attack]]
id = "cut"
cue = "bash"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.5], offset = [0.0, 1.0, -0.5] }
range = [0.0, 2.0]

[[item]]
id = "warbow"
name = "Warbow"
mesh = "items/bow"
slots = ["weapon"]
attacks = ["volley_shot"]

[[item]]
id = "blade"
name = "Blade"
mesh = "items/dagger"
slots = ["sidearm"]
attacks = ["cut"]

[[combat_style]]
id = "switcher"
reaction_time = 0.5
memory_time = 10.0
search_time = 2.0
weapon_switch_time = 1.0

[[character]]
id = "archer"
name = "Archer"
body = "bodies/dummy"
combat_style = "switcher"

"#;

/// The test capsules' radius.
const RADIUS: f32 = 0.3;

/// An archer `gap` in front of the player between capsule surfaces, facing it.
fn archer(gap: f32) -> (Arena, Entity) {
    let at = Vec3::new(0.0, 0.0, -(gap + 2.0 * RADIUS));
    let a = arena_with(
        WEAPONS,
        &[placed_as("x", "archer", at, "")],
        false,
        |_| {},
        None,
        CombatSettings::default(),
    );
    let x = a.dummy("x");
    a.s.f.world.get_mut::<Transform>(x).unwrap().rotation = Quat::from_rotation_y(PI);
    (a, x)
}

/// Makes NPCs hostile to the player, or nothing hostile.
fn hostile(a: &mut Arena, on: bool) {
    a.s.f
        .world
        .insert_resource(HostilityCheck(Box::new(move |_, _, to| on && to == PLAYER)));
}

fn wielded(a: &Arena, item: u64) -> bool {
    a.s.f.streaming.is_wielded(&a.s.f.world, item)
}

/// Ticks until `e` changes its combat state to `state`, at most `limit` ticks, calling `each`
/// before every tick.
fn until(a: &mut Arena, e: Entity, state: CombatState, limit: usize, each: &dyn Fn(&Arena)) {
    for _ in 0..limit {
        each(a);
        a.s.tick();
        if combat_state(&a.s.f.world, e) == state {
            return;
        }
    }
    panic!("never {state:?}");
}

// req: ENG-CMB-074
#[test]
fn an_npc_wields_its_sword_on_entering_fighting_and_stows_it_on_returning_to_calm() {
    let (mut a, x) = archer(3.0);
    let xid = a.id(x);
    let sword = a.equip_on(xid, "sword", "weapon");
    hostile(&mut a, true);
    until(&mut a, x, CombatState::Fighting, 120, &|a| {
        assert!(!wielded(a, sword), "before Fighting");
    });
    a.s.tick();
    assert!(wielded(&a, sword), "in the tick after entering Fighting");
    // Forgiven, it searches with the sword drawn, and then calms down.
    hostile(&mut a, false);
    until(&mut a, x, CombatState::Searching, 10, &|_| {});
    until(&mut a, x, CombatState::Calm, 3 * 60, &|a| {
        assert!(wielded(a, sword), "while Searching");
    });
    a.s.tick();
    assert!(!wielded(&a, sword), "in the tick after returning to Calm");
}

// req: ENG-CMB-074
#[test]
fn an_npc_whose_wielded_weapon_doesnt_fit_wields_one_that_does_on_entering_fighting() {
    let (mut a, x) = archer(1.0);
    let xid = a.id(x);
    let bow = a.wield_on(xid, "warbow");
    let blade = a.equip_on(xid, "blade", "sidearm");
    hostile(&mut a, true);
    until(&mut a, x, CombatState::Fighting, 120, &|_| {});
    a.s.tick();
    assert!(wielded(&a, blade) && !wielded(&a, bow));
}

// req: ENG-CMB-050
#[test]
fn an_archer_cornered_at_1_m_draws_its_blade_after_its_weapon_switch_time() {
    let (mut a, x) = archer(10.0);
    let xid = a.id(x);
    let bow = a.wield_on(xid, "warbow");
    let blade = a.equip_on(xid, "blade", "sidearm");
    hostile(&mut a, true);
    until(&mut a, x, CombatState::Fighting, 120, &|_| {});
    a.s.ticks(30);
    assert!(
        wielded(&a, bow) && !wielded(&a, blade),
        "the bow fits at 10 m"
    );
    // The opponent closes to 1 m between capsule surfaces and stays there.
    let mut ticks = 0;
    while !wielded(&a, blade) {
        let at = a.feet(x);
        let to = a.feet(a.player) - at;
        let p = at + to.with_y(0.0).normalize() * (1.0 + 2.0 * RADIUS);
        a.put(a.player, p.x, p.z);
        a.s.tick();
        ticks += 1;
        assert!(ticks <= 2 * 60, "the blade was never drawn");
    }
    let after = ticks as f32 * TICK;
    assert!((1.0..=1.5).contains(&after), "drawn after {after} s");
    assert!(!wielded(&a, bow), "the bow is stowed");
}
