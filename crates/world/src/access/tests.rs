use std::rc::Rc;

use mudwright_content::{Layer, LogicRegistry, RunValue, Type, eval, validate_stack};
use mudwright_core::serial::Serial;
use mudwright_core::serial_struct;
use mudwright_ecs::World;

use super::*;
use crate::area::area_tables;
use crate::effects::{Effect, LogicFns, WorldEnv, apply_ui};
use crate::ids::placed_id;
use crate::place::NoBounds;
use crate::state::capture;
use crate::testkit::*;

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Lock { pub locked: bool, pub code: i32 }
}

serial_struct! {
    #[derive(Debug, Clone, PartialEq)]
    pub struct Mark { pub n: i32 }
}

fn register(w: &mut World) {
    w.register_serial::<Lock>("lock");
    w.register_serial::<Mark>("mark");
    w.insert_resource(crate::effects::EffectQueue::default());
}

/// The test logic: `is_locked(entity)`, `exists(entity)`, and `unlock(entity)`.
fn logic() -> (LogicRegistry, LogicFns) {
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    logic.query("is_locked", vec![Type::Entity], Type::Bool);
    fns.queries
        .push(Rc::new(|world: &World, args: &[RunValue]| {
            let lock = args
                .first()
                .and_then(id_of)
                .and_then(|id| read_as::<Lock>(world, id, "lock"));
            RunValue::Bool(lock.is_some_and(|l| l.locked))
        }));
    register_access_logic(&mut logic, &mut fns);
    logic.effect("unlock", vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx| {
        if let Some(id) = args.first().and_then(id_of) {
            let code = read_as::<Lock>(cx.world, id, "lock").map_or(0, |l| l.code);
            write(
                cx,
                id,
                "lock",
                Lock {
                    locked: false,
                    code,
                }
                .to_value(),
            );
        }
    }));
    (logic, fns)
}

const CONTENT: &str = r#"[[character]]
id = "gate"
name = "gate"
body = "bodies/x"
components = { lock = { locked = true, code = 7 }, mark = { n = 3 } }

[[character]]
id = "smith"
name = "smith"
body = "bodies/x"
unique = true
components = { lock = { locked = false, code = 1 } }

[[condition]]
id = "gate_locked"
when = "is_locked(yard#gate)"

[[condition]]
id = "smith_open"
when = "exists(smith) and not is_locked(smith)"

"#;

fn content() -> String {
    format!(
        "{CONTENT}{}",
        place(
            "yard",
            0.0,
            "load_distance = 50\n",
            "{ id = \"gate\", position = [1, 0, 0], defines = \"gate\" }, { id = \"post\", position = [2, 0, 0], defines = \"gate\" }, { id = \"smithy\", position = [3, 0, 0], defines = \"smith\" }",
            "tex/other",
        )
    )
}

fn fixture() -> (Fixture, LogicFns) {
    let (logic, fns) = logic();
    let mut f = Fixture::new_full(&content(), register, &logic);
    // Far away: nothing is loaded, and no place entry has been read.
    f.update(1000.0);
    f.settle();
    (f, fns)
}

fn condition(f: &Fixture, id: &str) -> mudwright_content::Compiled {
    f.all[&("condition".to_owned(), id.to_owned())].conditions[0]
        .1
        .tree
        .clone()
}

/// Evaluates a named condition with the streaming state lent to the world.
fn holds(f: &mut Fixture, fns: &LogicFns, id: &str) -> bool {
    let tree = condition(f, id);
    lend(&mut f.world, &mut f.streaming, |world| {
        eval(&tree, &WorldEnv::new(world, fns)) == RunValue::Bool(true)
    })
}

fn gate_lock(f: &mut Fixture) -> Option<Lock> {
    let gate = placed_id("yard", "gate");
    lend(&mut f.world, &mut f.streaming, |world| {
        read_as::<Lock>(world, gate, "lock")
    })
}

fn apply(f: &mut Fixture, effect: impl FnOnce(&mut EffectCx<'_, '_>) + 'static) {
    lend(&mut f.world, &mut f.streaming, |world| {
        apply_ui(world, Effect::new("test", "test", effect));
    });
}

