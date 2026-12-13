//! Message globals' values (ENG-LOC, Message syntax): the game registers each one's name with
//! a function that reads its current value from world state, and messages read the values
//! through [`GlobalValues`] without their callers passing them. The content crate's formatter
//! sees only the values, never the world.

use std::rc::Rc;

use mudwright_content::{Arg, LogicRegistry, Number, Values};
use mudwright_ecs::World;

use crate::effects::{LogicFns, SharedLogic};

/// A message global's value: a number, or one of its fixed list of names.
#[derive(Debug, Clone, PartialEq)]
pub enum GlobalValue {
    /// A number, which plurals select by.
    Number(Number),
    /// A name, which selects select by.
    Name(String),
}

/// Reads a message global's current value from world state; `None` when it has none, which
/// shows the message as a missing value does (ENG-LOC, Failures).
pub type MessageGlobalFn = Rc<dyn Fn(&World) -> Option<GlobalValue>>;

/// Registers a message global: its name, which content may read, and the function that reads
/// its value. A duplicate name, or more than 16 globals, is a bug and panics.
pub fn register_message_global(
    logic: &mut LogicRegistry,
    fns: &mut LogicFns,
    name: &str,
    read: impl Fn(&World) -> Option<GlobalValue> + 'static,
) {
    logic.message_global(name);
    fns.message_globals.push((name.to_owned(), Rc::new(read)));
}

/// The message globals' values at one moment. A dialogue line holds those of the moment it
/// started, so a global that changes during the line doesn't change it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GlobalValues(Vec<(String, GlobalValue)>);

impl GlobalValues {
    /// Values given by name, for tests and callers that hold them already.
    pub fn of(values: Vec<(String, GlobalValue)>) -> Self {
        Self(values)
    }
}

impl Values for GlobalValues {
    fn get(&self, name: &str) -> Option<Arg<'_>> {
        self.0
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| match v {
                GlobalValue::Number(n) => Arg::Number(*n),
                GlobalValue::Name(s) => Arg::Text(s),
            })
    }
}

/// The registered message globals' current values, read from the world through the logic it
/// holds; none without it.
pub fn message_globals(world: &World) -> GlobalValues {
    let Some(fns) = world.try_resource::<SharedLogic>().map(|l| l.0.clone()) else {
        return GlobalValues::default();
    };
    GlobalValues(
        fns.message_globals
            .iter()
            .filter_map(|(name, read)| Some((name.clone(), read(world)?)))
            .collect(),
    )
}

#[cfg(test)]
mod tests;
