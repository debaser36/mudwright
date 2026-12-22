//! What mods do to the game's data content at a release build's Boot, with no game sources:
//! invalid mods disabled whole, patches and replaced named conditions applied, and cooked mods
//! cooked again when they are damaged or the build changed (ENG-DATA, Validation and invalid
//! content; Cooked form). The content a Boot cooked is read from its cache, as the next start
//! does, and quests run in a world holding it as a world session would.

use std::sync::Arc;

use mudwright::boot_mods::{BootMods, ModCookDone, ModCookInputs};
use mudwright_assets::package::FORMAT_VERSION;
use mudwright_assets::{KindRegistry as AssetKinds, Package};
use mudwright_content::cooked::read_all;
use mudwright_content::{
    Checked, KindRegistry, LogicRegistry, MODS_PACKAGE, ModSetup, ModState, RunValue, Type, Value,
    ValueKind, bindings_kind, find_mods,
};
use mudwright_core::WorkerPool;
use mudwright_ecs::{Phase, ScheduleBuilder, World};
use mudwright_screens::{ThemeAssets, theme_kind};
use mudwright_world::effects::{SharedLogic, initial_run_value};
use mudwright_world::quest::{QuestStates, QuestTable, register_quests, set_quests, set_step};
use mudwright_world::{NamedConditions, NoBounds, WorldVars, install_effects};

use super::*;

/// The game's content beside its bindings: an item, a quest that ends by a named condition,
/// and a dialogue that uses the quest's variable.
const TALE: &str = r#"
[[item]]
id = "sword"
value = 10
name = "Sword"

[[condition]]
id = "has_enough"
when = 'quest.errand.letters > 5'

[[quest]]
id = "errand"
title = "The errand"
vars = { letters = 0 }

[[quest.steps]]
id = "collect"
next = [{ when = "has_enough", to = "paid" }]

[[quest.steps]]
id = "paid"
end = true
"#;

const TALK: &str = "dialogue errand_talk\nnode start\n  if quest.errand.letters > 2\n    \
                    speaker: So many letters. #line:many01\n";

/// The mod list's keys without a mod's patch, the mods it lists in view.
fn list_mods(f: &Fixture) -> String {
    f.start(&open_mods("Down", "Return")).wait_for(MODS_SHOWN)
}

fn tale(name: &str) -> Fixture {
    Fixture::with_content(name, &[("tale.toml", TALE), ("talk.dlg", TALK)])
}

/// The entries of a cooked package.
pub fn entries(package: &Path) -> Vec<Checked> {
    read_all(&Package::open(package).unwrap()).unwrap()
}

/// The game's own entries.
fn shipped(f: &Fixture) -> Vec<Checked> {
    entries(&f.dir.join("game.mwpk"))
}

/// The active content the last Boot cooked: the game's with the running mods applied.
fn active(f: &Fixture) -> Vec<Checked> {
    entries(&f.cache().join(MODS_PACKAGE))
}

pub fn ids(content: &[Checked], kind: &str) -> Vec<String> {
    let of_kind = content.iter().filter(|c| c.entry.kind == kind);
    of_kind.map(|c| c.entry.id.clone()).collect()
}

// req: ENG-DATA-009
#[test]
fn a_mod_with_one_invalid_entry_of_11_runs_none_of_them() {
    let f = tale("invalid");
    let items = |n: usize| -> String {
        (0..n)
            .map(|i| format!("[[item]]\nid = \"m{i}\"\nvalue = {i}\n\n"))
            .collect()
    };
    // 10 valid entries, the last a patch of the menu's confirm key, and an invalid one.
    let valid = items(9) + &confirm_on("F5");
    let broken = "\n[[item]]\nid = \"broken\"\nvalue = \"lots\"\n";
    f.install("bad", &(valid.clone() + broken), 0);
    f.activate(&["bad"]);
    // The game's own confirm key still opens the mod list, which names the error.
    let log = list_mods(&f);
    let shown = mods_shown(&log);
    assert!(shown.contains("Mod bad | 1 | Disabled"), "{shown}");
    assert!(shown.contains("broken"), "{shown}");
    assert_eq!(ids(&active(&f), "item"), ["sword"]);
    assert_eq!(active(&f).len(), shipped(&f).len());

    // Without the invalid entry, the other 10 are active.
    f.install("bad", &valid, 0);
    let log = f.start(&open_mods("Down", "F5")).wait_for(MODS_SHOWN);
    assert!(mods_shown(&log).contains("Mod bad | 1 | Running"), "{log}");
    assert_eq!(ids(&active(&f), "item").len(), 10);
}

