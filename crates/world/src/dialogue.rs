//! Dialogue (ENG-DLG): the `dialogue` content kind and its source format, the dialogue
//! syntax of `.dlg` files.
//!
//! A topic's or node's body is a flat list of elements in written order, each with its
//! depth below the body's top, so a choice's or a branch's body is the run of deeper
//! elements after it. Schemas don't nest, and this keeps the tree in one list.

use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{
    ContentKind, Field, FieldType, KindRegistry, LogicRegistry, RunValue, Schema, Type, Value,
    ValueKind,
};
use mudwright_ecs::{Phase, ScheduleBuilder, World};

use crate::access::id_of;
use crate::define::CHARACTER_KIND;
use crate::effects::{LogicFns, apply_ui, queue_effect};

mod bark;
mod check;
mod conversation;
mod syntax;
mod tags;
mod voice;

pub use bark::{Barking, ShownBark, barks, say};
#[cfg(test)]
pub(crate) use conversation::ConversationUi;
pub use conversation::{
    CONVERSATION_REASON, Change, Conversation, DialogueSettings, DialogueTable, Dialogues, Element,
    Kind, LineAdvance, Logged, Shown, ToldTopics, Topic, TopicsTold, advance_line,
    conversation_log, end_conversation_now, freeze_line, line_has_clip, menu, pass_line_time,
    pick_choice, request_end, resolve_dialogue, shown, skip_line, start_conversation,
};
pub use tags::{Tagged, tag_lines, tag_source};
pub use voice::{CLIP_WAIT, Clip, ClipLength, Cue, LineVoice, VoiceClips};

/// The dialogue kind's name.
pub const DIALOGUE_KIND: &str = "dialogue";
/// The dialogue syntax's file extension.
pub const DIALOGUE_EXTENSION: &str = "dlg";

/// The fields of one element of a body. `kind` is `line`, `choice`, `if`, `else`, `do`, or
/// `jump`; `depth` is its depth below the body's top.
fn element_schema() -> Schema {
    Schema::new(vec![
        Field::required("kind", FieldType::Text),
        Field::required("depth", FieldType::Int),
        Field::optional("label", FieldType::Text),
        Field::optional("text", FieldType::PlayerText),
        Field::optional("tag", FieldType::Text),
        Field::optional("when", FieldType::Condition),
        Field::optional("shown", FieldType::Bool),
        Field::optional("effect", FieldType::Effects),
        Field::optional("target", FieldType::Text),
    ])
}

fn body() -> Field {
    Field::optional(
        "body",
        FieldType::List(Box::new(FieldType::Table(element_schema()))),
    )
}

/// The `dialogue` kind: topics and nodes as sub-entries (ENG-DLG, The dialogue kind).
pub fn dialogue_kind() -> ContentKind {
    let menu = Schema::new(vec![
        Field::required("text", FieldType::PlayerText),
        Field::optional("tag", FieldType::Text),
    ]);
    let speaker = Schema::new(vec![
        Field::required("speaker", FieldType::Text),
        Field::required("label", FieldType::Text),
    ]);
    let topic = Schema::new(vec![
        Field::required("for", FieldType::EntryRef(CHARACTER_KIND.to_owned())),
        Field::optional("when", FieldType::Condition),
        Field::required("menu", FieldType::Table(menu)),
        Field::optional("opening", FieldType::Bool),
        Field::optional("repeatable", FieldType::Bool),
        Field::optional("per_entity", FieldType::Bool),
        Field::optional("order", FieldType::Int),
        Field::optional("with", FieldType::List(Box::new(FieldType::Table(speaker)))),
        body(),
    ]);
    let node = Schema::new(vec![body()]);
    ContentKind {
        name: DIALOGUE_KIND.to_owned(),
        schema: Schema::new(vec![
            Field::optional("topics", FieldType::SubEntries(topic)),
            Field::optional("nodes", FieldType::SubEntries(node)),
        ]),
        cook_version: 1,
        check: Some(Arc::new(check::check_dialogue)),
    }
}

/// The marks of a dialogue entry's sub-entries: `topic` or `node`, and `per_entity`.
fn marks(entry: &mudwright_content::Entry) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (field, mark) in [("topics", "topic"), ("nodes", "node")] {
        let Some(ValueKind::Array(items)) = entry.fields.get(field).map(|v| &v.kind) else {
            continue;
        };
        for item in items {
            let Some(id) = item.get("id").and_then(Value::as_str) else {
                continue;
            };
            out.push((id.to_owned(), mark.to_owned()));
            if item.get("per_entity").and_then(Value::as_bool) == Some(true) {
                out.push((id.to_owned(), "per_entity".to_owned()));
            }
        }
    }
    out
}

/// Registers the `dialogue` kind and the dialogue syntax for `.dlg` files. A topic's logic
/// binds `speaker`, the conversation's NPC.
pub fn register_dialogue_kind(kinds: &mut KindRegistry) {
    kinds.register(dialogue_kind());
    kinds.bind_names(DIALOGUE_KIND, vec![("speaker".to_owned(), Type::Entity)]);
    kinds.register_sub_marks(DIALOGUE_KIND, Arc::new(marks));
    kinds.register_check_kinds(Arc::new(bark::check_says));
    kinds.register_format(DIALOGUE_EXTENSION, Arc::new(syntax::parse_dialogue));
    kinds.register_check_root(DIALOGUE_KIND, Arc::new(tags::check_tags));
    kinds.register_text_keys(DIALOGUE_KIND, Arc::new(tags::line_texts));
}

