use std::sync::Arc;

use mudwright_content::{LogicRegistry, Validated};
use mudwright_ecs::World;

use super::*;
use crate::define::Definitions;
use mudwright_core::serial::EntryRef;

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

/// A humanoid clip set with every locomotion cue but those in `without`, and `extra` cues.
fn humanoid(without: &[&str], extra: &str) -> String {
    let cues: Vec<String> = LOCOMOTION_CUES
        .iter()
        .filter(|c| !without.contains(c))
        .map(|c| format!("{c} = {{ clip = \"anims/human.glb#{c}\" }}"))
        .collect();
    format!(
        "[[clip_set]]\nid = \"humanoid\"\nmesh = \"bodies/human.glb\"\ncues = {{ {}{extra} }}\n\n",
        cues.join(", ")
    )
}

/// A character with the clip set `set` and a day plan doing `activity` at its post.
fn character(id: &str, set: &str, activity: &str) -> String {
    format!(
        "[[character]]\nid = \"{id}\"\nname = \"{id}\"\nbody = \"bodies/human.glb\"\nclip_set = \"{set}\"\n\n[[character.plans]]\nid = \"day\"\nperiods = [{{ at = \"06:00\", role = \"post\", activity = \"{activity}\" }}]\n\n"
    )
}

const SWEEP: &str = "[[activity]]\nid = \"sweep\"\nenter = \"sweep_start\"\nloop = \"sweep_loop\"\nexit = \"sweep_end\"\nvariations = [{ cue = \"lean\" }]\n\n";

// req: ENG-ANIM-010
#[test]
fn the_cook_fails_on_a_routine_activity_whose_cue_the_clip_set_lacks() {
    let cues = ", sweep_start = { clip = \"anims/human.glb#sweep_start\", loop = false }, \
                sweep_end = { clip = \"anims/human.glb#sweep_end\", loop = false }, \
                lean = { clip = \"anims/human.glb#lean\" }";
    let content = [
        humanoid(&[], cues),
        SWEEP.to_owned(),
        character("keeper", "humanoid", "sweep"),
    ]
    .concat();
    let (v, _) = validate(&content);
    let errs = errors(&v);
    assert_eq!(errs.len(), 1, "{errs:?}");
    for part in ["entry `keeper`", "`sweep`", "`sweep_loop`", "`humanoid`"] {
        assert!(errs[0].contains(part), "{part}: {}", errs[0]);
    }
    // With the loop cue, through a set that extends the humanoid one, the cook succeeds.
    let orc = "[[clip_set]]\nid = \"orc\"\nextends = \"humanoid\"\ncues = { sweep_loop = { clip = \"anims/orc.glb#sweep\" } }\n\n";
    let content = [
        humanoid(&[], cues),
        orc.to_owned(),
        SWEEP.to_owned(),
        character("grok", "orc", "sweep"),
    ]
    .concat();
    let (v, _) = validate(&content);
    assert!(
        v.errors.is_empty() && v.warnings.is_empty(),
        "{:?}",
        errors(&v)
    );
}

// req: ENG-ANIM-041
#[test]
fn the_cook_warns_once_about_a_characters_clip_set_without_a_locomotion_cue() {
    let stand = "[[activity]]\nid = \"stand\"\nloop = \"idle\"\n\n";
    let content = [
        humanoid(&["swim"], ""),
        stand.to_owned(),
        character("diver", "humanoid", "stand"),
    ]
    .concat();
    let (v, _) = validate(&content);
    // The cook succeeds: nothing it rejects.
    assert!(
        v.errors.is_empty() && v.warnings.is_empty(),
        "{:?}",
        errors(&v)
    );
    let warnings = clip_set_warnings(v.entries.values());
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    for part in ["`diver`", "`humanoid`", "`swim`"] {
        assert!(warnings[0].contains(part), "{part}: {}", warnings[0]);
    }
    assert!(!warnings[0].contains("`swim_idle`"), "{}", warnings[0]);
    // A set with every locomotion cue gives no warning.
    let content = [
        humanoid(&[], ""),
        stand.to_owned(),
        character("diver", "humanoid", "stand"),
    ]
    .concat();
    let (v, _) = validate(&content);
    assert!(clip_set_warnings(v.entries.values()).is_empty());
}

