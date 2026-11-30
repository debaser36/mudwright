//! Activities (ENG-ANIM, Activities): the `activity` kind's fields, compiled, and what an NPC
//! does at its marker. The routine walk (ENG-SIM, Daily routines) hands an NPC that comes
//! within [`ACTIVITY_REACH`] of its marker to its activity, which aligns it to the marker, plays
//! `enter`, then `loop` with variations now and then, and `exit` once its period ends, and
//! hands it back to the walk after that. Phases advance with the NPC's updates: every tick at
//! full simulation, and with the reduced update otherwise, so a reduced NPC sits down on the
//! same clock as a fully simulated one.

use std::sync::Arc;

use mudwright_content::{
    Entry, Field, FieldType as ContentType, Schema, Value as Content, ValueKind,
};
use mudwright_core::math::{Quat, Vec3};
use mudwright_core::serial::{FieldType, Serial, Value};
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, World};
use mudwright_physics::MovementIntent;

use super::bind::wrap_angle;
use super::clip::Layer;
use super::playback::{Animator, Priority, Request};
use super::systems::Animation;
use crate::physics::Physics;
use crate::random::SimRandom;
use crate::sim::Marker;

/// How near its marker, in meters, an NPC leaves the routine walk for its activity.
pub const ACTIVITY_REACH: f32 = 0.5;
/// Alignment ends within this distance of the marker, in meters…
pub const ALIGN_DISTANCE: f32 = 0.02;
/// …and within this angle of its facing, in degrees…
pub const ALIGN_ANGLE: f32 = 3.0;
/// …or after this many seconds, whichever comes first.
pub const ALIGN_TIMEOUT: f32 = 1.0;
/// How fast alignment turns an NPC toward its marker's facing, in degrees per second.
pub const ALIGN_TURN_RATE: f32 = 360.0;
/// The default range of time between variations, in seconds.
pub const VARIATION_INTERVAL: (f32, f32) = (8.0, 20.0);

/// Within this many seconds, a variation's interval has run out.
const EPS: f64 = 1.0e-6;

/// The `activity` kind's fields.
pub fn activity_schema() -> Schema {
    let variation = Schema::new(vec![
        Field::required("cue", ContentType::Text),
        Field::optional("weight", ContentType::Float),
    ]);
    let prop = Schema::new(vec![
        Field::required("mesh", ContentType::AssetPath),
        Field::required("socket", ContentType::Text),
    ]);
    Schema::new(vec![
        Field::optional("enter", ContentType::Text),
        Field::required("loop", ContentType::Text),
        Field::optional(
            "variations",
            ContentType::List(Box::new(ContentType::Table(variation))),
        ),
        Field::optional(
            "variation_interval",
            ContentType::List(Box::new(ContentType::Float)),
        ),
        Field::optional("exit", ContentType::Text),
        Field::optional("align", ContentType::Bool),
        Field::optional(
            "props",
            ContentType::List(Box::new(ContentType::Table(prop))),
        ),
    ])
}

fn number(v: &Content) -> Option<f32> {
    match v.kind {
        ValueKind::Float(f) => Some(f as f32),
        ValueKind::Int(i) => Some(i as f32),
        _ => None,
    }
}

fn list(v: Option<&Content>) -> &[Content] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

/// The check of an activity entry: its interval is two times, the first no greater than the
/// second, and its variations' weights are above zero.
pub fn check_activity(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    if let Some(v) = entry.fields.get("variation_interval") {
        let times: Vec<Option<f32>> = list(Some(v)).iter().map(number).collect();
        match times[..] {
            [Some(lo), Some(hi)] if lo >= 0.0 && lo <= hi => {}
            _ => out.push((
                v.span.start,
                "`variation_interval` must be two times in seconds, `[shortest, longest]`, \
                 neither below 0 and the first no greater than the second"
                    .to_owned(),
            )),
        }
    }
    for row in list(entry.fields.get("variations")) {
        if let Some(w) = row.get("weight")
            && number(w).is_none_or(|w| w <= 0.0)
        {
            out.push((
                w.span.start,
                "a variation's `weight` must be above 0".to_owned(),
            ));
        }
    }
    out
}

