//! The dedicated views (ENG-EDIT, Dedicated views): the character view, with its fields, its
//! editable routine timeline, its notes, and the topics offered for it, and the item view,
//! with its fields and where the target root places or carries it.

use std::collections::BTreeMap;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, Ui, vec2};
use mudwright_content::{
    FieldType, KindRegistry, SOURCE_EXTENSIONS, Schema, Value, ValueKind, parse_source,
};
use mudwright_core::Position;
use mudwright_world::routine::parse_at;
use mudwright_world::{ITEM_KIND, PLACE_KIND};

use crate::foreign::get_path;
use crate::inspector::{origin, set_commit};
use crate::{
    Commit, EditError, Edits, FieldWidgets, Inspected, Inspector, OfferedTopic, RootFiles, Target,
};

/// The step every timeline drag and split snaps to, in clock minutes.
pub const TIMELINE_SNAP: u32 = 15;
/// The timeline's height in points.
const TIMELINE_HEIGHT: f32 = 48.0;
/// How near a boundary, in points, a drag must start to move it.
const GRAB: f32 = 8.0;
/// The character fields the view shows above the routine.
const CHARACTER_FIELDS: [&str; 4] = ["name", "body", "items", "notes"];

/// A period of the shown plan, as the timeline places it.
#[derive(Debug, Clone)]
struct Period {
    /// Its index in the plan's `periods` list.
    index: usize,
    /// Its start, in clock minutes.
    at: u32,
    role: String,
}

/// Where the last frame drew the view's controls, for scripted input.
#[derive(Debug, Clone, Default)]
struct Drawn {
    timeline: Option<Rect>,
    plans: BTreeMap<String, Rect>,
    remove: Option<Rect>,
    topics: Vec<Rect>,
}

#[derive(Debug, Clone, Default)]
struct TimelineState {
    /// The plan shown, by ID; the first plan if unset or gone.
    plan: Option<String>,
    /// The selected period, by its index in the plan's list.
    selected: Option<usize>,
    /// The period whose start a drag moves, and its start where the pointer is now.
    drag: Option<(usize, u32)>,
    opened: Option<OfferedTopic>,
}

/// The character view: a character entry's name, body, starting items, and notes through the
/// inspector's widgets, its routine as an editable timeline of one plan at a time, the
/// selected period's other fields, and every topic offered for it.
#[derive(Default)]
pub struct CharacterView {
    fields: Inspector,
    period: Inspector,
    state: TimelineState,
    drawn: Drawn,
    /// The day's length the last frame drew, in clock minutes.
    day: u32,
}

impl CharacterView {
    /// A character view for entities with these serializable components (ENG-ARCH-015).
    pub fn new(components: BTreeMap<String, FieldType>) -> Self {
        Self {
            fields: Inspector::new(components.clone()),
            period: Inspector::new(components),
            ..Self::default()
        }
    }

    /// The inspector of the character's own fields.
    pub fn fields(&self) -> &Inspector {
        &self.fields
    }

    /// The inspector of the selected period's fields.
    pub fn period_fields(&self) -> &Inspector {
        &self.period
    }

    /// The plan the timeline shows, by ID, as the last frame drew it.
    pub fn plan(&self) -> Option<&str> {
        self.state.plan.as_deref()
    }

    /// Shows a plan on the timeline from the next frame.
    pub fn show_plan(&mut self, id: &str) {
        self.state.plan = Some(id.to_owned());
        self.state.selected = None;
    }

    /// The selected period, by its index in the shown plan's `periods` list.
    pub fn selected(&self) -> Option<usize> {
        self.state.selected
    }

    /// Where the last frame drew the timeline.
    pub fn timeline_rect(&self) -> Option<Rect> {
        self.drawn.timeline
    }

    /// The point on the timeline at a clock time in minutes, in the middle of its height.
    pub fn timeline_pos(&self, minutes: u32) -> Option<Pos2> {
        let r = self.drawn.timeline?;
        Some(Pos2::new(x_of(r, self.day, minutes), r.center().y))
    }

    /// Where the last frame drew a plan's button.
    pub fn plan_rect(&self, id: &str) -> Option<Rect> {
        self.drawn.plans.get(id).copied()
    }

    /// Where the last frame drew the button that removes the selected period.
    pub fn remove_rect(&self) -> Option<Rect> {
        self.drawn.remove
    }

