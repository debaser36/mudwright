//! The notification overlay (ENG-UI, Notifications): up to 4 messages at once, each shown
//! for 4 s and then fading out over 0.5 s on real frame time, taken from the world's queue
//! oldest first as room frees up. It is shown in every state, so a message posted in Paused
//! shows at once.

use std::time::Duration;

use mudwright_content::{Arg, Number};
use mudwright_ui::{Decl, Key, Length, Screen, WidgetId};
use mudwright_world::{Notice, Passed, take_notifications};

use crate::stack::{ScreenCode, ScreenCx, ScreenDecl, Screens};
use crate::texts::ShownTexts;

/// The notification overlay's name.
pub const NOTIFICATION_SCREEN: &str = "notifications";
/// The most messages shown at once.
pub const NOTIFICATIONS_SHOWN: usize = 4;
/// How long a message shows before it fades.
pub const NOTIFICATION_TIME: Duration = Duration::from_secs(4);
/// How long a message takes to fade out.
pub const NOTIFICATION_FADE: Duration = Duration::from_millis(500);

const AREA: Key = Key::Name("area");
const LIST: Key = Key::Name("list");

/// Registers the notification overlay and shows it in every state.
pub fn register_notification_screen(screens: &mut Screens) {
    screens.register(
        NOTIFICATION_SCREEN,
        ScreenDecl::overlay(),
        NotificationScreen::default(),
    );
    screens.show_in_every_state(NOTIFICATION_SCREEN);
}

/// The widget of the `n`-th message the overlay took, counted from 0 since it was
/// registered.
pub fn notification_widget(n: u64) -> WidgetId {
    WidgetId::root(NOTIFICATION_SCREEN)
        .child(AREA)
        .child(LIST)
        .child(Key::Data(n))
}

/// A message's opacity after it has shown for `age`: whole for 4 s, then falling linearly
/// to 0 over 0.5 s.
pub fn notification_opacity(age: Duration) -> f32 {
    let fading = age.saturating_sub(NOTIFICATION_TIME);
    (1.0 - fading.as_secs_f32() / NOTIFICATION_FADE.as_secs_f32()).max(0.0)
}

/// The text a message shows: its key's message, formatted with its passed values (ENG-LOC,
/// Message syntax).
pub fn notification_text(t: ShownTexts<'_>, notice: &Notice) -> String {
    let passed: Vec<(&str, Arg<'_>)> = notice
        .values
        .iter()
        .map(|(name, value)| {
            let arg = match value {
                Passed::Int(i) => Arg::Number(Number::Int(*i)),
                Passed::Float(f) => Arg::Number(Number::Float(*f)),
                Passed::Name(n) => Arg::Text(n),
            };
            (name.as_str(), arg)
        })
        .collect();
    t.content_with(&notice.key, &passed)
}

struct Shown {
    n: u64,
    notice: Notice,
    age: Duration,
}

#[derive(Default)]
struct NotificationScreen {
    /// The messages shown, oldest first.
    shown: Vec<Shown>,
    /// The number of the next message taken.
    next: u64,
}

impl ScreenCode for NotificationScreen {
    fn declare(&mut self, cx: &mut ScreenCx<'_>, s: &mut Screen<'_>) {
        let elapsed = Duration::from_secs_f32(s.frame_time());
        for m in &mut self.shown {
            m.age += elapsed;
        }
        self.shown
            .retain(|m| m.age < NOTIFICATION_TIME + NOTIFICATION_FADE);
        if let Some(world) = cx.world() {
            let room = NOTIFICATIONS_SHOWN.saturating_sub(self.shown.len());
            for notice in take_notifications(world, room) {
                self.shown.push(Shown {
                    n: self.next,
                    notice,
                    age: Duration::ZERO,
                });
                self.next += 1;
            }
        }
        if self.shown.is_empty() {
            return;
        }
        // A column at the top right, the oldest message at the top.
        let area = Decl::new()
            .key(AREA)
            .row()
            .width(Length::Fraction(1.0))
            .padding(32.0);
        let t = cx.texts();
        s.panel(area, |s| {
            s.panel(Decl::new().grow(1.0), |_| {});
            let list = Decl::new().key(LIST).gap(8.0).width(Length::Units(560.0));
            s.panel(list, |s| {
                for m in &self.shown {
                    let message = Decl::new()
                        .key(Key::Data(m.n))
                        .style("notification")
                        .opacity(notification_opacity(m.age));
                    s.panel(message, |s| {
                        s.label(Decl::new(), &notification_text(t, &m.notice));
                    });
                }
            });
        });
    }
}

#[cfg(test)]
mod tests;