/// A mesh attached to an NPC's socket while it does an activity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prop {
    /// The mesh's asset path.
    pub mesh: String,
    /// The socket it sits at.
    pub socket: String,
}

/// An activity entry, compiled.
#[derive(Clone, Debug, PartialEq)]
pub struct Activity {
    /// The cue that starts it.
    pub enter: Option<Arc<str>>,
    /// The cue that plays while it lasts, its `loop`.
    pub cue: Arc<str>,
    /// The cues that replace one pass of the loop now and then, with their weights.
    pub variations: Vec<(Arc<str>, f32)>,
    /// The shortest and longest time between variations, in seconds.
    pub variation_interval: (f32, f32),
    /// The cue that ends it.
    pub exit: Option<Arc<str>>,
    /// Whether the NPC aligns to its marker before `enter`.
    pub align: bool,
    /// Its props.
    pub props: Vec<Prop>,
}

impl Activity {
    /// The activity of a validated entry.
    pub fn of(entry: &Entry) -> Option<Self> {
        let text = |f: &str| entry.fields.get(f).and_then(Content::as_str);
        let cue = |f: &str| text(f).map(Arc::from);
        let variations = list(entry.fields.get("variations"))
            .iter()
            .filter_map(|row| {
                let w = row.get("weight").map_or(Some(1.0), number)?;
                Some((Arc::from(row.get("cue")?.as_str()?), w))
            })
            .collect();
        let times: Vec<f32> = list(entry.fields.get("variation_interval"))
            .iter()
            .filter_map(number)
            .collect();
        let variation_interval = match times[..] {
            [lo, hi] => (lo, hi),
            _ => VARIATION_INTERVAL,
        };
        let props = list(entry.fields.get("props"))
            .iter()
            .filter_map(|row| {
                Some(Prop {
                    mesh: row.get("mesh")?.as_str()?.to_owned(),
                    socket: row.get("socket")?.as_str()?.to_owned(),
                })
            })
            .collect();
        Some(Self {
            enter: cue("enter"),
            cue: cue("loop")?,
            variations,
            variation_interval,
            exit: cue("exit"),
            align: entry
                .fields
                .get("align")
                .and_then(Content::as_bool)
                .unwrap_or(true),
            props,
        })
    }
}

/// Where an NPC is in its activity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityPhase {
    /// Moving onto its marker's position and turning to its facing.
    Align,
    /// Playing `enter`.
    Enter,
    /// Playing `loop`.
    Loop,
    /// Playing a variation in place of a pass of the loop.
    Variation,
    /// Playing `exit`.
    Exit,
}

/// What an NPC does at its marker. It is saved, so a load resumes it in its phase (ENG-ANIM,
/// Poses and the tick update); an NPC that spawns at its marker starts in the loop.
#[derive(Clone, Debug, PartialEq)]
pub struct Doing {
    /// The activity entry.
    pub activity: String,
    /// The persistent ID of the marker it does it at.
    pub marker: u64,
    /// Its phase.
    pub phase: ActivityPhase,
    /// Seconds in its phase, by its updates.
    pub elapsed: f64,
    /// Seconds of the loop left until the next variation.
    pub until_variation: f64,
    /// The variation that plays in [`ActivityPhase::Variation`].
    pub variation: Option<Arc<str>>,
    /// Whether it is to end: its period ended, or what engages it asked it to.
    pub ending: bool,
    /// Whether its phase's cue was requested, in an earlier update of the phase.
    requested: bool,
    /// Whether its last update moved it the rest of the way onto its marker.
    closing: bool,
}

serial_struct! {
    /// What an NPC does at its marker, saved.
    #[derive(Clone, Debug, PartialEq)]
    struct SavedDoing {
        activity: String,
        marker: u64,
        phase: String,
        elapsed: f64,
        until_variation: f64,
        /// The variation, if one.
        variation: Vec<String>,
        ending: bool,
        requested: bool,
        closing: bool,
    }
}

