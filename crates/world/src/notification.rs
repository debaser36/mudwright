//! The notification queue (ENG-UI, Notifications): short messages that engine code, game
//! code, and the `notify` effect post, waiting in the world until the notification overlay
//! takes them, since the world layer can't call screens. The queue is transient: a save
//! drops it, and a new world starts with it empty.

use std::collections::VecDeque;
use std::rc::Rc;

use mudwright_content::{LogicRegistry, RunValue, Type};
use mudwright_ecs::World;

use crate::effects::LogicFns;

/// The engine's content kind whose entries hold the messages that code shows (ENG-LOC, Text
/// keys); the `notify` effect names one.
pub use mudwright_content::TEXT_KIND;

/// The most messages that wait for the overlay; a message posted while this many wait is
/// dropped with a warning.
pub const NOTIFICATION_LIMIT: usize = 64;

/// A value passed to a message for its placeholders (ENG-LOC, Message syntax).
#[derive(Debug, Clone, PartialEq)]
pub enum Passed {
    /// A whole number, such as a count.
    Int(i64),
    /// A number with a fraction.
    Float(f64),
    /// A name, such as one a select picks by.
    Name(String),
}

/// A posted message: its text key and the values passed to it by name.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The text key, such as `text.journal_updated`.
    pub key: String,
    /// The passed values, by name.
    pub values: Vec<(String, Passed)>,
}

impl Notice {
    /// A message without values.
    pub fn new(key: &str) -> Self {
        Self {
            key: key.to_owned(),
            values: Vec::new(),
        }
    }

    /// The same message with one more passed value.
    pub fn value(mut self, name: &str, value: Passed) -> Self {
        self.values.push((name.to_owned(), value));
        self
    }
}

/// The world resource holding the messages that wait for the notification overlay, oldest
/// first.
#[derive(Debug, Default)]
pub struct Notifications {
    waiting: VecDeque<Notice>,
    /// Whether a dropped message was reported.
    warned: bool,
}

impl Notifications {
    /// Adds a message after those waiting; while [`NOTIFICATION_LIMIT`] wait, it is dropped,
    /// with one warning per world.
    pub fn post(&mut self, notice: Notice) {
        if self.waiting.len() < NOTIFICATION_LIMIT {
            self.waiting.push_back(notice);
        } else if !std::mem::replace(&mut self.warned, true) {
            log::warn!(
                "{NOTIFICATION_LIMIT} notifications are waiting, so `{}` and later ones are \
                 dropped",
                notice.key
            );
        }
    }

    /// Takes up to `n` of the waiting messages, oldest first.
    pub fn take(&mut self, n: usize) -> Vec<Notice> {
        let n = n.min(self.waiting.len());
        self.waiting.drain(..n).collect()
    }

    /// The waiting messages, oldest first.
    pub fn waiting(&self) -> impl ExactSizeIterator<Item = &Notice> {
        self.waiting.iter()
    }
}

/// Gives the world its empty notification queue.
pub fn install_notifications(world: &mut World) {
    world.insert_resource(Notifications::default());
}

/// Posts a message for the notification overlay, as the `notify` effect does. A world
/// without the queue shows nothing, with a warning.
pub fn notify(world: &World, notice: Notice) {
    match world.try_resource_mut::<Notifications>() {
        Some(mut queue) => queue.post(notice),
        None => log::warn!(
            "the world has no notification queue, so `{}` is dropped",
            notice.key
        ),
    }
}

/// Takes up to `n` of the messages waiting in the world, oldest first, for the notification
/// overlay; none from a world without the queue.
pub fn take_notifications(world: &World, n: usize) -> Vec<Notice> {
    world
        .try_resource_mut::<Notifications>()
        .map_or_else(Vec::new, |mut queue| queue.take(n))
}

/// Registers ENG-UI's `notify(key)` effect, which posts the message of a `text` entry, by its
/// text key `text.<entry>`.
pub(crate) fn register_notification_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    logic.effect("notify", vec![Type::Entry(TEXT_KIND.to_owned())]);
    fns.effects.push(Rc::new(|args, cx| {
        if let Some(RunValue::Entry(_, id)) = args.first() {
            notify(cx.world, Notice::new(&format!("text.{id}")));
        }
    }));
}

#[cfg(test)]
mod tests;