    /// Where the last frame drew the button that opens the `i`-th offered topic.
    pub fn topic_rect(&self, i: usize) -> Option<Rect> {
        self.drawn.topics.get(i).copied()
    }

    /// The topic the user asked to open in the text pane, once.
    pub fn take_opened(&mut self) -> Option<OfferedTopic> {
        self.state.opened.take()
    }

    /// Draws the view of a character entry for one pass, in a day of `day_hours` hours,
    /// and queues the commits the user makes. A pass egui discards leaves its state as it
    /// was.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        character: &Inspected,
        topics: &[OfferedTopic],
        day_hours: u32,
        widgets: &FieldWidgets,
        edits: &mut Edits<'_>,
    ) {
        let before = self.state.clone();
        self.day = day_hours * 60;
        self.drawn = Drawn::default();
        ui.heading(format!("Character `{}`", character.id));
        origin(ui, &character.target);
        self.fields
            .ui_fields(ui, character, &CHARACTER_FIELDS, widgets, edits);
        ui.separator();
        ui.label("Daily routine");
        self.routine(ui, character, widgets, edits);
        ui.separator();
        ui.label("Topics offered");
        if topics.is_empty() {
            ui.label("None");
        }
        for topic in topics {
            ui.horizontal(|ui| {
                let open = ui.button("Open");
                self.drawn.topics.push(open.rect);
                if open.clicked() {
                    self.state.opened = Some(topic.clone());
                }
                ui.label(format!("{} ({}#{})", topic.menu, topic.entry, topic.id));
                if let Some(when) = &topic.when {
                    ui.weak(format!("when {when}"));
                }
            });
        }
        if ui.ctx().will_discard() {
            self.state = before;
        }
    }

    fn routine(
        &mut self,
        ui: &mut Ui,
        character: &Inspected,
        widgets: &FieldWidgets,
        edits: &mut Edits<'_>,
    ) {
        let plans: Vec<String> = match get_path(&character.fields, &key("plans")) {
            Some(Value {
                kind: ValueKind::Array(items),
                ..
            }) => items
                .iter()
                .filter_map(|p| p.get("id").and_then(Value::as_str).map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        let Some(first) = plans.first() else {
            ui.label("No routine");
            return;
        };
        if !self.state.plan.as_ref().is_some_and(|p| plans.contains(p)) {
            self.state.plan = Some(first.clone());
            self.state.selected = None;
        }
        let plan = self.state.plan.clone().unwrap_or_default();
        ui.horizontal(|ui| {
            for id in &plans {
                let r = ui.selectable_label(*id == plan, id);
                self.drawn.plans.insert(id.clone(), r.rect);
                if r.clicked() && *id != plan {
                    self.show_plan(id);
                }
            }
        });
        let list_path = vec!["plans".to_owned(), plan.clone(), "periods".to_owned()];
        let list = match get_path(&character.fields, &list_path) {
            Some(Value {
                kind: ValueKind::Array(items),
                ..
            }) => items.clone(),
            _ => Vec::new(),
        };
        let mut periods = Vec::new();
        for (index, p) in list.iter().enumerate() {
            let at = p.get("at").and_then(Value::as_str).unwrap_or("");
            let Some(at) = parse_at(at, self.day / 60) else {
                ui.label(format!(
                    "Period {index} starts at `{at}`, which isn't a time `HH:MM` inside the day; fix it in the text pane."
                ));
                return;
            };
            let role = p.get("role").and_then(Value::as_str).unwrap_or("");
            periods.push(Period {
                index,
                at,
                role: role.to_owned(),
            });
        }
        periods.sort_by_key(|p| p.at);
        if self.state.selected.is_some_and(|s| s >= list.len()) {
            self.state.selected = None;
        }
        let edit = self.timeline(ui, &periods);
        let editable = !matches!(character.target, Target::ReadOnly);
        let removable = editable && list.len() > 1 && self.state.selected.is_some();
        let remove = ui.add_enabled(removable, egui::Button::new("Remove period"));
        self.drawn.remove = Some(remove.rect);
        let edit = match (edit, self.state.selected) {
            (Some(e), _) => Some(e),
            (None, Some(s)) if remove.clicked() => Some(TimelineEdit::Remove(s)),
            _ => None,
        };
        if let Some(edit) = edit {
            let commit = edit_commit(character, &list_path, &list, edit);
            match commit {
                Ok(Some(c)) => edits.commit(c),
                Ok(None) => {}
                Err(e) => edits.report(e),
            }
            if let TimelineEdit::Remove(_) = edit {
                self.state.selected = None;
            }
        }
        if let Some(s) = self.state.selected
            && let Some(schema) = period_schema(&character.schema)
        {
            ui.label(format!("Period at {}", hhmm(periods_at(&periods, s))));
            let mut root = list_path;
            root.push(s.to_string());
            let period = Inspected {
                root,
                schema,
                ..character.clone()
            };
            self.period
                .ui_fields(ui, &period, &["role", "activity"], widgets, edits);
        }
    }

    /// Draws the timeline and turns the pointer's input on it into an edit.
    fn timeline(&mut self, ui: &mut Ui, periods: &[Period]) -> Option<TimelineEdit> {
        let size = vec2(ui.available_width(), TIMELINE_HEIGHT);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
        self.drawn.timeline = Some(rect);
        let day = self.day;
        let pointer_minutes = |pos: Pos2| minutes_of(rect, day, pos.x);
        let mut edit = None;
        if response.drag_started()
            && let Some(origin) = ui.input(|i| i.pointer.press_origin())
        {
            let near = periods
                .iter()
                .map(|p| (p, (x_of(rect, day, p.at) - origin.x).abs()))
                .filter(|(_, d)| *d <= GRAB)
                .min_by(|a, b| a.1.total_cmp(&b.1));
            self.state.drag = near.map(|(p, _)| (p.index, p.at));
        }
        if let Some((index, _)) = self.state.drag
            && let Some(pos) = response.interact_pointer_pos()
        {
            let at = clamp_start(periods, index, snap(pointer_minutes(pos)), day);
            self.state.drag = Some((index, at));
        }
        if response.drag_stopped()
            && let Some((index, at)) = self.state.drag.take()
            && periods.iter().any(|p| p.index == index && p.at != at)
        {
            edit = Some(TimelineEdit::Move(index, at));
        }
        if let Some(pos) = response.interact_pointer_pos() {
            let at = pointer_minutes(pos);
            if response.clicked() {
                self.state.selected = period_at(periods, at).map(|p| p.index);
            } else if response.secondary_clicked() {
                let at = snap(at);
                if at < day
                    && !periods.iter().any(|p| p.at == at)
                    && let Some(p) = period_at(periods, at)
                {
                    edit = Some(TimelineEdit::Split(p.index, at));
                }
            }
        }
        self.paint(ui, rect, periods);
        edit
    }

    fn paint(&self, ui: &Ui, rect: Rect, periods: &[Period]) {
        let painter = ui.painter_at(rect);
        let visuals = ui.visuals();
        painter.rect_filled(rect, 0.0, visuals.extreme_bg_color);
        let day = self.day;
        let starts: Vec<u32> = periods
            .iter()
            .map(|p| match self.state.drag {
                Some((i, at)) if i == p.index => at,
                _ => p.at,
            })
            .collect();
        for (i, p) in periods.iter().enumerate() {
            let from = x_of(rect, day, starts[i]);
            let to = starts
                .get(i + 1)
                .map_or(rect.right(), |&s| x_of(rect, day, s));
            let fill = if self.state.selected == Some(p.index) {
                visuals.selection.bg_fill
            } else if i % 2 == 0 {
                visuals.widgets.inactive.bg_fill
            } else {
                visuals.widgets.noninteractive.bg_fill
            };
            let span = Rect::from_x_y_ranges(from..=to, rect.y_range());
            painter.rect_filled(span, 0.0, fill);
            painter.text(
                span.left_center() + vec2(4.0, 0.0),
                Align2::LEFT_CENTER,
                format!("{} {}", hhmm(starts[i]), p.role),
                FontId::proportional(12.0),
                visuals.text_color(),
            );
            painter.line_segment(
                [Pos2::new(from, rect.top()), Pos2::new(from, rect.bottom())],
                Stroke::new(2.0, Color32::from_rgb(230, 160, 40)),
            );
        }
    }
}

/// An edit of the shown plan's periods, by index in its list.
#[derive(Debug, Clone, Copy)]
enum TimelineEdit {
    /// A period's new start.
    Move(usize, u32),
    /// A copy of a period, starting here.
    Split(usize, u32),
    Remove(usize),
}

/// The commit of a timeline edit: a move sets the one start time, a split or removal the
/// plan's whole list of periods. Each is one commit.
fn edit_commit(
    character: &Inspected,
    list_path: &[String],
    list: &[Value],
    edit: TimelineEdit,
) -> Result<Option<Commit>, EditError> {
    let text = |at: u32| ValueKind::String(hhmm(at));
    let mut items = list.to_vec();
    match edit {
        TimelineEdit::Move(i, at) => {
            let mut path = list_path.to_vec();
            path.extend([i.to_string(), "at".to_owned()]);
            return set_commit(character, &path, text(at));
        }
        TimelineEdit::Split(i, at) => {
            let mut copy = items[i].clone();
            if let ValueKind::Table(fields) = &mut copy.kind
                && let Some((_, _, v)) = fields.iter_mut().find(|(k, _, _)| k == "at")
            {
                v.kind = text(at);
            }
            items.insert(i + 1, copy);
        }
        TimelineEdit::Remove(i) => {
            items.remove(i);
        }
    }
    set_commit(character, list_path, ValueKind::Array(items))
}

/// A start time snapped to the timeline's step.
fn snap(minutes: u32) -> u32 {
    (minutes + TIMELINE_SNAP / 2) / TIMELINE_SNAP * TIMELINE_SNAP
}

/// A period's new start kept between its neighbors' starts, one snap step from each, so
/// periods never swap order or share a start time; the first stays at or after midnight,
/// the last a step before the day's end.
fn clamp_start(periods: &[Period], index: usize, at: u32, day: u32) -> u32 {
    let Some(i) = periods.iter().position(|p| p.index == index) else {
        return at;
    };
    let low = if i == 0 {
        0
    } else {
        periods[i - 1].at + TIMELINE_SNAP
    };
    let high = periods
        .get(i + 1)
        .map_or(day.saturating_sub(TIMELINE_SNAP), |n| {
            n.at.saturating_sub(TIMELINE_SNAP)
        });
    at.clamp(low, high.max(low))
}

/// The period running at a time of day: the latest that has started, or before the first
/// start, the last, since a day wraps around (ENG-SIM, Daily routines).
fn period_at(periods: &[Period], at: u32) -> Option<&Period> {
    periods
        .iter()
        .rev()
        .find(|p| p.at <= at)
        .or_else(|| periods.last())
}

fn periods_at(periods: &[Period], index: usize) -> u32 {
    periods
        .iter()
        .find(|p| p.index == index)
        .map_or(0, |p| p.at)
}

fn x_of(rect: Rect, day: u32, minutes: u32) -> f32 {
    rect.left() + rect.width() * minutes as f32 / day.max(1) as f32
}

fn minutes_of(rect: Rect, day: u32, x: f32) -> u32 {
    let t = ((x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
    (t * day as f32).round() as u32
}

/// Clock minutes as `HH:MM`.
fn hhmm(minutes: u32) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn key(k: &str) -> Vec<String> {
    vec![k.to_owned()]
}

/// The schema of a plan's period, from the character kind's schema.
fn period_schema(character: &Schema) -> Option<Schema> {
    let plans = character.fields.iter().find(|f| f.name == "plans")?;
    let FieldType::SubEntries(plan) = &plans.ty else {
        return None;
    };
    let periods = plan.fields.iter().find(|f| f.name == "periods")?;
    match &periods.ty {
        FieldType::List(elem) => match elem.as_ref() {
            FieldType::Table(s) => Some(s.clone()),
            _ => None,
        },
        _ => None,
    }
}

/// How the target root's content holds an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Held {
    /// A place entry's entity defined by it.
    Placed,
    /// In an `items` list: of a character or item entry, or of a placed entity.
    Carried,
}

/// One place where the target root's content places or carries an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemUse {
    /// The file, relative to the root.
    pub file: String,
    /// Where the holding entry or placed entity is.
    pub position: Position,
    /// The holding entry's kind.
    pub kind: String,
    /// The holding entry's ID.
    pub entry: String,
    /// The placed entity, for a place entry.
    pub entity: Option<String>,
    /// How it holds the item.
    pub held: Held,
}

/// Every place where a content root places or carries an item entry, in file order.
pub fn item_uses(root: &RootFiles<'_>, kinds: &KindRegistry, item: &str) -> Vec<ItemUse> {
    let carries = |v: &Value| match v.get("items").map(|i| &i.kind) {
        Some(ValueKind::Array(rows)) => rows
            .iter()
            .any(|r| r.get("item").and_then(Value::as_str) == Some(item)),
        _ => false,
    };
    let mut out = Vec::new();
    for (file, text) in root.files {
        let source = file
            .rsplit_once('.')
            .is_some_and(|(_, ext)| SOURCE_EXTENSIONS.contains(&ext));
        if !source {
            continue;
        }
        for entry in parse_source(file, text, kinds).entries {
            let at = |entity: Option<String>, position: Position, held| ItemUse {
                file: file.clone(),
                position,
                kind: entry.kind.clone(),
                entry: entry.id.clone(),
                entity,
                held,
            };
            if carries(&entry.fields) {
                out.push(at(None, entry.position.clone(), Held::Carried));
            }
            if entry.kind != PLACE_KIND {
                continue;
            }
            let Some(ValueKind::Array(entities)) = entry.fields.get("entities").map(|v| &v.kind)
            else {
                continue;
            };
            for e in entities {
                let Some(name) = e.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let position = entry
                    .sub_entries
                    .iter()
                    .find(|s| s.field == "entities" && s.id == name)
                    .map_or_else(|| entry.position.clone(), |s| s.position.clone());
                if e.get("defines").and_then(Value::as_str) == Some(item) {
                    out.push(at(Some(name.to_owned()), position.clone(), Held::Placed));
                }
                if carries(e) {
                    out.push(at(Some(name.to_owned()), position, Held::Carried));
                }
            }
        }
    }
    out
}

/// The item view: an item entry's fields through the inspector's widgets, a game's stats
/// among them, with its descriptions in the default language as the source holds them, and
/// where the target root's content places or carries it.
#[derive(Default)]
pub struct ItemView {
    fields: Inspector,
    uses: Vec<Rect>,
    opened: Option<ItemUse>,
}

impl ItemView {
    /// An item view for entities with these serializable components (ENG-ARCH-015).
    pub fn new(components: BTreeMap<String, FieldType>) -> Self {
        Self {
            fields: Inspector::new(components),
            ..Self::default()
        }
    }

    /// The inspector of the item's fields.
    pub fn fields(&self) -> &Inspector {
        &self.fields
    }

    /// Where the last frame drew the button that opens the `i`-th use.
    pub fn use_rect(&self, i: usize) -> Option<Rect> {
        self.uses.get(i).copied()
    }

    /// The use the user asked to open, once.
    pub fn take_opened(&mut self) -> Option<ItemUse> {
        self.opened.take()
    }

    /// Draws the view of an item entry for one pass, with its uses from `item_uses`, and
    /// queues the commits the user makes.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        item: &Inspected,
        uses: &[ItemUse],
        widgets: &FieldWidgets,
        edits: &mut Edits<'_>,
    ) {
        debug_assert_eq!(item.kind, ITEM_KIND);
        let before = self.opened.clone();
        self.uses.clear();
        ui.heading(format!("Item `{}`", item.id));
        origin(ui, &item.target);
        let names: Vec<&str> = item.schema.fields.iter().map(|f| f.name.as_str()).collect();
        self.fields.ui_fields(ui, item, &names, widgets, edits);
        ui.separator();
        ui.label("Placed or carried in the target root");
        if uses.is_empty() {
            ui.label("Nowhere");
        }
        for u in uses {
            ui.horizontal(|ui| {
                let open = ui.button("Open");
                self.uses.push(open.rect);
                if open.clicked() {
                    self.opened = Some(u.clone());
                }
                let how = match u.held {
                    Held::Placed => "placed in",
                    Held::Carried => "carried by",
                };
                let what = match &u.entity {
                    Some(e) => format!("{} `{}#{e}`", u.kind, u.entry),
                    None => format!("{} `{}`", u.kind, u.entry),
                };
                ui.label(format!("{how} {what}, {}", u.file));
            });
        }
        if ui.ctx().will_discard() {
            self.opened = before;
        }
    }
}
