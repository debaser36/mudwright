//! Daily routines as content (ENG-SIM, Daily routines): a character entry's day plans and
//! periods, the roles a placement binds to markers, the cooker's checks on them, and the
//! current plan and period, which depend only on the clock and on world state.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_content::condition::Expr;
use mudwright_content::{
    Checked, Compiled, ContentKind, Entry, Field, FieldType as ContentType, KindError, Node,
    Schema, Value as Content, ValueKind, parse_condition,
};

use crate::define::CHARACTER_KIND;
use crate::place::PLACE_KIND;

/// The activity kind's name.
pub const ACTIVITY_KIND: &str = "activity";
/// An NPC's walking speed if its entry sets no `pace`, in meters per second.
pub const DEFAULT_PACE: f32 = 1.4;

/// The `activity` kind, whose fields the animation and effects spec defines (ENG-ANIM,
/// Activities).
pub fn activity_kind() -> ContentKind {
    ContentKind {
        name: ACTIVITY_KIND.to_owned(),
        schema: crate::animation::activity_schema(),
        cook_version: 2,
        check: Some(std::sync::Arc::new(crate::animation::check_activity)),
    }
}

/// The fields a routine adds to the character kind: `plans` and `pace`.
pub fn routine_fields() -> Vec<Field> {
    let period = Schema::new(vec![
        Field::required("at", ContentType::Text),
        Field::required("role", ContentType::Text),
        Field::required("activity", ContentType::EntryRef(ACTIVITY_KIND.to_owned())),
    ]);
    vec![
        Field::optional(
            "plans",
            ContentType::SubEntries(Schema::new(vec![
                Field::optional("when", ContentType::Condition),
                Field::required(
                    "periods",
                    ContentType::List(Box::new(ContentType::Table(period))),
                ),
            ])),
        ),
        Field::optional("pace", ContentType::Float),
    ]
}

/// A period's start time, `HH:MM` inside a day of `day_hours`, in clock minutes.
pub fn parse_at(text: &str, day_hours: u32) -> Option<u32> {
    let (h, m) = text.split_once(':')?;
    if h.len() != 2 || m.len() != 2 || !text.bytes().all(|b| b.is_ascii_digit() || b == b':') {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < day_hours && m < 60).then_some(h * 60 + m)
}

