//! Events: one queue per registered event type, read through a cursor per reader
//! (ENG-CORE, Events).

use std::any::Any;
use std::cell::{Ref, RefCell};
use std::collections::VecDeque;

/// The most events a queue holds of one type; beyond it the oldest are dropped
/// (ENG-CORE-066).
pub const EVENT_LIMIT: usize = 65_536;

/// The events of one type, each with the tick it counts as sent in.
pub(crate) struct EventQueue<E> {
    name: &'static str,
    events: VecDeque<(u64, E)>,
    /// The absolute index of `events[0]`; readers' cursors are absolute indices.
    start: u64,
    warned: bool,
}

impl<E> EventQueue<E> {
    pub(crate) fn new(name: &'static str) -> Self {
        Self {
            name,
            events: VecDeque::new(),
            start: 0,
            warned: false,
        }
    }

    pub(crate) fn name(&self) -> &'static str {
        self.name
    }

    fn end(&self) -> u64 {
        self.start + self.events.len() as u64
    }

    pub(crate) fn push(&mut self, tick: u64, event: E) {
        if self.events.len() == EVENT_LIMIT {
            self.events.pop_front();
            self.start += 1;
            if !std::mem::replace(&mut self.warned, true) {
                log::warn!(
                    "event queue `{}` is full at {EVENT_LIMIT} events; the oldest are dropped",
                    self.name
                );
            }
        }
        self.events.push_back((tick, event));
    }

    /// The position of a reader's first unread event: a new reader starts at the oldest
    /// event in the queue, and a cursor behind the queue's start catches up to it.
    fn first_unread(&self, cursor: Option<u64>) -> u64 {
        cursor.map_or(self.start, |c| c.max(self.start))
    }
}

/// A queue without its event type, for the upkeep and world replacement.
pub(crate) trait ErasedQueue {
    /// Drops the events sent before `tick`.
    fn upkeep(&self, tick: u64);
    /// Drops every event; readers' cursors then sit at its end.
    fn clear(&self);
    fn len(&self) -> usize;
    fn as_any(&self) -> &dyn Any;
}

impl<E: 'static> ErasedQueue for RefCell<EventQueue<E>> {
    fn upkeep(&self, tick: u64) {
        let mut queue = self.borrow_mut();
        while queue.events.front().is_some_and(|&(sent, _)| sent < tick) {
            queue.events.pop_front();
            queue.start += 1;
        }
    }

    fn clear(&self) {
        let mut queue = self.borrow_mut();
        queue.start = queue.end();
        queue.events.clear();
    }

    fn len(&self) -> usize {
        self.borrow().events.len()
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The events one read returned, oldest first. Holds the queue's borrow: sending an event of
/// this type while it is live panics.
pub struct Events<'w, E> {
    queue: Ref<'w, EventQueue<E>>,
    skip: usize,
}

impl<'w, E> Events<'w, E> {
    /// Reads the queue for a reader at `cursor` (`None` for a new reader) and returns the
    /// unread events with the reader's new cursor, the end of the queue.
    pub(crate) fn read(queue: Ref<'w, EventQueue<E>>, cursor: Option<u64>) -> (Self, u64) {
        let skip = usize::try_from(queue.first_unread(cursor) - queue.start).unwrap_or(0);
        let end = queue.end();
        (Self { queue, skip }, end)
    }

    /// The events, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &E> {
        self.queue.events.iter().skip(self.skip).map(|(_, e)| e)
    }

    /// The number of events.
    pub fn len(&self) -> usize {
        self.queue.events.len() - self.skip
    }

    /// Whether the read returned no event.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