impl ActivityPhase {
    const NAMES: [(Self, &'static str); 5] = [
        (Self::Align, "align"),
        (Self::Enter, "enter"),
        (Self::Loop, "loop"),
        (Self::Variation, "variation"),
        (Self::Exit, "exit"),
    ];

    fn name(self) -> &'static str {
        Self::NAMES
            .iter()
            .find(|(p, _)| *p == self)
            .map_or("loop", |(_, n)| n)
    }

    fn named(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(_, n)| *n == name)
            .map(|(p, _)| *p)
    }
}

impl Serial for Doing {
    fn field_type() -> FieldType {
        SavedDoing::field_type()
    }

    fn to_value(&self) -> Value {
        SavedDoing {
            activity: self.activity.clone(),
            marker: self.marker,
            phase: self.phase.name().to_owned(),
            elapsed: self.elapsed,
            until_variation: self.until_variation,
            variation: self.variation.iter().map(|v| v.to_string()).collect(),
            ending: self.ending,
            requested: self.requested,
            closing: self.closing,
        }
        .to_value()
    }

    fn from_value(value: &Value) -> Option<Self> {
        let s = SavedDoing::from_value(value)?;
        Some(Self {
            activity: s.activity,
            marker: s.marker,
            phase: ActivityPhase::named(&s.phase)?,
            elapsed: s.elapsed,
            until_variation: s.until_variation,
            variation: s.variation.first().map(|v| Arc::from(v.as_str())),
            ending: s.ending,
            requested: s.requested,
            closing: s.closing,
        })
    }

    fn default_value() -> Value {
        Doing::new("", 0, ActivityPhase::Loop).to_value()
    }
}

impl Doing {
    fn new(activity: &str, marker: u64, phase: ActivityPhase) -> Self {
        Self {
            activity: activity.to_owned(),
            marker,
            phase,
            elapsed: 0.0,
            until_variation: 0.0,
            variation: None,
            ending: false,
            requested: false,
            closing: false,
        }
    }

    fn enter_phase(&mut self, phase: ActivityPhase) {
        self.phase = phase;
        self.elapsed = 0.0;
        self.requested = false;
        self.closing = false;
    }
}

/// What a routine NPC's update hands its activity.
pub(crate) struct Update<'a> {
    pub(crate) world: &'a World,
    /// The activity entries.
    pub(crate) activities: &'a dyn Fn(&str) -> Option<Arc<Activity>>,
    /// Seconds since the NPC's last update.
    pub(crate) dt: f32,
    /// Whether its character controller moves it by its movement intent; otherwise the
    /// update moves it directly.
    pub(crate) controlled: bool,
    /// Its walking speed, in meters per second.
    pub(crate) pace: f32,
    /// Movement intents to give entities that have none.
    pub(crate) intents: &'a mut Vec<(Entity, MovementIntent)>,
}

/// What the routine wants of the NPC: an activity at a marker it is at rest at, and whether
/// it was just placed there, by a spawn, a load, or a time skip.
pub(crate) struct Wanted<'a> {
    pub(crate) activity: &'a str,
    pub(crate) marker: &'a Marker,
    pub(crate) placed: bool,
}

/// The yaw of a rotation's forward direction, −Z.
fn yaw(q: Quat) -> f32 {
    let f = q * Vec3::NEG_Z;
    f32::atan2(-f.x, -f.z)
}

/// Whether the NPC's animator can play `cue`: it has one, its clip set has the cue, and
/// playback runs.
fn plays(world: &World, e: Entity, cue: &str) -> bool {
    let (Some(anim), Some(animator)) =
        (world.try_resource::<Animation>(), world.get::<Animator>(e))
    else {
        return false;
    };
    world.contains_resource::<Physics>()
        && anim
            .clip_set(&animator.clip_set)
            .is_some_and(|s| s.cue(cue).is_some())
}

/// Whether `cue` is done: it can't play, or it was requested and reached its end.
fn done(world: &World, e: Entity, d: &Doing, cue: Option<&Arc<str>>) -> bool {
    let Some(cue) = cue else {
        return true;
    };
    !plays(world, e, cue)
        || (d.requested
            && world
                .get::<Animator>(e)
                .is_some_and(|a| a.finished(Layer::Base, cue)))
}

