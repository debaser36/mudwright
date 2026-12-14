//! The inspector: the fields of an entry or sub-entry, generated from its kind's schema and
//! the registered components, with a generic widget for every schema field type, the field
//! widgets a game registers, and the marks and commands of patched entries (ENG-EDIT,
//! World-editing panels; Panels and game extensions; Content roots).

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use egui::{Color32, Id, Key, Rect, Ui};
use mudwright_content::condition::{parse_condition, parse_effect};
use mudwright_content::{FieldType, Schema, Value, ValueKind, is_valid_id};

use crate::foreign::{get_path, is_sub_list, remove_path, set_path, through_plain_list};
use crate::{Commit, Confirm, EditError, Edits, EntryOp, Foreign, Removal, float_text};

/// The color of the mark on a field a patch sets.
const MARK: Color32 = Color32::from_rgb(230, 160, 40);
/// The color of a refused input's message.
const REFUSED: Color32 = Color32::from_rgb(220, 70, 70);

/// How the inspected entry is edited, by where its root stands against the target root.
#[derive(Debug, Clone)]
pub enum Target {
    /// The target root declares it, in this file.
    Own { file: String },
    /// A root before the target declares it: edited through the target root's patch.
    Foreign(Box<Foreign>),
    /// A root after the target declares it: shown, not edited.
    ReadOnly,
}

/// What the inspector shows: an entry, or a sub-entry of one, such as a placed entity.
#[derive(Debug, Clone)]
pub struct Inspected {
    /// The entry's content kind.
    pub kind: String,
    /// The entry's ID.
    pub id: String,
    /// The field path from the entry's table to what is shown, empty for the whole entry.
    /// A segment after a list of sub-entries is a sub-entry ID, as for `EntryOp`.
    pub root: Vec<String>,
    /// The schema of what is shown.
    pub schema: Schema,
    /// The entry's fields: as its file holds them, or merged from every root if foreign.
    pub fields: Value,
    /// How it is edited.
    pub target: Target,
}

/// A field as a widget draws it.
#[derive(Debug, Clone, Copy)]
pub struct FieldView<'a> {
    /// Its path from the entry's table.
    pub path: &'a [String],
    /// Its schema type.
    pub ty: &'a FieldType,
    /// Its value; `None` if the entry doesn't set it.
    pub value: Option<&'a ValueKind>,
    /// Whether it can be edited.
    pub enabled: bool,
}

/// A widget a game registers for one schema field type or one component's field.
pub trait FieldWidget: Send + Sync {
    /// Draws the field; returns the new value when the user confirms an edit.
    fn ui(&self, ui: &mut Ui, field: &FieldView<'_>) -> Option<ValueKind>;
}

/// The registered field widgets, which replace the generic widget wherever their field
/// appears (ENG-EDIT-021).
#[derive(Default, Clone)]
pub struct FieldWidgets {
    types: Vec<(FieldType, Arc<dyn FieldWidget>)>,
    components: BTreeMap<(String, String), Arc<dyn FieldWidget>>,
}

impl FieldWidgets {
    /// No widgets: every field gets the generic widget.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a widget for every field of a schema type.
    pub fn register_type(&mut self, ty: FieldType, widget: impl FieldWidget + 'static) {
        self.types.retain(|(t, _)| *t != ty);
        self.types.push((ty, Arc::new(widget)));
    }

    /// Registers a widget for one field of a component.
    pub fn register_component_field(
        &mut self,
        component: &str,
        field: &str,
        widget: impl FieldWidget + 'static,
    ) {
        self.components
            .insert((component.to_owned(), field.to_owned()), Arc::new(widget));
    }

    /// The widget for a field: the one registered for its component's field, else the one
    /// for its type.
    pub fn get(
        &self,
        ty: &FieldType,
        component_field: Option<(&str, &str)>,
    ) -> Option<&Arc<dyn FieldWidget>> {
        component_field
            .and_then(|(c, f)| self.components.get(&(c.to_owned(), f.to_owned())))
            .or_else(|| self.types.iter().find(|(t, _)| t == ty).map(|(_, w)| w))
    }
}

/// A control the inspector draws for a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Control {
    /// The field's value widget.
    Value,
    /// Reverts a field the target root's patch sets.
    Revert,
    /// Removes an optional field, a table key, a list element, a component, or a sub-entry.
    Remove,
    /// Adds a list element, or names a new table key or component.
    Add,
    /// Confirms the pending confirmation; drawn with an empty path.
    Confirm,
    /// Cancels the pending confirmation; drawn with an empty path.
    Cancel,
}

