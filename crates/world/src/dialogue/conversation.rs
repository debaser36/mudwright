//! Conversations (ENG-DLG, Topics; Told topics; Starting a conversation; Participants;
//! Running a conversation; Ending a conversation): the compiled dialogue table, the told
//! set, the conversation as a world-state resource, and the runtime that steps it.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use mudwright_content::{
    Checked, CompiledCondition, CompiledEffect, EntityName, RunValue, Value, ValueKind, eval,
};
use mudwright_core::serial_struct;
use mudwright_ecs::{Entity, Transform, World};

use super::DIALOGUE_KIND;
use super::voice::{Cue, LineVoice, Wanter, line_start, send, want};
use crate::effects::{Effect, LogicFns, SharedLogic, WorldEnv, content_effects_bound};
use crate::message_global::{GlobalValues, message_globals};
use crate::npc::{Inert, disengage, engage};
use crate::stream::{Resolved, Streaming};

/// A structural change the runtime asks for, such as engaging a participant, applied
/// where the caller can change the world.
pub type Change = Box<dyn FnOnce(&mut World)>;

/// The engagement reason of a conversation's participants (ADR-0025).
pub const CONVERSATION_REASON: &str = "conversation";

/// What an element of a body is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A line: a label and text.
    Line,
    /// A player choice; consecutive ones at one depth form a group.
    Choice,
    /// A branch.
    If,
    /// The branch taken when the `if` before it doesn't hold.
    Else,
    /// An effect.
    Do,
    /// A jump to a node, or the conversation's end.
    Jump,
}

/// One element of a topic's or node's body, compiled.
#[derive(Debug, Clone)]
pub struct Element {
    /// What it is.
    pub kind: Kind,
    /// Its depth below the body's top.
    pub depth: u32,
    /// A line's label.
    pub label: String,
    /// A line's or choice's text.
    pub text: String,
    /// Its line tag, if it has one.
    pub tag: Option<String>,
    /// A choice's or `if`'s condition.
    pub when: Option<CompiledCondition>,
    /// Whether a choice whose condition doesn't hold shows as disabled.
    pub shown: bool,
    /// A `do`'s effect.
    pub effects: Vec<CompiledEffect>,
    /// A jump's node, or `end`.
    pub target: String,
}

/// A topic, compiled.
#[derive(Debug, Clone)]
pub struct Topic {
    /// Its entry.
    pub entry: String,
    /// Its ID.
    pub id: String,
    /// `<entry>#<topic>`, as told marks name it.
    pub key: String,
    /// The character entry it is offered for.
    pub character: String,
    /// Its condition.
    pub when: Option<CompiledCondition>,
    /// Its menu text and tag.
    pub menu: (String, Option<String>),
    /// Whether it runs when a conversation starts.
    pub opening: bool,
    /// Whether it is offered again once told.
    pub repeatable: bool,
    /// Whether it is told per NPC.
    pub per_entity: bool,
    /// Its menu order.
    pub order: i64,
    /// Its extra speakers: each speaker reference and label.
    pub with: Vec<(String, String)>,
    /// Its body.
    pub body: Vec<Element>,
}