// req: ENG-DATA-054
#[test]
fn a_mod_retyping_a_variable_the_games_dialogue_uses_is_disabled_naming_the_dialogue() {
    let f = tale("retype");
    let quest = "[[quest]]\nid = \"errand\"\nreplace = true\ntitle = \"The errand\"\n\
                 vars = { letters = false }\n\n[[quest.steps]]\nid = \"paid\"\nend = true\n\n\
                 [[condition]]\nid = \"has_enough\"\nreplace = true\nwhen = 'true'\n";
    f.install("retype", quest, 0);
    f.activate(&["retype"]);
    let log = list_mods(&f);
    let shown = mods_shown(&log);
    assert!(shown.contains("Mod retype | 1 | Disabled"), "{shown}");
    assert!(shown.contains("errand_talk"), "{shown}");
    let quest = active(&f).into_iter().find(|c| c.entry.kind == "quest");
    assert_eq!(quest.unwrap().vars[0].ty, Type::Int, "the game's quest");
}

/// Whether the content's quest is finished after 4 letters, in a world whose ticks check its
/// step transitions.
fn finished_after_4_letters(content: &[Checked]) -> bool {
    let mut world = World::new();
    let mut schedule = ScheduleBuilder::new();
    install_effects(&mut world, &mut schedule);
    register_quests(&mut world, &mut schedule);
    world.end_startup();
    let mut schedule = schedule.build(&mut world);
    world.insert_resource(SharedLogic::default());
    world.insert_resource(NamedConditions::of(content));
    let vars = content.iter().flat_map(|c| &c.vars);
    world.insert_resource(WorldVars(
        vars.map(|v| (v.full_name.clone(), initial_run_value(v)))
            .collect(),
    ));
    set_quests(&world, Arc::new(QuestTable::of(content)));
    set_step(&world, "errand", "collect");
    let mut tick = |world: &mut World| {
        for phase in [Phase::PreTick, Phase::Tick, Phase::PostTick] {
            schedule.run_phase(world, phase);
        }
        world.resource::<QuestStates>().quests[0].finished
    };
    tick(&mut world);
    assert!(!tick(&mut world), "without letters");
    let letters = "quest.errand.letters".to_owned();
    let mut vars = world.resource_mut::<WorldVars>();
    assert!(vars.0.insert(letters, RunValue::Int(4)).is_some());
    drop(vars);
    tick(&mut world)
}

// req: ENG-DATA-053
#[test]
fn a_mod_replacing_a_named_condition_changes_the_games_quest_that_uses_it() {
    let f = tale("condition");
    f.install(
        "sooner",
        "[[condition]]\nid = \"has_enough\"\nreplace = true\nwhen = 'quest.errand.letters > 3'\n",
        0,
    );
    f.activate(&["sooner"]);
    let log = list_mods(&f);
    assert!(
        mods_shown(&log).contains("Mod sooner | 1 | Running"),
        "{log}"
    );
    assert!(!finished_after_4_letters(&shipped(&f)));
    assert!(finished_after_4_letters(&active(&f)));
}

/// A table's fields by name.
fn fields(v: &Value) -> Vec<(String, ValueKind)> {
    let ValueKind::Table(fields) = &v.kind else {
        panic!("{v:?}");
    };
    fields
        .iter()
        .map(|(name, _, v)| (name.clone(), v.kind.clone()))
        .collect()
}

// req: ENG-DATA-058
#[test]
fn a_patch_of_one_field_of_the_games_item_changes_only_that_field() {
    let f = tale("patch");
    f.install(
        "dear",
        "[[item]]\nid = \"sword\"\npatch = true\nvalue = 25\n",
        0,
    );
    f.activate(&["dear"]);
    let log = list_mods(&f);
    assert!(mods_shown(&log).contains("Mod dear | 1 | Running"), "{log}");
    let sword = |content: Vec<Checked>| {
        let sword = content.into_iter().find(|c| c.entry.id == "sword");
        let mut fields = fields(&sword.unwrap().entry.fields);
        fields.retain(|(name, _)| name != "patch");
        fields.sort_by(|a, b| a.0.cmp(&b.0));
        fields
    };
    let (before, after) = (sword(shipped(&f)), sword(active(&f)));
    let changed: Vec<_> = before.iter().zip(&after).filter(|(b, a)| b != a).collect();
    assert_eq!(before.len(), after.len(), "{before:?}\n{after:?}");
    assert_eq!(changed.len(), 1, "{changed:?}");
    assert_eq!(*changed[0].1, ("value".to_owned(), ValueKind::Int(25)));
}

