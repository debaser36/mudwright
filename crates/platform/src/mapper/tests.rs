//! Tests of the mapping from device input to action values, driven through the test double
//! level: device events injected straight into the mapper (ENG-PLAT, Testing).

use super::*;
use crate::binding::Slot;
use crate::device::DeviceType;

const PAD1: DeviceId = DeviceId(1);
const PAD2: DeviceId = DeviceId(2);

struct Fixture {
    mapper: InputMapper,
    on_foot: ActionSetId,
    dialogue: ActionSetId,
    menu: ActionSetId,
    jump: ActionId,
    interact: ActionId,
    attack: ActionId,
    movement: ActionId,
    look: ActionId,
    mouse_look: ActionId,
    scroll: ActionId,
    throttle: ActionId,
    reply: ActionId,
    fire: ActionId,
}

fn key(scancode: Scancode, down: bool) -> DeviceEvent {
    DeviceEvent::Key {
        scancode,
        keycode: Keycode(0),
        down,
        repeat: false,
    }
}

fn axis(pad: DeviceId, axis: GamepadAxis, value: f32) -> DeviceEvent {
    DeviceEvent::GamepadAxis { pad, axis, value }
}

fn wasd() -> Source {
    Source::KeyVector {
        up: KeyMatch::Position(Scancode::W),
        down: KeyMatch::Position(Scancode::S),
        left: KeyMatch::Position(Scancode::A),
        right: KeyMatch::Position(Scancode::D),
    }
}

fn fixture() -> Fixture {
    let mut r = ActionRegistry::new();
    let on_foot = r.add_set("on_foot");
    let dialogue = r.add_set("dialogue");
    let menu = r.add_set("menu");
    let jump = r.add_action(on_foot, "jump", ValueType::Button, false);
    let interact = r.add_action(on_foot, "interact", ValueType::Button, false);
    let attack = r.add_action(on_foot, "attack", ValueType::Button, false);
    let movement = r.add_action(on_foot, "move", ValueType::Axis2, false);
    let look = r.add_action(on_foot, "look", ValueType::Axis2, false);
    let mouse_look = r.add_action(on_foot, "mouse_look", ValueType::Delta2, false);
    let scroll = r.add_action(on_foot, "scroll", ValueType::Button, false);
    let throttle = r.add_action(
        on_foot,
        "throttle",
        ValueType::Axis1(AxisRange::Positive),
        false,
    );
    let reply = r.add_action(dialogue, "reply_1", ValueType::Button, false);
    let fire = r.add_action(menu, "fire", ValueType::Button, false);

    let mut b = Bindings::new(&r);
    b.set(jump, Slot::Primary, Some(Binding::key(Scancode::SPACE)));
    b.set(jump, Slot::Secondary, Some(Binding::key(Scancode::J)));
    b.set(
        jump,
        Slot::Primary,
        Some(Binding::input(Input::GamepadButton(GamepadButton::South))),
    );
    b.set(
        jump,
        Slot::Secondary,
        Some(Binding::input(Input::GamepadButton(GamepadButton::West))),
    );
    b.set(interact, Slot::Primary, Some(Binding::key(Scancode::E)));
    b.set(
        attack,
        Slot::Primary,
        Some(Binding::input(Input::GamepadAxis(
            GamepadAxis::RightTrigger,
        ))),
    );
    b.set(movement, Slot::Primary, Some(Binding::new(wasd())));
    b.set(
        movement,
        Slot::Secondary,
        Some(Binding::new(Source::KeyVector {
            up: KeyMatch::Position(Scancode::UP),
            down: KeyMatch::Position(Scancode::DOWN),
            left: KeyMatch::Position(Scancode::LEFT),
            right: KeyMatch::Position(Scancode::RIGHT),
        })),
    );
    b.set(
        movement,
        Slot::Primary,
        Some(Binding::input(Input::GamepadStick(Stick::Left))),
    );
    b.set(
        look,
        Slot::Primary,
        Some(Binding::input(Input::GamepadStick(Stick::Right))),
    );
    b.set(
        mouse_look,
        Slot::Primary,
        Some(Binding::input(Input::MouseMotion)),
    );
    b.set(
        scroll,
        Slot::Primary,
        Some(Binding::input(Input::WheelDown)),
    );
    b.set(
        throttle,
        Slot::Primary,
        Some(Binding::input(Input::GamepadAxis(GamepadAxis::LeftTrigger))),
    );
    b.set(reply, Slot::Primary, Some(Binding::key(Scancode::E)));
    b.set(fire, Slot::Primary, Some(Binding::key(Scancode::F)));

    let mut mapper = InputMapper::new(r);
    mapper.set_bindings(b).unwrap();
    mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![on_foot],
    });
    mapper.handle(&DeviceEvent::GamepadConnected { pad: PAD1 });
    Fixture {
        mapper,
        on_foot,
        dialogue,
        menu,
        jump,
        interact,
        attack,
        movement,
        look,
        mouse_look,
        scroll,
        throttle,
        reply,
        fire,
    }
}

/// Runs frames of `frame_ns` at 60 ticks per second, with a plain accumulator, calling
/// `events` before each frame's ticks and collecting every tick's snapshot.
fn run_frames(
    mapper: &mut InputMapper,
    frame_ns: u64,
    frames: usize,
    mut events: impl FnMut(usize, usize, &mut InputMapper),
) -> Vec<InputSnapshot> {
    const TICK_NS: u64 = 16_666_667;
    let mut acc = 0;
    let mut ticks = Vec::new();
    for frame in 0..frames {
        events(frame, ticks.len(), mapper);
        mapper.route();
        acc += frame_ns;
        while acc >= TICK_NS {
            acc -= TICK_NS;
            ticks.push(mapper.tick());
        }
    }
    ticks
}

fn frame(mapper: &mut InputMapper, events: &[DeviceEvent]) -> InputSnapshot {
    for e in events {
        mapper.handle(e);
    }
    mapper.route();
    mapper.tick()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 0.01
}

