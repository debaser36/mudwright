//! Quests (ENG-DLG, The quest kind; Quest state; Advancing quests; Journal; Repeatable
//! quests): the `quest` content kind, quest states and the journal as world-state
//! resources, `set_step`, and the per-tick check of step transitions.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{
    Checked, Compiled, CompiledCondition, CompiledEffect, ContentKind, EntityName, Entry, Env,
    Field, FieldType, KindRegistry, LogicRegistry, RunValue, Schema, Type, Value, ValueKind, eval,
};
use mudwright_core::serial_struct;
use mudwright_ecs::{Phase, ScheduleBuilder, World};

use crate::clock::Clock;
use crate::effects::{
    Effect, LogicFns, SharedLogic, WorldEnv, WorldVars, content_effects, queue_effect,
};

/// The quest kind's name.
pub const QUEST_KIND: &str = "quest";

serial_struct! {
    /// One started or finished quest's state: its current step, empty once a finished
    /// quest's end step is gone, and whether it is finished.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct QuestState { pub quest: String, pub step: String, pub finished: bool }
}

serial_struct! {
    /// The states of every quest that isn't "not started", saved under the name `quests`.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct QuestStates { pub quests: Vec<QuestState> }
}

serial_struct! {
    /// A journal entry: the quest, the step, and the in-game time it was entered; its text
    /// is read from current content when shown.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct JournalEntry { pub quest: String, pub step: String, pub day: u64, pub ms: u64 }
}

serial_struct! {
    /// The journal, in the order entries were added, saved under the name `journal`.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Journal { pub entries: Vec<JournalEntry> }
}

impl QuestStates {
    fn get(&self, quest: &str) -> Option<&QuestState> {
        self.quests.iter().find(|q| q.quest == quest)
    }
}

/// One step of a quest, compiled.
#[derive(Debug, Clone)]
pub struct StepDef {
    /// Its ID.
    pub id: String,
    /// Whether entering it finishes the quest.
    pub end: bool,
    /// Its journal text, if it has one.
    pub journal: Option<String>,
    /// The effects queued when the quest enters it.
    pub effects: Vec<CompiledEffect>,
    /// Its step transitions, in list order: a condition and the step it goes to.
    pub next: Vec<(CompiledCondition, String)>,
}

/// One quest, compiled.
#[derive(Debug, Clone)]
pub struct QuestDef {
    /// Its ID.
    pub id: String,
    /// Whether it starts again when a step of it is set once finished.
    pub repeatable: bool,
    /// Its steps.
    pub steps: Vec<StepDef>,
}

impl QuestDef {
    /// A step by ID.
    pub fn step(&self, id: &str) -> Option<&StepDef> {
        self.steps.iter().find(|s| s.id == id)
    }
}