fn list(v: Option<&Content>) -> &[Content] {
    match v.map(|v| &v.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

fn calls(node: &Node, name: &str) -> bool {
    match &node.expr {
        Expr::Call { name: n, args } => n == name || args.iter().any(|a| calls(a, name)),
        Expr::Not(a) | Expr::Neg(a) => calls(a, name),
        Expr::And(a, b)
        | Expr::Or(a, b)
        | Expr::Add(a, b)
        | Expr::Sub(a, b)
        | Expr::Compare(_, a, b) => calls(a, name) || calls(b, name),
        Expr::Quant {
            collection, body, ..
        } => calls(collection, name) || calls(body, name),
        _ => false,
    }
}

/// A character entry's own routine rules: each `at` is `HH:MM` inside the day, no two
/// periods of a plan share a start time, a plan holds a period, only the last plan has no
/// condition, no plan's condition asks `on_plan`, and `pace` is positive (ENG-SIM-036).
pub fn check_routine(entry: &Entry, day_hours: u32) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    if let Some(p) = entry.fields.get("pace") {
        let positive = match p.kind {
            ValueKind::Float(f) => f > 0.0,
            ValueKind::Int(i) => i > 0,
            _ => false,
        };
        if !positive {
            out.push((
                p.span.start,
                "`pace` is a walking speed above 0 m/s".to_owned(),
            ));
        }
    }
    let plans = list(entry.fields.get("plans"));
    for (i, plan) in plans.iter().enumerate() {
        let id = plan.get("id").and_then(Content::as_str).unwrap_or("");
        let last = i + 1 == plans.len();
        match (plan.get("when"), last) {
            (Some(w), true) => out.push((
                w.span.start,
                format!(
                    "the routine of `{}` ends with the conditional plan `{id}`; its last plan must have no condition",
                    entry.id
                ),
            )),
            (None, false) => out.push((
                plan.span.start,
                format!("the plan `{id}` has no condition, so no plan after it can apply; it must come last"),
            )),
            _ => {}
        }
        if let Some(w) = plan.get("when")
            && let Some(text) = w.as_str()
            && parse_condition(text).is_ok_and(|n| calls(&n, "on_plan"))
        {
            out.push((
                w.span.start,
                format!("the condition of the plan `{id}` asks `on_plan`, which would depend on the plans themselves"),
            ));
        }
        let periods = list(plan.get("periods"));
        if periods.is_empty() {
            out.push((
                plan.get("periods")
                    .map_or(plan.span.start, |p| p.span.start),
                format!("the plan `{id}` has no period"),
            ));
        }
        let mut seen: BTreeMap<u32, ()> = BTreeMap::new();
        for period in periods {
            let Some(at) = period.get("at") else { continue };
            let text = at.as_str().unwrap_or("");
            match parse_at(text, day_hours) {
                None => out.push((
                    at.span.start,
                    format!("`{text}` isn't a time `HH:MM` inside the day of {day_hours} hours"),
                )),
                Some(minutes) => {
                    if seen.insert(minutes, ()).is_some() {
                        out.push((
                            at.span.start,
                            format!("two periods of the plan `{id}` start at {text}"),
                        ));
                    }
                }
            }
        }
    }
    out
}

/// The roles a character entry's routine names, across its plans.
fn roles_of(entry: &Entry) -> BTreeSet<String> {
    list(entry.fields.get("plans"))
        .iter()
        .flat_map(|plan| list(plan.get("periods")))
        .filter_map(|p| p.get("role").and_then(Content::as_str))
        .map(str::to_owned)
        .collect()
}

/// A marker a `roles` table names: `<place entry>#<name>`, or a bare name in `place`.
pub fn marker(place: &str, text: &str) -> (String, String) {
    match text.split_once('#') {
        Some((p, n)) => (p.to_owned(), n.to_owned()),
        None => (place.to_owned(), text.to_owned()),
    }
}

fn entities(entry: &Entry) -> &[Content] {
    list(entry.fields.get("entities"))
}

/// The rules that relate placements and routines: a placement binds every role its
/// character's routine names, and each role's marker is a placed entity in the
/// placement's region (ENG-SIM-008, ENG-SIM-036).
pub fn check_roles(entries: &[&Entry]) -> Vec<(String, KindError)> {
    let mut out = Vec::new();
    let characters: BTreeMap<&str, &Entry> = entries
        .iter()
        .filter(|e| e.kind == CHARACTER_KIND)
        .map(|e| (e.id.as_str(), *e))
        .collect();
    let places: BTreeMap<&str, &Entry> = entries
        .iter()
        .filter(|e| e.kind == PLACE_KIND)
        .map(|e| (e.id.as_str(), *e))
        .collect();
    let region = |e: &Entry| {
        e.fields
            .get("region")
            .and_then(Content::as_str)
            .map(str::to_owned)
    };
    for place in places.values() {
        for item in entities(place) {
            let name = item.get("id").and_then(Content::as_str).unwrap_or("");
            let mut fail = |at: usize, message: String| {
                out.push((
                    PLACE_KIND.to_owned(),
                    KindError {
                        id: place.id.clone(),
                        at: Some(at),
                        message,
                        also: Vec::new(),
                        file: None,
                    },
                ));
            };
            let bound: Vec<(&str, &Content)> = match item.get("roles").map(|r| &r.kind) {
                Some(ValueKind::Table(t)) => t.iter().map(|(k, _, v)| (k.as_str(), v)).collect(),
                _ => Vec::new(),
            };
            if let Some(character) = item
                .get("defines")
                .and_then(Content::as_str)
                .and_then(|d| characters.get(d))
            {
                for role in roles_of(character) {
                    if !bound.iter().any(|(r, _)| *r == role) {
                        fail(
                            item.get("roles").map_or(item.span.start, |r| r.span.start),
                            format!(
                                "the placement `{}#{name}` binds no marker to the role `{role}` of the routine of `{}`",
                                place.id, character.id
                            ),
                        );
                    }
                }
            }
            for (role, v) in bound {
                let text = v.as_str().unwrap_or("");
                let (mp, mn) = marker(&place.id, text);
                let target = places.get(mp.as_str()).filter(|p| {
                    entities(p)
                        .iter()
                        .any(|e| e.get("id").and_then(Content::as_str) == Some(mn.as_str()))
                });
                match target {
                    None => fail(
                        v.span.start,
                        format!(
                            "the role `{role}` of `{name}` is bound to `{text}`, which is no placed entity"
                        ),
                    ),
                    Some(p) if region(p) != region(place) => fail(
                        v.span.start,
                        format!(
                            "the role `{role}` of `{name}` is bound to `{text}`, which is in another region; a routine never crosses regions"
                        ),
                    ),
                    Some(_) => {}
                }
            }
        }
    }
    out
}

/// One period of a plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Period {
    /// Its start, in clock minutes into the day.
    pub at: u32,
    /// The role whose marker the NPC goes to.
    pub role: String,
    /// What the NPC does there.
    pub activity: String,
}

