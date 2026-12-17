//! Effects: queued by systems and applied first in, first out at the end of the phase that
//! queued them; effects queued while effects apply wait for the next tick's pre-tick phase
//! (ENG-ARCH, Logic in content).

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{CONDITION_KIND, Checked, Compiled, CompiledEffect, Env, RunValue, eval};
use mudwright_ecs::{Commands, Context, Phase, PhaseEdge, PhaseHook, World};

/// More deferred effects than this applied in one tick draws a warning (ENG-ARCH-035).
pub const DEFERRED_WARNING: usize = 1_000;
/// The deferred-effect queue holds at most this many (ENG-ARCH-038).
pub const DEFERRED_LIMIT: usize = 100_000;

type Apply = Box<dyn FnOnce(&mut EffectCx<'_, '_>)>;

/// One queued effect: what applies it, and the entry it comes from, for the limits'
/// messages.
pub struct Effect {
    entry: Arc<str>,
    name: Arc<str>,
    apply: Apply,
    /// Its parameters as a value, for an effect of a registered type, so a save can hold it.
    params: Option<mudwright_core::serial::Value>,
}

impl Effect {
    /// An effect of an entry, by its effect type's name. Pass shared names to effects that
    /// queue many copies, so each copy costs no allocation for them.
    pub fn new(
        entry: impl Into<Arc<str>>,
        name: impl Into<Arc<str>>,
        apply: impl FnOnce(&mut EffectCx<'_, '_>) + 'static,
    ) -> Self {
        Self {
            entry: entry.into(),
            name: name.into(),
            apply: Box::new(apply),
            params: None,
        }
    }

    /// An effect of a registered type with typed parameters, which a save can hold: an
    /// entity parameter is a persistent ID, so no runtime entity ID reaches a save
    /// (ENG-SAVE-041, ENG-SAVE-079).
    pub fn typed<P: mudwright_core::serial::Serial + 'static>(
        entry: impl Into<Arc<str>>,
        name: &'static str,
        params: P,
        apply: fn(&P, &mut EffectCx<'_, '_>),
    ) -> Self {
        let value = params.to_value();
        let mut e = Self::new(entry, name, move |cx: &mut EffectCx<'_, '_>| {
            apply(&params, cx)
        });
        e.params = Some(value);
        e
    }

    /// The entry it comes from.
    pub fn entry(&self) -> &str {
        &self.entry
    }
}

/// What an effect sees while it applies: the world, the phase's commands, and a queue for
/// effects it starts, which wait for the next tick.
pub struct EffectCx<'a, 'c> {
    /// The world, shared; resources change through their cells.
    pub world: &'a World,
    /// Structural changes, applied at the phase's flush after the systems' commands.
    pub commands: &'a mut Commands<'c>,
    deferral: &'a mut Deferral,
    entry: Arc<str>,
}

/// Effects deferred by one batch, within the room the deferred queue has left.
struct Deferral {
    room: usize,
    kept: Vec<(Arc<str>, Effect)>,
    dropped: BTreeMap<Arc<str>, usize>,
}

impl EffectCx<'_, '_> {
    /// The entry the effect comes from, such as `dialogue:<id>`.
    pub fn entry(&self) -> &str {
        &self.entry
    }

    /// Queues an effect from this one: it is deferred to the pre-tick phase of the next
    /// tick that runs, or dropped if the deferred queue is full (ENG-ARCH-038).
    pub fn queue(&mut self, effect: Effect) {
        if self.deferral.kept.len() < self.deferral.room {
            self.deferral.kept.push((self.entry.clone(), effect));
        } else {
            *self.deferral.dropped.entry(self.entry.clone()).or_default() += 1;
        }
    }
}

/// The world resource holding queued and deferred effects.
#[derive(Default)]
pub struct EffectQueue {
    phase: Vec<Effect>,
    deferred: VecDeque<(Arc<str>, Effect)>,
    warned: BTreeSet<String>,
    dropped_reported: BTreeSet<String>,
    largest: usize,
    reports: Vec<String>,
}

impl EffectQueue {
    /// Effects deferred to the next tick.
    pub fn deferred_len(&self) -> usize {
        self.deferred.len()
    }