// req: ENG-ENT-006
#[test]
fn a_query_reads_the_same_whether_its_entity_is_pristine_live_or_stored() {
    let (mut f, fns) = fixture();
    let gate = placed_id("yard", "gate");
    // Pristine, its place entry not in memory: content's value.
    assert!(f.streaming.state_of(gate).is_none());
    assert!(holds(&mut f, &fns, "gate_locked"));
    assert_eq!(gate_lock(&mut f).map(|l| l.code), Some(7));
    // Live.
    f.update(0.0);
    f.settle();
    assert!(matches!(f.streaming.resolve(gate), Resolved::Live(_)));
    assert!(holds(&mut f, &fns, "gate_locked"));
    // Stored after a change and an unload: the changed value.
    let Resolved::Live(e) = f.streaming.resolve(gate) else {
        unreachable!()
    };
    f.world.get_mut::<Lock>(e).unwrap().locked = false;
    f.update(1000.0);
    f.settle();
    assert_eq!(f.streaming.resolve(gate), Resolved::NotLoaded);
    assert!(f.streaming.state_of(gate).is_some() || f.streaming.extras.contains_key(&gate));
    assert!(!holds(&mut f, &fns, "gate_locked"));
}

// req: ENG-ENT-004
#[test]
fn a_unique_entry_names_its_entity() {
    let (mut f, fns) = fixture();
    let smith = lend(&mut f.world, &mut f.streaming, |world| {
        entity_of(
            world,
            &mudwright_content::EntityName::Unique {
                kind: "character".to_owned(),
                id: "smith".to_owned(),
            },
        )
    });
    assert_eq!(smith, Some(placed_id("yard", "smithy")));
    assert!(holds(&mut f, &fns, "smith_open"));
}

// req: ENG-ENT-007
#[test]
fn an_effect_changes_an_entity_that_isnt_loaded() {
    let (mut f, fns) = fixture();
    let gate = placed_id("yard", "gate");
    apply(&mut f, move |cx| {
        let code = read_as::<Lock>(cx.world, gate, "lock").map_or(0, |l| l.code);
        assert!(write(
            cx,
            gate,
            "lock",
            Lock {
                locked: false,
                code
            }
            .to_value()
        ));
    });
    // The next tick's query reads it unlocked.
    assert!(!holds(&mut f, &fns, "gate_locked"));
    // When the area loads, it is unlocked, with its other components as content defines.
    f.update(0.0);
    f.settle();
    let Resolved::Live(e) = f.streaming.resolve(gate) else {
        panic!("not live")
    };
    assert_eq!(
        *f.world.get::<Lock>(e).unwrap(),
        Lock {
            locked: false,
            code: 7
        }
    );
    assert_eq!(f.world.get::<Mark>(e).unwrap().n, 3);
    // A live one changes too, through the phase's commands.
    apply(&mut f, move |cx| {
        write(cx, gate, "mark", Mark { n: 9 }.to_value());
    });
    assert_eq!(f.world.get::<Mark>(e).unwrap().n, 9);
}

// req: ENG-ENT-009
#[test]
fn a_destroyed_or_unknown_entity_is_absent_and_an_effect_on_it_does_nothing() {
    let (mut f, fns) = fixture();
    let gate = placed_id("yard", "gate");
    f.streaming.destroy(&mut f.world, gate);
    assert!(!holds(&mut f, &fns, "gate_locked"));
    let exists_gate = lend(&mut f.world, &mut f.streaming, |w| exists(w, gate));
    assert!(!exists_gate);
    assert_eq!(gate_lock(&mut f), None);
    let before = capture(&f.world, &f.streaming, "vale", 0);
    logs::start();
    apply(&mut f, move |cx| {
        assert!(!write(
            cx,
            gate,
            "lock",
            Lock {
                locked: false,
                code: 0
            }
            .to_value()
        ));
    });
    assert_eq!(capture(&f.world, &f.streaming, "vale", 0), before);
    assert_eq!(
        logs::at(log::Level::Warn).len(),
        1,
        "{:?}",
        logs::at(log::Level::Warn)
    );
    // An unknown placed ID also reports a content error.
    f.streaming
        .set_placed_index(f.tables["vale"].placed.keys().copied().collect());
    let nobody = placed_id("yard", "nobody");
    logs::start();
    apply(&mut f, move |cx| {
        assert!(!write(
            cx,
            nobody,
            "lock",
            Lock {
                locked: false,
                code: 0
            }
            .to_value()
        ));
    });
    let errors = logs::at(log::Level::Error);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("content error") && e.contains(&format!("{nobody:#x}"))),
        "{errors:?}"
    );
    assert_eq!(capture(&f.world, &f.streaming, "vale", 0), before);
}

