//! The stack on its own, through the toolkit's frame.

use std::cell::RefCell;
use std::rc::Rc;

use mudwright_platform::{ActionRegistry, MouseButton};
use mudwright_ui::{Decl, Key, Viewport, WidgetId};

use super::*;
use crate::Settings;

const DOWN: Vec2 = Vec2::NEG_Y;
const LEFT: Vec2 = Vec2::NEG_X;

/// Step 4 of one frame in `state`, without capture.
fn frame(screens: &mut Screens, ui: &mut Ui, state: StateClass) -> Changes {
    frame_captured(screens, ui, state, false)
}

fn frame_captured(
    screens: &mut Screens,
    ui: &mut Ui,
    state: StateClass,
    captured: bool,
) -> Changes {
    ui.begin_frame(Viewport::new(1920, 1080));
    screens.declare(ui, &Settings::<()>::new());
    ui.end_frame();
    screens.end_update(state, captured)
}

fn click(input: &mut ScreenInput<'_>, position: Vec2) {
    for down in [true, false] {
        input.pointer(&PointerEvent::Button {
            button: MouseButton::Left,
            down,
            position,
        });
    }
}

type Log = Rc<RefCell<Vec<String>>>;

/// An inventory of five 400 × 60 rows down the left edge, each logging its activation.
fn inventory(log: &Log) -> impl ScreenCode + 'static {
    let log = log.clone();
    move |_: &mut ScreenCx<'_>, s: &mut Screen<'_>| {
        s.panel(Decl::new().at(100.0, 100.0).gap(20.0), |s| {
            for item in 0..5 {
                let row = s.button(Decl::new().key(Key::Data(item)).size(400.0, 60.0));
                if row.activated {
                    log.borrow_mut().push(format!("row {item}"));
                }
            }
        });
    }
}

/// A confirmation dialog in the middle: yes and no, no focused when it opens.
fn dialog(log: &Log) -> impl ScreenCode + 'static {
    let log = log.clone();
    move |_: &mut ScreenCx<'_>, s: &mut Screen<'_>| {
        s.panel(Decl::new().at(760.0, 480.0).row().gap(100.0), |s| {
            for (name, default) in [("yes", false), ("no", true)] {
                let mut d = Decl::new().key(Key::Name(name)).size(150.0, 60.0);
                if default {
                    d = d.default_focus();
                }
                if s.button(d).activated {
                    log.borrow_mut().push(name.to_owned());
                }
            }
        });
    }
}

fn row_id(item: u64) -> WidgetId {
    WidgetId::root("inventory")
        .child(Key::Index(0))
        .child(Key::Data(item))
}

fn dialog_id(name: &'static str) -> WidgetId {
    WidgetId::root("dialog")
        .child(Key::Index(0))
        .child(Key::Name(name))
}

// req: ENG-UI-011
#[test]
fn only_the_topmost_modal_screen_takes_pointer_and_navigation_input() {
    let log = Log::default();
    let mut screens = Screens::new();
    screens.register("inventory", ScreenDecl::modal(), inventory(&log));
    screens.register("dialog", ScreenDecl::modal(), dialog(&log));
    let mut ui = Ui::new();
    screens.open("inventory");
    frame(&mut screens, &mut ui, StateClass::Play);
    frame(&mut screens, &mut ui, StateClass::Play);
    screens.input(&mut ui).navigate(DOWN);
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(ui.focused("inventory"), Some(row_id(1)));

    screens.open("dialog");
    frame(&mut screens, &mut ui, StateClass::Play);
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(screens.focus_holder(), Some("dialog"));
    assert_eq!(ui.focused("dialog"), Some(dialog_id("no")));

    // A click on the fourth row, outside the dialog, and a navigate input.
    let row = ui.rect_px("inventory", row_id(3)).unwrap();
    let dialog = ui.rect_px("dialog", WidgetId::root("dialog").child(Key::Index(0)));
    assert!(!dialog.unwrap().contains(row.center()));
    let mut input = screens.input(&mut ui);
    click(&mut input, row.center());
    input.navigate(LEFT);
    input.navigate(DOWN);
    frame(&mut screens, &mut ui, StateClass::Play);
    frame(&mut screens, &mut ui, StateClass::Play);

    assert_eq!(ui.focused("inventory"), Some(row_id(1)));
    assert!(log.borrow().is_empty(), "activated: {:?}", log.borrow());
    // The navigate input went to the dialog.
    assert_eq!(ui.focused("dialog"), Some(dialog_id("yes")));
}