    /// The most effects the deferred queue has held.
    pub fn largest(&self) -> usize {
        self.largest
    }

    /// The warnings and errors the limits produced, as logged.
    pub fn reports(&self) -> &[String] {
        &self.reports
    }

    /// Drops the queued and deferred effects, as unloading the world does (ENG-LOOP-036).
    pub fn clear(&mut self) {
        self.phase.clear();
        self.deferred.clear();
    }
}

/// Installs the effect queue and the UI command queue: their resources, the hook that
/// applies queued effects at the end of each tick phase and deferred ones at the start of
/// pre-tick, and the hook that applies the queued UI commands after them, before pre-tick's
/// first system (ENG-LOOP, Pre-tick queue).
pub fn install_effects(world: &mut World, schedule: &mut mudwright_ecs::ScheduleBuilder) {
    world.insert_resource(EffectQueue::default());
    schedule.add_phase_hook(effects_hook());
    crate::ui_commands::install_ui_commands(world, schedule);
}

/// Queues an effect from a system, applied at the end of its phase (ENG-ARCH-039).
///
/// # Panics
///
/// In a render-extract system, naming the system and the effect: render-extract runs once
/// per frame, so a change it made would depend on the frame rate (ENG-ARCH-044).
pub fn queue_effect(world: &World, cx: &Context<'_>, effect: Effect) {
    assert!(
        cx.phase() != Phase::RenderExtract,
        "the render-extract system `{}` queued the effect `{}` of `{}`; render-extract changes no simulation state",
        cx.system(),
        effect.name,
        effect.entry
    );
    world.resource_mut::<EffectQueue>().phase.push(effect);
}

fn apply_all(world: &World, commands: &mut Commands<'_>, effects: Vec<(Arc<str>, Effect)>) {
    let room = DEFERRED_LIMIT.saturating_sub(world.resource::<EffectQueue>().deferred.len());
    let mut deferral = Deferral {
        room,
        kept: Vec::new(),
        dropped: BTreeMap::new(),
    };
    for (_, effect) in effects {
        let mut cx = EffectCx {
            world,
            commands,
            deferral: &mut deferral,
            entry: effect.entry.clone(),
        };
        (effect.apply)(&mut cx);
    }
    defer(world, deferral);
}

/// Adds a batch's deferred effects to the queue; for the ones dropped because it was full,
/// an error names the entry that queued the most, once per entry and process run.
fn defer(world: &World, deferral: Deferral) {
    let mut q = world.resource_mut::<EffectQueue>();
    q.deferred.extend(deferral.kept);
    q.largest = q.largest.max(q.deferred.len());
    // Ties name the first entry in ID order.
    if let Some((entry, n)) = deferral
        .dropped
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
        .map(|(e, n)| (e.to_string(), *n))
        && q.dropped_reported.insert(entry.clone())
    {
        let message = format!(
            "the deferred-effect queue is full ({DEFERRED_LIMIT}): {n} effects queued by `{entry}` were dropped"
        );
        log::error!("{message}");
        q.reports.push(message);
    }
}

fn effects_hook() -> PhaseHook {
    Box::new(|world, commands, phase, edge| {
        if phase == Phase::RenderExtract {
            return;
        }
        let batch: Vec<(Arc<str>, Effect)> = match (phase, edge) {
            (Phase::PreTick, PhaseEdge::Start) => {
                let deferred: Vec<(Arc<str>, Effect)> = world
                    .resource_mut::<EffectQueue>()
                    .deferred
                    .drain(..)
                    .collect();
                if deferred.len() > DEFERRED_WARNING {
                    let mut by: BTreeMap<&Arc<str>, usize> = BTreeMap::new();
                    for (e, _) in &deferred {
                        *by.entry(e).or_default() += 1;
                    }
                    if let Some((entry, n)) = by
                        .iter()
                        .max_by(|a, b| a.1.cmp(b.1).then(b.0.cmp(a.0)))
                        .map(|(e, n)| (e.to_string(), *n))
                    {
                        let mut q = world.resource_mut::<EffectQueue>();
                        if q.warned.insert(entry.clone()) {
                            let message = format!(
                                "{} deferred effects applied in one tick, {n} queued by `{entry}`: a chain of effects keeps growing",
                                deferred.len()
                            );
                            log::warn!("{message}");
                            q.reports.push(message);
                        }
                    }
                }
                deferred
            }
            (_, PhaseEdge::End) => {
                let queued = std::mem::take(&mut world.resource_mut::<EffectQueue>().phase);
                queued.into_iter().map(|e| (e.entry.clone(), e)).collect()
            }
            _ => return,
        };
        apply_all(world, commands, batch);
    })
}

