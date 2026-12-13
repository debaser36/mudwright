//! The notification overlay over a world with the notification queue, its frames run on a
//! set frame time as the facade's are.

use std::rc::Rc;

use mudwright_content::{LogicRegistry, Names, Scope, compile_effect, parse_effect};
use mudwright_ecs::World;
use mudwright_ui::{Screen, Ui, Viewport};
use mudwright_world::{
    EffectQueue, LogicFns, Notice, Notifications, TEXT_KIND, apply_ui, content_effects,
    install_notifications, notify, register_entity_logic,
};

use super::*;
use crate::settings::Settings;
use crate::stack::{ScreenCx, ScreenDecl, StateClass, Views};
use crate::texts::tests::{TestTexts, english, unprefixed};
use crate::texts::{LocalizerTexts, ShownTexts};
use mudwright_content::NoValues;

struct Harness {
    screens: Screens,
    ui: Ui,
    settings: Settings<()>,
    world: World,
    /// The messages shown; without them, the keys.
    texts: Option<TestTexts>,
}

impl Harness {
    /// The overlay shown in a state without screens of its own.
    fn new() -> Self {
        let mut screens = Screens::new();
        register_notification_screen(&mut screens);
        screens.set_state(&[], false, false);
        let mut world = World::new();
        world.insert_resource(EffectQueue::default());
        install_notifications(&mut world);
        Self {
            screens,
            ui: Ui::new(),
            settings: Settings::new(),
            world,
            texts: None,
        }
    }

    /// Step 4 of a frame `seconds` after the previous one.
    fn frame(&mut self, seconds: f32) {
        self.ui.set_frame_time(seconds);
        self.ui.begin_frame(Viewport::new(1920, 1080));
        let mut views = Views::new(&self.settings).with_world(&self.world);
        if let Some(texts) = &self.texts {
            views = views.with_texts(texts);
        }
        self.screens.declare(&mut self.ui, views);
        self.ui.end_frame();
        self.screens.end_update(StateClass::Paused, false);
    }

    /// Applies an effect list of a `notify` effect per `text` entry, compiled as content is.
    fn notify_all(&mut self, entries: &[String]) {
        let mut logic = LogicRegistry::new();
        let mut fns = LogicFns::default();
        register_entity_logic(&mut logic, &mut fns, &[]);
        let mut names = Names::default();
        names.entries.insert(TEXT_KIND.to_owned(), entries.to_vec());
        let list: Vec<_> = entries
            .iter()
            .map(|id| {
                let effect = parse_effect(&format!("notify({id})")).unwrap();
                compile_effect(&effect, &logic, &names, &Scope::default()).unwrap()
            })
            .collect();
        for effect in content_effects("quest:test", &list, &Rc::new(fns)) {
            apply_ui(&mut self.world, effect);
        }
    }

    /// The messages shown, by the number the overlay gave them, from the top down.
    fn shown(&self) -> Vec<u64> {
        let mut shown: Vec<(f32, u64)> = (0..8)
            .filter_map(|n| {
                let rect = self.ui.rect(NOTIFICATION_SCREEN, notification_widget(n))?;
                Some((rect.min.y, n))
            })
            .collect();
        shown.sort_by(|a, b| a.0.total_cmp(&b.0));
        shown.into_iter().map(|(_, n)| n).collect()
    }
}

// req: ENG-UI-042
#[test]
fn six_messages_show_4_at_once_and_the_other_2_after_the_first_ones_fade_in_order() {
    let mut h = Harness::new();
    let entries: Vec<String> = (0..6).map(|i| format!("message_{i}")).collect();
    h.notify_all(&entries);
    // Posted in Paused, they show in the next frame's step 4.
    h.frame(1.0 / 60.0);
    assert_eq!(h.shown(), [0, 1, 2, 3]);
    // The other 2 wait in the world, in the order the effects posted them.
    let queue = h.world.resource::<Notifications>();
    let waiting: Vec<&str> = queue.waiting().map(|n| n.key.as_str()).collect();
    assert_eq!(waiting, ["text.message_4", "text.message_5"]);
    drop(queue);
    // Shown for 4 s, then fading for 0.5 s.
    for _ in 0..44 {
        h.frame(0.1);
    }
    assert_eq!(h.shown(), [0, 1, 2, 3]);
    h.frame(0.1);
    h.frame(0.1);
    assert_eq!(h.shown(), [4, 5]);
    assert_eq!(h.world.resource::<Notifications>().waiting().len(), 0);
    for _ in 0..46 {
        h.frame(0.1);
    }
    assert!(h.shown().is_empty());
}