#[derive(Debug, Clone)]
enum Change {
    Set(ValueKind),
    Remove,
    Revert,
}

#[derive(Debug, Clone)]
struct Edit {
    path: Vec<String>,
    change: Change,
}

/// Where a field sits among components, for the widgets registered for component fields.
#[derive(Debug, Clone, Copy)]
enum Comp<'a> {
    None,
    /// The component itself.
    Root(&'a str),
    /// A field of the component.
    Field(&'a str, &'a str),
}

/// What every field of one frame shares.
struct Frame<'a> {
    inspected: &'a Inspected,
    widgets: &'a FieldWidgets,
    enabled: bool,
    marks: Vec<Vec<String>>,
}

impl Frame<'_> {
    fn id(&self, path: &[String], control: Control) -> Id {
        Id::unique((
            "inspector",
            &self.inspected.kind,
            &self.inspected.id,
            path,
            control,
        ))
    }
}

/// The inspector panel's state between frames.
#[derive(Default)]
pub struct Inspector {
    components: BTreeMap<String, FieldType>,
    /// Text being typed into a field, or refused, by field and control.
    buffers: HashMap<(Vec<String>, Control), String>,
    /// Why a field's input was refused.
    refused: HashMap<(Vec<String>, Control), String>,
    rects: HashMap<(Vec<String>, Control), Rect>,
    marked: Vec<Vec<String>>,
    confirm: Option<Confirm>,
}

impl Inspector {
    /// An inspector for entities with these serializable components, by registered name,
    /// each in its content form (ENG-ARCH-015).
    pub fn new(components: BTreeMap<String, FieldType>) -> Self {
        Self {
            components,
            ..Self::default()
        }
    }

    /// Where the last frame drew a field's control, by field path; for moving to a field
    /// from the problems list, and for scripted input.
    pub fn control_rect(&self, path: &[String], control: Control) -> Option<Rect> {
        self.rects.get(&(path.to_vec(), control)).copied()
    }

    /// The fields the last frame marked as set by the target root's patch.
    pub fn marked(&self) -> &[Vec<String>] {
        &self.marked
    }

    /// The confirmation the inspector is showing, if any.
    pub fn pending(&self) -> Option<&Confirm> {
        self.confirm.as_ref()
    }

    /// Why a field's input was refused, if it was.
    pub fn refusal(&self, path: &[String]) -> Option<&str> {
        self.refused
            .get(&(path.to_vec(), Control::Value))
            .map(String::as_str)
    }

