//! UI commands over the session: queued in states that run ticks and applied at the start of
//! the next pre-tick, applied at the end of the UI update in states that don't, carried over
//! a pause in order, applied and cleared before the world unloads, and waited for by saves
//! (ENG-LOOP, Pre-tick queue; Save point; ENG-ARCH-022).

use mudwright_content::RunValue;
use mudwright_core::math::Vec2;
use mudwright_screens::{ScreenCx, ScreenDecl, Screens};
use mudwright_ui::{Decl, Screen};
use mudwright_world::{
    BuildInfo, Declared, Effect, EffectCx, EffectQueue, SaveStore, Slot, UiCommand, WorldVars,
    apply_ui, ui_commands_queued,
};

use super::*;

const LIST: &str = "vars.test.list";

fn content() -> String {
    [
        place("home", 0.0, "", "tex/a", ""),
        place(
            "far",
            2000.0,
            "",
            "tex/b",
            "{ id = \"crate\", position = [2003, 0, 0] }",
        ),
    ]
    .concat()
}

/// Appends the digit `n` to the world-state list: an integer variable, since saves hold no
/// collections, whose decimal digits are the list.
fn append(world: &World, n: i64) {
    let mut vars = world.resource_mut::<WorldVars>();
    let list = vars.0.entry(LIST.to_owned()).or_insert(RunValue::Int(0));
    if let RunValue::Int(digits) = list {
        *digits = *digits * 10 + n;
    }
}

fn list_of(variables: &[(String, RunValue)]) -> Vec<i64> {
    let Some((_, RunValue::Int(mut digits))) = variables.iter().find(|(k, _)| k == LIST).cloned()
    else {
        return Vec::new();
    };
    let mut list = Vec::new();
    while digits > 0 {
        list.insert(0, digits % 10);
        digits /= 10;
    }
    list
}

fn list(h: &Harness) -> Vec<i64> {
    let s = h.session.borrow();
    let vars = s.world.resource::<WorldVars>();
    let variables: Vec<(String, RunValue)> = vars.0.clone().into_iter().collect();
    list_of(&variables)
}

/// Opens an overlay that issues a command appending each number pushed to the returned list,
/// at its next declaration; it is declared from the frame after the next.
fn actions(h: &mut Harness) -> Rc<RefCell<Vec<i64>>> {
    let issue = Rc::new(RefCell::new(Vec::<i64>::new()));
    let pending = issue.clone();
    let mut screens = Screens::new();
    screens.register(
        "actions",
        ScreenDecl::overlay(),
        move |cx: &mut ScreenCx<'_>, _: &mut Screen<'_>| {
            for n in pending.borrow_mut().drain(..) {
                cx.command(UiCommand::new("append", move |world| {
                    append(world, n);
                    Ok(())
                }));
            }
        },
    );
    h.runner.set_screens(screens);
    h.runner.screens.open("actions");
    h.frame_ticking();
    issue
}

/// An effect applied now that defers one appending `n` to the next pre-tick.
fn deferring(n: i64) -> Effect {
    Effect::new("chain", "defer", move |cx: &mut EffectCx<'_, '_>| {
        cx.queue(Effect::new(
            "chain",
            "append",
            move |cx: &mut EffectCx<'_, '_>| {
                append(cx.world, n);
            },
        ));
    })
}

fn queued(h: &Harness) -> (usize, usize) {
    let s = h.session.borrow();
    let deferred = s.world.resource::<EffectQueue>().deferred_len();
    (deferred, ui_commands_queued(&s.world))
}

fn enable_saves(h: &Harness, dir: &Dir) -> BuildInfo {
    let build = BuildInfo {
        game_id: "testgame".to_owned(),
        save_version: 1,
        oldest_supported: 1,
    };
    h.session.borrow_mut().enable_saves(SaveSetup {
        store: SaveStore::new(&dir.0, build.clone(), 3),
        build: build.clone(),
        migrations: Vec::new(),
        variables: vec![Declared {
            name: LIST.to_owned(),
            default: RunValue::Int(0),
        }],
        mods: Vec::new(),
        entry_exists: Box::new(|_| true),
    });
    build
}

/// Ticking frames until the save in progress is written; its path.
fn written(h: &mut Harness) -> PathBuf {
    for _ in 0..500 {
        h.frame_ticking();
        if h.session.borrow().pool.pending() > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
        if let Some(o) = h.session.borrow_mut().take_save_outcomes().pop() {
            return o.result.unwrap();
        }
    }
    panic!("no save was written");
}

