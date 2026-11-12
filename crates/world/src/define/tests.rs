use mudwright_content::{KindRegistry, LogicRegistry, Validated, validate};
use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::World;

use super::*;
use crate::place::{NoBounds, register_world_kinds};

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Stats { pub health: i32, pub speed: f32, pub tag: String }
}

serial_struct! {
    /// The same component under another Rust name.
    #[derive(Debug, Clone, PartialEq)]
    pub struct Renamed { pub health: i32, pub speed: f32, pub tag: String }
}

fn kinds_with(
    register: impl FnOnce(&mut World),
    player: Option<&str>,
) -> (KindRegistry, EntityKinds) {
    let mut world = World::new();
    crate::stream::register_components(&mut world);
    register(&mut world);
    world.end_startup();
    let mut kinds = KindRegistry::with_engine_kinds();
    register_world_kinds(&mut kinds, Arc::new(NoBounds));
    let mut ek = EntityKinds::new(ComponentTypes::of(&world));
    if let Some(p) = player {
        ek.set_player(p);
    }
    ek.register(&mut kinds);
    (kinds, ek)
}

fn run(kinds: &KindRegistry, files: &[(&str, &str)]) -> Validated {
    let mut all = vec![(
        "r.toml".to_owned(),
        "[[region]]\nid = \"vale\"\n".to_owned(),
    )];
    all.extend(
        files
            .iter()
            .map(|(n, t)| ((*n).to_owned(), (*t).to_owned())),
    );
    validate(&all, kinds, &LogicRegistry::new())
}

fn errors(v: &Validated) -> Vec<String> {
    v.errors.iter().map(|e| e.to_string()).collect()
}

const PLACE: &str = "[[place]]\nid = \"yard\"\nregion = \"vale\"\nentities = [\n  { id = \"a\", position = [0, 0, 0], defines = \"guard\" },\n  { id = \"b\", position = [1, 0, 0], defines = \"guard\" },\n]\n";

// req: ENG-ENT-002, ENG-ARCH-015
#[test]
fn a_components_table_sets_components_by_registered_name() {
    let content = "[[character]]\nid = \"guard\"\nname = \"x\"\nbody = \"bodies/b\"\ncomponents = { stats = { health = 60, tag = \"x\" } }\n\n[[item]]\nid = \"sword\"\nname = \"Sword\"\nmesh = \"items/sword\"\ncomponents = { stats = { speed = 2 } }\n";
    for register in [
        (|w: &mut World| w.register_serial::<Stats>("stats")) as fn(&mut World),
        |w: &mut World| w.register_serial::<Renamed>("stats"),
    ] {
        let (kinds, ek) = kinds_with(register, None);
        let v = run(&kinds, &[("c.toml", content), ("p.toml", PLACE)]);
        assert!(v.errors.is_empty(), "{:?}", errors(&v));
        let defs = ek.definitions(v.entries.values());
        let guard = defs.named("guard").unwrap();
        assert_eq!(
            guard.components,
            [(
                "stats".to_owned(),
                Stats {
                    health: 60,
                    speed: 0.0,
                    tag: "x".to_owned()
                }
                .to_value()
            )]
        );
        let sword = defs.named("sword").unwrap();
        assert_eq!(sword.components[0].1.field("speed"), Some(&Value::F32(2.0)));
    }
    // An unknown name is invalid content, at its position.
    let (kinds, _) = kinds_with(|w| w.register_serial::<Stats>("stats"), None);
    let bad = "[[character]]\nid = \"guard\"\nname = \"x\"\nbody = \"bodies/b\"\ncomponents = { stat = { health = 60 } }\n";
    let v = run(&kinds, &[("c.toml", bad), ("p.toml", PLACE)]);
    let e = errors(&v);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(
        e[0].contains("c.toml, line 5") && e[0].contains("`stat` isn't a registered component"),
        "{e:?}"
    );
    // So is a field the component lacks, or a value of the wrong type.
    for bad in [
        "components = { stats = { mana = 1 } }",
        "components = { stats = { health = \"x\" } }",
        "components = { stats = { health = 3000000000 } }",
    ] {
        let text =
            format!("[[character]]\nid = \"guard\"\nname = \"x\"\nbody = \"bodies/b\"\n{bad}\n");
        let v = run(&kinds, &[("c.toml", &text), ("p.toml", PLACE)]);
        assert_eq!(v.errors.len(), 1, "{bad}: {:?}", errors(&v));
    }
}

// req: ENG-ENT-003
#[test]
fn a_unique_entry_placed_twice_fails_naming_both_placements() {
    let (kinds, _) = kinds_with(|_| {}, None);
    let content =
        "[[character]]\nid = \"guard\"\nname = \"x\"\nbody = \"bodies/b\"\nunique = true\n";
    let v = run(&kinds, &[("c.toml", content), ("p.toml", PLACE)]);
    let e = errors(&v);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(
        e[0].contains("`guard`") && e[0].contains("yard#a") && e[0].contains("yard#b"),
        "{e:?}"
    );
}