    /// Draws the inspected fields for one pass and queues the commits the user confirms.
    /// A pass egui discards leaves the inspector's state as it was.
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        inspected: &Inspected,
        widgets: &FieldWidgets,
        edits: &mut Edits<'_>,
    ) {
        let before = (
            self.buffers.clone(),
            self.refused.clone(),
            self.confirm.clone(),
        );
        self.draw(ui, inspected, widgets, edits, true);
        if ui.ctx().will_discard() {
            (self.buffers, self.refused, self.confirm) = before;
        }
    }

    /// Draws only the named fields of the inspected schema, in its order and without the
    /// heading: for a dedicated view, which arranges the inspector's fields (ENG-EDIT,
    /// Dedicated views).
    pub fn ui_fields(
        &mut self,
        ui: &mut Ui,
        inspected: &Inspected,
        names: &[&str],
        widgets: &FieldWidgets,
        edits: &mut Edits<'_>,
    ) {
        let mut shown = inspected.clone();
        shown
            .schema
            .fields
            .retain(|f| names.contains(&f.name.as_str()));
        let before = (
            self.buffers.clone(),
            self.refused.clone(),
            self.confirm.clone(),
        );
        self.draw(ui, &shown, widgets, edits, false);
        if ui.ctx().will_discard() {
            (self.buffers, self.refused, self.confirm) = before;
        }
    }

    fn draw(
        &mut self,
        ui: &mut Ui,
        inspected: &Inspected,
        widgets: &FieldWidgets,
        edits: &mut Edits<'_>,
        heading: bool,
    ) {
        self.rects.clear();
        self.confirmation(ui, edits);
        let marks = match &inspected.target {
            Target::Foreign(f) => f.marks(),
            _ => Vec::new(),
        };
        let frame = Frame {
            inspected,
            widgets,
            enabled: !matches!(inspected.target, Target::ReadOnly) && self.confirm.is_none(),
            marks,
        };
        self.marked.clear();
        if heading {
            ui.heading(format!("{} `{}`", inspected.kind, inspected.id));
            origin(ui, &inspected.target);
        }
        let shown = get_path(&inspected.fields, &inspected.root);
        let edit = self.fields(
            ui,
            &frame,
            &inspected.root,
            &inspected.schema,
            shown,
            Comp::None,
        );
        if let Some(edit) = edit {
            match commit_for(inspected, edit) {
                Ok(Some(Action::Commit(c))) => edits.commit(c),
                Ok(Some(Action::Confirm(c))) => self.confirm = Some(c),
                Ok(None) => {}
                Err(e) => edits.report(e),
            }
        }
    }

    fn confirmation(&mut self, ui: &mut Ui, edits: &mut Edits<'_>) {
        let Some(confirm) = &self.confirm else {
            return;
        };
        let mut answer = None;
        let mut rects = Vec::new();
        egui::Modal::new(Id::unique("inspector confirmation")).show(ui.ctx(), |ui| {
            ui.label(&confirm.message);
            ui.horizontal(|ui| {
                let yes = ui.button("Replace");
                let no = ui.button("Cancel");
                rects.push((Control::Confirm, yes.rect));
                rects.push((Control::Cancel, no.rect));
                if yes.clicked() {
                    answer = Some(true);
                } else if no.clicked() {
                    answer = Some(false);
                }
            });
        });
        for (control, rect) in rects {
            self.rects.insert((Vec::new(), control), rect);
        }
        if let Some(yes) = answer
            && let Some(confirm) = self.confirm.take()
            && yes
        {
            edits.commit(confirm.commit);
        }
    }

    /// The fields of a schema under `path`, with the table that holds them.
    fn fields(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<'_>,
        path: &[String],
        schema: &Schema,
        table: Option<&Value>,
        comp: Comp<'_>,
    ) -> Option<Edit> {
        let mut edit = None;
        for field in &schema.fields {
            if field.name == "id" {
                continue;
            }
            let child = child_path(path, &field.name);
            let value = table.and_then(|t| t.get(&field.name));
            let comp = match comp {
                Comp::Root(c) => Comp::Field(c, &field.name),
                _ => Comp::None,
            };
            let e = self.field(
                ui,
                frame,
                &child,
                &field.name,
                &field.ty,
                value,
                comp,
                !field.required,
            );
            edit = edit.or(e);
        }
        edit
    }

    /// One field: a row with its name, its widget or the start of its body, and its
    /// commands; a compound field's body follows, indented.
    #[allow(clippy::too_many_arguments)]
    fn field(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<'_>,
        path: &[String],
        label: &str,
        ty: &FieldType,
        value: Option<&Value>,
        comp: Comp<'_>,
        removable: bool,
    ) -> Option<Edit> {
        let widget = match comp {
            Comp::Field(c, f) => frame.widgets.get(ty, Some((c, f))),
            _ => frame.widgets.get(ty, None),
        };
        let compound = widget.is_none() && is_compound(ty);
        let marked = frame.marks.iter().any(|m| m == path);
        if marked {
            self.marked.push(path.to_vec());
        }
        let mut edit = None;
        ui.horizontal(|ui| {
            if marked {
                ui.colored_label(MARK, "\u{2022}")
                    .on_hover_text("Set by the target root's patch");
            }
            ui.label(label);
            if let Some(widget) = widget {
                let view = FieldView {
                    path,
                    ty,
                    value: value.map(|v| &v.kind),
                    enabled: frame.enabled,
                };
                let r = ui.add_enabled_ui(frame.enabled, |ui| widget.ui(ui, &view));
                self.rects
                    .insert((path.to_vec(), Control::Value), r.response.rect);
                edit = r.inner.map(|v| set(path, v));
            } else if !compound {
                edit = self.scalar(ui, frame, path, ty, value);
            }
            if marked && matches!(frame.inspected.target, Target::Foreign(_)) {
                let r = ui.add_enabled(frame.enabled, egui::Button::new("Revert"));
                self.rects.insert((path.to_vec(), Control::Revert), r.rect);
                if r.clicked() {
                    edit = Some(Edit {
                        path: path.to_vec(),
                        change: Change::Revert,
                    });
                }
            }
            if removable && value.is_some() {
                let r = ui.add_enabled(frame.enabled, egui::Button::new("Remove"));
                self.rects.insert((path.to_vec(), Control::Remove), r.rect);
                if r.clicked() {
                    edit = Some(Edit {
                        path: path.to_vec(),
                        change: Change::Remove,
                    });
                }
            }
        });
        if let Some(message) = self.refused.get(&(path.to_vec(), Control::Value)) {
            ui.colored_label(REFUSED, message);
        }
        if compound {
            let id = frame.id(path, Control::Value);
            let body = ui.indent(id, |ui| self.body(ui, frame, path, ty, value, comp));
            edit = edit.or(body.inner);
        }
        edit
    }

    /// The generic widget of a field that isn't compound.
    fn scalar(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<'_>,
        path: &[String],
        ty: &FieldType,
        value: Option<&Value>,
    ) -> Option<Edit> {
        if *ty == FieldType::Bool {
            let mut b = value.and_then(Value::as_bool).unwrap_or(false);
            let r = ui.add_enabled(frame.enabled, egui::Checkbox::without_text(&mut b));
            self.rects.insert((path.to_vec(), Control::Value), r.rect);
            return r.changed().then(|| set(path, ValueKind::Bool(b)));
        }
        let current = value.map(|v| text_of(&v.kind)).unwrap_or_default();
        let multiline = *ty == FieldType::Effects;
        let parsed = self.text(ui, frame, path, Control::Value, &current, multiline, |t| {
            parse_text(ty, t)
        });
        parsed.map(|v| set(path, v))
    }

    /// A text field, which commits on Enter or when it loses focus, refuses input that
    /// `parse` rejects in place, and drops the input on Escape. Returns the parsed input
    /// once it is confirmed and differs from `current`.
    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<'_>,
        path: &[String],
        control: Control,
        current: &str,
        multiline: bool,
        parse: impl Fn(&str) -> Result<ValueKind, String>,
    ) -> Option<ValueKind> {
        let key = (path.to_vec(), control);
        let mut text = self
            .buffers
            .get(&key)
            .cloned()
            .unwrap_or_else(|| current.to_owned());
        let edit = if multiline {
            egui::TextEdit::multiline(&mut text).desired_rows(2)
        } else {
            egui::TextEdit::singleline(&mut text)
        };
        let r = ui.add_enabled(frame.enabled, edit.id(frame.id(path, control)));
        self.rects.insert(key.clone(), r.rect);
        if r.has_focus() || self.refused.contains_key(&key) {
            self.buffers.insert(key.clone(), text.clone());
        }
        if !r.lost_focus() {
            return None;
        }
        let escaped = ui.input(|i| i.key_pressed(Key::Escape));
        if escaped || text == current {
            self.buffers.remove(&key);
            self.refused.remove(&key);
            return None;
        }
        match parse(&text) {
            Ok(v) => {
                self.buffers.remove(&key);
                self.refused.remove(&key);
                Some(v)
            }
            Err(message) => {
                self.buffers.insert(key.clone(), text);
                self.refused.insert(key, message);
                None
            }
        }
    }

    /// The body of a compound field.
    fn body(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<'_>,
        path: &[String],
        ty: &FieldType,
        value: Option<&Value>,
        comp: Comp<'_>,
    ) -> Option<Edit> {
        match ty {
            FieldType::Table(schema) => self.fields(ui, frame, path, schema, value, comp),
            FieldType::SubEntries(schema) => {
                let mut edit = None;
                let items = match value.map(|v| &v.kind) {
                    Some(ValueKind::Array(items)) => items.as_slice(),
                    _ => &[],
                };
                for item in items {
                    let Some(sub) = item.get("id").and_then(Value::as_str) else {
                        continue;
                    };
                    let child = child_path(path, sub);
                    let e = self.field(
                        ui,
                        frame,
                        &child,
                        sub,
                        &FieldType::Table(schema.clone()),
                        Some(item),
                        Comp::None,
                        true,
                    );
                    edit = edit.or(e);
                }
                edit
            }
            FieldType::List(elem) => self.list(ui, frame, path, elem, value),
            FieldType::Map(elem) => {
                let mut edit = None;
                if let Some(ValueKind::Table(entries)) = value.map(|v| &v.kind) {
                    for (key, _, v) in entries {
                        let child = child_path(path, key);
                        let e = self.field(ui, frame, &child, key, elem, Some(v), Comp::None, true);
                        edit = edit.or(e);
                    }
                }
                let default = default_value(elem);
                let added = self.add_key(ui, frame, path, value, |key| {
                    is_valid_id(key)
                        .then_some(())
                        .ok_or_else(|| format!("`{key}` isn't a valid key"))
                });
                edit.or(added.map(|key| set(&child_path(path, &key), default)))
            }
            FieldType::Components => {
                let mut edit = None;
                if let Some(ValueKind::Table(entries)) = value.map(|v| &v.kind) {
                    for (name, _, v) in entries {
                        let child = child_path(path, name);
                        let e = match self.components.get(name).cloned() {
                            Some(ty) => self.field(
                                ui,
                                frame,
                                &child,
                                name,
                                &ty,
                                Some(v),
                                Comp::Root(name),
                                true,
                            ),
                            None => {
                                ui.label(format!("{name}: not a registered component"));
                                None
                            }
                        };
                        edit = edit.or(e);
                    }
                }
                let components = self.components.clone();
                let added = self.add_key(ui, frame, path, value, |name| {
                    components
                        .contains_key(name)
                        .then_some(())
                        .ok_or_else(|| format!("`{name}` isn't a registered component"))
                });
                edit.or(added.and_then(|name| {
                    let ty = components.get(&name)?;
                    Some(set(&child_path(path, &name), default_value(ty)))
                }))
            }
            _ => None,
        }
    }

    /// A list's elements, each edited in place and committed as the whole list.
    fn list(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<'_>,
        path: &[String],
        elem: &FieldType,
        value: Option<&Value>,
    ) -> Option<Edit> {
        let items = match value.map(|v| &v.kind) {
            Some(ValueKind::Array(items)) => items.clone(),
            _ => Vec::new(),
        };
        let mut edit = None;
        for (i, item) in items.iter().enumerate() {
            let child = child_path(path, &i.to_string());
            let e = self.field(
                ui,
                frame,
                &child,
                &i.to_string(),
                elem,
                Some(item),
                Comp::None,
                true,
            );
            edit = edit.or(e);
        }
        let r = ui.add_enabled(frame.enabled, egui::Button::new("Add"));
        self.rects.insert((path.to_vec(), Control::Add), r.rect);
        let mut items = items;
        if r.clicked() {
            items.push(plain(default_value(elem)));
            return Some(set(path, ValueKind::Array(items)));
        }
        let edit = edit?;
        let rel = &edit.path[path.len()..];
        let (index, rest) = rel.split_first()?;
        let i: usize = index.parse().ok()?;
        match (&edit.change, rest.is_empty()) {
            (Change::Remove, true) => {
                items.remove(i);
            }
            (Change::Remove, false) => {
                remove_path(&mut items[i], rest, false);
            }
            (Change::Set(v), _) => set_path(&mut items[i], rest, v.clone(), None).ok()?,
            (Change::Revert, _) => return None,
        }
        Some(set(path, ValueKind::Array(items)))
    }

    /// A text field that names a new key of a table; returns the key once confirmed.
    fn add_key(
        &mut self,
        ui: &mut Ui,
        frame: &Frame<'_>,
        path: &[String],
        value: Option<&Value>,
        check: impl Fn(&str) -> Result<(), String>,
    ) -> Option<String> {
        let mut key = None;
        ui.horizontal(|ui| {
            ui.label("Add");
            let parsed = self.text(ui, frame, path, Control::Add, "", false, |t| {
                let t = t.trim();
                check(t)?;
                if value.and_then(|v| v.get(t)).is_some() {
                    return Err(format!("`{t}` is already there"));
                }
                Ok(ValueKind::String(t.to_owned()))
            });
            if let Some(ValueKind::String(k)) = parsed {
                key = Some(k);
            }
        });
        if let Some(message) = self.refused.get(&(path.to_vec(), Control::Add)) {
            ui.colored_label(REFUSED, message);
        }
        key
    }
}