/// The current dialogue entries, compiled: topics by character, and every body.
#[derive(Debug, Clone, Default)]
pub struct DialogueTable {
    topics: BTreeMap<(String, String), Arc<Topic>>,
    nodes: BTreeMap<(String, String), Vec<Element>>,
    /// Each character entry's topics in menu order.
    menus: BTreeMap<String, Vec<Arc<Topic>>>,
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match v.get(key).map(|l| &l.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn flag(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn body(c: &Checked, path: &str, v: &Value) -> Vec<Element> {
    let condition = |p: String| {
        c.conditions
            .iter()
            .find(|(q, _)| *q == p)
            .map(|(_, x)| x.clone())
    };
    list(v, "body")
        .iter()
        .enumerate()
        .map(|(i, e)| Element {
            kind: match e.get("kind").and_then(Value::as_str) {
                Some("choice") => Kind::Choice,
                Some("if") => Kind::If,
                Some("else") => Kind::Else,
                Some("do") => Kind::Do,
                Some("jump") => Kind::Jump,
                _ => Kind::Line,
            },
            depth: match e.get("depth").map(|d| &d.kind) {
                Some(ValueKind::Int(d)) => u32::try_from(*d).unwrap_or(0),
                _ => 0,
            },
            label: text(e, "label"),
            text: text(e, "text"),
            tag: e.get("tag").and_then(Value::as_str).map(str::to_owned),
            when: condition(format!("{path}.body[{i}].when")),
            shown: flag(e, "shown"),
            effects: c
                .effects
                .iter()
                .find(|(q, _)| *q == format!("{path}.body[{i}].effect"))
                .map(|(_, x)| x.clone())
                .unwrap_or_default(),
            target: text(e, "target"),
        })
        .collect()
}

impl DialogueTable {
    /// The table of the dialogue entries among validated entries.
    pub fn of<'a>(entries: impl IntoIterator<Item = &'a Checked>) -> Self {
        let mut table = Self::default();
        for c in entries
            .into_iter()
            .filter(|c| c.entry.kind == DIALOGUE_KIND)
        {
            let entry = &c.entry.id;
            for t in list(&c.entry.fields, "topics") {
                let id = text(t, "id");
                let path = format!("topics#{id}");
                let menu = t.get("menu");
                let topic = Topic {
                    entry: entry.clone(),
                    character: text(t, "for"),
                    when: c
                        .conditions
                        .iter()
                        .find(|(q, _)| *q == format!("{path}.when"))
                        .map(|(_, x)| x.clone()),
                    menu: (
                        menu.map(|m| text(m, "text")).unwrap_or_default(),
                        menu.and_then(|m| m.get("tag"))
                            .and_then(Value::as_str)
                            .map(str::to_owned),
                    ),
                    opening: flag(t, "opening"),
                    repeatable: flag(t, "repeatable"),
                    per_entity: flag(t, "per_entity"),
                    order: match t.get("order").map(|o| &o.kind) {
                        Some(ValueKind::Int(o)) => *o,
                        _ => 0,
                    },
                    with: list(t, "with")
                        .iter()
                        .map(|w| (text(w, "speaker"), text(w, "label")))
                        .collect(),
                    body: body(c, &path, t),
                    key: key(entry, &id),
                    id: id.clone(),
                };
                table.topics.insert((entry.clone(), id), Arc::new(topic));
            }
            for n in list(&c.entry.fields, "nodes") {
                let id = text(n, "id");
                let nodes = body(c, &format!("nodes#{id}"), n);
                table.nodes.insert((entry.clone(), id), nodes);
            }
        }
        let mut menus: BTreeMap<String, Vec<Arc<Topic>>> = BTreeMap::new();
        for t in table.topics.values() {
            menus
                .entry(t.character.clone())
                .or_default()
                .push(t.clone());
        }
        for topics in menus.values_mut() {
            // `order`, then entry ID, then topic ID (ENG-DLG-002).
            topics.sort_by(|a, b| (a.order, &a.entry, &a.id).cmp(&(b.order, &b.entry, &b.id)));
        }
        table.menus = menus;
        table
    }

    /// A topic by entry and ID.
    pub fn topic(&self, entry: &str, id: &str) -> Option<&Topic> {
        self.topics
            .get(&(entry.to_owned(), id.to_owned()))
            .map(|t| &**t)
    }

    pub(super) fn node(&self, entry: &str, id: &str) -> Option<&Vec<Element>> {
        self.nodes.get(&(entry.to_owned(), id.to_owned()))
    }
}

/// The world resource holding the current dialogue table.
#[derive(Clone, Default)]
pub struct Dialogues(pub Arc<DialogueTable>);

/// Whether a line waits for the player after its time, or advances on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineAdvance {
    /// It waits for the advance command.
    #[default]
    Wait,
    /// It advances on its own.
    Auto,
}

/// The game settings of dialogue (ENG-DLG, Game settings).
#[derive(Debug, Clone, PartialEq)]
pub struct DialogueSettings {
    /// Whether conversations detain their participants.
    pub detention: bool,
    /// How near the player a participant must be, in meters.
    pub distance: f32,
    /// Whether a line waits for the player.
    pub advance: LineAdvance,
    /// A line's reading time: this base, in seconds…
    pub reading_base: f32,
    /// …plus this per Unicode scalar value of its text.
    pub reading_per_char: f32,
    /// The text key of the leave choice; a game must set it.
    pub leave_text: Option<String>,
}

impl Default for DialogueSettings {
    fn default() -> Self {
        Self {
            detention: false,
            distance: 5.0,
            advance: LineAdvance::Wait,
            reading_base: 1.0,
            reading_per_char: 0.05,
            leave_text: None,
        }
    }
}

serial_struct! {
    /// The shared topics told, as `<entry>#<topic>`, saved under the name `told`.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct ToldTopics { pub topics: Vec<String> }
}

serial_struct! {
    /// An NPC's per-entity topics told, as `<entry>#<topic>`; a persistent component.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct TopicsTold { pub topics: Vec<String> }
}

serial_struct! {
    /// The running conversation, saved under the name `conversation`. With `entry` empty it
    /// is at the topic menu; otherwise at element `at` of topic or node `sub`. `waiting`
    /// tells whether it waits at that element, or runs from it at the next step.
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct Conversation {
        pub active: bool,
        pub owner: u64,
        pub speakers: Vec<u64>,
        pub entry: String,
        pub sub: String,
        pub node: bool,
        pub topic: String,
        pub at: u64,
        pub waiting: bool,
        pub fingerprint: u64,
        pub tag: String,
    }
}

/// What the player's screen shows of the conversation.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Shown {
    /// Nothing waits for the player.
    #[default]
    Nothing,
    /// A line: its label, the persistent ID of whoever speaks it, its text, its tag, and the
    /// message globals' values from when it started.
    Line {
        /// Its label.
        label: String,
        /// Who speaks it; `None` for a label no participant has.
        by: Option<u64>,
        /// Its text in the default language, as its source has it.
        text: String,
        /// Its tag, its text key (ENG-LOC, Text keys).
        tag: Option<String>,
        /// The message globals' values when it started, which it is formatted with.
        globals: GlobalValues,
    },
    /// A choice group: each choice's text, tag, and whether it can be picked.
    Choices(Vec<(String, Option<String>, bool)>),
    /// The topic menu: each topic's menu text and tag, then the leave text.
    Menu(Vec<(String, Option<String>)>, String),
}

