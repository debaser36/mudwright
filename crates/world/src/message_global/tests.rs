use std::rc::Rc;

use mudwright_content::{
    DefaultMessages, GAME_ROOT, LanguageRules, Localizer, MessageFormatter, NoValues, RunValue,
};

use super::*;
use crate::WorldVars;

const FEMININE: &str = "vars.player.feminine";

/// A world whose `player_gender` global reads a variable, and whose `coins` global is a
/// number.
fn world() -> (World, LogicRegistry) {
    let mut world = World::new();
    let mut logic = LogicRegistry::new();
    let mut fns = LogicFns::default();
    register_message_global(&mut logic, &mut fns, "player_gender", |w| {
        let feminine = w.try_resource::<WorldVars>()?.0.get(FEMININE)? == &RunValue::Bool(true);
        let name = if feminine { "feminine" } else { "masculine" };
        Some(GlobalValue::Name(name.to_owned()))
    });
    register_message_global(&mut logic, &mut fns, "coins", |_| {
        Some(GlobalValue::Number(Number::Int(3)))
    });
    world.insert_resource(WorldVars::default());
    world.insert_resource(SharedLogic(Rc::new(fns)));
    (world, logic)
}

fn set_feminine(world: &World, feminine: bool) {
    world
        .resource_mut::<WorldVars>()
        .0
        .insert(FEMININE.to_owned(), RunValue::Bool(feminine));
}

// req: ENG-LOC-007
#[test]
fn a_message_reads_the_globals_current_values_from_the_world() {
    let (world, logic) = world();
    assert_eq!(logic.message_globals(), ["player_gender", "coins"]);
    let mut defaults = DefaultMessages::new();
    let line = "{player_gender, select, feminine {Welcome, sister.} other {Welcome, brother.}} \
        {coins, plural, one {# coin} other {# coins}}";
    defaults.insert(GAME_ROOT, "greet", line).unwrap();
    defaults.show_from("greet", vec![GAME_ROOT.to_owned()]);
    let rules = LanguageRules::new("en");
    let mut localizer = Localizer::new(defaults, MessageFormatter::new(rules), false);

    set_feminine(&world, true);
    let then = message_globals(&world);
    assert_eq!(
        localizer.format_text("greet", &NoValues, &then),
        "Welcome, sister. 3 coins"
    );
    // The values are read when asked for; those read before stay as they were.
    set_feminine(&world, false);
    let now = message_globals(&world);
    assert_eq!(
        localizer.format_text("greet", &NoValues, &now),
        "Welcome, brother. 3 coins"
    );
    assert_eq!(
        localizer.format_text("greet", &NoValues, &then),
        "Welcome, sister. 3 coins"
    );
}

#[test]
fn a_world_without_logic_has_no_values() {
    let world = World::new();
    assert_eq!(message_globals(&world), GlobalValues::default());
    assert_eq!(message_globals(&world).get("player_gender"), None);
}
