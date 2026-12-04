//! Combat's content: the cooker's checks of attacks and the entries that list them, and the
//! compiled definitions.

use std::sync::Arc;

use mudwright_content::{LogicRegistry, Validated};
use mudwright_core::math::Vec3;
use mudwright_ecs::World;
use mudwright_physics::QueryShape;

use super::*;
use crate::define::Definitions;

fn world() -> World {
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    world.end_startup();
    world
}

fn validate(content: &str) -> (Validated, Arc<Definitions>) {
    crate::testkit::validate_content(&world(), content, &LogicRegistry::new())
}

fn errors(v: &Validated) -> Vec<String> {
    v.errors.iter().map(ToString::to_string).collect()
}

const VALID: &str = r#"[[projectile]]
id = "arrow"
speed = 40.0

[[attack]]
id = "slash"
cue = "swing"
hit_mode = "swept"
input = "primary"

[[attack]]
id = "bash"
cue = "bash"
layer = "upper_body"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 1.8, 2.0], offset = [0.0, 0.9, -1.0] }
cooldown = 2.0
range = [0.0, 1.5]
weight = 2.0

[[attack]]
id = "shoot"
cue = "draw_bow"
hit_mode = "projectile"
projectile = "arrow"
socket = "hand"
ammo = "arrow_item"

[[attack]]
id = "bite"
cue = "bite"
hit_mode = "volume"
volume = { shape = "sphere", size = [0.5], offset = [0.0, 0.6, -0.6] }

[[item]]
id = "arrow_item"
name = "Arrow"
mesh = "items/arrow"

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
attacks = ["slash", "bash"]
reach = 1.5
hit_shape = { shape = "capsule", size = [0.05, 1.0], offset = [0.0, 0.5, 0.0] }

[[character]]
id = "wolf"
name = "Wolf"
body = "bodies/wolf"
attacks = ["bite"]
body_parts = [{ name = "legs", from = 0.0 }, { name = "head", from = 0.85 }]
"#;

#[test]
fn valid_combat_content_cooks_into_its_definitions() {
    let (v, defs) = validate(VALID);
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
    let combat = defs.combat();
    let bash = combat.attack("bash").unwrap();
    assert_eq!(bash.hit_mode, HitMode::Volume);
    assert_eq!(bash.layer, crate::animation::Layer::UpperBody);
    assert_eq!(
        bash.volume,
        Some(Volume {
            shape: QueryShape::Box {
                half_extents: Vec3::new(0.5, 0.9, 1.0)
            },
            offset: Vec3::new(0.0, 0.9, -1.0),
        })
    );
    assert_eq!(
        (bash.cooldown, bash.range, bash.weight),
        (2.0, (0.0, 1.5), 2.0)
    );
    let shoot = combat.attack("shoot").unwrap();
    assert_eq!(shoot.projectile.as_deref(), Some("arrow"));
    assert_eq!(shoot.ammo.as_deref(), Some("arrow_item"));
    assert_eq!(
        combat.attack("slash").unwrap().input,
        Some(AttackInput::Primary)
    );
    let sword = combat.weapon("sword").unwrap();
    assert_eq!(sword.reach, 1.5);
    let attacks: Vec<&str> = sword.attacks.iter().map(|a| &**a).collect();
    assert_eq!(attacks, ["slash", "bash"]);
    assert!(sword.hit_shape.is_some());
    assert!(combat.weapon("arrow_item").is_none());
    let wolf = combat.fighter("wolf").unwrap();
    let parts = wolf.body_parts.as_deref().unwrap();
    assert_eq!(band_of(parts, 0.5).map(|b| &**b), Some("legs"));
    assert_eq!(band_of(parts, 0.9).map(|b| &**b), Some("head"));
}