/// An entry of the conversation log (ENG-UI, Dialogue).
#[derive(Debug, Clone, PartialEq)]
pub enum Logged {
    /// A line shown: its label, the persistent ID of whoever speaks it, its text, its tag,
    /// and the message globals' values from when it started.
    Line {
        /// Its label.
        label: String,
        /// Who speaks it; `None` for a label no participant has.
        by: Option<u64>,
        /// Its text in the default language, as its source has it.
        text: String,
        /// Its tag, its text key.
        tag: Option<String>,
        /// The message globals' values when it started.
        globals: GlobalValues,
    },
    /// A choice or a topic the player picked: its text and its tag.
    Choice(String, Option<String>),
}

/// The UI commands waiting for the runtime's next step, and what the screen shows.
#[derive(Debug, Clone, Default)]
pub struct ConversationUi {
    pick: Option<usize>,
    advance: bool,
    skip: bool,
    end: bool,
    /// The shown line's time: how long it has shown, its clip's length if it has one, and
    /// its reading time.
    line: Option<LineTime>,
    /// How long the runtime has waited at a line whose clip is loading.
    waited: Option<std::time::Duration>,
    /// Whether the shown line is frozen, and its clip paused, since the last frame whose time
    /// counts for it.
    frozen: bool,
    /// What the screen shows.
    pub shown: Shown,
    /// What each shown choice or menu topic leads to, by index.
    picks: Vec<Pick>,
    /// The lines shown and the choices picked in the current conversation, in order. It is
    /// transient: it starts empty with each conversation, and after a load or reload with
    /// the wait point shown again.
    log: Vec<Logged>,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LineTime {
    pub(super) elapsed: std::time::Duration,
    pub(super) clip: Option<std::time::Duration>,
    pub(super) reading: std::time::Duration,
}

/// The UI command that skips the shown line: it ends at once, and its clip stops.
pub fn skip_line(world: &World) {
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        ui.skip = true;
    }
}

/// Real time that counts for the shown line, measured by the platform's monotonic clock:
/// the caller passes it in frames that run ticks, and in other frames outside Hold while
/// the dialogue screen is the top screen. A line that [`freeze_line`] froze runs again, and
/// its clip resumes.
pub fn pass_line_time(world: &World, dt: std::time::Duration) {
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        if std::mem::take(&mut ui.frozen) {
            cue_clip(world, &ui, Cue::Resume);
        }
        if let Some(line) = ui.line.as_mut() {
            line.elapsed += dt;
        }
        if let Some(waited) = ui.waited.as_mut() {
            *waited += dt;
        }
    }
    super::bark::pass_bark_time(world, dt);
}

/// A frame whose time doesn't count for the shown line, in place of [`pass_line_time`]: one
/// in Hold, or in another state without ticks while a screen is over the dialogue screen,
/// such as a pause menu. The line freezes, and its clip pauses until time passes again, so
/// the two stay in sync (ENG-DLG, Running a conversation).
pub fn freeze_line(world: &World) {
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>()
        && !ui.frozen
    {
        ui.frozen = true;
        cue_clip(world, &ui, Cue::Pause);
    }
}

/// Sends a cue for the shown line's clip, if it has one that is still playing.
fn cue_clip(world: &World, ui: &ConversationUi, cue: Cue) {
    let playing = ui
        .line
        .is_some_and(|t| t.clip.is_some_and(|clip| t.elapsed < clip));
    let tag = world
        .try_resource::<Conversation>()
        .filter(|c| c.active && !c.tag.is_empty())
        .map(|c| c.tag.clone());
    if playing && let Some(tag) = tag {
        send(
            world,
            LineVoice {
                tag,
                cue,
                by: None,
                bark: false,
            },
        );
    }
}

#[derive(Debug, Clone)]
enum Pick {
    Element(usize),
    Disabled,
    Topic(String, String),
    Leave,
}

/// The UI command that picks a shown choice or menu entry, by index; one that can't be
/// picked is ignored.
pub fn pick_choice(world: &World, index: usize) {
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        ui.pick = Some(index);
    }
}

/// The UI command that advances the shown line.
pub fn advance_line(world: &World) {
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        ui.advance = true;
    }
}

/// What the player's screen shows of the conversation.
pub fn shown(world: &World) -> Shown {
    world
        .try_resource::<ConversationUi>()
        .map(|u| u.shown.clone())
        .unwrap_or_default()
}

/// Whether the shown line plays a voice clip in the voice language. A line without one shows
/// its text even with conversation subtitles off (ENG-UI, Subtitles).
pub fn line_has_clip(world: &World) -> bool {
    world
        .try_resource::<ConversationUi>()
        .and_then(|u| u.line)
        .is_some_and(|t| t.clip.is_some())
}

/// The conversation log: the lines shown and the choices and topics picked in the current
/// conversation, in order (ENG-UI, Dialogue).
pub fn conversation_log(world: &World) -> Vec<Logged> {
    world
        .try_resource::<ConversationUi>()
        .map(|u| u.log.clone())
        .unwrap_or_default()
}

/// The persistent ID's live entity, if it is live.
pub(super) fn live(world: &World, id: u64) -> Option<mudwright_ecs::Entity> {
    match world.try_resource::<Streaming>()?.resolve(id) {
        Resolved::Live(e) if world.is_alive(e) => Some(e),
        _ => None,
    }
}

/// How far a live participant stands from the player; `None` if either isn't live.
fn distance(world: &World, id: u64) -> Option<f32> {
    let e = live(world, id)?;
    let player = world.try_resource::<Streaming>()?.player_entity()?;
    let at = world.get::<Transform>(e)?.translation;
    let p = world.get::<Transform>(player)?.translation;
    Some(at.distance(p))
}