fn saved_list(h: &Harness, path: &PathBuf) -> Vec<i64> {
    let checked = h
        .session
        .borrow()
        .check(&std::fs::read(path).unwrap())
        .unwrap();
    list_of(&checked.state().variables)
}

// req: ENG-LOOP-056
#[test]
fn commands_queued_before_a_pause_apply_before_the_first_paused_updates_own() {
    let mut h = Harness::new(&content(), 0.0, &[], &[]);
    h.new_game();
    let issue = actions(&mut h);
    // The last UI update in Play queues a command, and the player pauses.
    issue.borrow_mut().push(1);
    h.frame_ticking();
    assert_eq!((list(&h), queued(&h).1), (vec![], 1), "queued for a tick");
    h.runner
        .request(Request::to(StateId::PAUSED, "pause menu").0);
    // The first paused frame's UI update issues another: both apply at its end, in order.
    issue.borrow_mut().push(2);
    h.frame_ticking();
    assert_eq!(h.state(), StateId::PAUSED);
    assert_eq!(list(&h), [1, 2]);
    // Further paused updates apply theirs at once.
    issue.borrow_mut().push(3);
    h.frame_ticking();
    assert_eq!(list(&h), [1, 2, 3]);
}

#[test]
fn screens_and_commands_in_paused_see_the_world_with_its_streaming_state() {
    let mut h = Harness::new(&content(), 0.0, &[], &[]);
    h.new_game();
    let seen = Rc::new(RefCell::new(Vec::<(&str, bool)>::new()));
    let into = seen.clone();
    let mut screens = Screens::new();
    screens.register(
        "probe",
        ScreenDecl::overlay(),
        move |cx: &mut ScreenCx<'_>, _: &mut Screen<'_>| {
            let player = |w: &World| {
                w.try_resource::<mudwright_world::Streaming>()
                    .and_then(|s| s.player_id())
                    .is_some()
            };
            into.borrow_mut()
                .push(("screen", cx.world().is_some_and(player)));
            let into = into.clone();
            cx.command(UiCommand::new("probe", move |w| {
                into.borrow_mut().push(("command", player(w)));
                Ok(())
            }));
        },
    );
    h.runner.set_screens(screens);
    h.runner.screens.open("probe");
    h.runner
        .request(Request::to(StateId::PAUSED, "pause menu").0);
    for _ in 0..3 {
        h.frame_ticking();
    }
    assert_eq!(h.state(), StateId::PAUSED);
    let seen = seen.borrow();
    assert!(seen.contains(&("command", true)), "{seen:?}");
    assert!(seen.iter().all(|&(_, found)| found), "{seen:?}");
}

// req: ENG-LOOP-036
#[test]
fn unloading_the_world_clears_the_deferred_effects_and_ui_commands() {
    let dir = Dir::new();
    let mut h = Harness::new(&content(), 0.0, &[], &[]);
    enable_saves(&h, &dir);
    h.new_game();
    let issue = actions(&mut h);
    h.session
        .borrow_mut()
        .request_save(Slot::Quick, &h.runner.states)
        .unwrap();
    let path = written(&mut h);
    let checked = h
        .session
        .borrow()
        .check(&std::fs::read(path).unwrap())
        .unwrap();
    // In Play: a command queued in the UI update, then an effect deferred to the next tick.
    issue.borrow_mut().push(2);
    h.frame_ticking();
    apply_ui(&mut h.session.borrow_mut().world, deferring(1));
    assert_eq!(queued(&h), (1, 1));
    // Loading the save from Play applies neither in the loaded world.
    let load = Request::to(StateId::LOADING, "load screen").0;
    let target = crate::states::LoadTarget::Save(Rc::new(checked));
    h.runner.request(load.with_payload(target));
    h.frame_ticking();
    assert_eq!(queued(&h), (0, 0));
    h.until(StateId::PLAY, 500);
    for _ in 0..10 {
        h.frame_ticking();
    }
    assert_eq!(list(&h), Vec::<i64>::new());
    // A new game started from Play doesn't apply a deferred effect of the old world either.
    apply_ui(&mut h.session.borrow_mut().world, deferring(1));
    h.new_game();
    for _ in 0..10 {
        h.frame_ticking();
    }
    assert_eq!(list(&h), Vec::<i64>::new());
}