// req: ENG-PLAT-023
#[test]
fn a_key_held_for_30_ticks_counts_1_to_30_at_30_and_144_fps() {
    for frame_ns in [33_333_334, 6_944_444] {
        let mut f = fixture();
        let jump = f.jump;
        let ticks = run_frames(&mut f.mapper, frame_ns, 200, |frame, ticks, m| {
            if frame == 0 {
                m.handle(&key(Scancode::SPACE, true));
            }
            if ticks == 30 && frame > 0 {
                m.handle(&key(Scancode::SPACE, false));
            }
        });
        let held: Vec<u32> = ticks.iter().take(30).map(|t| t.button(jump).held).collect();
        assert_eq!(
            held,
            (1..=30).collect::<Vec<_>>(),
            "at {frame_ns} ns per frame"
        );
        assert_eq!(ticks[0].button(jump).presses, 1);
        let after = ticks[30].button(jump);
        assert!(
            !after.down && after.held == 0 && after.releases == 1,
            "{after:?}"
        );
        let presses: u32 = ticks.iter().map(|t| t.button(jump).presses).sum();
        assert_eq!(presses, 1);
    }
}

// req: ENG-PLAT-023
#[test]
fn a_press_and_release_in_one_frame_gives_the_next_tick_both_edges() {
    let mut f = fixture();
    let jump = f.jump;
    let ticks = run_frames(&mut f.mapper, 33_333_334, 2, |frame, _, m| {
        if frame == 1 {
            m.handle(&key(Scancode::SPACE, true));
            m.handle(&key(Scancode::SPACE, false));
        }
    });
    let first = ticks[2].button(jump);
    assert_eq!(
        first,
        ButtonState {
            down: true,
            presses: 1,
            releases: 1,
            held: 1
        }
    );
    assert_eq!(ticks[3].button(jump), ButtonState::default());
}

// req: ENG-PLAT-043
#[test]
fn five_wheel_steps_in_one_frame_give_five_presses_and_releases() {
    let mut f = fixture();
    let events: Vec<DeviceEvent> = (0..5)
        .map(|_| DeviceEvent::Wheel {
            delta: Vec2::new(0.0, -1.0),
        })
        .collect();
    let t = frame(&mut f.mapper, &events);
    let s = t.button(f.scroll);
    assert_eq!((s.presses, s.releases, s.held), (5, 5, 1));
    // Fractional steps add up: four quarter steps are one step.
    let quarter = DeviceEvent::Wheel {
        delta: Vec2::new(0.0, -0.25),
    };
    let t = frame(
        &mut f.mapper,
        &[quarter.clone(), quarter.clone(), quarter.clone()],
    );
    assert_eq!(t.button(f.scroll).presses, 0);
    let t = frame(&mut f.mapper, &[quarter]);
    assert_eq!(t.button(f.scroll).presses, 1);
}

// req: ENG-PLAT-044
#[test]
fn a_trigger_tap_shorter_than_a_frame_gives_a_press_and_a_release() {
    let mut f = fixture();
    let attack = f.attack;
    let ticks = run_frames(&mut f.mapper, 33_333_334, 1, |_, _, m| {
        m.handle(&axis(PAD1, GamepadAxis::RightTrigger, 1.0));
        m.handle(&axis(PAD1, GamepadAxis::RightTrigger, 0.0));
    });
    let b = ticks[0].button(attack);
    assert_eq!((b.presses, b.releases, b.held), (1, 1, 1));
}

// req: ENG-PLAT-044
#[test]
fn a_stick_between_the_thresholds_gives_no_edges() {
    let mut r = ActionRegistry::new();
    let set = r.add_set("menu");
    let down = r.add_action(set, "down", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    let stick = Binding::input(Input::GamepadStickDirection(Stick::Left, Direction::Down))
        .with_dead_zone(0.0);
    b.set(down, Slot::Primary, Some(stick));
    let mut m = InputMapper::new(r);
    m.set_bindings(b).unwrap();
    m.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    m.handle(&DeviceEvent::GamepadConnected { pad: PAD1 });
    let t = frame(&mut m, &[axis(PAD1, GamepadAxis::LeftY, -0.6)]);
    assert_eq!(t.button(down).presses, 1);
    // 2 s at 60 fps of jitter between 0.42 and 0.55.
    let mut edges = 0;
    for i in 0..120 {
        let v = if i % 2 == 0 { 0.42 } else { 0.55 };
        let t = frame(&mut m, &[axis(PAD1, GamepadAxis::LeftY, -v)]);
        let s = t.button(down);
        edges += s.presses + s.releases;
        assert!(s.down);
    }
    assert_eq!(edges, 0);
    let t = frame(&mut m, &[axis(PAD1, GamepadAxis::LeftY, -0.39)]);
    assert_eq!(t.button(down).releases, 1);
}

// req: ENG-PLAT-024
#[test]
fn stick_input_gets_the_dead_zone_curve_sensitivity_and_invert() {
    let mut f = fixture();
    let read = |f: &mut Fixture, x: f32, y: f32| {
        let t = frame(
            &mut f.mapper,
            &[
                axis(PAD1, GamepadAxis::LeftX, x),
                axis(PAD1, GamepadAxis::LeftY, y),
            ],
        );
        t.axis2(f.movement)
    };
    assert_eq!(read(&mut f, 0.10, 0.0), Vec2::ZERO);
    assert!(close(read(&mut f, 0.575, 0.0).length(), 0.50));
    let diag = read(&mut f, 0.6, 0.6);
    assert!(close(diag.x, diag.y));
    assert!(close(read(&mut f, 0.6, 0.0).x, 0.53));
    f.mapper.set_tuning(
        f.movement,
        Tuning {
            sensitivity: 2.0,
            ..Tuning::default()
        },
    );
    let v = read(&mut f, 0.6, 0.6);
    assert!(close(v.length(), 1.0) && close(v.x, v.y));

    let look = |f: &mut Fixture, y: f32| {
        frame(&mut f.mapper, &[axis(PAD1, GamepadAxis::RightY, y)]).axis2(f.look)
    };
    f.mapper.set_tuning(
        f.look,
        Tuning {
            sensitivity: 2.0,
            invert_y: true,
            ..Tuning::default()
        },
    );
    assert!(close(look(&mut f, 0.25).y, -0.235));
    assert!(close(look(&mut f, 0.75).y, -1.0));
}

// req: ENG-PLAT-024
#[test]
fn two_sticks_at_equal_magnitude_give_the_first_connected_direction() {
    let mut f = fixture();
    let t = frame(
        &mut f.mapper,
        &[
            DeviceEvent::GamepadConnected { pad: PAD2 },
            axis(PAD2, GamepadAxis::LeftX, -0.8),
            axis(PAD1, GamepadAxis::LeftY, 0.8),
        ],
    );
    let v = t.axis2(f.movement);
    assert!(v.y > 0.0 && v.x == 0.0, "{v:?}");
}

// req: ENG-PLAT-036
#[test]
fn several_inputs_combine_by_type() {
    let mut f = fixture();
    // W plus a stick forward at 0.5 reads 1.0 forward.
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::W, true), axis(PAD1, GamepadAxis::LeftY, 0.5)],
    );
    assert!(close(t.axis2(f.movement).y, 1.0));
    // W plus D reads (0.71, 0.71).
    let t = frame(
        &mut f.mapper,
        &[axis(PAD1, GamepadAxis::LeftY, 0.0), key(Scancode::D, true)],
    );
    let v = t.axis2(f.movement);
    assert!(close(v.x, 0.71) && close(v.y, 0.71), "{v:?}");
    // A plus D reads 0.
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::W, false), key(Scancode::A, true)],
    );
    assert_eq!(t.axis2(f.movement), Vec2::ZERO);
    // Releasing one of two pressed bindings of a button gives no release edge.
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::SPACE, true), key(Scancode::J, true)],
    );
    assert_eq!(t.button(f.jump).presses, 1);
    let t = frame(&mut f.mapper, &[key(Scancode::SPACE, false)]);
    let j = t.button(f.jump);
    assert!(j.down && j.releases == 0);
    // Two mice moving 10 and 5 counts along x in one tick read 15.
    f.mapper.set_captured(true);
    let t = frame(
        &mut f.mapper,
        &[
            DeviceEvent::MouseMotion {
                mouse: DeviceId(10),
                delta: Vec2::new(10.0, 0.0),
            },
            DeviceEvent::MouseMotion {
                mouse: DeviceId(11),
                delta: Vec2::new(5.0, 0.0),
            },
        ],
    );
    assert_eq!(t.delta2(f.mouse_look), Vec2::new(15.0, 0.0));
    // The delta is gone on the next tick.
    assert_eq!(frame(&mut f.mapper, &[]).delta2(f.mouse_look), Vec2::ZERO);
}