/// Applies an effect chosen in the UI at once, as in a state that runs no ticks; what it
/// queues waits for the next tick (ENG-ARCH, Logic in content).
pub fn apply_ui(world: &mut World, effect: Effect) {
    world.with_commands(|world, commands| {
        apply_all(world, commands, vec![(effect.entry.clone(), effect)]);
    });
}

/// The values of world-state variables, by full name. ENG-SAVE stores them; this is the
/// store effects write and conditions read.
#[derive(Debug, Default, Clone)]
pub struct WorldVars(pub BTreeMap<String, RunValue>);

/// The world resource holding the active content's named conditions by ID. Content uses them
/// by name, so one a mod replaces changes for every entry that uses it (ENG-DATA-053).
#[derive(Debug, Default, Clone)]
pub struct NamedConditions(pub Arc<BTreeMap<String, Compiled>>);

impl NamedConditions {
    /// The named conditions among validated entries.
    pub fn of<'a>(entries: impl IntoIterator<Item = &'a Checked>) -> Self {
        let named = entries
            .into_iter()
            .filter(|c| c.entry.kind == CONDITION_KIND)
            .filter_map(|c| {
                let (_, when) = c.conditions.iter().find(|(path, _)| path == "when")?;
                Some((c.entry.id.clone(), when.tree.clone()))
            })
            .collect();
        Self(Arc::new(named))
    }
}

/// An effect type's implementation: its evaluated arguments, and the effect's context.
pub type EffectFn = Rc<dyn Fn(&[RunValue], &mut EffectCx<'_, '_>)>;
/// A query function's implementation.
pub type QueryFn = Rc<dyn Fn(&World, &[RunValue]) -> RunValue>;

/// The implementations of the registered query functions and effect types, in their
/// registration order (ENG-ARCH-009). They run on the main thread.
#[derive(Default, Clone)]
pub struct LogicFns {
    /// Query functions.
    pub queries: Vec<QueryFn>,
    /// Effect types.
    pub effects: Vec<EffectFn>,
    /// Message globals' names and readers (ENG-LOC, Message syntax).
    pub message_globals: Vec<(String, crate::message_global::MessageGlobalFn)>,
}

/// A deferred effect as a save holds it: its type, the entry that queued it, and its
/// parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedEffect {
    /// The effect type's registered name.
    pub name: String,
    /// The entry it comes from.
    pub entry: String,
    /// Its parameters.
    pub params: mudwright_core::serial::Value,
}

type Rebuild = Rc<dyn Fn(&str, &mudwright_core::serial::Value) -> Option<Effect>>;

/// The registered effect types with typed parameters: each one's parameter type, and how to
/// rebuild a queued effect from a save.
#[derive(Default, Clone)]
pub struct EffectTypes {
    types: BTreeMap<String, (mudwright_core::serial::FieldType, Rebuild)>,
}

impl EffectTypes {
    /// Registers an effect type by name, with its parameters' type and implementation.
    pub fn register<P: mudwright_core::serial::Serial + 'static>(
        &mut self,
        name: &'static str,
        apply: fn(&P, &mut EffectCx<'_, '_>),
    ) {
        let rebuild: Rebuild = Rc::new(move |entry, value| {
            P::from_value(value).map(|p| Effect::typed(entry.to_owned(), name, p, apply))
        });
        self.types
            .insert(name.to_owned(), (P::field_type(), rebuild));
    }

    /// Every type's name and parameter type, for a save's schema table.
    pub fn schema(&self) -> Vec<(String, mudwright_core::serial::FieldType)> {
        self.types
            .iter()
            .map(|(n, (t, _))| (n.clone(), t.clone()))
            .collect()
    }

    /// Rebuilds a saved effect, if its type is registered and its parameters fit.
    pub fn rebuild(&self, saved: &SavedEffect) -> Option<Effect> {
        let (_, rebuild) = self.types.get(&saved.name)?;
        rebuild(&saved.entry, &saved.params)
    }
}