/// The current quest entries, compiled, by ID.
#[derive(Debug, Clone, Default)]
pub struct QuestTable {
    quests: BTreeMap<String, QuestDef>,
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match v.get(key).map(|l| &l.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

impl QuestTable {
    /// The table of the quest entries among validated entries.
    pub fn of<'a>(entries: impl IntoIterator<Item = &'a Checked>) -> Self {
        let mut quests = BTreeMap::new();
        for c in entries.into_iter().filter(|c| c.entry.kind == QUEST_KIND) {
            let condition = |path: &str| {
                c.conditions
                    .iter()
                    .find(|(p, _)| p == path)
                    .map(|(_, cond)| cond.clone())
            };
            let steps = list(&c.entry.fields, "steps")
                .iter()
                .filter_map(|s| {
                    let id = s.get("id")?.as_str()?.to_owned();
                    let effects = c
                        .effects
                        .iter()
                        .find(|(p, _)| *p == format!("steps#{id}.effects"))
                        .map(|(_, e)| e.clone())
                        .unwrap_or_default();
                    let next = list(s, "next")
                        .iter()
                        .enumerate()
                        .filter_map(|(i, t)| {
                            let to = t.get("to")?.as_str()?.to_owned();
                            Some((condition(&format!("steps#{id}.next[{i}].when"))?, to))
                        })
                        .collect();
                    Some(StepDef {
                        end: s.get("end").and_then(Value::as_bool).unwrap_or(false),
                        journal: s.get("journal").and_then(Value::as_str).map(str::to_owned),
                        effects,
                        next,
                        id,
                    })
                })
                .collect();
            let def = QuestDef {
                id: c.entry.id.clone(),
                repeatable: c
                    .entry
                    .fields
                    .get("repeatable")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                steps,
            };
            quests.insert(def.id.clone(), def);
        }
        Self { quests }
    }

    /// A quest by ID.
    pub fn get(&self, id: &str) -> Option<&QuestDef> {
        self.quests.get(id)
    }
}

/// The world resource holding the current quest table.
#[derive(Clone, Default)]
pub struct Quests(pub Arc<QuestTable>);

/// The quests whose step an effect set, with the tick it was set in; transient. Only the
/// current tick's matter, so the check drops older ones and the list stays short.
#[derive(Debug, Clone, Default)]
struct SetIn(Vec<(String, u64)>);

/// The quest kind's check function: a quest has an end step, an end step has no step
/// transitions, and every step transition goes to a step of the quest (ENG-DLG-056).
fn check_quest(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let steps = list(&entry.fields, "steps");
    let ids: BTreeSet<&str> = steps
        .iter()
        .filter_map(|s| s.get("id").and_then(Value::as_str))
        .collect();
    if !steps
        .iter()
        .any(|s| s.get("end").and_then(Value::as_bool) == Some(true))
    {
        let at = entry.fields.get("steps").map_or(0, |s| s.span.start);
        out.push((
            at,
            "the quest has no end step; give one step `end = true`".to_owned(),
        ));
    }
    for s in steps {
        let next = list(s, "next");
        if s.get("end").and_then(Value::as_bool) == Some(true) && !next.is_empty() {
            let at = s.get("next").map_or(s.span.start, |n| n.span.start);
            out.push((at, "an end step can't have step transitions".to_owned()));
        }
        for t in next {
            if let Some(to) = t.get("to")
                && let Some(name) = to.as_str()
                && !ids.contains(name)
            {
                out.push((
                    to.span.start,
                    format!("the step transition goes to `{name}`, which is no step of this quest"),
                ));
            }
        }
    }
    out
}

/// The `quest` kind (ENG-DLG, The quest kind).
pub fn quest_kind() -> ContentKind {
    let next = Schema::new(vec![
        Field::required("when", FieldType::Condition),
        Field::required("to", FieldType::Text),
    ]);
    let step = Schema::new(vec![
        Field::optional("end", FieldType::Bool),
        Field::optional("journal", FieldType::PlayerText),
        Field::optional("effects", FieldType::Effects),
        Field::optional("next", FieldType::List(Box::new(FieldType::Table(next)))),
    ]);
    ContentKind {
        name: QUEST_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::required("title", FieldType::PlayerText),
            Field::optional("repeatable", FieldType::Bool),
            Field::required("steps", FieldType::SubEntries(step)),
        ]),
        cook_version: 1,
        check: Some(Arc::new(check_quest)),
    }
}

/// Registers the `quest` kind.
pub fn register_quest_kind(kinds: &mut KindRegistry) {
    kinds.register(quest_kind());
}

/// Enters a step: the quest's state, a journal entry if the step has journal text, and the
/// step's effects, returned for the caller to queue.
fn enter(world: &World, quest: &QuestDef, step: &StepDef) -> Vec<Effect> {
    if let Some(mut states) = world.try_resource_mut::<QuestStates>() {
        let state = QuestState {
            quest: quest.id.clone(),
            step: step.id.clone(),
            finished: step.end,
        };
        match states.quests.iter_mut().find(|q| q.quest == quest.id) {
            Some(q) => *q = state,
            None => states.quests.push(state),
        }
    }
    if step.journal.is_some()
        && let Some(mut journal) = world.try_resource_mut::<Journal>()
    {
        let clock = world.try_resource::<Clock>().map(|c| *c);
        journal.entries.push(JournalEntry {
            quest: quest.id.clone(),
            step: step.id.clone(),
            day: clock.map_or(0, |c| c.day),
            ms: clock.map_or(0, |c| c.ms),
        });
    }
    match world.try_resource::<SharedLogic>() {
        Some(fns) => content_effects(&format!("quest:{}", quest.id), &step.effects, &fns.0),
        None => Vec::new(),
    }
}