// req: ENG-PLAT-036
#[test]
fn a_button_follows_its_combined_state() {
    let mut f = fixture();
    // One input pressed 5 times while another is held gives no edge.
    frame(&mut f.mapper, &[key(Scancode::SPACE, true)]);
    let mut events = Vec::new();
    for _ in 0..5 {
        events.push(key(Scancode::J, true));
        events.push(key(Scancode::J, false));
    }
    let t = frame(&mut f.mapper, &events);
    assert_eq!(
        (t.button(f.jump).presses, t.button(f.jump).releases),
        (0, 0)
    );
    frame(&mut f.mapper, &[key(Scancode::SPACE, false)]);
    // Two inputs going down in one frame give one press.
    let t = frame(
        &mut f.mapper,
        &[
            key(Scancode::SPACE, true),
            DeviceEvent::GamepadButton {
                pad: PAD1,
                button: GamepadButton::South,
                down: true,
            },
        ],
    );
    assert_eq!(t.button(f.jump).presses, 1);
    frame(
        &mut f.mapper,
        &[
            key(Scancode::SPACE, false),
            DeviceEvent::GamepadButton {
                pad: PAD1,
                button: GamepadButton::South,
                down: false,
            },
        ],
    );
    // One input pressed and released 5 times gives 5 presses and 5 releases.
    let t = frame(&mut f.mapper, &events);
    assert_eq!(
        (t.button(f.jump).presses, t.button(f.jump).releases),
        (5, 5)
    );
}

// req: ENG-PLAT-022
#[test]
fn an_action_takes_two_bindings_per_device_type() {
    let mut f = fixture();
    let pad = |button, down| DeviceEvent::GamepadButton {
        pad: PAD1,
        button,
        down,
    };
    let inputs = [
        (key(Scancode::SPACE, true), key(Scancode::SPACE, false)),
        (key(Scancode::J, true), key(Scancode::J, false)),
        (
            pad(GamepadButton::South, true),
            pad(GamepadButton::South, false),
        ),
        (
            pad(GamepadButton::West, true),
            pad(GamepadButton::West, false),
        ),
    ];
    for (press, release) in inputs {
        assert_eq!(frame(&mut f.mapper, &[press]).button(f.jump).presses, 1);
        frame(&mut f.mapper, &[release]);
    }
    let move_bindings = f.mapper.bindings().of(f.movement);
    assert_eq!(
        move_bindings
            .get(DeviceType::KeyboardMouse, Slot::Primary)
            .map(|b| b.source),
        Some(wasd())
    );
    assert!(
        move_bindings
            .get(DeviceType::KeyboardMouse, Slot::Secondary)
            .is_some()
    );
    // Both keyboard slots drive the action.
    let t = frame(&mut f.mapper, &[key(Scancode::UP, true)]);
    assert!(close(t.axis2(f.movement).y, 1.0));
    // A third binding of one device type is refused.
    let mut b = f.mapper.bindings().clone();
    let three = [
        Binding::key(Scancode::SPACE),
        Binding::key(Scancode::J),
        Binding::key(Scancode::Q),
    ];
    let r = f.mapper.registry().clone();
    assert!(matches!(
        b.set_list(&r, f.jump, DeviceType::KeyboardMouse, &three),
        Err(BindingError::TooMany { .. })
    ));
}