// req: ENG-UI-011
#[test]
fn without_a_modal_screen_no_screen_takes_pointer_or_navigation_input() {
    let log = Log::default();
    let mut screens = Screens::new();
    screens.register("inventory", ScreenDecl::overlay(), inventory(&log));
    screens.set_state(&["inventory".to_owned()], false, false);
    let mut ui = Ui::new();
    frame(&mut screens, &mut ui, StateClass::Play);
    let focused = ui.focused("inventory");
    let row = ui.rect_px("inventory", row_id(2)).unwrap();
    let mut input = screens.input(&mut ui);
    assert_eq!(input.holder(), None);
    click(&mut input, row.center());
    input.navigate(DOWN);
    input.confirm();
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(ui.focused("inventory"), focused);
    assert!(log.borrow().is_empty());
}

fn sets(n: usize) -> Vec<ActionSetId> {
    let mut r = ActionRegistry::new();
    (0..n).map(|i| r.add_set(&format!("set{i}"))).collect()
}

fn nothing() -> impl ScreenCode + 'static {
    |_: &mut ScreenCx<'_>, _: &mut Screen<'_>| {}
}

// req: ENG-UI-012
#[test]
fn a_modal_screen_that_does_not_pass_input_disables_the_sets_below_it() {
    let s = sets(4);
    let mut screens = Screens::new();
    let hud = ScreenDecl::overlay().sets(vec![s[0]]);
    screens.register("hud", hud, nothing());
    let inventory = ScreenDecl::modal().sets(vec![s[1]]);
    screens.register("inventory", inventory, nothing());
    let map = ScreenDecl::modal().sets(vec![s[2]]).passing_input();
    screens.register("map", map, nothing());
    screens.register("notes", ScreenDecl::overlay().sets(vec![s[3]]), nothing());
    screens.set_state(&["hud".to_owned()], false, false);
    let mut ui = Ui::new();
    assert_eq!(
        screens.sets(),
        ScreenSets {
            screens: vec![vec![s[0]]],
            state: true
        }
    );

    screens.open("inventory");
    screens.open("map");
    screens.open("notes");
    // Requests wait for the end of step 4.
    assert_eq!(screens.sets().screens.len(), 1);
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(
        screens.sets(),
        ScreenSets {
            screens: vec![vec![s[3]], vec![s[2]], vec![s[1]]],
            state: false
        }
    );

    screens.close("inventory");
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(
        screens.sets(),
        ScreenSets {
            screens: vec![vec![s[3]], vec![s[2]], vec![s[0]]],
            state: true
        }
    );
}

// req: ENG-UI-013
#[test]
fn the_first_pausing_screen_in_play_pauses_and_the_last_one_resumes() {
    let mut screens = Screens::new();
    for name in ["inventory", "journal"] {
        screens.register(name, ScreenDecl::modal().pausing(), nothing());
    }
    screens.register("dialogue", ScreenDecl::modal(), nothing());
    let mut ui = Ui::new();
    let pause = |pause| Changes {
        pause,
        capture: None,
    };

    screens.open("inventory");
    let changes = frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(changes, pause(Some(Pause::Pause)));
    screens.open("journal");
    screens.open("dialogue");
    assert_eq!(
        frame(&mut screens, &mut ui, StateClass::Paused),
        pause(None)
    );
    screens.close("journal");
    screens.close("dialogue");
    assert_eq!(
        frame(&mut screens, &mut ui, StateClass::Paused),
        pause(None)
    );
    screens.close("inventory");
    let changes = frame(&mut screens, &mut ui, StateClass::Paused);
    assert_eq!(changes, pause(Some(Pause::Resume)));

    // Opened and closed in one frame: nothing to request.
    screens.open("inventory");
    screens.close("inventory");
    assert_eq!(frame(&mut screens, &mut ui, StateClass::Play), pause(None));

    // A pause the screens didn't request isn't theirs to end.
    screens.open("inventory");
    assert_eq!(
        frame(&mut screens, &mut ui, StateClass::Paused),
        pause(None)
    );
    screens.close("inventory");
    assert_eq!(
        frame(&mut screens, &mut ui, StateClass::Paused),
        pause(None)
    );
}