// req: ENG-ENT-045
#[test]
fn an_effect_on_a_pristine_entity_whose_definition_isnt_in_memory_is_dropped() {
    let (mut f, _) = fixture();
    // `post` is named by nothing, and its place entry has never been read.
    let post = placed_id("yard", "post");
    assert!(!f.streaming.definition_in_memory(post));
    let before = capture(&f.world, &f.streaming, "vale", 0);
    logs::start();
    apply(&mut f, move |cx| {
        assert!(!write(cx, post, "mark", Mark { n: 1 }.to_value()));
    });
    assert_eq!(capture(&f.world, &f.streaming, "vale", 0), before);
    let w = logs::at(log::Level::Warn);
    assert_eq!(w.len(), 1, "{w:?}");
    assert!(w[0].contains(&format!("{post:#x}")), "{w:?}");
}

// req: ENG-ENT-010
#[test]
fn the_named_entity_table_holds_what_content_names_and_nothing_else() {
    let (logic, _) = logic();
    let many: Vec<String> = (0..100)
        .map(|i| format!("{{ id = \"e{i}\", position = [{i}, 0, 0], defines = \"gate\" }}"))
        .collect();
    let game = format!(
        "{}\n[[condition]]\nid = \"a\"\nwhen = \"is_locked(town#e1) or is_locked(town#e2)\"\n\n[[item]]\nid = \"key\"\nname = \"Key\"\nmesh = \"items/key\"\nuse = {{ effects = ['unlock(town#e3)'] }}\n\n{}",
        "[[character]]\nid = \"gate\"\nname = \"x\"\nbody = \"b\"\ncomponents = { lock = { locked = true, code = 7 } }\n",
        place("town", 0.0, "", &many.join(", "), "tex/other")
    );
    let f = Fixture::new_full(&game, register, &logic);
    let named: Vec<u64> = f.tables["vale"].named.keys().copied().collect();
    let mut want: Vec<u64> = (1..=3)
        .map(|i| placed_id("town", &format!("e{i}")))
        .collect();
    want.sort_unstable();
    assert_eq!(named, want);
    assert_eq!(
        f.tables["vale"].named[&placed_id("town", "e1")]
            .defines
            .as_deref(),
        Some("gate")
    );
    // A mod naming a fourth gets it into the tables built over the mod's content.
    let mut kinds = mudwright_content::KindRegistry::with_engine_kinds();
    crate::place::register_world_kinds(&mut kinds, std::sync::Arc::new(NoBounds));
    crate::define::EntityKinds::new(crate::define::ComponentTypes::of(&f.world))
        .register(&mut kinds);
    let layers = [
        Layer {
            mod_id: None,
            files: vec![
                (
                    "r.toml".to_owned(),
                    "[[region]]\nid = \"vale\"\n".to_owned(),
                ),
                ("g.toml".to_owned(), game.clone()),
            ],
        },
        Layer {
            mod_id: Some("m".to_owned()),
            files: vec![(
                "m.toml".to_owned(),
                "[[condition]]\nid = \"b\"\nwhen = \"is_locked(town#e4)\"\n".to_owned(),
            )],
        },
    ];
    let report = validate_stack(&layers, &kinds, &logic);
    assert!(
        report.content.errors.is_empty(),
        "{:?}",
        report.content.errors
    );
    let tables = area_tables(report.content.entries.values(), &NoBounds);
    assert_eq!(tables["vale"].named.len(), 4);
    assert!(tables["vale"].named.contains_key(&placed_id("town", "e4")));
}