// req: ENG-PLAT-021
#[test]
fn one_input_on_two_actions_of_a_set_is_a_conflict() {
    let f = fixture();
    let r = f.mapper.registry();
    // The rebinding screen asks before binding attack to E.
    let conflicts =
        f.mapper
            .bindings()
            .conflicts(r, f.attack, Slot::Primary, &Binding::key(Scancode::E));
    assert_eq!(conflicts, vec![f.interact]);
    // Binding E to the dialogue set's reply doesn't conflict: that's another set.
    let reply =
        f.mapper
            .bindings()
            .conflicts(r, f.reply, Slot::Secondary, &Binding::key(Scancode::E));
    assert_eq!(reply, vec![f.reply]);
    // The same duplicate in default bindings fails the check, naming both actions.
    let mut b = f.mapper.bindings().clone();
    b.set(f.attack, Slot::Primary, Some(Binding::key(Scancode::E)));
    let errors = b.check(r).unwrap_err();
    assert!(errors.iter().any(|e| {
        let text = e.to_string();
        text.contains("interact") && text.contains("attack") && text.contains("on_foot")
    }));
    // One input in both slots of one action is a conflict too.
    let mut b = f.mapper.bindings().clone();
    b.set(f.interact, Slot::Secondary, Some(Binding::key(Scancode::E)));
    assert!(matches!(
        b.check(r).unwrap_err()[..],
        [BindingError::Conflict { ref first, ref second, .. }] if first == "interact" && second == "interact"
    ));
}

// req: ENG-PLAT-039
#[test]
fn no_binding_is_a_key_combination() {
    let f = fixture();
    let r = f.mapper.registry();
    // A source of more than one input exists only as a key group for an axis; on a button
    // action it is a combination and fails the check.
    let mut b = f.mapper.bindings().clone();
    b.set(
        f.jump,
        Slot::Primary,
        Some(Binding::new(Source::KeyAxis {
            negative: Some(KeyMatch::Position(Scancode::LEFT_CTRL)),
            positive: KeyMatch::Position(Scancode::Z),
        })),
    );
    assert!(matches!(
        b.check(r).unwrap_err()[..],
        [BindingError::Combination { .. }]
    ));
    // Two keys on a 0-to-1 axis are invalid too; one key is fine.
    let mut b = f.mapper.bindings().clone();
    b.set(
        f.throttle,
        Slot::Primary,
        Some(Binding::new(Source::KeyAxis {
            negative: Some(KeyMatch::Position(Scancode::Z)),
            positive: KeyMatch::Position(Scancode::V),
        })),
    );
    assert!(matches!(
        b.check(r).unwrap_err()[..],
        [BindingError::TwoKeysOnPositiveAxis { .. }]
    ));
}

// req: ENG-PLAT-020
#[test]
fn an_input_in_several_enabled_sets_drives_the_first() {
    let mut f = fixture();
    // Walking: E interacts.
    let t = frame(&mut f.mapper, &[key(Scancode::E, true)]);
    assert_eq!(t.button(f.interact).presses, 1);
    frame(&mut f.mapper, &[key(Scancode::E, false)]);
    // The dialogue screen is open: E picks the first reply, and no tick gets interact.
    f.mapper.enable(&EnabledSets {
        screens: vec![vec![f.dialogue]],
        state: vec![f.on_foot],
    });
    f.mapper.handle(&key(Scancode::E, true));
    let read = f.mapper.read(f.reply);
    assert_eq!(read.presses, 1);
    f.mapper.consume(f.reply);
    f.mapper.route();
    let t = f.mapper.tick();
    assert_eq!(t.button(f.interact), ButtonState::default());
    assert_eq!(t.button(f.reply), ButtonState::default());

    // Play enabling two sets that both bind F: the set Play lists first drives.
    let mut b = f.mapper.bindings().clone();
    b.set(f.attack, Slot::Primary, Some(Binding::key(Scancode::F)));
    f.mapper.set_bindings(b).unwrap();
    f.mapper.handle(&key(Scancode::E, false));
    for (order, wins) in [
        (vec![f.menu, f.on_foot], f.fire),
        (vec![f.on_foot, f.menu], f.attack),
    ] {
        f.mapper.enable(&EnabledSets {
            screens: vec![],
            state: order,
        });
        let t = frame(&mut f.mapper, &[key(Scancode::F, true)]);
        assert_eq!(t.button(wins).presses, 1);
        let other = if wins == f.fire { f.attack } else { f.fire };
        assert!(!t.button(other).down);
        frame(&mut f.mapper, &[key(Scancode::F, false)]);
    }
}

// req: ENG-PLAT-020
#[test]
fn a_screen_consumes_edges_of_a_set_the_state_also_enables() {
    let mut f = fixture();
    f.mapper.enable(&EnabledSets {
        screens: vec![vec![f.on_foot]],
        state: vec![f.on_foot],
    });
    // Consumed: no tick sees the press, nor the release.
    f.mapper.handle(&key(Scancode::SPACE, true));
    assert_eq!(f.mapper.read(f.jump).presses, 1);
    f.mapper.consume(f.jump);
    f.mapper.route();
    let t = f.mapper.tick();
    assert_eq!(t.button(f.jump).presses, 0);
    assert!(t.button(f.jump).down, "held state reaches ticks either way");
    let t = frame(&mut f.mapper, &[key(Scancode::SPACE, false)]);
    assert_eq!(t.button(f.jump).releases, 0);
    // Not consumed: exactly one tick sees it.
    f.mapper.handle(&key(Scancode::SPACE, true));
    f.mapper.route();
    let presses = f.mapper.tick().button(f.jump).presses + f.mapper.tick().button(f.jump).presses;
    assert_eq!(presses, 1);
}

// req: ENG-PLAT-037
#[test]
fn switching_sets_while_held_gives_no_edges() {
    let mut f = fixture();
    f.mapper.enable(&EnabledSets {
        screens: vec![vec![f.dialogue]],
        state: vec![f.on_foot],
    });
    f.mapper.handle(&key(Scancode::E, true));
    f.mapper.consume(f.reply);
    f.mapper.route();
    f.mapper.tick();
    // The dialogue screen closes while E is held.
    f.mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![f.on_foot],
    });
    assert_eq!(f.mapper.read(f.reply).releases, 0);
    f.mapper.route();
    let t = f.mapper.tick();
    let i = t.button(f.interact);
    assert!(i.down && i.presses == 0, "{i:?}");
    // Releasing E afterward gives interact no release edge.
    let t = frame(&mut f.mapper, &[key(Scancode::E, false)]);
    let i = t.button(f.interact);
    assert!(!i.down && i.releases == 0, "{i:?}");
}