// req: ENG-ASSET-051
#[test]
fn a_mod_package_with_a_corrupted_table_of_contents_is_cooked_again() {
    let f = Fixture::new("damaged");
    f.install("a", &confirm_on("F5"), 2);
    f.activate(&["a"]);
    let start = || f.start(&open_mods("Down", "F5")).wait_for(MODS_SHOWN);
    assert_eq!(cooked(&start(), "a"), Some(2));
    // Its asset package, and the package of the mods' data content.
    for name in ["mod_packages/a.mwpk", MODS_PACKAGE] {
        let package = f.cache().join(name);
        let whole = std::fs::read(&package).unwrap();
        // The table of contents ends the file.
        let mut damaged = whole.clone();
        *damaged.last_mut().unwrap() ^= 0xff;
        std::fs::write(&package, &damaged).unwrap();
        assert!(Package::open(&package).is_err());
        let log = start();
        assert!(!log.contains("mod `a` reused"), "{name}: {log}");
        // The textures come from the cook cache.
        assert_eq!(cooked(&log, "a"), Some(0), "{name}: {log}");
        assert!(mods_shown(&log).contains("Mod a | 1 | Running"), "{log}");
        assert!(std::fs::read(&package).unwrap() == whole, "{name}");
        assert!(start().contains("mod `a` reused"), "{name}");
    }
}

/// The test game's registrations for a mod cook, the `theme` kind among them, with an effect
/// `reward` that takes `param`.
pub struct Registries {
    pub kinds: KindRegistry,
    pub logic: LogicRegistry,
    pub assets: AssetKinds,
}

/// The cook knows no theme's fonts and images here, so it takes every one.
struct AnyAsset;

impl ThemeAssets for AnyAsset {
    fn has_font(&self, _: &str) -> bool {
        true
    }
    fn has_image(&self, _: &str) -> bool {
        true
    }
}

impl Registries {
    pub fn new(param: Type) -> Self {
        let mut game = testgame::game();
        let mut kinds: KindRegistry = std::mem::take(&mut game.content_kinds);
        kinds.register(bindings_kind(Arc::new(game.registry.clone())));
        kinds.register(theme_kind(Arc::new(AnyAsset)));
        mudwright_world::register_world_kinds(&mut kinds, Arc::new(NoBounds));
        let mut logic: LogicRegistry = std::mem::take(&mut game.logic);
        logic.effect("reward", vec![param]);
        let mut assets = AssetKinds::new();
        mudwright::register_engine_asset_kinds(&mut assets);
        Self {
            kinds,
            logic,
            assets,
        }
    }
}

/// The mod cook of one start of a game build whose `reward` effect takes `param`, over the
/// test game's other registrations.
pub fn boot(f: &Fixture, param: Type) -> ModCookDone {
    let build = Registries::new(param);
    let list = find_mods(&ModSetup {
        user_data: f.user(),
        ..testgame::game().mods
    })
    .list;
    let inputs = ModCookInputs {
        shipped: vec![f.dir.join("game.mwpk")],
        kinds: Arc::new(build.kinds),
        logic: Arc::new(build.logic),
        assets: Arc::new(build.assets),
        game_build: None,
        cache: f.cache(),
        cook_cache: f.cache(),
        format_version: FORMAT_VERSION,
    };
    let mut pool: WorkerPool<()> = WorkerPool::new();
    let mut mods = BootMods::start(&mut pool, list, inputs);
    pool.wait_for_results(1);
    pool.apply_results(&mut (), || true);
    mods.take().unwrap()
}

// req: ENG-DATA-049
#[test]
fn a_build_with_a_changed_effect_signature_cooks_the_mod_again_and_disables_it() {
    let f = tale("build");
    f.install(
        "gift",
        "[[quest]]\nid = \"gift\"\ntitle = \"Gift\"\n\n[[quest.steps]]\nid = \"given\"\n\
         end = true\neffects = ['reward(sword)']\n",
        0,
    );
    f.activate(&["gift"]);
    let item = || Type::Entry("item".to_owned());
    let (_, first) = boot(&f, item());
    assert!(!first.reused, "{:?}", first.log);
    let (list, again) = boot(&f, item());
    assert!(again.reused, "{:?}", again.log);
    assert_eq!(list.ready(), ["gift"]);
    assert_eq!(ids(&again.content, "quest"), ["errand", "gift"]);
    // The new build's effect takes a number.
    let (list, new_build) = boot(&f, Type::Int);
    assert!(!new_build.reused, "{:?}", new_build.log);
    assert_eq!(list.entries[0].state, ModState::Disabled);
    let error = list.entries[0].errors[0].to_string();
    assert!(
        error.contains("gift") && error.contains("`sword`"),
        "{error}"
    );
    assert_eq!(ids(&new_build.content, "quest"), ["errand"]);
}