// req: ENG-ENT-005
#[test]
fn a_unique_entry_placed_nowhere_fails_unless_it_is_the_players() {
    let (kinds, _) = kinds_with(|_| {}, Some("hero"));
    let content = "[[character]]\nid = \"hermit\"\nname = \"x\"\nbody = \"bodies/b\"\nunique = true\n\n[[character]]\nid = \"hero\"\nname = \"x\"\nbody = \"bodies/b\"\nunique = true\n";
    let v = run(&kinds, &[("c.toml", content)]);
    let e = errors(&v);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(
        e[0].contains("`hermit`") && e[0].contains("placed nowhere"),
        "{e:?}"
    );
}

// req: ENG-ENT-055
#[test]
fn unique_ids_clashing_with_each_other_or_bound_names_are_invalid() {
    let (kinds, _) = kinds_with(|_| {}, Some("hero"));
    let place = |names: &[&str]| {
        let list: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, n)| format!("{{ id = \"e{i}\", position = [{i}, 0, 0], defines = \"{n}\" }}"))
            .collect();
        format!(
            "[[place]]\nid = \"yard\"\nregion = \"vale\"\nentities = [{}]\n",
            list.join(", ")
        )
    };
    let item =
        |id: &str| format!("[[item]]\nid = \"{id}\"\nname = \"x\"\nmesh = \"m\"\nunique = true\n");
    // A unique `player` that isn't the registered entry.
    let text = "[[character]]\nid = \"player\"\nname = \"x\"\nbody = \"bodies/b\"\nunique = true\n";
    let v = run(&kinds, &[("c.toml", text), ("p.toml", &place(&["player"]))]);
    assert!(
        errors(&v).iter().any(|e| e.contains("`player`")),
        "{:?}",
        errors(&v)
    );
    // A unique character and a unique item sharing an ID: both fail.
    let text = format!(
        "[[character]]\nid = \"lamp\"\nname = \"x\"\nbody = \"bodies/b\"\nunique = true\n\n{}",
        item("lamp")
    );
    let v = run(&kinds, &[("c.toml", &text)]);
    let e = errors(&v);
    assert_eq!(
        e.iter()
            .filter(|e| e.contains("character:lamp") && e.contains("item:lamp"))
            .count(),
        2,
        "{e:?}"
    );
    // A unique item with the ID `user`.
    let v = run(
        &kinds,
        &[("c.toml", &item("user")), ("p.toml", &place(&["user"]))],
    );
    let e = errors(&v);
    assert_eq!(e.len(), 1, "{e:?}");
    assert!(e[0].contains("`user`") && e[0].contains("binds"), "{e:?}");
    // The registered player entry, placed nowhere, is fine; placed, it fails.
    let hero = "[[character]]\nid = \"hero\"\nname = \"x\"\nbody = \"bodies/b\"\nunique = true\n";
    assert!(run(&kinds, &[("c.toml", hero)]).errors.is_empty());
    let v = run(&kinds, &[("c.toml", hero), ("p.toml", &place(&["hero"]))]);
    assert!(
        errors(&v).iter().any(|e| e.contains("player's entry")),
        "{:?}",
        errors(&v)
    );
}

#[test]
fn defines_names_one_defining_entry() {
    let (kinds, _) = kinds_with(|_| {}, None);
    let v = run(&kinds, &[("p.toml", PLACE)]);
    assert!(
        errors(&v)[0].contains("no defining entry"),
        "{:?}",
        errors(&v)
    );
    let both = "[[character]]\nid = \"guard\"\nname = \"x\"\nbody = \"bodies/b\"\n\n[[item]]\nid = \"guard\"\nname = \"x\"\nmesh = \"m\"\n";
    let v = run(&kinds, &[("c.toml", both), ("p.toml", PLACE)]);
    assert!(errors(&v)[0].contains("several kinds"), "{:?}", errors(&v));
}

mod spawning {
    use mudwright_core::math::Vec3;
    use mudwright_ecs::Transform;

    use super::*;
    use crate::ids::placed_id;
    use crate::state::{capture, decode_body, encode_body, install, schema_of};
    use crate::stream::{Persistent, Resolved};
    use crate::testkit::*;

    fn register(w: &mut World) {
        w.register_serial::<Stats>("stats");
    }

    const GUARD: &str = "[[character]]\nid = \"guard\"\nname = \"x\"\nbody = \"bodies/b\"\ncomponents = { stats = { health = 60, tag = \"guard\" } }\n\n[[item]]\nid = \"sword\"\nname = \"Sword\"\nmesh = \"items/sword\"\ncomponents = { stats = { speed = 2 } }\n\n";

    fn content() -> String {
        format!(
            "{GUARD}{}",
            place(
                "yard",
                0.0,
                "load_distance = 50\n",
                "{ id = \"g1\", position = [1, 0, 0], defines = \"guard\" }, { id = \"g2\", position = [2, 0, 0], defines = \"guard\" }, { id = \"g3\", position = [3, 0, 0], defines = \"guard\" }, { id = \"blade\", position = [4, 0, 0], defines = \"sword\" }",
                "tex/other",
            )
        )
    }