// req: ENG-PLAT-016
#[test]
fn a_snapshot_holds_only_action_values() {
    let mut f = fixture();
    let mut scripted = InputSnapshot::at_rest(f.mapper.registry());
    scripted.set(
        f.jump,
        ActionValue::Button(ButtonState {
            down: true,
            presses: 1,
            releases: 0,
            held: 1,
        }),
    );
    scripted.set(f.movement, ActionValue::Axis2(Vec2::Y));
    assert_eq!(scripted.button(f.jump).presses, 1);
    assert_eq!(scripted.axis2(f.movement), Vec2::Y);
    // A mapped snapshot has the same shape as a scripted one.
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::W, true), key(Scancode::SPACE, true)],
    );
    assert_eq!(t, scripted);
}

#[test]
fn a_disconnected_pad_releases_without_edges() {
    let mut f = fixture();
    let t = frame(
        &mut f.mapper,
        &[DeviceEvent::GamepadButton {
            pad: PAD1,
            button: GamepadButton::South,
            down: true,
        }],
    );
    assert_eq!(t.button(f.jump).presses, 1);
    let t = frame(
        &mut f.mapper,
        &[DeviceEvent::GamepadDisconnected { pad: PAD1 }],
    );
    assert_eq!(t.button(f.jump), ButtonState::default());
}

#[test]
fn a_0_to_1_axis_reads_the_trigger() {
    let mut f = fixture();
    let t = frame(&mut f.mapper, &[axis(PAD1, GamepadAxis::LeftTrigger, 1.0)]);
    assert!(close(t.axis1(f.throttle), 1.0));
}

fn repeat(scancode: Scancode) -> DeviceEvent {
    DeviceEvent::Key {
        scancode,
        keycode: Keycode(0),
        down: true,
        repeat: true,
    }
}

/// A menu set with a repeating navigate axis on the arrow keys and a repeating `next`
/// button on Page Down, plus a non-repeating confirm on E.
struct Menu {
    mapper: InputMapper,
    play: ActionSetId,
    menu: ActionSetId,
    navigate: ActionId,
    next: ActionId,
    confirm: ActionId,
    interact: ActionId,
}

fn menu() -> Menu {
    let mut r = ActionRegistry::new();
    let play = r.add_set("play");
    let menu = r.add_set("menu");
    let interact = r.add_action(play, "interact", ValueType::Button, false);
    let navigate = r.add_action(menu, "navigate", ValueType::Axis2, true);
    let next = r.add_action(menu, "next", ValueType::Button, true);
    let confirm = r.add_action(menu, "confirm", ValueType::Button, true);
    let mut b = Bindings::new(&r);
    b.set(interact, Slot::Primary, Some(Binding::key(Scancode::E)));
    b.set(
        navigate,
        Slot::Primary,
        Some(Binding::new(Source::KeyVector {
            up: KeyMatch::Position(Scancode::UP),
            down: KeyMatch::Position(Scancode::DOWN),
            left: KeyMatch::Position(Scancode::LEFT),
            right: KeyMatch::Position(Scancode::RIGHT),
        })),
    );
    b.set(next, Slot::Primary, Some(Binding::key(Scancode::PAGE_DOWN)));
    b.set(confirm, Slot::Primary, Some(Binding::key(Scancode::E)));
    let mut mapper = InputMapper::new(r);
    mapper.set_bindings(b).unwrap();
    Menu {
        mapper,
        play,
        menu,
        navigate,
        next,
        confirm,
        interact,
    }
}

/// Holds a key for `frames` frames at 60 fps with OS repeats after 500 ms every 33 ms,
/// returning the screen read of `action` and the tick snapshot of each frame.
fn hold_with_repeats(
    m: &mut InputMapper,
    key_code: Scancode,
    action: ActionId,
    frames: usize,
) -> Vec<(ScreenRead, InputSnapshot)> {
    let mut out = Vec::new();
    for frame in 0..frames {
        let ms = frame as u64 * 1000 / 60;
        let prev = if frame == 0 {
            None
        } else {
            Some((frame as u64 - 1) * 1000 / 60)
        };
        if frame == 0 {
            m.handle(&key(key_code, true));
        } else if ms >= 500 {
            // A repeat fires each time the 33 ms grid after 500 ms is crossed.
            let slot = |t: u64| (t.saturating_sub(500)) / 33;
            if prev.is_some_and(|p| p < 500 || slot(ms) != slot(p)) {
                m.handle(&repeat(key_code));
            }
        }
        let read = m.read(action);
        m.route();
        out.push((read, m.tick()));
    }
    m.handle(&key(key_code, false));
    out
}

// req: ENG-PLAT-015
#[test]
fn key_repeat_never_reaches_a_tick() {
    let mut f = fixture();
    let jump = f.jump;
    let frames = hold_with_repeats(&mut f.mapper, Scancode::SPACE, jump, 180);
    let presses: u32 = frames.iter().map(|(_, t)| t.button(jump).presses).sum();
    assert_eq!(presses, 1);

    // A repeating action in a set both Play and a non-pausing screen enable gets repeats on
    // the screen's reads and none in any tick.
    let mut m = menu();
    m.mapper.enable(&EnabledSets {
        screens: vec![vec![m.menu]],
        state: vec![m.play, m.menu],
    });
    let next = m.next;
    let frames = hold_with_repeats(&mut m.mapper, Scancode::PAGE_DOWN, next, 120);
    let screen: u32 = frames.iter().map(|(r, _)| r.presses).sum();
    let ticks: u32 = frames.iter().map(|(_, t)| t.button(next).presses).sum();
    assert!(screen > 10, "{screen} presses on screen reads");
    assert_eq!(ticks, 1);
}