/// One day plan.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// Its sub-entry ID.
    pub id: String,
    /// When it applies; `None` for the last plan.
    pub when: Option<Compiled>,
    /// Its periods, in order of their start times.
    pub periods: Vec<Period>,
}

impl Plan {
    /// The index of the current period at a time of day: the latest that has started, or
    /// before the first start time, the plan's last period, so a day wraps around
    /// (ENG-SIM-007).
    pub fn period_at(&self, minutes: u32) -> usize {
        self.periods
            .iter()
            .rposition(|p| p.at <= minutes)
            .unwrap_or(self.periods.len().saturating_sub(1))
    }
}

/// A character entry's routine, compiled.
#[derive(Debug, Clone, PartialEq)]
pub struct Routine {
    /// Its plans, in written order.
    pub plans: Vec<Plan>,
    /// The NPC's walking speed, in meters per second.
    pub pace: f32,
}

impl Routine {
    /// The routine of a validated character entry; `None` if it has no plans.
    pub fn of(c: &Checked, day_hours: u32) -> Option<Self> {
        let plans: Vec<Plan> = list(c.entry.fields.get("plans"))
            .iter()
            .filter_map(|plan| {
                let id = plan.get("id")?.as_str()?.to_owned();
                let path = format!("plans#{id}.when");
                let mut periods: Vec<Period> = list(plan.get("periods"))
                    .iter()
                    .filter_map(|p| {
                        Some(Period {
                            at: parse_at(p.get("at")?.as_str()?, day_hours)?,
                            role: p.get("role")?.as_str()?.to_owned(),
                            activity: p.get("activity")?.as_str()?.to_owned(),
                        })
                    })
                    .collect();
                periods.sort_by_key(|p| p.at);
                Some(Plan {
                    when: c
                        .conditions
                        .iter()
                        .find(|(p, _)| *p == path)
                        .map(|(_, cond)| cond.tree.clone()),
                    id,
                    periods,
                })
            })
            .collect();
        if plans.is_empty() {
            return None;
        }
        let pace = match c.entry.fields.get("pace").map(|p| &p.kind) {
            Some(ValueKind::Float(f)) => *f as f32,
            Some(ValueKind::Int(i)) => *i as f32,
            _ => DEFAULT_PACE,
        };
        Some(Self { plans, pace })
    }

    /// The index of the current plan: the first whose condition holds (ENG-SIM-006). The
    /// last plan has none, so there always is one.
    pub fn plan_now(&self, holds: &dyn Fn(&Compiled) -> bool) -> usize {
        self.plans
            .iter()
            .position(|p| p.when.as_ref().is_none_or(holds))
            .unwrap_or(self.plans.len().saturating_sub(1))
    }
}

#[cfg(test)]
mod tests;