/// Says where a shown entry comes from, if not from the target root.
pub(crate) fn origin(ui: &mut Ui, target: &Target) {
    match target {
        Target::Own { .. } => {}
        Target::Foreign(_) => {
            ui.label("From an earlier content root: edits go into the target root's patch.");
        }
        Target::ReadOnly => {
            ui.label("From a later content root: read-only.");
        }
    }
}

enum Action {
    Commit(Commit),
    Confirm(Confirm),
}

/// The commit that sets a field of the inspected entry, by its path from the entry's
/// table; `None` if the entry is read-only.
pub(crate) fn set_commit(
    inspected: &Inspected,
    path: &[String],
    value: ValueKind,
) -> Result<Option<Commit>, EditError> {
    match commit_for(inspected, set(path, value))? {
        Some(Action::Commit(c)) => Ok(Some(c)),
        _ => Ok(None),
    }
}

/// The commit, or the confirmation, an edit of the inspected entry gives.
fn commit_for(inspected: &Inspected, edit: Edit) -> Result<Option<Action>, EditError> {
    let Inspected { kind, id, .. } = inspected;
    let path = edit.path;
    let own_op = |path: Vec<String>, value: ValueKind| EntryOp::Set {
        kind: kind.clone(),
        id: id.clone(),
        path,
        value,
    };
    let label = |what: &str| format!("{what} {} of {kind} `{id}`", path.join("."));
    Ok(Some(match (&inspected.target, edit.change) {
        (Target::ReadOnly, _) => return Ok(None),
        (Target::Own { file }, Change::Set(value)) => {
            Action::Commit(Commit::new(&label("set")).op(file, own_op(path.clone(), value)))
        }
        (Target::Own { file }, Change::Remove) => {
            let parent = &path[..path.len().saturating_sub(1)];
            let in_list =
                !parent.is_empty() && get_path(&inspected.fields, parent).is_some_and(is_sub_list);
            let op = if in_list {
                // A sub-entry goes by writing its list whole without it.
                let mut copy = inspected.fields.clone();
                remove_path(&mut copy, &path, false);
                let list = get_path(&copy, parent)
                    .map_or(ValueKind::Array(Vec::new()), |v| v.kind.clone());
                own_op(parent.to_vec(), list)
            } else {
                EntryOp::Remove {
                    kind: kind.clone(),
                    id: id.clone(),
                    path: path.clone(),
                }
            };
            Action::Commit(Commit::new(&label("remove")).op(file, op))
        }
        (Target::Own { .. }, Change::Revert) => return Ok(None),
        (Target::Foreign(f), Change::Set(value)) => {
            let (path, value) = through_plain_list(&inspected.fields, &path, value);
            Action::Commit(f.set(&path, value)?)
        }
        (Target::Foreign(f), Change::Revert) => Action::Commit(f.revert(&path)?),
        (Target::Foreign(f), Change::Remove) => match f.remove(&path)? {
            Removal::Commit(c) => Action::Commit(c),
            Removal::Confirm(c) => Action::Confirm(c),
        },
    }))
}