pub(super) fn settings(world: &World) -> DialogueSettings {
    world
        .try_resource::<DialogueSettings>()
        .map(|s| s.clone())
        .unwrap_or_default()
}

/// Whether an NPC is present: live, not inert, and within the conversation distance.
fn present(world: &World, id: u64) -> bool {
    live(world, id).is_some_and(|e| !world.has::<Inert>(e))
        && distance(world, id).is_some_and(|d| d <= settings(world).distance)
}

/// An extra speaker's persistent ID: a placed entity `<place>#<name>`, or a unique entry.
fn speaker_id(world: &World, speaker: &str) -> Option<u64> {
    let name = match speaker.split_once('#') {
        Some((place, name)) => EntityName::Placed {
            place: place.to_owned(),
            name: name.to_owned(),
        },
        None => EntityName::Unique {
            kind: crate::define::CHARACTER_KIND.to_owned(),
            id: speaker.to_owned(),
        },
    };
    crate::access::entity_of(world, &name)
}

fn key(entry: &str, topic: &str) -> String {
    format!("{entry}#{topic}")
}

/// Marks a topic told by an NPC; a mark on an NPC that has none yet is a structural change.
fn tell(world: &World, topic: &Topic, npc: u64, apply: &mut dyn FnMut(Change)) {
    let k = topic.key.clone();
    if topic.per_entity {
        let Some(e) = live(world, npc) else {
            return;
        };
        match world.get_mut::<TopicsTold>(e) {
            Some(mut marks) => {
                if !marks.topics.contains(&k) {
                    marks.topics.push(k);
                }
            }
            None => apply(Box::new(move |world| {
                world.insert(e, TopicsTold { topics: vec![k] });
            })),
        }
    } else if let Some(mut told) = world.try_resource_mut::<ToldTopics>()
        && !told.topics.contains(&k)
    {
        told.topics.push(k);
    }
}

pub(super) fn fns(world: &World) -> Option<Rc<LogicFns>> {
    world.try_resource::<SharedLogic>().map(|l| l.0.clone())
}

/// Whether a topic would be offered for the owner now: its extra speakers are present, its
/// condition holds, and it isn't told unless repeatable. `marks` are the owner's per-entity
/// marks, read once per menu.
fn offered(world: &World, topic: &Topic, env: &WorldEnv<'_>, marks: Option<&TopicsTold>) -> bool {
    let told = if topic.per_entity {
        marks.is_some_and(|m| m.topics.contains(&topic.key))
    } else {
        world
            .try_resource::<ToldTopics>()
            .is_some_and(|t| t.topics.contains(&topic.key))
    };
    (topic.repeatable || !told)
        && topic
            .with
            .iter()
            .all(|(s, _)| speaker_id(world, s).is_some_and(|id| present(world, id)))
        && topic
            .when
            .as_ref()
            .is_none_or(|c| eval(&c.tree, env) == RunValue::Bool(true))
}

/// The topics the owner's menu offers now, in menu order.
pub(super) fn offered_topics(world: &World, owner: u64) -> Vec<Arc<Topic>> {
    let (Some(table), Some(fns)) = (
        world.try_resource::<Dialogues>().map(|d| d.0.clone()),
        fns(world),
    ) else {
        return Vec::new();
    };
    let Some(character) = world
        .try_resource::<Streaming>()
        .and_then(|s| s.entry_of(owner))
        .filter(|e| e.kind == crate::define::CHARACTER_KIND)
        .map(|e| e.id)
    else {
        return Vec::new();
    };
    let bound = [("speaker".to_owned(), RunValue::Entity(owner))];
    let env = WorldEnv::bound(world, &fns, &bound);
    let marks = crate::access::read_as::<TopicsTold>(world, owner, "topics_told");
    table
        .menus
        .get(&character)
        .into_iter()
        .flatten()
        .filter(|t| offered(world, t, &env, marks.as_ref()))
        .cloned()
        .collect()
}

/// The topics the owner's menu offers now, in menu order, as (entry, topic).
pub fn menu(world: &World, owner: u64) -> Vec<(String, String)> {
    offered_topics(world, owner)
        .iter()
        .map(|t| (t.entry.clone(), t.id.clone()))
        .collect()
}

/// Starts a conversation owned by an NPC, as `start_conversation` does (ENG-DLG, Starting a
/// conversation). Returns whether it started. Engaging the owner is a structural change,
/// applied by `apply`.
pub fn start_conversation(world: &World, npc: u64, apply: &mut dyn FnMut(Change)) -> bool {
    let running = world
        .try_resource::<Conversation>()
        .is_some_and(|c| c.active);
    let absent = world
        .try_resource::<Streaming>()
        .is_none_or(|s| matches!(s.resolve(npc), Resolved::Gone | Resolved::Unknown));
    if absent {
        log::warn!("`start_conversation` did nothing: the entity {npc:#x} is absent");
        return false;
    }
    let why = if running {
        Some("a conversation runs")
    } else if live(world, npc).is_none() {
        Some("the NPC isn't live")
    } else if live(world, npc).is_some_and(|e| world.has::<Inert>(e)) {
        Some("the NPC is inert")
    } else if !distance(world, npc).is_some_and(|d| d <= settings(world).distance) {
        Some("the NPC is beyond the conversation distance")
    } else {
        None
    };
    if let Some(why) = why {
        log::debug!("`start_conversation({npc:#x})` did nothing: {why}");
        return false;
    }
    // The first opening topic in menu order that would be offered runs at once.
    let opening = world.try_resource::<Dialogues>().and_then(|d| {
        menu(world, npc)
            .into_iter()
            .find(|(e, t)| d.0.topic(e, t).is_some_and(|t| t.opening))
    });
    if let Some(mut c) = world.try_resource_mut::<Conversation>() {
        *c = Conversation {
            active: true,
            owner: npc,
            ..Conversation::default()
        };
        if let Some((entry, topic)) = opening {
            c.entry = entry;
            c.sub = topic.clone();
            c.topic = topic;
        }
    }
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        *ui = ConversationUi::default();
    }
    if let Some(e) = live(world, npc) {
        // A bark the owner was speaking is cut off.
        super::bark::cut(world, e, apply);
        take_part(e, settings(world).detention, apply);
    }
    true
}