/// A test clip that knows its asset path by name.
fn loaded(path: &str) -> Arc<Clip> {
    Arc::new(Clip {
        name: path.into(),
        length: 1.0,
        tracks: Vec::new(),
    })
}

const ORC: &str = "[[clip_set]]\nid = \"orc\"\nextends = \"humanoid\"\ncues = { walk = { clip = \"anims/orc.glb#walk\", speed = 1.2 } }\n\n[[character]]\nid = \"grunt\"\nname = \"Grunt\"\nbody = \"bodies/orc.glb\"\nclip_set = \"orc\"\n\n";

// req: ENG-ANIM-048
#[test]
fn a_set_that_extends_another_plays_its_own_cues_and_the_base_sets_others() {
    let (v, defs) = validate(&[humanoid(&[], ""), ORC.to_owned()].concat());
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
    let grunt = EntryRef {
        kind: crate::define::CHARACTER_KIND.to_owned(),
        id: "grunt".to_owned(),
    };
    assert_eq!(defs.clip_set_of(&grunt), Some("orc"));
    let orc = defs.clip_set("orc").unwrap();
    assert_eq!(&*orc.mesh, "bodies/human.glb", "the base set's mesh");
    let set = orc.clip_set(&mut loaded);
    assert_eq!(&*set.cue("walk").unwrap().clip.name, "anims/orc.glb#walk");
    assert_eq!(set.cue("walk").unwrap().speed, Some(1.2));
    assert_eq!(&*set.cue("idle").unwrap().clip.name, "anims/human.glb#idle");
    assert_eq!(set.cues.len(), LOCOMOTION_CUES.len());
    // A change to the humanoid `idle` reaches the orc with the reloaded content.
    let changed = humanoid(&[], "").replace("human.glb#idle", "human.glb#idle_tired");
    let (_, defs) = validate(&[changed, ORC.to_owned()].concat());
    let set = defs.clip_set("orc").unwrap().clip_set(&mut loaded);
    assert_eq!(
        &*set.cue("idle").unwrap().clip.name,
        "anims/human.glb#idle_tired"
    );
    assert_eq!(&*set.cue("walk").unwrap().clip.name, "anims/orc.glb#walk");
}