// req: ENG-LOOP-045
#[test]
fn a_save_requested_with_a_command_at_144_fps_holds_its_change_also_after_a_quit() {
    let dir = Dir::new();
    let mut h = Harness::new(&content(), 0.0, &[], &[]);
    enable_saves(&h, &dir);
    h.runner.states.allow("play", "main_menu");
    h.frame_time = Duration::from_secs_f64(1.0 / 144.0);
    let mut waited = false;
    for (n, quit) in [(1, false), (2, false), (3, true), (4, true), (5, true)] {
        h.new_game();
        // A new game keeps the variables of the last one, so each run starts its list anew.
        let vars = WorldVars::default();
        h.session.borrow_mut().world.insert_resource(vars);
        let issue = actions(&mut h);
        // Shift the frames against the ticks, so the next frame runs no tick in some runs.
        for _ in 0..n {
            h.frame_ticking();
        }
        // A command and a save request in the same UI update.
        issue.borrow_mut().push(n);
        h.frame_ticking();
        h.session
            .borrow_mut()
            .request_save(Slot::Quick, &h.runner.states)
            .unwrap();
        if quit {
            // The next frame quits to the main menu.
            let report = h.frame_ticking();
            waited |= report.ticks == 0;
            h.runner
                .request(Request::to(StateId::MAIN_MENU, "pause menu").0);
        }
        let path = written(&mut h);
        assert_eq!(saved_list(&h, &path), [n], "run {n}");
        if !quit {
            h.runner
                .request(Request::to(StateId::MAIN_MENU, "pause menu").0);
            h.frame();
        }
        assert_eq!(h.state(), StateId::MAIN_MENU);
    }
    assert!(waited, "some quit came before the command's tick");
}

// req: ENG-ARCH-022
#[test]
fn paused_and_hold_frames_change_the_world_only_through_commands_and_loading() {
    let mut h = Harness::new(&content(), 0.0, &[], &[]);
    h.new_game();
    for _ in 0..30 {
        h.frame_ticking();
    }
    assert_eq!(h.stage("home"), Some(AreaStage::Loaded));
    // A pausing menu of three buttons, navigated for 600 frames with no command issued.
    let mut screens = Screens::new();
    screens.register(
        "pause",
        ScreenDecl::modal().pausing(),
        |_: &mut ScreenCx<'_>, s: &mut Screen<'_>| {
            for _ in 0..3 {
                s.button(Decl::new().size(300.0, 60.0));
            }
        },
    );
    h.runner.set_screens(screens);
    h.runner.screens.open("pause");
    h.frame_ticking();
    h.frame_ticking();
    assert_eq!(h.state(), StateId::PAUSED);
    let before = h.session.borrow().snapshot().unwrap();
    for n in 0..600 {
        let down = Vec2::new(0.0, if n % 4 < 2 { -1.0 } else { 1.0 });
        h.navigate = Some(down);
        h.frame_ticking();
    }
    h.navigate = None;
    assert_eq!(h.state(), StateId::PAUSED);
    assert_eq!(h.session.borrow().snapshot().unwrap(), before);
    // Hold: 600 frames of the fade while the far area's read is held, then it streams in.
    h.runner.screens.close("pause");
    h.frame_ticking();
    h.frame_ticking();
    assert_eq!(h.state(), StateId::PLAY);
    *h.gate.lock().unwrap() = Some("far".to_owned());
    h.session.borrow_mut().teleport(Vec3::new(2000.0, 0.0, 0.0));
    h.frame_ticking();
    assert_eq!(h.state(), StateId::HOLD);
    let before = h.session.borrow().snapshot().unwrap();
    for _ in 0..600 {
        h.frame_ticking();
    }
    assert_eq!(h.state(), StateId::HOLD);
    *h.gate.lock().unwrap() = None;
    let mut last = None;
    for _ in 0..500 {
        if h.state() != StateId::HOLD {
            break;
        }
        last = h.session.borrow().snapshot();
        h.frame_ticking();
        // Waits for a streaming job, as `until` does, so a slow runner's reads finish within
        // the frames.
        let pending = h.session.borrow().pool.pending();
        if pending > 0 {
            h.session.borrow_mut().pool.wait_for_results(1);
        }
    }
    assert_eq!(h.state(), StateId::PLAY);
    let mut after = last.unwrap();
    // Only the far area's section is new.
    let new: Vec<_> = after
        .sections
        .keys()
        .filter(|k| !before.sections.contains_key(k))
        .cloned()
        .collect();
    assert!(
        new.iter()
            .all(|k| matches!(k, mudwright_world::SectionKey::Area(_))),
        "{new:?}"
    );
    for k in &new {
        after.sections.remove(k);
    }
    assert_eq!(after, before);
}