// req: ENG-CMB-033
#[test]
fn the_cook_rejects_attacks_without_the_data_their_hit_mode_needs_naming_each_entry() {
    let content = r#"[[attack]]
id = "slash"
cue = "swing"
hit_mode = "swept"

[[attack]]
id = "shoot"
cue = "draw_bow"
hit_mode = "projectile"

[[attack]]
id = "bash"
cue = "bash"
hit_mode = "volume"

[[item]]
id = "sword"
name = "Sword"
mesh = "items/sword"
attacks = ["slash"]

[[character]]
id = "brawler"
name = "Brawler"
body = "bodies/human"
attacks = ["slash"]
"#;
    let (v, _) = validate(content);
    let errs = errors(&v);
    assert_eq!(errs.len(), 4, "{errs:?}");
    for (entry, what) in [
        ("sword", "`hit_shape`"),
        ("brawler", "no weapon"),
        ("shoot", "`projectile`"),
        ("bash", "`volume`"),
    ] {
        assert!(
            errs.iter()
                .any(|e| e.contains(&format!("`{entry}`")) && e.contains(what)),
            "{entry}: {errs:?}"
        );
    }
}

#[test]
fn the_cook_rejects_bad_volumes_layers_and_body_parts() {
    let content = r#"[[attack]]
id = "a"
cue = "a"
hit_mode = "volume"
layer = "legs"
volume = { shape = "cone", size = [1.0] }

[[attack]]
id = "b"
cue = "b"
hit_mode = "volume"
volume = { shape = "box", size = [1.0, 2.0] }
range = [3.0, 1.0]

[[character]]
id = "c"
name = "C"
body = "bodies/human"
body_parts = [{ name = "head", from = 0.85 }, { name = "legs", from = 0.0 }]
"#;
    let (v, _) = validate(content);
    let errs = errors(&v);
    for part in [
        "`layer`",
        "`shape`",
        "`[x, y, z]`",
        "`range`",
        "`body_parts`",
    ] {
        assert!(errs.iter().any(|e| e.contains(part)), "{part}: {errs:?}");
    }
    assert_eq!(errs.len(), 5, "{errs:?}");
}

#[test]
fn reach_scales_a_volume_horizontally() {
    let v = Volume {
        shape: QueryShape::Box {
            half_extents: Vec3::new(0.5, 0.9, 1.0),
        },
        offset: Vec3::new(0.0, 0.9, -1.0),
    };
    let r = v.reached(1.5);
    assert_eq!(r.offset, Vec3::new(0.0, 0.9, -1.5));
    assert_eq!(
        r.shape,
        QueryShape::Box {
            half_extents: Vec3::new(0.75, 0.9, 1.5)
        }
    );
}

#[test]
fn a_combat_style_sets_its_fields_over_the_games_default_style() {
    let content = r#"[[combat_style]]
id = "archer"
preferred_distance = 12.0
reaction_time = 0.25

[[character]]
id = "bowman"
name = "Bowman"
body = "bodies/human"
combat_style = "archer"
sight_distance = 60.0
view_cone = 90.0

[[character]]
id = "farmer"
name = "Farmer"
body = "bodies/human"
"#;
    let (v, defs) = validate(content);
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
    let game = CombatStyle {
        search_time: 30.0,
        ..CombatStyle::default()
    };
    let combat = defs.combat();
    let archer = combat.style(Some("bowman"), game);
    assert_eq!(archer.preferred_distance, 12.0);
    assert_eq!(archer.reaction_time, 0.25);
    assert_eq!(archer.search_time, 30.0, "left out, so the game's");
    assert_eq!(combat.style(Some("farmer"), game), game);
    let bowman = combat.fighter("bowman").unwrap();
    assert_eq!(bowman.sight_distance, Some(60.0));
    assert_eq!(bowman.view_cone, Some(90.0));
}

#[test]
fn the_cook_rejects_styles_and_sight_out_of_range() {
    let content = r#"[[combat_style]]
id = "wild"
aggression = 1.5
memory_time = -1.0

[[character]]
id = "c"
name = "C"
body = "bodies/human"
sight_distance = 0.0
view_cone = 400.0
"#;
    let (v, _) = validate(content);
    let errs = errors(&v);
    for field in [
        "`aggression`",
        "`memory_time`",
        "`sight_distance`",
        "`view_cone`",
    ] {
        assert!(errs.iter().any(|e| e.contains(field)), "{field}: {errs:?}");
    }
    assert_eq!(errs.len(), 4, "{errs:?}");
}