// req: ENG-PLAT-038
#[test]
fn a_key_repeat_reaches_a_screen_action_as_a_repeat_press() {
    let mut m = menu();
    m.mapper.enable(&EnabledSets {
        screens: vec![vec![m.menu]],
        state: vec![m.play],
    });
    let navigate = m.navigate;
    let frames = hold_with_repeats(&mut m.mapper, Scancode::DOWN, navigate, 120);
    // One step on the press, then one per repeat, 0 between them.
    let steps: Vec<u32> = frames.iter().map(|(r, _)| r.steps).collect();
    assert_eq!(steps[0], 1);
    assert!(steps.iter().all(|&s| s <= 1));
    let repeats = steps[1..].iter().filter(|&&s| s == 1).count();
    assert_eq!(repeats, (2000 - 500) / 33 + 1 - 1);
    assert!(
        steps[1..30].iter().all(|&s| s == 0),
        "no repeat before the delay"
    );
    assert_eq!(frames[60].0.value, ActionValue::Axis2(Vec2::NEG_Y));

    // E held past the repeat delay while it opens the dialogue screen picks nothing until
    // it is released and pressed again.
    let mut m = menu();
    m.mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![m.play],
    });
    let t = frame(&mut m.mapper, &[key(Scancode::E, true)]);
    assert_eq!(t.button(m.interact).presses, 1);
    m.mapper.enable(&EnabledSets {
        screens: vec![vec![m.menu]],
        state: vec![m.play],
    });
    for _ in 0..30 {
        m.mapper.handle(&repeat(Scancode::E));
        assert_eq!(m.mapper.read(m.confirm).presses, 0);
        m.mapper.route();
        m.mapper.tick();
    }
    m.mapper.handle(&key(Scancode::E, false));
    m.mapper.handle(&key(Scancode::E, true));
    assert_eq!(m.mapper.read(m.confirm).presses, 1);
}

// req: ENG-PLAT-045
#[test]
fn text_input_keeps_text_and_editing_keys_from_actions() {
    let mut f = fixture();
    let mut r = f.mapper.registry().clone();
    // The fixture's registry has no close action; a screen set with Esc is added.
    let screen = r.add_set("text_screen");
    let close_action = r.add_action(screen, "close", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    for i in 0..f.mapper.registry().action_count() {
        let a = ActionId(i as u32);
        b.actions[i] = f.mapper.bindings().of(a).clone();
    }
    b.set(
        close_action,
        Slot::Primary,
        Some(Binding::key(Scancode::ESCAPE)),
    );
    f.mapper = InputMapper::new(r);
    f.mapper.set_bindings(b).unwrap();
    f.mapper.enable(&EnabledSets {
        screens: vec![vec![screen]],
        state: vec![f.on_foot],
    });
    f.mapper.set_text_input(true);

    // Typing E drives no action.
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::E, true), key(Scancode::E, false)],
    );
    assert_eq!(t.button(f.interact), ButtonState::default());
    // Arrow keys move the caret, not the character.
    let t = frame(&mut f.mapper, &[key(Scancode::RIGHT, true)]);
    assert_eq!(t.axis2(f.movement), Vec2::ZERO);
    frame(&mut f.mapper, &[key(Scancode::RIGHT, false)]);
    // Ctrl+F goes to the field only; F drives nothing even though Ctrl reaches actions.
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::LEFT_CTRL, true), key(Scancode::F, true)],
    );
    assert!(t.button(f.jump) == ButtonState::default());
    frame(
        &mut f.mapper,
        &[key(Scancode::F, false), key(Scancode::LEFT_CTRL, false)],
    );
    // Esc still closes the screen.
    f.mapper.handle(&key(Scancode::ESCAPE, true));
    assert_eq!(f.mapper.read(close_action).presses, 1);
    f.mapper.route();
    f.mapper.tick();
    // With text input off, E interacts again.
    f.mapper.set_text_input(false);
    let t = frame(&mut f.mapper, &[key(Scancode::E, true)]);
    assert_eq!(t.button(f.interact).presses, 1);
}