impl EffectQueue {
    /// The deferred effects a save holds, in order: those of registered types. An effect
    /// without saved parameters is internal to the engine and isn't saved.
    pub fn saved_deferred(&self) -> Vec<SavedEffect> {
        self.deferred
            .iter()
            .filter_map(|(_, e)| {
                e.params.as_ref().map(|p| SavedEffect {
                    name: e.name.to_string(),
                    entry: e.entry.to_string(),
                    params: p.clone(),
                })
            })
            .collect()
    }

    /// Replaces the deferred effects with loaded ones, applied in the next pre-tick.
    pub fn restore(&mut self, effects: Vec<Effect>) {
        self.deferred = effects.into_iter().map(|e| (e.entry.clone(), e)).collect();
    }
}

/// The refresh effect's name: it re-checks the conditions of the active region's areas
/// (ENG-WORLD, Conditional areas).
pub const REFRESH_EFFECT: &str = "refresh_areas";

/// Set by the refresh effect; the world layer runs the refresh once the phase's effects
/// have applied.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RefreshRequested(pub bool);

/// Registers the world layer's engine effects: their signatures for content, and their
/// implementations at the same index.
pub fn register_world_effects(logic: &mut mudwright_content::LogicRegistry, fns: &mut LogicFns) {
    logic.effect(REFRESH_EFFECT, Vec::new());
    fns.effects.push(Rc::new(|_, cx: &mut EffectCx<'_, '_>| {
        if let Some(mut r) = cx.world.try_resource_mut::<RefreshRequested>() {
            r.0 = true;
        }
    }));
    crate::trigger::register_trigger_logic(logic, fns);
}

/// Whether a compiled condition holds in the world, against its world-state variables.
pub fn condition_holds(
    world: &World,
    fns: &LogicFns,
    c: &mudwright_content::CompiledCondition,
) -> bool {
    eval(&c.tree, &WorldEnv::new(world, fns)) == RunValue::Bool(true)
}

/// Conditions and effects evaluate against the world through this.
pub struct WorldEnv<'w> {
    world: &'w World,
    fns: &'w LogicFns,
    bound: &'w [(String, RunValue)],
    /// The world's named conditions, taken when the first one is used.
    named: OnceCell<NamedConditions>,
}

impl<'w> WorldEnv<'w> {
    /// The environment of a world and the logic implementations.
    pub fn new(world: &'w World, fns: &'w LogicFns) -> Self {
        Self::bound(world, fns, &[])
    }

    /// The environment with the values of the names a kind binds, such as a use block's
    /// `user` and `item` (ADR-0013).
    pub fn bound(world: &'w World, fns: &'w LogicFns, bound: &'w [(String, RunValue)]) -> Self {
        Self {
            world,
            fns,
            bound,
            named: OnceCell::new(),
        }
    }
}

/// The logic implementations, shared with effects that run other content logic, such as
/// `use_item`.
#[derive(Clone, Default)]
pub struct SharedLogic(pub Rc<LogicFns>);

impl Env for WorldEnv<'_> {
    fn query(&self, index: usize, args: &[RunValue]) -> RunValue {
        self.fns
            .queries
            .get(index)
            .map_or(RunValue::Bool(false), |q| q(self.world, args))
    }
    fn var(&self, full_name: &str) -> RunValue {
        self.world
            .try_resource::<WorldVars>()
            .and_then(|v| v.0.get(full_name).cloned())
            .unwrap_or(RunValue::Bool(false))
    }
    fn kind_name(&self, name: &str) -> RunValue {
        self.bound
            .iter()
            .find(|(n, _)| n == name)
            .map_or(RunValue::Bool(false), |(_, v)| v.clone())
    }
    fn named(&self, id: &str) -> Option<&Compiled> {
        let named = self.named.get_or_init(|| {
            let conditions = self.world.try_resource::<NamedConditions>();
            conditions.map(|c| c.clone()).unwrap_or_default()
        });
        named.0.get(id)
    }
    fn entity(&self, name: &mudwright_content::EntityName) -> RunValue {
        crate::access::entity_of(self.world, name).map_or(RunValue::Bool(false), RunValue::Entity)
    }
}