/// Registers conversations: the game's settings, the conversation and the told set as
/// world-state resources, the dialogue table, and the runtime, which steps in the pre-tick
/// phase and queues its effects to the end of that phase.
///
/// # Panics
///
/// Without a leave text, naming the setting: a game must set it (ENG-DLG-057).
pub fn register_conversations(
    world: &mut World,
    schedule: &mut ScheduleBuilder,
    settings: DialogueSettings,
) {
    assert!(
        settings.leave_text.is_some(),
        "the dialogue setting `leave text` isn't set; a game sets it when it registers dialogue"
    );
    world.insert_resource(settings);
    world.register_serial_resource("conversation", Conversation::default());
    world.register_serial_resource("told", ToldTopics::default());
    world.insert_resource(conversation::ConversationUi::default());
    world.insert_resource(Dialogues::default());
    schedule.add(Phase::PreTick, "conversation", |world, cx| {
        let mut changes = Vec::new();
        let effects = conversation::step_conversation(world, &mut |f| changes.push(f));
        bark::step_barks(world, &mut |f| changes.push(f));
        for effect in effects {
            queue_effect(world, cx, effect);
        }
        for f in changes {
            f(world);
        }
    });
}

/// The runtime's step in a state that runs no ticks, at the end of the UI update: its
/// effects apply at once, as those of UI commands do there.
pub fn step_conversation_ui(world: &mut World) {
    let mut changes = Vec::new();
    let effects = conversation::step_conversation(world, &mut |f| changes.push(f));
    for f in changes {
        f(world);
    }
    for effect in effects {
        apply_ui(world, effect);
    }
}

/// Sets the dialogue table, as loading content does.
pub fn set_dialogues(world: &World, table: Arc<DialogueTable>) {
    if let Some(mut d) = world.try_resource_mut::<Dialogues>() {
        d.0 = table;
    }
}

/// Applies a changed dialogue table, as hot reload does, and resolves the told marks and
/// the running conversation against it. Returns the warnings.
pub fn reload_dialogues(world: &mut World, table: Arc<DialogueTable>) -> Vec<String> {
    set_dialogues(world, table);
    resolve_dialogue(world)
}

/// Registers `told`, `told_by`, `in_conversation`, `start_conversation`, and
/// `end_conversation`. `told` takes a shared topic and `told_by` a per-entity one; the
/// other is invalid content.
pub fn register_dialogue_logic(logic: &mut LogicRegistry, fns: &mut LogicFns) {
    let topic = Type::SubEntry(DIALOGUE_KIND.to_owned());
    let check = |per_entity: bool, other: &'static str| -> mudwright_content::ArgCheckFn {
        Arc::new(move |kind, entry, sub, names| {
            if !names.marked(kind, entry, sub, "topic") {
                Some(format!("`{entry}#{sub}` is no topic"))
            } else if names.marked(kind, entry, sub, "per_entity") != per_entity {
                let what = if per_entity { "shared" } else { "per-entity" };
                Some(format!(
                    "`{entry}#{sub}` is a {what} topic; read it with `{other}`"
                ))
            } else {
                None
            }
        })
    };
    logic.query("told", vec![topic.clone()], Type::Bool);
    logic.check_arg("told", 0, check(false, "told_by"));
    fns.queries.push(Rc::new(|world, args| {
        let Some(RunValue::SubEntry(_, entry, topic)) = args.first() else {
            return RunValue::Bool(false);
        };
        let k = format!("{entry}#{topic}");
        RunValue::Bool(
            world
                .try_resource::<ToldTopics>()
                .is_some_and(|t| t.topics.contains(&k)),
        )
    }));
    logic.query("told_by", vec![topic, Type::Entity], Type::Bool);
    logic.check_arg("told_by", 0, check(true, "told"));
    fns.queries.push(Rc::new(|world, args| {
        let (Some(RunValue::SubEntry(_, entry, topic)), Some(npc)) =
            (args.first(), args.get(1).and_then(id_of))
        else {
            return RunValue::Bool(false);
        };
        let k = format!("{entry}#{topic}");
        RunValue::Bool(
            crate::access::read_as::<TopicsTold>(world, npc, "topics_told")
                .is_some_and(|t| t.topics.contains(&k)),
        )
    }));
    logic.query("in_conversation", vec![Type::Entity], Type::Bool);
    fns.queries.push(Rc::new(|world, args| {
        let Some(id) = args.first().and_then(id_of) else {
            return RunValue::Bool(false);
        };
        RunValue::Bool(
            world
                .try_resource::<Conversation>()
                .is_some_and(|c| c.active && (c.owner == id || c.speakers.contains(&id))),
        )
    }));
    logic.effect("start_conversation", vec![Type::Entity]);
    fns.effects.push(Rc::new(|args, cx| {
        if let Some(id) = args.first().and_then(id_of) {
            let commands = &mut *cx.commands;
            start_conversation(cx.world, id, &mut |f| commands.run(f));
        }
    }));
    logic.effect(
        "say",
        vec![Type::Entity, Type::SubEntry(DIALOGUE_KIND.to_owned())],
    );
    logic.check_arg(
        "say",
        1,
        Arc::new(|kind, entry, sub, names| {
            (!names.marked(kind, entry, sub, "node")).then(|| format!("`{entry}#{sub}` is no node"))
        }),
    );
    fns.effects.push(Rc::new(|args, cx| {
        if let (Some(id), Some(RunValue::SubEntry(_, entry, node))) =
            (args.first().and_then(id_of), args.get(1))
        {
            let commands = &mut *cx.commands;
            say(cx.world, id, entry, node, &mut |f| commands.run(f));
        }
    }));
    logic.effect("end_conversation", Vec::new());
    fns.effects.push(Rc::new(|_, cx| {
        let commands = &mut *cx.commands;
        conversation::end_conversation(cx.world, &mut |f| commands.run(f));
    }));
}

#[cfg(test)]
mod tests;