/// Sets a quest's step, as `set_step` does, and returns the step's effects to queue. A
/// quest that isn't started starts; one already at the step, or finished and not
/// repeatable, is left alone with a debug entry; a finished repeatable quest starts again
/// with its journal entries removed. Its variables are never touched.
pub fn set_step(world: &World, quest: &str, step: &str) -> Vec<Effect> {
    let Some(table) = world.try_resource::<Quests>().map(|q| q.0.clone()) else {
        return Vec::new();
    };
    let Some((def, step_def)) = table.get(quest).and_then(|q| Some((q, q.step(step)?))) else {
        log::warn!("`set_step` names `{quest}#{step}`, which is no quest step");
        return Vec::new();
    };
    let current = world
        .try_resource::<QuestStates>()
        .and_then(|s| s.get(quest).cloned());
    match current {
        Some(s) if s.finished && !def.repeatable => {
            log::debug!("`set_step({quest}#{step})` does nothing: the quest is finished");
            return Vec::new();
        }
        Some(s) if s.finished => {
            if let Some(mut journal) = world.try_resource_mut::<Journal>() {
                journal.entries.retain(|e| e.quest != quest);
            }
        }
        Some(s) if s.step == step => {
            log::debug!("`set_step({quest}#{step})` does nothing: the quest is at that step");
            return Vec::new();
        }
        _ => {}
    }
    if let Some(mut set_in) = world.try_resource_mut::<SetIn>() {
        let tick = world.tick();
        set_in.0.retain(|(_, t)| *t >= tick);
        set_in.0.push((quest.to_owned(), tick));
    }
    enter(world, def, step_def)
}

/// Conditions read through the world, with the variables borrowed once for a whole check:
/// evaluating a condition changes nothing. The last variable read is kept, since one
/// step's transitions often read the same one.
struct CheckEnv<'w> {
    world: WorldEnv<'w>,
    vars: Option<std::cell::Ref<'w, WorldVars>>,
    last: std::cell::RefCell<(String, RunValue)>,
}

impl Env for CheckEnv<'_> {
    fn query(&self, index: usize, args: &[RunValue]) -> RunValue {
        self.world.query(index, args)
    }
    fn var(&self, full_name: &str) -> RunValue {
        let mut last = self.last.borrow_mut();
        if !last.0.is_empty() && last.0 == full_name {
            return last.1.clone();
        }
        let v = self
            .vars
            .as_ref()
            .and_then(|v| v.0.get(full_name).cloned())
            .unwrap_or(RunValue::Bool(false));
        // The name's buffer is reused, so a check allocates nothing for it.
        last.0.clear();
        last.0.push_str(full_name);
        last.1 = v.clone();
        v
    }
    fn kind_name(&self, name: &str) -> RunValue {
        self.world.kind_name(name)
    }
    fn named(&self, id: &str) -> Option<&Compiled> {
        self.world.named(id)
    }
    fn entity(&self, name: &EntityName) -> RunValue {
        self.world.entity(name)
    }
}

/// The per-tick check: every started quest whose step no effect set in this tick takes the
/// first step transition of its current step whose condition holds, and at most one. Every
/// condition is evaluated against the states from before this tick's transitions.
fn transitions(world: &World, cx: &mudwright_ecs::Context<'_>) {
    let (Some(table), Some(fns)) = (
        world.try_resource::<Quests>().map(|q| q.0.clone()),
        world.try_resource::<SharedLogic>().map(|l| l.0.clone()),
    ) else {
        return;
    };
    let tick = world.tick();
    let taken: Vec<(&QuestDef, &StepDef)> = {
        let Some(states) = world.try_resource::<QuestStates>() else {
            return;
        };
        let set_in: Vec<String> = match world.try_resource_mut::<SetIn>() {
            Some(mut s) => {
                s.0.retain(|(_, t)| *t >= tick);
                s.0.iter().map(|(q, _)| q.clone()).collect()
            }
            None => Vec::new(),
        };
        let env = CheckEnv {
            world: WorldEnv::new(world, &fns),
            vars: world.try_resource::<WorldVars>(),
            last: std::cell::RefCell::new((String::new(), RunValue::Bool(false))),
        };
        states
            .quests
            .iter()
            .filter(|q| !q.finished)
            .filter(|q| !set_in.contains(&q.quest))
            .filter_map(|q| {
                let def = table.get(&q.quest)?;
                let (_, to) = def
                    .step(&q.step)?
                    .next
                    .iter()
                    .find(|(cond, _)| eval(&cond.tree, &env) == RunValue::Bool(true))?;
                Some((def, def.step(to)?))
            })
            .collect()
    };
    for (def, to) in taken {
        for effect in enter(world, def, to) {
            queue_effect(world, cx, effect);
        }
    }
}

/// Registers quest states and the journal as world-state resources, the quest table, and
/// the check of step transitions, one system in the tick phase.
pub fn register_quests(world: &mut World, schedule: &mut ScheduleBuilder) {
    world.register_serial_resource("quests", QuestStates::default());
    world.register_serial_resource("journal", Journal::default());
    world.insert_resource(Quests::default());
    world.insert_resource(SetIn::default());
    schedule
        .add(Phase::Tick, "quest_transitions", |world, cx| {
            transitions(world, cx);
        })
        .counts_toward(mudwright_core::BudgetRow::ContentLogic);
}