// req: ENG-PLAT-018
#[test]
fn keys_match_by_position_or_by_label() {
    let mut r = ActionRegistry::new();
    let set = r.add_set("on_foot");
    let by_position = r.add_action(set, "by_position", ValueType::Button, false);
    let by_label = r.add_action(set, "by_label", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    let position = KeyMatch::Position(Scancode::Q);
    let label = KeyMatch::Label {
        keycode: Keycode::from_char('q'),
        fallback: Scancode::Q,
    };
    b.set(
        by_position,
        Slot::Primary,
        Some(Binding::input(Input::Key(position))),
    );
    b.set(
        by_label,
        Slot::Primary,
        Some(Binding::input(Input::Key(label))),
    );
    let mut m = InputMapper::new(r);
    m.set_bindings(b).unwrap();
    m.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    let layout = |pairs: &[(Scancode, char)]| {
        pairs
            .iter()
            .map(|&(s, c)| (s, Keycode::from_char(c)))
            .collect::<HashMap<_, _>>()
    };
    m.set_layout(layout(&[
        (Scancode::Q, 'q'),
        (Scancode::A, 'a'),
        (Scancode::W, 'w'),
        (Scancode::Z, 'z'),
    ]));
    assert_eq!(m.key_label(position), Some(Keycode::from_char('q')));

    // Switched to AZERTY while running: Q's position is labeled A, A's position Q.
    m.set_layout(layout(&[
        (Scancode::Q, 'a'),
        (Scancode::A, 'q'),
        (Scancode::W, 'z'),
        (Scancode::Z, 'w'),
    ]));
    let t = frame(&mut m, &[key(Scancode::Q, true)]);
    assert_eq!(t.button(by_position).presses, 1, "the key labeled A");
    assert!(!t.button(by_label).down);
    frame(&mut m, &[key(Scancode::Q, false)]);
    let t = frame(&mut m, &[key(Scancode::A, true)]);
    assert_eq!(t.button(by_label).presses, 1, "the key labeled Q");
    assert!(!t.button(by_position).down);
    frame(&mut m, &[key(Scancode::A, false)]);
    assert_eq!(m.key_label(position), Some(Keycode::from_char('a')));
    assert_eq!(m.key_label(label), Some(Keycode::from_char('q')));

    // A Russian layout has no Q: the label binding falls back to Q's position (with the
    // position binding to Q removed, since both now resolve to that key).
    let mut b = m.bindings().clone();
    b.set(by_position, Slot::Primary, None);
    m.set_bindings(b).unwrap();
    m.set_layout(layout(&[(Scancode::Q, 'й'), (Scancode::A, 'ф')]));
    let t = frame(&mut m, &[key(Scancode::Q, true)]);
    assert_eq!(t.button(by_label).presses, 1);
}

// req: ENG-PLAT-014
#[test]
fn the_last_used_device_type_changes_on_use_only() {
    let mut f = fixture();
    assert_eq!(f.mapper.last_used(), DeviceType::KeyboardMouse);
    f.mapper.handle(&DeviceEvent::GamepadButton {
        pad: PAD1,
        button: GamepadButton::South,
        down: true,
    });
    assert_eq!(f.mapper.take_last_used_change(), Some(DeviceType::Gamepad));
    assert_eq!(f.mapper.take_last_used_change(), None);
    // A key press switches back within the frame.
    f.mapper.handle(&key(Scancode::E, true));
    assert_eq!(
        f.mapper.take_last_used_change(),
        Some(DeviceType::KeyboardMouse)
    );
    // A stick pushed to 50 % of its dead zone for 60 s at 60 fps never switches.
    for i in 0..3600 {
        let v = if i % 2 == 0 { 0.075 } else { 0.07 };
        f.mapper.handle(&axis(PAD1, GamepadAxis::LeftX, v));
        f.mapper.route();
        f.mapper.tick();
        assert_eq!(f.mapper.take_last_used_change(), None);
    }
    // Past the binding's dead zone it does.
    f.mapper.handle(&axis(PAD1, GamepadAxis::LeftX, 0.3));
    assert_eq!(f.mapper.take_last_used_change(), Some(DeviceType::Gamepad));
}

// req: ENG-PLAT-061
#[test]
fn a_joystick_binding_drives_from_every_joystick_of_its_guid() {
    let guid = JoystickGuid([7; 16]);
    let mut r = ActionRegistry::new();
    let set = r.add_set("flight");
    let fire = r.add_action(set, "fire", ValueType::Button, false);
    let up = r.add_action(set, "up", ValueType::Button, false);
    let yaw = r.add_action(set, "yaw", ValueType::Axis1(AxisRange::Signed), false);
    let mut b = Bindings::new(&r);
    b.set(
        fire,
        Slot::Primary,
        Some(Binding::input(Input::JoystickButton { guid, index: 0 })),
    );
    b.set(
        up,
        Slot::Primary,
        Some(Binding::input(Input::JoystickHat {
            guid,
            index: 0,
            direction: Direction::Up,
        })),
    );
    b.set(
        yaw,
        Slot::Primary,
        Some(Binding::input(Input::JoystickAxis { guid, index: 2 })),
    );
    let mut m = InputMapper::new(r);
    m.set_bindings(b).unwrap();
    m.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    let (j1, j2) = (DeviceId(20), DeviceId(21));
    let button = |joystick, down| DeviceEvent::JoystickButton {
        joystick,
        index: 0,
        down,
    };
    m.handle(&DeviceEvent::JoystickConnected { joystick: j1, guid });
    m.handle(&DeviceEvent::JoystickConnected { joystick: j2, guid });
    assert_eq!(frame(&mut m, &[button(j1, true)]).button(fire).presses, 1);
    let t = frame(&mut m, &[button(j2, true), button(j1, false)]);
    assert!(t.button(fire).down && t.button(fire).presses == 0 && t.button(fire).releases == 0);
    assert_eq!(frame(&mut m, &[button(j2, false)]).button(fire).releases, 1);
    // A hat's up position drives the hat-up binding.
    let t = frame(
        &mut m,
        &[DeviceEvent::JoystickHat {
            joystick: j2,
            index: 0,
            directions: vec![Direction::Up, Direction::Left],
        }],
    );
    assert_eq!(t.button(up).presses, 1);
}

// req: ENG-PLAT-013
#[test]
fn a_joystick_binding_survives_reconnecting() {
    let guid = JoystickGuid([9; 16]);
    let mut r = ActionRegistry::new();
    let set = r.add_set("flight");
    let yaw = r.add_action(set, "yaw", ValueType::Axis1(AxisRange::Signed), false);
    let mut b = Bindings::new(&r);
    b.set(
        yaw,
        Slot::Primary,
        Some(Binding::input(Input::JoystickAxis { guid, index: 0 }).with_dead_zone(0.0)),
    );
    let mut m = InputMapper::new(r);
    m.set_bindings(b).unwrap();
    m.enable(&EnabledSets {
        screens: vec![],
        state: vec![set],
    });
    let stick = |joystick, value| DeviceEvent::JoystickAxis {
        joystick,
        index: 0,
        value,
    };
    m.handle(&DeviceEvent::JoystickConnected {
        joystick: DeviceId(30),
        guid,
    });
    assert!(close(
        frame(&mut m, &[stick(DeviceId(30), 0.5)]).axis1(yaw),
        0.5
    ));
    // Unplugged, and plugged into another port: SDL gives a new instance ID.
    let t = frame(
        &mut m,
        &[DeviceEvent::JoystickDisconnected {
            joystick: DeviceId(30),
        }],
    );
    assert_eq!(t.axis1(yaw), 0.0);
    m.handle(&DeviceEvent::JoystickConnected {
        joystick: DeviceId(31),
        guid,
    });
    assert!(close(
        frame(&mut m, &[stick(DeviceId(31), -0.5)]).axis1(yaw),
        -0.5
    ));
}

// req: ENG-PLAT-006
#[test]
fn focus_loss_releases_held_input_without_edges() {
    let mut f = fixture();
    let mut r = f.mapper.registry().clone();
    let combat = r.add_set("combat");
    let aim = r.add_action(combat, "aim", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    for i in 0..f.mapper.registry().action_count() {
        b.actions[i] = f.mapper.bindings().of(ActionId(i as u32)).clone();
    }
    b.set(
        aim,
        Slot::Primary,
        Some(Binding::input(Input::MouseButton(MouseButton::Right))),
    );
    f.mapper = InputMapper::new(r);
    f.mapper.set_bindings(b).unwrap();
    f.mapper.enable(&EnabledSets {
        screens: vec![],
        state: vec![f.on_foot, combat],
    });
    f.mapper
        .handle(&DeviceEvent::GamepadConnected { pad: PAD1 });
    f.mapper.set_captured(true);
    let t = frame(
        &mut f.mapper,
        &[
            key(Scancode::W, true),
            DeviceEvent::MouseButton {
                button: MouseButton::Right,
                down: true,
            },
        ],
    );
    assert!(t.axis2(f.movement).y > 0.0 && t.button(aim).down);
    // Switching to another application.
    f.mapper.focus_lost();
    f.mapper.route();
    let t = f.mapper.tick();
    assert_eq!(t.axis2(f.movement), Vec2::ZERO);
    assert_eq!(t.button(aim), ButtonState::default());
    // Mouse motion no longer reaches mouse look: capture ended.
    f.mapper.handle(&DeviceEvent::MouseMotion {
        mouse: DeviceId(10),
        delta: Vec2::X,
    });
    // A gamepad button pressed while unfocused drives nothing.
    let t = frame(
        &mut f.mapper,
        &[DeviceEvent::GamepadButton {
            pad: PAD1,
            button: GamepadButton::South,
            down: true,
        }],
    );
    assert_eq!(t.button(f.jump), ButtonState::default());
    assert_eq!(t.delta2(f.mouse_look), Vec2::ZERO);
    // Holding W through losing and regaining focus, then releasing it, gives no edge.
    f.mapper
        .focus_gained(&[key(Scancode::W, true), key(Scancode::SPACE, true)]);
    let t = frame(&mut f.mapper, &[]);
    assert!(t.axis2(f.movement).y > 0.0);
    let j = t.button(f.jump);
    assert!(j.down && j.presses == 0, "{j:?}");
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::W, false), key(Scancode::SPACE, false)],
    );
    assert_eq!(t.button(f.jump).releases, 0);
    assert_eq!(t.axis2(f.movement), Vec2::ZERO);
}