/// A participant starts taking part: it is engaged, and detained with the setting on.
fn take_part(e: mudwright_ecs::Entity, detain: bool, apply: &mut dyn FnMut(Change)) {
    apply(Box::new(move |world| {
        engage(world, e, CONVERSATION_REASON);
        if detain {
            world.insert(e, crate::npc::Detained);
        }
    }));
}

/// Ends the running conversation, as the leave choice, `-> end`, and `end_conversation`
/// do: no further element runs, and its participants are no longer engaged.
pub fn end_conversation(world: &World, apply: &mut dyn FnMut(Change)) {
    let Some(mut c) = world.try_resource_mut::<Conversation>() else {
        return;
    };
    if !c.active {
        return;
    }
    let participants: Vec<u64> = std::iter::once(c.owner)
        .chain(c.speakers.iter().copied())
        .collect();
    let tag = std::mem::take(&mut c.tag);
    *c = Conversation::default();
    drop(c);
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        // A clip still playing stops with the conversation.
        let playing = ui
            .line
            .is_some_and(|t| t.clip.is_some_and(|clip| t.elapsed < clip));
        *ui = ConversationUi::default();
        drop(ui);
        if playing && !tag.is_empty() {
            send(
                world,
                LineVoice {
                    tag,
                    cue: Cue::Stop,
                    by: None,
                    bark: false,
                },
            );
        }
    }
    want(world, Wanter::Conversation, Vec::new());
    for id in participants {
        if let Some(e) = live(world, id) {
            apply(Box::new(move |world| {
                disengage(world, e, CONVERSATION_REASON);
                world.remove::<crate::npc::Detained>(e);
            }));
        }
    }
}

/// Ends the conversation from game code.
pub fn end_conversation_now(world: &mut World) {
    let mut changes = Vec::new();
    end_conversation(world, &mut |f| changes.push(f));
    for f in changes {
        f(world);
    }
}

/// The index after element `i`'s subtree is done: past the rest of a choice group, or an
/// `else` after an `if`; once a body ends, past the construct that holds it. `None` at the
/// end of the topic or node.
pub(super) fn after(body: &[Element], i: usize) -> Option<usize> {
    let d = body[i].depth;
    let skip = |j: usize| (j + 1..body.len()).find(|&k| body[k].depth <= body[j].depth);
    let mut k = skip(i);
    match body[i].kind {
        Kind::Choice => {
            while let Some(n) = k.filter(|&n| body[n].depth == d && body[n].kind == Kind::Choice) {
                k = skip(n);
            }
        }
        Kind::If => {
            if let Some(n) = k.filter(|&n| body[n].depth == d && body[n].kind == Kind::Else) {
                k = skip(n);
            }
        }
        _ => {}
    }
    match k {
        Some(n) if body[n].depth == d => Some(n),
        _ if d == 0 => None,
        _ => {
            let parent = (0..i).rev().find(|&p| body[p].depth + 1 == d)?;
            after(body, parent)
        }
    }
}

/// Where a construct's body starts; `None` for an empty body.
pub(super) fn inside(body: &[Element], i: usize) -> Option<usize> {
    body.get(i + 1)
        .filter(|e| e.depth > body[i].depth)
        .map(|_| i + 1)
}

/// The choices of the group that starts at `i`.
fn group(body: &[Element], i: usize) -> Vec<usize> {
    let d = body[i].depth;
    let mut out = vec![i];
    let mut j = i;
    while let Some(n) = (j + 1..body.len()).find(|&k| body[k].depth <= d)
        && body[n].depth == d
        && body[n].kind == Kind::Choice
    {
        out.push(n);
        j = n;
    }
    out
}

/// A fingerprint of a topic's or node's cooked form, so a save or a reload can tell whether
/// it changed: FNV-1a over the elements' debug form, the same on every run.
pub(super) fn fingerprint(body: &[Element]) -> u64 {
    format!("{body:?}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
        })
}