/// Draws the time until the next variation.
fn draw(world: &World, def: &Activity) -> f64 {
    let (lo, hi) = def.variation_interval;
    let t = world
        .try_resource_mut::<SimRandom>()
        .map_or(lo, |mut r| r.range(lo, hi));
    f64::from(t)
}

/// One update of an NPC's activity: starts it when the routine wants one, ends it when the
/// routine wants another or none, advances its phase, requests its cue, and moves the NPC
/// while it aligns. Returns whether the activity holds the NPC, so the walk leaves it be.
pub(crate) fn update(
    up: &mut Update<'_>,
    e: Entity,
    doing: &mut Option<Doing>,
    wanted: Option<Wanted<'_>>,
) -> bool {
    let world = up.world;
    // An NPC just placed at its marker, or doing another activity there, starts afresh.
    if let (Some(w), Some(d)) = (&wanted, doing.as_ref())
        && w.placed
        && (d.activity != w.activity || d.marker != w.marker.id)
    {
        *doing = None;
    }
    if let Some(d) = doing.as_mut()
        && wanted
            .as_ref()
            .is_none_or(|w| d.activity != w.activity || d.marker != w.marker.id)
    {
        d.ending = true;
    }
    if doing.is_none()
        && let Some(w) = &wanted
        && let Some(def) = (up.activities)(w.activity)
    {
        let phase = if w.placed {
            ActivityPhase::Loop
        } else if def.align {
            ActivityPhase::Align
        } else {
            ActivityPhase::Enter
        };
        let mut d = Doing::new(w.activity, w.marker.id, phase);
        if phase == ActivityPhase::Loop {
            d.until_variation = draw(world, &def);
        }
        *doing = Some(d);
    } else if let Some(d) = doing.as_mut() {
        d.elapsed += f64::from(up.dt);
        if d.phase == ActivityPhase::Loop {
            d.until_variation -= f64::from(up.dt);
        }
    }
    let Some(d) = doing.as_mut() else {
        return false;
    };
    let Some(def) = (up.activities)(&d.activity) else {
        release(up, e);
        *doing = None;
        return false;
    };
    let marker = wanted
        .as_ref()
        .map(|w| w.marker)
        .filter(|m| m.id == d.marker);
    // Phase changes; each one at most once per update.
    for _ in 0..5 {
        let next = match d.phase {
            ActivityPhase::Align if d.ending => {
                release(up, e);
                *doing = None;
                return false;
            }
            ActivityPhase::Align => match marker {
                // It ends in the update after the one that covered the rest of the way, moved
                // directly or by its controller alike, so both sit down on one clock.
                Some(m)
                    if d.elapsed < f64::from(ALIGN_TIMEOUT)
                        && !(d.closing && within(world, e, m)) =>
                {
                    d.closing = align(up, e, m);
                    None
                }
                _ => Some(ActivityPhase::Enter),
            },
            ActivityPhase::Enter
                if def.enter.is_none() || done(world, e, d, def.enter.as_ref()) =>
            {
                Some(if d.ending {
                    ActivityPhase::Exit
                } else {
                    ActivityPhase::Loop
                })
            }
            ActivityPhase::Loop | ActivityPhase::Variation if d.ending => Some(ActivityPhase::Exit),
            ActivityPhase::Loop
                if !def.variations.is_empty() && d.until_variation <= EPS && d.elapsed > 0.0 =>
            {
                let weights: Vec<f32> = def.variations.iter().map(|v| v.1).collect();
                let pick = world
                    .try_resource_mut::<SimRandom>()
                    .and_then(|mut r| r.pick(&weights));
                d.variation = pick.map(|i| Arc::clone(&def.variations[i].0));
                d.variation.is_some().then_some(ActivityPhase::Variation)
            }
            ActivityPhase::Variation if done(world, e, d, d.variation.as_ref()) => {
                Some(ActivityPhase::Loop)
            }
            ActivityPhase::Exit if done(world, e, d, def.exit.as_ref()) => {
                release(up, e);
                *doing = None;
                return false;
            }
            _ => None,
        };
        let Some(next) = next else {
            break;
        };
        d.enter_phase(next);
        if next == ActivityPhase::Loop {
            d.until_variation = draw(world, &def);
        }
    }
    let cue = match d.phase {
        ActivityPhase::Align => None,
        ActivityPhase::Enter => def.enter.clone(),
        ActivityPhase::Loop => Some(Arc::clone(&def.cue)),
        ActivityPhase::Variation => d.variation.clone(),
        ActivityPhase::Exit => def.exit.clone(),
    };
    if let (Some(cue), Some(mut a)) = (cue, world.get_mut::<Animator>(e)) {
        let mut request = Request::cue(&cue, Priority::MEDIUM);
        if !d.requested && d.phase != ActivityPhase::Loop {
            request = request.restarting();
        }
        a.request(Layer::Base, request);
        d.requested = true;
    }
    if d.phase != ActivityPhase::Align {
        hold(up, e, Vec3::ZERO, 0.0);
    }
    true
}