fn set(path: &[String], value: ValueKind) -> Edit {
    Edit {
        path: path.to_vec(),
        change: Change::Set(value),
    }
}

fn child_path(path: &[String], key: &str) -> Vec<String> {
    let mut p = path.to_vec();
    p.push(key.to_owned());
    p
}

fn plain(kind: ValueKind) -> Value {
    Value { kind, span: 0..0 }
}

/// Whether a type's generic widget is a body of fields rather than one widget.
fn is_compound(ty: &FieldType) -> bool {
    matches!(
        ty,
        FieldType::List(_)
            | FieldType::SubEntries(_)
            | FieldType::Table(_)
            | FieldType::Map(_)
            | FieldType::Components
    )
}

/// The value a new field, list element, table key, or component starts with: its required
/// fields at their types' defaults.
fn default_value(ty: &FieldType) -> ValueKind {
    match ty {
        FieldType::Bool => ValueKind::Bool(false),
        FieldType::Int => ValueKind::Int(0),
        FieldType::Float => ValueKind::Float(0.0),
        FieldType::Text
        | FieldType::PlayerText
        | FieldType::EntryRef(_)
        | FieldType::SubEntryRef(_)
        | FieldType::AssetPath
        | FieldType::Condition => ValueKind::String(String::new()),
        FieldType::Effects | FieldType::List(_) | FieldType::SubEntries(_) => {
            ValueKind::Array(Vec::new())
        }
        FieldType::Table(schema) => ValueKind::Table(
            schema
                .fields
                .iter()
                .filter(|f| f.required)
                .map(|f| (f.name.clone(), 0..0, plain(default_value(&f.ty))))
                .collect(),
        ),
        FieldType::Map(_) | FieldType::Components => ValueKind::Table(Vec::new()),
    }
}