// req: ENG-PLAT-017
#[test]
fn new_default_bindings_apply_while_running() {
    let mut f = fixture();
    let t = frame(&mut f.mapper, &[key(Scancode::SPACE, true)]);
    assert_eq!(t.button(f.jump).presses, 1);
    // The bindings file changes jump from Space and J to J alone, and is reloaded.
    let mut b = f.mapper.bindings().clone();
    b.set(f.jump, Slot::Primary, Some(Binding::key(Scancode::J)));
    b.set(f.jump, Slot::Secondary, None);
    f.mapper.set_bindings(b).unwrap();
    // Space, still held, is no longer bound: released without an edge.
    let t = frame(&mut f.mapper, &[]);
    assert_eq!(t.button(f.jump), ButtonState::default());
    let t = frame(
        &mut f.mapper,
        &[key(Scancode::SPACE, false), key(Scancode::J, true)],
    );
    let j = t.button(f.jump);
    assert_eq!((j.presses, j.releases), (1, 0));
}

// req: ENG-PLAT-038
#[test]
fn the_d_pad_drives_a_2d_axis_as_four_keys_do_and_its_buttons_conflict_within_its_set() {
    let mut r = ActionRegistry::new();
    let menu = r.add_set("menu");
    let navigate = r.add_action(menu, "navigate", ValueType::Axis2, true);
    let confirm = r.add_action(menu, "confirm", ValueType::Button, false);
    let mut b = Bindings::new(&r);
    b.set(
        navigate,
        Slot::Primary,
        Some(Binding::input(Input::GamepadStick(Stick::Left))),
    );
    b.set(
        navigate,
        Slot::Secondary,
        Some(Binding::input(Input::GamepadDpad)),
    );
    b.set(
        confirm,
        Slot::Primary,
        Some(Binding::input(Input::GamepadButton(GamepadButton::South))),
    );
    // A d-pad button bound to another action of the set conflicts with the d-pad.
    let mut clash = b.clone();
    clash.set(
        confirm,
        Slot::Secondary,
        Some(Binding::input(Input::GamepadButton(
            GamepadButton::DpadDown,
        ))),
    );
    let mut m = InputMapper::new(r);
    assert!(matches!(
        m.set_bindings(clash).unwrap_err().as_slice(),
        [BindingError::Conflict { .. }]
    ));
    m.set_bindings(b).unwrap();
    m.enable(&EnabledSets {
        screens: vec![vec![menu]],
        state: vec![],
    });
    let button = |button, down| DeviceEvent::GamepadButton {
        pad: PAD1,
        button,
        down,
    };
    m.handle(&DeviceEvent::GamepadConnected { pad: PAD1 });
    let read = |m: &mut InputMapper, events: &[DeviceEvent]| {
        for e in events {
            m.handle(e);
        }
        let v = m.read(navigate).value;
        m.route();
        v
    };
    assert_eq!(
        read(&mut m, &[button(GamepadButton::DpadDown, true)]),
        ActionValue::Axis2(Vec2::NEG_Y)
    );
    assert_eq!(m.last_used(), DeviceType::Gamepad);
    // Held, it stays down: the d-pad has no OS repeat, the UI toolkit repeats it.
    assert_eq!(read(&mut m, &[]), ActionValue::Axis2(Vec2::NEG_Y));
    let ActionValue::Axis2(diagonal) = read(&mut m, &[button(GamepadButton::DpadRight, true)])
    else {
        panic!("navigate is a 2D axis");
    };
    assert!(
        close(diagonal.x, 0.71) && close(diagonal.y, -0.71),
        "{diagonal:?}"
    );
    assert_eq!(
        read(&mut m, &[button(GamepadButton::DpadLeft, true)]),
        ActionValue::Axis2(Vec2::NEG_Y),
        "opposing directions cancel"
    );
    let released = [
        button(GamepadButton::DpadDown, false),
        button(GamepadButton::DpadLeft, false),
        button(GamepadButton::DpadRight, false),
    ];
    assert_eq!(read(&mut m, &released), ActionValue::Axis2(Vec2::ZERO));
}