    fn loaded() -> Fixture {
        let mut f = Fixture::new_with(&content(), register);
        f.update(0.0);
        f.settle();
        f
    }

    fn live(f: &Fixture, id: u64) -> mudwright_ecs::Entity {
        match f.streaming.resolve(id) {
            Resolved::Live(e) => e,
            other => panic!("{id:#x}: {other:?}"),
        }
    }

    fn guard_entry() -> EntryRef {
        EntryRef {
            kind: CHARACTER_KIND.to_owned(),
            id: "guard".to_owned(),
        }
    }

    fn guard_stats() -> Stats {
        Stats {
            health: 60,
            speed: 0.0,
            tag: "guard".to_owned(),
        }
    }

    // req: ENG-ENT-001, ENG-ENT-002, ENG-ARCH-015
    #[test]
    fn an_entry_placed_three_times_and_spawned_twice_gives_five_entities() {
        let mut f = loaded();
        // Two more, spawned at the third guard's position.
        let at = *f
            .world
            .get::<Transform>(live(&f, placed_id("yard", "g3")))
            .unwrap();
        for id in [10, 11] {
            f.streaming
                .spawn_defined(&mut f.world, &mut || id, &guard_entry(), at)
                .unwrap();
        }
        let guards: Vec<(u64, Stats, Vec3)> = f
            .world
            .query::<(mudwright_ecs::Entity, &Persistent)>()
            .map(|(e, p)| (e, p.0))
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|(e, id)| {
                let s = f.world.get::<Stats>(e)?.clone();
                (s.tag == "guard")
                    .then(|| (id, s, f.world.get::<Transform>(e).unwrap().translation))
            })
            .collect();
        assert_eq!(guards.len(), 5);
        let ids: BTreeSet<u64> = guards.iter().map(|g| g.0).collect();
        assert_eq!(ids.len(), 5, "each its own persistent ID");
        assert!(guards.iter().all(|g| g.1 == guard_stats()));
        for g in guards.iter().filter(|g| g.0 == 10 || g.0 == 11) {
            assert_eq!(g.2, at.translation);
        }
        // The item entry's component reaches its placed entity too.
        let blade = f
            .world
            .get::<Stats>(live(&f, placed_id("yard", "blade")))
            .unwrap()
            .clone();
        assert_eq!(blade.speed, 2.0);
    }

    // req: ENG-SAVE-001, ENG-ENT-001
    #[test]
    fn a_save_holds_only_what_differs_from_the_definition() {
        let mut f = loaded();
        f.streaming.set_counter(20);
        f.streaming
            .spawn_defined(
                &mut f.world,
                &mut || 10,
                &guard_entry(),
                Transform::from_translation(Vec3::new(5.0, 0.0, 0.0)),
            )
            .unwrap();
        // One placed guard is hurt; the others match their definition.
        let g1 = live(&f, placed_id("yard", "g1"));
        f.world.get_mut::<Stats>(g1).unwrap().health = 5;
        let state = capture(&f.world, &f.streaming, "vale", 20);
        let records: BTreeMap<u64, &crate::state::EntityRecord> =
            state.entities().map(|r| (r.id, r)).collect();
        assert_eq!(records.len(), 2, "{records:?}");
        let hurt = records[&placed_id("yard", "g1")];
        assert_eq!(hurt.components.len(), 1);
        assert_eq!(hurt.components[0].1.field("health"), Some(&Value::I32(5)));
        let spawned = records[&10];
        assert_eq!(spawned.entry, Some(guard_entry()));
        assert_eq!(
            spawned
                .components
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>(),
            ["transform"],
            "the definition's components aren't saved"
        );
        // Loading restores the definition and the change.
        let schema = schema_of(&f.world);
        let decoded = decode_body(&encode_body(&state, &schema).unwrap(), &schema).unwrap();
        let mut g = Fixture::new_with(&content(), register);
        let table = g.tables["vale"].clone();
        assert!(install(&decoded, &mut g.world, &mut g.streaming, &table).is_empty());
        g.update(0.0);
        g.settle();
        assert_eq!(
            g.world
                .get::<Stats>(live(&g, placed_id("yard", "g1")))
                .unwrap()
                .health,
            5
        );
        assert_eq!(*g.world.get::<Stats>(live(&g, 10)).unwrap(), guard_stats());
        // Unloaded and loaded again, the spawned guard keeps its definition.
        g.update(1000.0);
        g.settle();
        assert_eq!(g.streaming.resolve(10), Resolved::NotLoaded);
        let state = capture(&g.world, &g.streaming, "vale", 20);
        let rec = state.entities().find(|r| r.id == 10).unwrap();
        assert_eq!(rec.entry, Some(guard_entry()));
        g.update(0.0);
        g.settle();
        assert_eq!(*g.world.get::<Stats>(live(&g, 10)).unwrap(), guard_stats());
        // An unchanged placed guard that unloads returns to pristine.
        g.update(1000.0);
        g.settle();
        assert!(g.streaming.state_of(placed_id("yard", "g2")).is_none());
        assert!(g.streaming.state_of(placed_id("yard", "g1")).is_some());
    }
}