/// The effects of a compiled effect list, in written order (ENG-DATA-027): an assignment
/// sets a world-state variable, and a call runs its effect type's implementation.
pub fn content_effects(entry: &str, list: &[CompiledEffect], fns: &Rc<LogicFns>) -> Vec<Effect> {
    content_effects_bound(entry, list, fns, &[])
}

/// The effects of a compiled effect list whose kind binds names, with their values.
pub fn content_effects_bound(
    entry: &str,
    list: &[CompiledEffect],
    fns: &Rc<LogicFns>,
    bound: &[(String, RunValue)],
) -> Vec<Effect> {
    let bound: Rc<[(String, RunValue)]> = bound.into();
    list.iter()
        .map(|effect| {
            let bound = bound.clone();
            let fns = fns.clone();
            let effect = effect.clone();
            let name = match &effect {
                CompiledEffect::Assign { var, .. } => format!("{var} ="),
                CompiledEffect::Call { effect, .. } => format!("effect #{effect}"),
            };
            Effect::new(
                entry,
                name.as_str(),
                move |cx: &mut EffectCx<'_, '_>| match effect {
                    CompiledEffect::Assign { var, value } => {
                        let v = eval(&value, &WorldEnv::bound(cx.world, &fns, &bound));
                        if let Some(mut vars) = cx.world.try_resource_mut::<WorldVars>() {
                            vars.0.insert(var, v);
                        }
                    }
                    CompiledEffect::Call { effect, args } => {
                        let args: Vec<RunValue> = args
                            .iter()
                            .map(|a| eval(a, &WorldEnv::bound(cx.world, &fns, &bound)))
                            .collect();
                        if let Some(f) = fns.effects.get(effect) {
                            f(&args, cx);
                        }
                    }
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;

/// A variable's starting value as the world-state store holds it.
pub fn initial_run_value(var: &mudwright_content::Variable) -> RunValue {
    use mudwright_content::{Type, ValueKind};
    let v = mudwright_content::initial_value(var);
    match (&var.ty, &v.kind) {
        (_, ValueKind::Bool(b)) => RunValue::Bool(*b),
        (_, ValueKind::Int(i)) => RunValue::Int(*i),
        (_, ValueKind::Float(f)) => RunValue::Float(*f),
        (Type::Entry(kind), ValueKind::String(id)) => RunValue::Entry(kind.clone(), id.clone()),
        _ => RunValue::Bool(false),
    }
}

/// Brings the world-state store in line with hot-reloaded content: a removed variable is
/// dropped, a retyped one resets to its default, and a reference variable whose entry is
/// gone resets to its default, each with one warning (ENG-DATA-020, ENG-DATA-059).
pub fn reconcile_world_vars(
    store: &mudwright_content::ContentStore,
    before: &[mudwright_content::Variable],
    vars: &mut WorldVars,
) -> Vec<String> {
    let now: BTreeMap<String, mudwright_content::Variable> = store
        .entries()
        .flat_map(|c| c.vars.iter().cloned())
        .map(|v| (v.full_name.clone(), v))
        .collect();
    let mut warnings = Vec::new();
    for old in before {
        let name = &old.full_name;
        match now.get(name) {
            None => {
                if vars.0.remove(name).is_some() {
                    warnings.push(format!(
                        "the variable `{name}` was removed; its value is dropped"
                    ));
                }
            }
            Some(var) if var.ty != old.ty => {
                vars.0.insert(name.clone(), initial_run_value(var));
                warnings.push(format!(
                    "the variable `{name}` changed its type; it is reset to its default"
                ));
            }
            Some(_) => {}
        }
    }
    for var in now.values() {
        if let (mudwright_content::Type::Entry(kind), Some(RunValue::Entry(_, held))) =
            (&var.ty, vars.0.get(&var.full_name))
            && store.get(kind, held).is_none()
        {
            let held = held.clone();
            vars.0.insert(var.full_name.clone(), initial_run_value(var));
            warnings.push(format!(
                "the variable `{}` held `{held}`, which is gone; it is reset to its default",
                var.full_name
            ));
        }
    }
    for w in &warnings {
        log::warn!("{w}");
    }
    warnings
}