// req: ENG-UI-046
#[test]
fn the_first_modal_screen_releases_capture_and_the_last_one_restores_it() {
    let mut screens = Screens::new();
    screens.register("hud", ScreenDecl::overlay(), nothing());
    screens.register("inventory", ScreenDecl::modal(), nothing());
    screens.register("dialog", ScreenDecl::modal(), nothing());
    let mut ui = Ui::new();
    let capture = |capture| Changes {
        pause: None,
        capture,
    };
    let mut step4 = |screens: &mut Screens, captured| {
        frame_captured(screens, &mut ui, StateClass::Play, captured)
    };

    screens.open("hud");
    assert_eq!(step4(&mut screens, true), capture(None));
    screens.open("inventory");
    assert_eq!(step4(&mut screens, true), capture(Some(false)));
    screens.open("dialog");
    assert_eq!(step4(&mut screens, false), capture(None));
    screens.close("dialog");
    assert_eq!(step4(&mut screens, false), capture(None));
    screens.close("inventory");
    assert_eq!(step4(&mut screens, false), capture(Some(true)));

    // Capture that was off stays off.
    screens.open("inventory");
    assert_eq!(step4(&mut screens, false), capture(None));
    screens.close("inventory");
    assert_eq!(step4(&mut screens, false), capture(None));

    // A transition that closes the last modal screen restores capture too.
    screens.open("inventory");
    assert_eq!(step4(&mut screens, true), capture(Some(false)));
    let changes = screens.set_state(&[], false, false);
    assert_eq!(changes, capture(Some(true)));
}

// req: ENG-UI-044
#[test]
fn opened_screens_stay_through_kept_transitions_and_close_on_others() {
    let mut screens = Screens::new();
    for name in ["hud", "pause_menu", "dialogue", "main_menu"] {
        screens.register(name, ScreenDecl::modal(), nothing());
    }
    let mut ui = Ui::new();
    screens.set_state(&["hud".to_owned()], false, false);
    screens.open("dialogue");
    frame(&mut screens, &mut ui, StateClass::Play);
    let names = |s: &Screens| s.names().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(names(&screens), ["hud", "dialogue"]);

    // Play to Hold to Paused and back keep it, above the state's screens.
    screens.set_state(&[], true, false);
    assert_eq!(names(&screens), ["dialogue"]);
    screens.set_state(&["pause_menu".to_owned()], true, false);
    assert_eq!(names(&screens), ["pause_menu", "dialogue"]);
    screens.set_state(&["hud".to_owned()], true, false);
    assert_eq!(names(&screens), ["hud", "dialogue"]);

    // A state's screen closes only with the state.
    screens.close("hud");
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(names(&screens), ["hud", "dialogue"]);

    // Quitting to the main menu closes it.
    screens.set_state(&["main_menu".to_owned()], false, false);
    assert_eq!(names(&screens), ["main_menu"]);
}

// req: ENG-UI-003
#[test]
fn a_screen_registered_under_a_taken_name_replaces_the_earlier_one() {
    let declared = Log::default();
    let mut screens = Screens::new();
    for (i, name) in ["default", "game"].into_iter().enumerate() {
        let declared = declared.clone();
        let decl = if i == 0 {
            ScreenDecl::modal()
        } else {
            ScreenDecl::modal().pausing()
        };
        screens.register(
            "inventory",
            decl,
            move |_: &mut ScreenCx<'_>, _: &mut Screen<'_>| {
                declared.borrow_mut().push(name.to_owned());
            },
        );
    }
    let mut ui = Ui::new();
    screens.open("inventory");
    let changes = frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(changes.pause, Some(Pause::Pause));
    frame(&mut screens, &mut ui, StateClass::Paused);
    frame(&mut screens, &mut ui, StateClass::Paused);
    assert_eq!(*declared.borrow(), ["game", "game"]);
}