/// Sets the quest table, as loading content does.
pub fn set_quests(world: &World, table: Arc<QuestTable>) {
    if let Some(mut q) = world.try_resource_mut::<Quests>() {
        q.0 = table;
    }
}

/// Resolves quest states and the journal against the current quest table, as loading a
/// save and hot reload do: a started quest whose step is gone is not started again, a
/// finished one whose end step is gone stays finished with no known outcome, and journal
/// entries of gone steps are dropped. Returns a warning for each.
pub fn resolve_quests(world: &World) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(table) = world.try_resource::<Quests>().map(|q| q.0.clone()) else {
        return warnings;
    };
    let exists = |quest: &str, step: &str| table.get(quest).and_then(|q| q.step(step)).is_some();
    if let Some(mut states) = world.try_resource_mut::<QuestStates>() {
        states.quests.retain_mut(|s| {
            if s.step.is_empty() || exists(&s.quest, &s.step) {
                return true;
            }
            if s.finished {
                warnings.push(format!(
                    "the finished quest `{}` ended at the step `{}`, which no longer exists; it stays finished with no known outcome",
                    s.quest, s.step
                ));
                s.step.clear();
                true
            } else {
                warnings.push(format!(
                    "the quest `{}` was at the step `{}`, which no longer exists; it is not started again",
                    s.quest, s.step
                ));
                false
            }
        });
    }
    if let Some(mut journal) = world.try_resource_mut::<Journal>() {
        journal.entries.retain(|e| {
            let keep = exists(&e.quest, &e.step);
            if !keep {
                warnings.push(format!(
                    "the journal entry of `{}#{}` is dropped: that step no longer exists",
                    e.quest, e.step
                ));
            }
            keep
        });
    }
    warnings
}

/// Applies a changed quest table, as hot reload does, and resolves running state against
/// it. Returns the warnings.
pub fn reload_quests(world: &World, table: Arc<QuestTable>) -> Vec<String> {
    set_quests(world, table);
    resolve_quests(world)
}

/// A journal entry as the journal screen shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalLine {
    /// The quest.
    pub quest: String,
    /// The step.
    pub step: String,
    /// The in-game day and clock milliseconds into it when the step was entered.
    pub day: u64,
    /// See `day`.
    pub ms: u64,
    /// The step's current journal text, in the default language.
    pub text: String,
}

/// The journal query: the entries in the order they were added, each with its step's
/// current text.
pub fn journal(world: &World) -> Vec<JournalLine> {
    let table = world
        .try_resource::<Quests>()
        .map(|q| q.0.clone())
        .unwrap_or_default();
    let Some(journal) = world.try_resource::<Journal>() else {
        return Vec::new();
    };
    journal
        .entries
        .iter()
        .map(|e| JournalLine {
            quest: e.quest.clone(),
            step: e.step.clone(),
            day: e.day,
            ms: e.ms,
            text: table
                .get(&e.quest)
                .and_then(|q| q.step(&e.step))
                .and_then(|s| s.journal.clone())
                .unwrap_or_default(),
        })
        .collect()
}

fn state_of(world: &World, quest: &str) -> Option<QuestState> {
    world
        .try_resource::<QuestStates>()
        .and_then(|s| s.get(quest).cloned())
}

/// Registers `quest_at`, `quest_started`, `quest_finished`, and `set_step`.
pub fn register_quest_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    logic.query(
        "quest_at",
        vec![Type::SubEntry(QUEST_KIND.to_owned())],
        Type::Bool,
    );
    fns.queries.push(Rc::new(|world, args| {
        RunValue::Bool(match args.first() {
            Some(RunValue::SubEntry(_, quest, step)) => {
                state_of(world, quest).is_some_and(|s| !s.step.is_empty() && s.step == *step)
            }
            _ => false,
        })
    }));
    for (name, finished) in [("quest_started", false), ("quest_finished", true)] {
        logic.query(name, vec![Type::Entry(QUEST_KIND.to_owned())], Type::Bool);
        fns.queries.push(Rc::new(move |world, args| {
            RunValue::Bool(match args.first() {
                Some(RunValue::Entry(_, quest)) => {
                    state_of(world, quest).is_some_and(|s| s.finished == finished)
                }
                _ => false,
            })
        }));
    }
    logic.effect("set_step", vec![Type::SubEntry(QUEST_KIND.to_owned())]);
    fns.effects.push(Rc::new(|args, cx| {
        if let Some(RunValue::SubEntry(_, quest, step)) = args.first() {
            for effect in set_step(cx.world, quest, step) {
                cx.queue(effect);
            }
        }
    }));
}

#[cfg(test)]
mod tests;
