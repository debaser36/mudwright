//! Actions and action sets, registered by the game in code (ENG-PLAT, Bindings; Action sets).

/// A registered action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActionId(pub(crate) u32);

impl ActionId {
    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// A registered action set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ActionSetId(pub(crate) u32);

impl ActionSetId {
    /// The engine's own set, which every state enables, ranked before all other sets.
    pub const ENGINE: Self = Self(0);

    pub(crate) fn index(self) -> usize {
        self.0 as usize
    }
}

/// The range a 1D axis action declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AxisRange {
    /// −1 to 1.
    Signed,
    /// 0 to 1.
    Positive,
}

/// An action's value type (ENG-PLAT, Bindings).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ValueType {
    /// Down or not, edges since the previous tick, and the held count.
    Button,
    /// One value in the declared range.
    Axis1(AxisRange),
    /// A vector of length at most 1.
    Axis2,
    /// The sum of motion since the previous tick.
    Delta2,
}

#[derive(Debug, Clone)]
pub(crate) struct ActionInfo {
    pub name: String,
    pub set: ActionSetId,
    pub value_type: ValueType,
    pub repeats: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct SetInfo {
    pub name: String,
    pub actions: Vec<ActionId>,
}

/// The registered actions and action sets. Registering a duplicate name is a bug and panics.
#[derive(Debug, Clone)]
pub struct ActionRegistry {
    pub(crate) sets: Vec<SetInfo>,
    pub(crate) actions: Vec<ActionInfo>,
}

impl Default for ActionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ActionRegistry {
    /// The name of the engine's action set.
    pub const ENGINE_SET: &'static str = "engine";

    /// A registry holding only the engine's action set, still empty.
    pub fn new() -> Self {
        Self {
            sets: vec![SetInfo {
                name: Self::ENGINE_SET.to_owned(),
                actions: Vec::new(),
            }],
            actions: Vec::new(),
        }
    }

    /// Registers an action set.
    pub fn add_set(&mut self, name: &str) -> ActionSetId {
        assert!(
            self.set(name).is_none(),
            "action set `{name}` registered twice"
        );
        let id = ActionSetId(u32::try_from(self.sets.len()).expect("too many action sets"));
        self.sets.push(SetInfo {
            name: name.to_owned(),
            actions: Vec::new(),
        });
        id
    }

    /// Registers an action in a set. `repeats` makes it receive key repeats on screen reads
    /// (ENG-PLAT, Key repeat).
    pub fn add_action(
        &mut self,
        set: ActionSetId,
        name: &str,
        value_type: ValueType,
        repeats: bool,
    ) -> ActionId {
        assert!(
            self.action(set, name).is_none(),
            "action `{name}` registered twice in set `{}`",
            self.set_name(set)
        );
        let id = ActionId(u32::try_from(self.actions.len()).expect("too many actions"));
        self.actions.push(ActionInfo {
            name: name.to_owned(),
            set,
            value_type,
            repeats,
        });
        self.sets[set.index()].actions.push(id);
        id
    }

    /// The set registered under `name`.
    pub fn set(&self, name: &str) -> Option<ActionSetId> {
        self.sets
            .iter()
            .position(|s| s.name == name)
            .map(|i| ActionSetId(i as u32))
    }

    /// The action registered under `name` in `set`.
    pub fn action(&self, set: ActionSetId, name: &str) -> Option<ActionId> {
        self.sets[set.index()]
            .actions
            .iter()
            .copied()
            .find(|a| self.actions[a.index()].name == name)
    }

    /// A set's name.
    pub fn set_name(&self, set: ActionSetId) -> &str {
        &self.sets[set.index()].name
    }

    /// An action's name.
    pub fn action_name(&self, action: ActionId) -> &str {
        &self.actions[action.index()].name
    }

    /// The set an action belongs to.
    pub fn set_of(&self, action: ActionId) -> ActionSetId {
        self.actions[action.index()].set
    }

    /// An action's value type.
    pub fn value_type(&self, action: ActionId) -> ValueType {
        self.actions[action.index()].value_type
    }

    /// Whether an action receives key repeats.
    pub fn repeats(&self, action: ActionId) -> bool {
        self.actions[action.index()].repeats
    }

    /// The actions of a set, in registration order.
    pub fn actions_of(&self, set: ActionSetId) -> &[ActionId] {
        &self.sets[set.index()].actions
    }

    /// The number of registered actions.
    pub fn action_count(&self) -> usize {
        self.actions.len()
    }

    /// The number of registered sets, the engine's included.
    pub fn set_count(&self) -> usize {
        self.sets.len()
    }
}