#[test]
fn screens_open_from_screen_code_and_unknown_or_open_ones_are_ignored() {
    let mut screens = Screens::new();
    screens.register(
        "menu",
        ScreenDecl::modal(),
        |cx: &mut ScreenCx<'_>, _: &mut Screen<'_>| {
            cx.open("settings");
            cx.open("missing");
        },
    );
    screens.register("settings", ScreenDecl::modal(), nothing());
    let mut ui = Ui::new();
    screens.open("menu");
    screens.open("menu");
    frame(&mut screens, &mut ui, StateClass::Other);
    assert_eq!(screens.names().collect::<Vec<_>>(), ["menu"]);
    frame(&mut screens, &mut ui, StateClass::Other);
    frame(&mut screens, &mut ui, StateClass::Other);
    assert_eq!(screens.names().collect::<Vec<_>>(), ["menu", "settings"]);
    assert!(screens.is_open("settings"));
    assert_eq!(screens.focus_holder(), Some("settings"));
}

#[test]
fn back_closes_the_topmost_modal_screen_unless_it_handles_back_or_belongs_to_the_state() {
    let backs: Log = Rc::default();
    let mut screens = Screens::new();
    screens.register("main", ScreenDecl::modal(), nothing());
    screens.register("hud", ScreenDecl::overlay(), nothing());
    screens.register("settings", ScreenDecl::modal(), nothing());
    let seen = backs.clone();
    screens.register(
        "listening",
        ScreenDecl::modal(),
        move |cx: &mut ScreenCx<'_>, _: &mut Screen<'_>| {
            cx.handle_back();
            if cx.back() {
                seen.borrow_mut().push("back".to_owned());
            }
        },
    );
    let mut ui = Ui::new();
    screens.set_state(&["main".to_owned()], false, false);
    screens.input(&mut ui).back();
    frame(&mut screens, &mut ui, StateClass::Other);
    assert!(screens.is_open("main"), "a state's screen stays open");

    screens.open("settings");
    screens.open("hud");
    frame(&mut screens, &mut ui, StateClass::Other);
    screens.input(&mut ui).back();
    frame(&mut screens, &mut ui, StateClass::Other);
    assert_eq!(screens.names().collect::<Vec<_>>(), ["main", "hud"]);

    // The screen declared that it handles back, so back reaches its next declaration.
    screens.open("listening");
    frame(&mut screens, &mut ui, StateClass::Other);
    frame(&mut screens, &mut ui, StateClass::Other);
    screens.input(&mut ui).back();
    frame(&mut screens, &mut ui, StateClass::Other);
    assert!(screens.is_open("listening"));
    assert_eq!(*backs.borrow(), ["back"]);
    frame(&mut screens, &mut ui, StateClass::Other);
    assert_eq!(backs.borrow().len(), 1, "read once");
}