/// A value as its text field shows it; effects one per line.
fn text_of(value: &ValueKind) -> String {
    match value {
        ValueKind::Bool(b) => b.to_string(),
        ValueKind::Int(i) => i.to_string(),
        ValueKind::Float(f) => float_text(*f),
        ValueKind::String(s) | ValueKind::Datetime(s) => s.clone(),
        ValueKind::Array(items) => items
            .iter()
            .map(|v| text_of(&v.kind))
            .collect::<Vec<_>>()
            .join("\n"),
        ValueKind::Table(_) => String::new(),
    }
}

/// A text field's input as a value of the field's type, or why it is refused: what a field
/// checks before it commits (ENG-EDIT, Edits reach sources on commit).
fn parse_text(ty: &FieldType, text: &str) -> Result<ValueKind, String> {
    let t = text.trim();
    match ty {
        FieldType::Int => t
            .parse()
            .map(ValueKind::Int)
            .map_err(|_| format!("`{t}` isn't an integer")),
        FieldType::Float => match t.parse::<f64>() {
            Ok(f) if f.is_finite() => Ok(ValueKind::Float(f)),
            _ => Err(format!("`{t}` isn't a finite number")),
        },
        FieldType::EntryRef(_) => is_valid_id(t)
            .then(|| ValueKind::String(t.to_owned()))
            .ok_or_else(|| format!("`{t}` isn't a valid entry ID")),
        FieldType::SubEntryRef(_) => match t.split_once('#') {
            Some((e, s)) if is_valid_id(e) && is_valid_id(s) => Ok(ValueKind::String(t.to_owned())),
            _ => Err(format!("`{t}` isn't `<entry>#<sub-entry>`")),
        },
        FieldType::AssetPath if t.is_empty() => Err("an asset path can't be empty".to_owned()),
        FieldType::Condition => parse_condition(t)
            .map(|_| ValueKind::String(t.to_owned()))
            .map_err(|e| e.to_string()),
        FieldType::Effects => {
            let mut items = Vec::new();
            for line in t.lines().map(str::trim).filter(|l| !l.is_empty()) {
                parse_effect(line).map_err(|e| format!("`{line}`: {e}"))?;
                items.push(plain(ValueKind::String(line.to_owned())));
            }
            Ok(ValueKind::Array(items))
        }
        // Players' text keeps its spaces; other strings are taken as typed too.
        _ => Ok(ValueKind::String(text.to_owned())),
    }
}