/// Resolves the told marks and the running conversation against the current dialogue
/// table, as loading a save and hot reload do (ENG-DLG, Saves and hot reload). Returns a
/// warning for each mark dropped and for a conversation moved to the menu or ended.
pub fn resolve_dialogue(world: &mut World) -> Vec<String> {
    let mut warnings = Vec::new();
    let Some(table) = world.try_resource::<Dialogues>().map(|d| d.0.clone()) else {
        return warnings;
    };
    let kinds: BTreeMap<&str, bool> = table
        .topics
        .values()
        .map(|t| (t.key.as_str(), t.per_entity))
        .collect();
    let why = |k: &str, per_entity: bool| match kinds.get(k) {
        None => Some("that topic no longer exists"),
        Some(p) if *p != per_entity => Some("that topic changed between shared and per-entity"),
        Some(_) => None,
    };
    if let Some(mut told) = world.try_resource_mut::<ToldTopics>() {
        told.topics.retain(|k| match why(k, false) {
            Some(why) => {
                warnings.push(format!("the told mark of `{k}` is dropped: {why}"));
                false
            }
            None => true,
        });
    }
    let marked: Vec<Entity> = world
        .query::<(Entity, &TopicsTold)>()
        .map(|(e, _)| e)
        .collect();
    let mut dropped = std::collections::BTreeSet::new();
    for e in marked {
        if let Some(mut marks) = world.get_mut::<TopicsTold>(e) {
            marks.topics.retain(|k| match why(k, true) {
                Some(why) => {
                    if dropped.insert(k.clone()) {
                        warnings.push(format!("the told marks of `{k}` are dropped: {why}"));
                    }
                    false
                }
                None => true,
            });
        }
    }
    let Some(mut c) = world.try_resource::<Conversation>().map(|c| c.clone()) else {
        return warnings;
    };
    if !c.active {
        return warnings;
    }
    if !c.entry.is_empty() {
        let body = if c.node {
            table.node(&c.entry, &c.sub).cloned()
        } else {
            table.topic(&c.entry, &c.sub).map(|t| t.body.clone())
        };
        let Some(body) = body else {
            warnings.push(format!(
                "the conversation was at `{}#{}`, which no longer exists; it ends",
                c.entry, c.sub
            ));
            end_conversation_now(world);
            return warnings;
        };
        if fingerprint(&body) != c.fingerprint {
            let found = body
                .iter()
                .position(|e| !c.tag.is_empty() && e.tag.as_deref() == Some(c.tag.as_str()));
            match found {
                Some(i) => {
                    c.at = i as u64;
                    c.fingerprint = fingerprint(&body);
                }
                None => {
                    warnings.push(format!(
                        "the conversation's place in `{}#{}` no longer exists; it returns to the topic menu",
                        c.entry, c.sub
                    ));
                    c.entry.clear();
                    c.sub.clear();
                    c.topic.clear();
                }
            }
        }
    }
    // It shows its wait point again from the start: the line, the group, or the menu.
    c.waiting = false;
    if let Some(mut stored) = world.try_resource_mut::<Conversation>() {
        *stored = c;
    }
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        *ui = ConversationUi::default();
    }
    warnings
}

/// The most elements one step runs, against a loop of jumps that never waits.
const MOST_ELEMENTS: usize = 10_000;