#[test]
fn a_clip_sets_fields_compile_and_an_extending_set_overrides_them_by_name() {
    let base = "[[clip_set]]\nid = \"base\"\nmesh = \"bodies/human.glb\"\ncues = { idle = { clip = \"a.glb#idle\" }, sit_down = { clip = \"a.glb#sit\", loop = false, root_motion = true, steer_rate = 30, crossfade = 0.3, events = [{ name = \"seat\", time = 0.8 }, { name = \"bend\", time = 0.2 }] } }\nmasks = { upper_body = [\"spine\"] }\nsockets = [{ name = \"hand_r\", bone = \"hand_r\", offset = [0, 0.1, 0] }, { name = \"hip\", bone = \"pelvis\" }]\nlook_at = [{ bone = \"spine\", share = 0.3 }, { bone = \"head\" }]\nfeet = { pelvis = \"pelvis\", feet = [\"foot_l\", \"foot_r\"] }\neffects = [{ event = \"seat\", effect = \"dust\", socket = \"hip\" }]\nsounds = [{ event = \"seat\", sound = \"creak\", socket = \"hip\" }, { event = \"bend\", sound = \"rustle\" }]\n\n[[visual_effect]]\nid = \"dust\"\n\n[[visual_effect]]\nid = \"thud\"\n\n[[sound_event]]\nid = \"creak\"\nsounds = [{ sound = \"a.wav\" }]\n\n[[sound_event]]\nid = \"rustle\"\nsounds = [{ sound = \"a.wav\" }]\n\n[[sound_event]]\nid = \"thump\"\nsounds = [{ sound = \"a.wav\" }]\n\n";
    let top = "[[clip_set]]\nid = \"top\"\nextends = \"base\"\nmesh = \"bodies/tall.glb\"\nmasks = { additive = [\"head\"] }\nsockets = [{ name = \"hip\", bone = \"spine\", offset = [0, 0, 0.2] }]\neffects = [{ event = \"seat\", effect = \"thud\" }]\nsounds = [{ event = \"seat\", sound = \"thump\" }]\n\n";
    let (v, defs) = validate(&[base, top].concat());
    assert!(v.errors.is_empty(), "{:?}", errors(&v));
    let base = defs.clip_set("base").unwrap();
    let sit = base.cue("sit_down").unwrap();
    assert!(!sit.looping && sit.root_motion);
    assert_eq!((sit.steer_rate, sit.crossfade), (30.0, 0.3));
    let times: Vec<f32> = sit.events.iter().map(|e| e.time).collect();
    assert_eq!(times, [0.2, 0.8], "events by time");
    let idle = base.cue("idle").unwrap();
    assert!(idle.looping && !idle.root_motion);
    assert_eq!(idle.crossfade, DEFAULT_CROSSFADE);
    assert_eq!(
        base.look_at.as_ref().unwrap().chain[1],
        ("head".to_owned(), 1.0)
    );
    let top = defs.clip_set("top").unwrap();
    assert_eq!(&*top.mesh, "bodies/tall.glb");
    assert_eq!(top.cues.len(), 2);
    assert_eq!(top.masks[&Layer::UpperBody], ["spine"]);
    assert_eq!(top.masks[&Layer::Additive], ["head"]);
    let hip = top.sockets.iter().find(|s| s.name == "hip").unwrap();
    assert_eq!((hip.bone.as_str(), hip.translation.z), ("spine", 0.2));
    assert_eq!(top.sockets.len(), 2);
    assert_eq!(top.effects.len(), 1);
    assert_eq!(
        (&*top.effects[0].effect, top.effects[0].socket.is_none()),
        ("thud", true)
    );
    let sounds = |set: &ClipSetDef| -> Vec<(String, String, Option<String>)> {
        let mut out: Vec<_> = set
            .sounds
            .iter()
            .map(|b| {
                let socket = b.socket.as_deref().map(str::to_owned);
                (b.event.to_string(), b.sound.to_string(), socket)
            })
            .collect();
        out.sort();
        out
    };
    let own = |event: &str, sound: &str, socket: Option<&str>| {
        (
            event.to_owned(),
            sound.to_owned(),
            socket.map(str::to_owned),
        )
    };
    assert_eq!(
        sounds(base),
        [
            own("bend", "rustle", None),
            own("seat", "creak", Some("hip"))
        ]
    );
    // The top set's own binding of `seat` replaces the base's; `bend`'s stays.
    assert_eq!(
        sounds(top),
        [own("bend", "rustle", None), own("seat", "thump", None)]
    );
    assert_eq!(top.look_at, base.look_at);
    assert_eq!(top.feet.as_ref().unwrap().feet, ["foot_l", "foot_r"]);
}

#[test]
fn the_cook_rejects_a_clip_set_that_extends_itself_or_names_no_mesh() {
    let content = "[[clip_set]]\nid = \"a\"\nextends = \"b\"\n\n[[clip_set]]\nid = \"b\"\nextends = \"a\"\n\n[[clip_set]]\nid = \"loose\"\n\n[[clip_set]]\nid = \"odd\"\nmesh = \"m.glb\"\ncues = { walk = { clip = \"w.glb#walk\", speed = 0 } }\nsockets = [{ name = \"s\", bone = \"b\", offset = [1, 2] }]\n";
    let (v, defs) = validate(content);
    let errs = errors(&v);
    for (entry, part) in [
        ("a", "extends itself: `a` -> `b` -> `a`"),
        ("b", "extends itself: `b` -> `a` -> `b`"),
        ("loose", "needs a `mesh`"),
        ("odd", "speed is 0"),
        ("odd", "`[x, y, z]`"),
    ] {
        assert!(
            errs.iter()
                .any(|e| e.contains(&format!("entry `{entry}`")) && e.contains(part)),
            "{entry}: {part}: {errs:?}"
        );
    }
    assert!(defs.clip_set("a").is_none() && defs.clip_set("loose").is_none());
}