// req: ENG-UI-042
#[test]
fn a_message_fades_out_over_half_a_second_after_4_s() {
    let at = |ms| notification_opacity(Duration::from_millis(ms));
    assert_eq!(at(0), 1.0);
    assert_eq!(at(4_000), 1.0);
    assert!((at(4_250) - 0.5).abs() < 1e-6);
    assert_eq!(at(4_500), 0.0);
    let mut localizer = english(&[(
        "text.arrows",
        "{count, plural, one {# arrow} other {# arrows}}",
    )]);
    let texts = LocalizerTexts::new(&mut localizer, &NoValues);
    let t = ShownTexts::new(&texts);
    let mut notice = Notice::new("text.arrows");
    notice.values.push(("count".to_owned(), Passed::Int(1)));
    assert_eq!(notification_text(t, &notice), "1 arrow");
    notice.values[0].1 = Passed::Int(3);
    assert_eq!(notification_text(t, &notice), "3 arrows");
    assert_eq!(
        notification_text(ShownTexts::keys(), &notice),
        "text.arrows"
    );
}

#[test]
fn a_message_posted_later_waits_for_room_and_shows_below_the_older_ones() {
    let mut h = Harness::new();
    for i in 0..3 {
        notify(&h.world, Notice::new(&format!("text.message_{i}")));
    }
    h.frame(0.0);
    for _ in 0..20 {
        h.frame(0.1);
    }
    notify(&h.world, Notice::new("text.late"));
    notify(&h.world, Notice::new("text.later"));
    h.frame(0.1);
    assert_eq!(h.shown(), [0, 1, 2, 3]);
    // The fifth waits until the first three are gone, 2.4 s later.
    for _ in 0..23 {
        h.frame(0.1);
    }
    assert_eq!(h.shown(), [0, 1, 2, 3]);
    h.frame(0.1);
    h.frame(0.1);
    assert_eq!(h.shown(), [3, 4]);
}

#[test]
fn the_overlay_is_open_in_every_state_above_the_states_screens() {
    let mut screens = Screens::new();
    register_notification_screen(&mut screens);
    screens.register("hud", ScreenDecl::overlay(), nothing());
    screens.register("menu", ScreenDecl::modal(), nothing());
    screens.register("inventory", ScreenDecl::modal(), nothing());
    screens.set_state(&["hud".to_owned()], false, false);
    screens.open("inventory");
    screens.end_update(StateClass::Play, false);
    let names = |s: &Screens| s.names().map(str::to_owned).collect::<Vec<_>>();
    assert_eq!(names(&screens), ["hud", NOTIFICATION_SCREEN, "inventory"]);
    screens.set_state(&["menu".to_owned()], false, false);
    assert_eq!(names(&screens), ["menu", NOTIFICATION_SCREEN]);
    // Like a state's screen, it closes only with the states.
    screens.close(NOTIFICATION_SCREEN);
    screens.end_update(StateClass::Other, false);
    assert_eq!(names(&screens), ["menu", NOTIFICATION_SCREEN]);
    assert_eq!(screens.focus_holder(), Some("menu"));
}

fn nothing() -> impl ScreenCode + 'static {
    |_: &mut ScreenCx<'_>, _: &mut Screen<'_>| {}
}

// req: ENG-LOC-001
#[test]
fn in_a_language_that_prefixes_every_message_notifications_show_only_messages() {
    let mut h = Harness::new();
    let arrows = "{count, plural, one {# arrow} other {# arrows}}";
    h.texts = Some(TestTexts::prefixed(&[
        ("text.journal", "Journal updated"),
        ("text.arrows", arrows),
    ]));
    notify(&h.world, Notice::new("text.journal"));
    let mut found = Notice::new("text.arrows");
    found.values.push(("count".to_owned(), Passed::Int(12)));
    notify(&h.world, found);
    h.frame(0.0);
    let shown = h.ui.texts(NOTIFICATION_SCREEN);
    assert_eq!(shown, ["@Journal updated", "@12 arrows"]);
    assert_eq!(unprefixed(&h.ui, NOTIFICATION_SCREEN, &[]), [""; 0]);
}