/// Whether the NPC stands within the alignment's tolerances of the marker.
fn within(world: &World, e: Entity, m: &Marker) -> bool {
    world.get::<Transform>(e).is_some_and(|t| {
        let d = (m.position - t.translation).with_y(0.0).length();
        let a = wrap_angle(yaw(m.facing) - yaw(t.rotation)).abs();
        d <= ALIGN_DISTANCE && a <= ALIGN_ANGLE.to_radians()
    })
}

/// Moves the NPC toward the marker's position at its pace and turns it toward its facing, in
/// this update; returns whether that covers the rest of the way.
fn align(up: &mut Update<'_>, e: Entity, m: &Marker) -> bool {
    let Some(t) = up.world.get::<Transform>(e).map(|t| *t) else {
        return false;
    };
    let to = (m.position - t.translation).with_y(0.0);
    let dist = to.length();
    let error = wrap_angle(yaw(m.facing) - yaw(t.rotation));
    let reach = up.pace * up.dt;
    let max_turn = ALIGN_TURN_RATE.to_radians() * up.dt;
    let step = dist.min(reach);
    let turn = error.clamp(-max_turn, max_turn);
    let closing = dist <= reach && error.abs() <= max_turn;
    if up.controlled {
        let velocity = if dist > 0.0 && up.dt > 0.0 {
            to * (step / dist / up.dt)
        } else {
            Vec3::ZERO
        };
        hold(up, e, velocity, turn);
    } else if let Some(mut t) = up.world.get_mut::<Transform>(e) {
        if dist > 0.0 {
            let full = m.position - t.translation;
            t.translation += full * (step / dist);
        }
        t.rotation = (Quat::from_rotation_y(turn) * t.rotation).normalize();
    }
    closing
}

/// Sets the movement intent of an NPC its controller moves: `velocity` and `turn`, and no
/// displacement, which root motion writes after this.
fn hold(up: &mut Update<'_>, e: Entity, velocity: Vec3, turn: f32) {
    if !up.controlled {
        return;
    }
    let new = |i: &mut MovementIntent| {
        i.velocity = velocity;
        i.turn = turn;
        i.displacement = None;
    };
    match up.world.get_mut::<MovementIntent>(e) {
        Some(mut i) => {
            if i.velocity != velocity || i.turn != turn || i.displacement.is_some() {
                new(&mut i);
            }
        }
        None if velocity != Vec3::ZERO || turn != 0.0 => {
            let mut i = MovementIntent::default();
            new(&mut i);
            up.intents.push((e, i));
        }
        None => {}
    }
}

/// Lets go of the NPC: it stands still until the walk moves it on.
fn release(up: &mut Update<'_>, e: Entity) {
    hold(up, e, Vec3::ZERO, 0.0);
}

/// Asks an NPC to end its activity: it plays `exit` once `enter` has finished. One that is
/// neither detained nor suspended starts the activity again at its marker; whatever engages
/// an NPC asks for this when it needs it to stand (ENG-ANIM, Activities).
pub fn end_activity(world: &World, e: Entity) {
    if let Some(mut state) = world.get_mut::<crate::npc::RoutineState>(e)
        && let Some(d) = state.doing.as_mut()
    {
        d.ending = true;
    }
}