// req: ENG-ENT-022, ENG-ENT-058
#[test]
fn a_screen_issues_commands_and_receives_the_reason_of_its_refused_one() {
    use mudwright_world::{UiCommands, apply_ui_commands, queue_ui_commands};
    let mut world = World::new();
    world.insert_resource(UiCommands::default());
    world.end_startup();
    let seen: Log = Rc::default();
    let mut screens = Screens::new();
    for name in ["bag", "other"] {
        let seen = seen.clone();
        let mut issued = false;
        let code = move |cx: &mut ScreenCx<'_>, _: &mut Screen<'_>| {
            if let Some(reason) = cx.refusal() {
                seen.borrow_mut().push(format!("{name}: {reason}"));
            }
            if !std::mem::replace(&mut issued, true) {
                let refuse = name == "bag";
                cx.command(UiCommand::new("take", move |_| {
                    if refuse {
                        Err("too heavy".to_owned())
                    } else {
                        Ok(())
                    }
                }));
            }
        };
        screens.register(name, ScreenDecl::overlay(), code);
        screens.open(name);
    }
    let mut ui = Ui::new();
    let settings = Settings::<()>::new();
    let mut step4 = |screens: &mut Screens, world: &World| {
        ui.begin_frame(Viewport::new(1920, 1080));
        screens.declare(&mut ui, Views::new(&settings).with_world(world));
        ui.end_frame();
        screens.end_update(StateClass::Other, false);
        screens.take_commands()
    };
    step4(&mut screens, &world);
    let commands = step4(&mut screens, &world);
    let from: Vec<&str> = commands.iter().map(UiCommand::screen).collect();
    assert_eq!(from, ["bag", "other"], "stamped with the issuing screen");
    queue_ui_commands(&mut world, commands);
    apply_ui_commands(&mut world);
    assert!(step4(&mut screens, &world).is_empty());
    step4(&mut screens, &world);
    assert_eq!(
        *seen.borrow(),
        ["bag: too heavy"],
        "once, to its screen only"
    );
}

fn key_event(scancode: Scancode, down: bool, repeat: bool) -> PlatformEvent {
    PlatformEvent::Device(DeviceEvent::Key {
        scancode,
        keycode: mudwright_platform::Keycode(0),
        down,
        repeat,
    })
}

// req: ENG-PLAT-015, ENG-PLAT-060
#[test]
fn text_and_editing_keys_reach_the_holders_field_with_their_repeats() {
    let text = Rc::new(RefCell::new("name".to_owned()));
    let mut screens = Screens::new();
    let field = text.clone();
    screens.register(
        "notes",
        ScreenDecl::modal(),
        move |_: &mut ScreenCx<'_>, s: &mut Screen<'_>| {
            s.text_field(Decl::new().size(400.0, 40.0), &mut field.borrow_mut());
        },
    );
    let mut ui = Ui::new();
    let mut clip = mudwright_ui::MemoryClipboard(Some("Ψ".to_owned()));
    assert!(!screens.text_field_focused(&ui));
    screens.open("notes");
    frame(&mut screens, &mut ui, StateClass::Play);
    frame(&mut screens, &mut ui, StateClass::Play);
    assert!(screens.text_field_focused(&ui));
    {
        let mut input = screens.input(&mut ui);
        // Backspace held: its press and 2 OS repeats delete 3 characters.
        input.field(&key_event(Scancode::BACKSPACE, true, false), &mut clip);
        input.field(&key_event(Scancode::BACKSPACE, true, true), &mut clip);
        input.field(&key_event(Scancode::BACKSPACE, true, true), &mut clip);
        input.field(&key_event(Scancode::BACKSPACE, false, false), &mut clip);
        input.field(&PlatformEvent::Text("E".to_owned()), &mut clip);
        // Ctrl+V pastes; V alone, with Ctrl released, would arrive as text.
        input.field(&key_event(Scancode::LEFT_CTRL, true, false), &mut clip);
        input.field(&key_event(Scancode::V, true, false), &mut clip);
        input.field(&key_event(Scancode::LEFT_CTRL, false, false), &mut clip);
        input.field(&key_event(Scancode::V, true, false), &mut clip);
    }
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(*text.borrow(), "nEΨ");
    // A focus loss forgets a held Ctrl, so V after it pastes nothing.
    {
        let mut input = screens.input(&mut ui);
        input.field(&key_event(Scancode::LEFT_CTRL, true, false), &mut clip);
        input.field(&PlatformEvent::FocusLost, &mut clip);
        input.field(&key_event(Scancode::V, true, false), &mut clip);
    }
    frame(&mut screens, &mut ui, StateClass::Play);
    assert_eq!(*text.borrow(), "nEΨ");
    screens.close("notes");
    frame(&mut screens, &mut ui, StateClass::Play);
    frame(&mut screens, &mut ui, StateClass::Play);
    assert!(!screens.text_field_focused(&ui));
}