/// One step of the runtime (ENG-DLG, Running a conversation): runs elements until a wait
/// point and returns the effects of the `do` run it stopped at, for the caller to apply.
pub fn step_conversation(world: &World, apply: &mut dyn FnMut(Change)) -> Vec<Effect> {
    let (Some(table), Some(fns)) = (
        world.try_resource::<Dialogues>().map(|d| d.0.clone()),
        fns(world),
    ) else {
        return Vec::new();
    };
    let Some(mut c) = world.try_resource::<Conversation>().map(|c| c.clone()) else {
        return Vec::new();
    };
    if !c.active {
        return Vec::new();
    }
    let (pick, advance, skip, end, picks, line, waited, frozen) =
        match world.try_resource_mut::<ConversationUi>() {
            Some(mut ui) => (
                ui.pick.take(),
                std::mem::take(&mut ui.advance),
                std::mem::take(&mut ui.skip),
                std::mem::take(&mut ui.end),
                ui.picks.clone(),
                ui.line,
                ui.waited,
                ui.frozen,
            ),
            None => return Vec::new(),
        };
    let settings = settings(world);
    // A participant that stopped being live, became inert, or stands beyond the
    // conversation distance plus 1 m ends it.
    let gone = std::iter::once(c.owner)
        .chain(c.speakers.iter().copied())
        .any(|id| match live(world, id) {
            None => true,
            Some(e) => {
                world.has::<Inert>(e)
                    || distance(world, id).is_some_and(|d| d > settings.distance + 1.0)
            }
        });
    if end || gone {
        end_conversation(world, apply);
        return Vec::new();
    }
    // Every live participant is engaged, and detained with the setting on, as loading a
    // save needs, since both are transient (ENG-DLG-042).
    for id in std::iter::once(c.owner).chain(c.speakers.iter().copied()) {
        if let Some(e) = live(world, id) {
            let engaged = world
                .get::<crate::npc::Engaged>(e)
                .is_some_and(|g| g.reasons.contains(CONVERSATION_REASON));
            let detained = world.has::<crate::npc::Detained>(e);
            if !engaged || (settings.detention && !detained) {
                take_part(e, settings.detention, apply);
            }
        }
    }
    let owner = c.owner;
    let bound = [("speaker".to_owned(), RunValue::Entity(owner))];
    let mut shown = None;
    let mut effects = Vec::new();
    let mut ended = false;
    let mut new_line: Option<LineTime> = None;
    let mut line_ended = false;
    let mut new_wait = None;
    let mut logged = Vec::new();
    // The clips of lines the runtime may reach from the wait point it stops at, which the
    // audio layer loads ahead (ENG-AUD, Voice-over).
    let mut wants: Option<Vec<String>> = None;
    let topic_of = |c: &Conversation| table.topic(&c.entry, &c.topic).cloned();
    for _ in 0..MOST_ELEMENTS {
        // At the topic menu.
        if c.entry.is_empty() {
            if !c.waiting {
                let offered = offered_topics(world, owner);
                let items = offered.iter().map(|t| t.menu.clone()).collect();
                let leave = settings.leave_text.clone().unwrap_or_default();
                let mut picks: Vec<Pick> = offered
                    .iter()
                    .map(|t| Pick::Topic(t.entry.clone(), t.id.clone()))
                    .collect();
                picks.push(Pick::Leave);
                wants = Some(
                    offered
                        .iter()
                        .filter_map(|t| line_tag(&t.body, Some(0)))
                        .collect(),
                );
                shown = Some((Shown::Menu(items, leave), picks));
                c.waiting = true;
                break;
            }
            match pick.and_then(|n| picks.get(n)) {
                Some(Pick::Leave) => {
                    ended = true;
                    break;
                }
                Some(Pick::Topic(entry, topic)) => {
                    if let Some(t) = table.topic(entry, topic) {
                        logged.push(Logged::Choice(t.menu.0.clone(), t.menu.1.clone()));
                    }
                    c.entry.clone_from(entry);
                    c.sub.clone_from(topic);
                    c.topic.clone_from(topic);
                    c.node = false;
                    c.at = 0;
                    c.waiting = false;
                    // Extra speakers take part from the first topic that names them.
                    if let Some(t) = table.topic(entry, topic) {
                        for (s, _) in &t.with {
                            if let Some(id) = speaker_id(world, s)
                                && id != owner
                                && !c.speakers.contains(&id)
                                && let Some(e) = live(world, id)
                            {
                                c.speakers.push(id);
                                take_part(e, settings.detention, apply);
                            }
                        }
                    }
                    continue;
                }
                _ => break,
            }
        }
        let body = if c.node {
            table.node(&c.entry, &c.sub).cloned()
        } else {
            table.topic(&c.entry, &c.sub).map(|t| t.body.clone())
        };
        let Some(body) = body else {
            // Its topic or node is gone: back to the menu.
            c.entry.clear();
            c.waiting = false;
            continue;
        };
        let i = usize::try_from(c.at).unwrap_or(usize::MAX);
        let Some(element) = body.get(i) else {
            // The end of a topic or node: the topic is told, and the menu returns.
            if let Some(t) = topic_of(&c) {
                tell(world, &t, owner, apply);
            }
            c.entry.clear();
            c.sub.clear();
            c.topic.clear();
            c.waiting = false;
            continue;
        };
        let go = |c: &mut Conversation, next: Option<usize>| {
            c.at = next.map_or(u64::MAX, |n| n as u64);
            c.waiting = false;
        };
        match element.kind {
            Kind::Line if !c.waiting => {
                let by = match element.label.as_str() {
                    "speaker" => Some(owner),
                    "player" => world
                        .try_resource::<Streaming>()
                        .and_then(|s| s.player_id()),
                    label => topic_of(&c)
                        .and_then(|t| t.with.iter().find(|(_, l)| l == label).cloned())
                        .and_then(|(s, _)| speaker_id(world, &s)),
                };
                let next = line_tag(&body, after(&body, i));
                c.tag = element.tag.clone().unwrap_or_default();
                c.fingerprint = fingerprint(&body);
                // A line whose clip is loading waits for it, then starts with it.
                let Some(clip) =
                    line_start(world, element.tag.as_deref(), waited.unwrap_or_default())
                else {
                    new_wait = Some(waited.unwrap_or_default());
                    wants = Some(element.tag.iter().cloned().chain(next).collect());
                    break;
                };
                // A line is formatted with the globals' values when it starts (ENG-LOC,
                // Message syntax).
                let globals = message_globals(world);
                shown = Some((
                    Shown::Line {
                        label: element.label.clone(),
                        by,
                        text: element.text.clone(),
                        tag: element.tag.clone(),
                        globals: globals.clone(),
                    },
                    Vec::new(),
                ));
                logged.push(Logged::Line {
                    label: element.label.clone(),
                    by,
                    text: element.text.clone(),
                    tag: element.tag.clone(),
                    globals,
                });
                if let (Some(tag), Some(_)) = (&element.tag, clip) {
                    // A line that starts frozen starts its clip paused.
                    let cues = if frozen {
                        &[Cue::Play, Cue::Pause][..]
                    } else {
                        &[Cue::Play]
                    };
                    for &cue in cues {
                        send(
                            world,
                            LineVoice {
                                tag: tag.clone(),
                                cue,
                                by,
                                bark: false,
                            },
                        );
                    }
                }
                wants = Some(element.tag.iter().cloned().chain(next).collect());
                new_line = Some(LineTime {
                    elapsed: std::time::Duration::ZERO,
                    clip,
                    reading: std::time::Duration::from_secs_f32(
                        settings.reading_base
                            + settings.reading_per_char * element.text.chars().count() as f32,
                    ),
                });
                c.waiting = true;
                break;
            }
            Kind::Line => {
                // A clip plays to its end unless skipped; then the line waits for the
                // player, or advances on its own after its clip or reading time.
                let time = line.unwrap_or(LineTime {
                    elapsed: std::time::Duration::ZERO,
                    clip: None,
                    reading: std::time::Duration::ZERO,
                });
                let clip_done = time.clip.is_none_or(|c| time.elapsed >= c);
                let auto = settings.advance == LineAdvance::Auto
                    && time.elapsed >= time.clip.unwrap_or(time.reading);
                if skip {
                    if !clip_done && let Some(tag) = &element.tag {
                        send(
                            world,
                            LineVoice {
                                tag: tag.clone(),
                                cue: Cue::Stop,
                                by: None,
                                bark: false,
                            },
                        );
                    }
                } else if !(advance && clip_done || auto) {
                    break;
                }
                new_line = None;
                line_ended = true;
                go(&mut c, after(&body, i));
            }
            Kind::Choice if !c.waiting => {
                let mut items = Vec::new();
                let mut targets = Vec::new();
                for g in group(&body, i) {
                    let ok = element_holds(world, &fns, &body[g], &bound);
                    if ok || body[g].shown {
                        items.push((body[g].text.clone(), body[g].tag.clone(), ok));
                        targets.push(if ok { Pick::Element(g) } else { Pick::Disabled });
                    }
                }
                if !items.iter().any(|(_, _, ok)| *ok) {
                    // No choice can be picked: the group is skipped.
                    go(&mut c, after(&body, i));
                    continue;
                }
                wants = Some(
                    group(&body, i)
                        .into_iter()
                        .filter_map(|g| line_tag(&body, inside(&body, g)))
                        .collect(),
                );
                shown = Some((Shown::Choices(items), targets));
                c.tag = element.tag.clone().unwrap_or_default();
                c.fingerprint = fingerprint(&body);
                c.waiting = true;
                break;
            }
            Kind::Choice => match pick.and_then(|n| picks.get(n)) {
                Some(Pick::Element(g)) => {
                    let g = *g;
                    logged.push(Logged::Choice(body[g].text.clone(), body[g].tag.clone()));
                    go(&mut c, inside(&body, g).or_else(|| after(&body, g)));
                }
                // A disabled choice, or none, is ignored.
                _ => break,
            },
            Kind::If => {
                if element_holds(world, &fns, element, &bound) {
                    go(&mut c, inside(&body, i).or_else(|| after(&body, i)));
                } else {
                    let otherwise = (i + 1..body.len())
                        .find(|&k| body[k].depth <= element.depth)
                        .filter(|&k| body[k].depth == element.depth && body[k].kind == Kind::Else);
                    match otherwise {
                        Some(e) => go(&mut c, inside(&body, e).or_else(|| after(&body, e))),
                        None => go(&mut c, after(&body, i)),
                    }
                }
            }
            Kind::Else => go(&mut c, after(&body, i)),
            Kind::Do => {
                // The run of consecutive `do` elements is queued, and the step stops.
                let mut j = i;
                while body
                    .get(j)
                    .is_some_and(|e| e.kind == Kind::Do && e.depth == element.depth)
                {
                    effects.extend(content_effects_bound(
                        &format!("dialogue:{}", c.entry),
                        &body[j].effects,
                        &fns,
                        &bound,
                    ));
                    j += 1;
                }
                if let Some(t) = topic_of(&c) {
                    tell(world, &t, owner, apply);
                }
                go(&mut c, after(&body, j - 1));
                wants = Some(line_tag(&body, after(&body, j - 1)).into_iter().collect());
                // Saved here, it resumes after the effects; its next element's tag finds
                // its place if the body changes.
                c.tag =
                    c.at.try_into()
                        .ok()
                        .and_then(|n: usize| body.get(n))
                        .and_then(|e| e.tag.clone())
                        .unwrap_or_default();
                c.fingerprint = fingerprint(&body);
                break;
            }
            Kind::Jump => {
                if element.target == "end" {
                    if let Some(t) = topic_of(&c) {
                        tell(world, &t, owner, apply);
                    }
                    ended = true;
                    break;
                }
                c.sub.clone_from(&element.target);
                c.node = true;
                c.at = 0;
                c.waiting = false;
            }
        }
    }
    if ended {
        end_conversation(world, apply);
        return effects;
    }
    if let Some(mut stored) = world.try_resource_mut::<Conversation>() {
        *stored = c;
    }
    if let Some(tags) = wants {
        want(world, Wanter::Conversation, tags);
    }
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        if new_line.is_some() || line_ended {
            ui.line = new_line;
        }
        ui.waited = new_wait;
        ui.log.extend(logged);
        if let Some((s, p)) = shown {
            ui.shown = s;
            ui.picks = p;
        }
    }
    effects
}

/// The tag of the element at `i` of `body`, if it is a line with one.
fn line_tag(body: &[Element], i: Option<usize>) -> Option<String> {
    i.and_then(|i| body.get(i))
        .filter(|e| e.kind == Kind::Line)
        .and_then(|e| e.tag.clone())
}

fn element_holds(
    world: &World,
    fns: &LogicFns,
    element: &Element,
    bound: &[(String, RunValue)],
) -> bool {
    element
        .when
        .as_ref()
        .is_none_or(|c| eval(&c.tree, &WorldEnv::bound(world, fns, bound)) == RunValue::Bool(true))
}

/// Asks the runtime to end the conversation at its next step, as game code may from a
/// system.
pub fn request_end(world: &World) {
    if let Some(mut ui) = world.try_resource_mut::<ConversationUi>() {
        ui.end = true;
    }
}

#[cfg(test)]
mod tests;
