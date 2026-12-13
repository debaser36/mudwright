//! Barks (ENG-DLG, Barks): a node's lines spoken outside a conversation, advancing on their
//! own, with no menu, engagement, or detention. Transient: a save drops them.

use std::collections::BTreeMap;
use std::time::Duration;

use mudwright_content::{Entry, Expr, KindError, Value, ValueKind, eval, parse_effect};
use mudwright_ecs::{Entity, World};

use super::DIALOGUE_KIND;
use super::conversation::{
    Change, Conversation, Dialogues, Element, Kind, LineTime, after, fns, inside, live, settings,
};
use super::voice::{Cue, LineVoice, Wanter, line_start, send, want};
use crate::effects::WorldEnv;
use crate::message_global::{GlobalValues, message_globals};
use crate::npc::Inert;
use crate::stream::{Resolved, Streaming};

/// An NPC's bark: its node, the element it is at, and the shown line with its time.
#[derive(Debug, Clone)]
pub struct Barking {
    entry: String,
    node: String,
    at: Option<usize>,
    line: Option<(LineTime, ShownBark)>,
    /// How long it has waited at a line whose clip is loading.
    waited: Option<Duration>,
}

/// Why an element can't be in a bark, if it can't: a node that a `say` names has only
/// `speaker` lines and `if` blocks.
fn not_in_bark(element: &Value) -> Option<String> {
    match element.get("kind").and_then(Value::as_str) {
        Some("line") => {
            let label = element.get("label").and_then(Value::as_str).unwrap_or("");
            (label != "speaker").then(|| format!("a line labeled `{label}`"))
        }
        Some("if" | "else") => None,
        Some("choice") => Some("a choice".to_owned()),
        Some("jump") => Some("a jump".to_owned()),
        Some("do") => Some("a `do`".to_owned()),
        other => Some(format!("{other:?}")),
    }
}

/// Every string value of a field tree, with its span start.
fn strings<'a>(v: &'a Value, out: &mut Vec<(&'a str, usize)>) {
    match &v.kind {
        ValueKind::String(s) => out.push((s, v.span.start)),
        ValueKind::Array(items) => items.iter().for_each(|i| strings(i, out)),
        ValueKind::Table(fields) => fields.iter().for_each(|(_, _, f)| strings(f, out)),
        _ => {}
    }
}

/// The check across entries of every kind for `say`: wherever an effect calls it, its node
/// must be a valid bark; otherwise the entry with the call is invalid, with an error at the
/// node's offending element, naming the call (ENG-DLG-033).
pub(super) fn check_says(entries: &[&Entry]) -> Vec<(String, KindError)> {
    let nodes: BTreeMap<(&str, &str), (&Entry, &Value)> = entries
        .iter()
        .filter(|e| e.kind == DIALOGUE_KIND)
        .flat_map(|e| {
            let list = match e.fields.get("nodes").map(|n| &n.kind) {
                Some(ValueKind::Array(items)) => items.as_slice(),
                _ => &[],
            };
            list.iter()
                .filter_map(move |n| Some(((e.id.as_str(), n.get("id")?.as_str()?), (*e, n))))
        })
        .collect();
    let mut out = Vec::new();
    for e in entries {
        let mut texts = Vec::new();
        strings(&e.fields, &mut texts);
        for (text, at) in texts {
            let Ok(mudwright_content::Effect::Call(call)) = parse_effect(text) else {
                continue;
            };
            let Expr::Call { name, args } = &call.expr else {
                continue;
            };
            let Some(Expr::Name {
                parts,
                sub: Some(node),
            }) = args.get(1).map(|a| &a.expr)
            else {
                continue;
            };
            if name != "say" || parts.len() != 1 {
                continue;
            }
            let Some((dialogue, n)) = nodes.get(&(parts[0].as_str(), node.as_str())) else {
                continue;
            };
            let body = match n.get("body").map(|b| &b.kind) {
                Some(ValueKind::Array(items)) => items.as_slice(),
                _ => &[],
            };
            if let Some((element, why)) = body
                .iter()
                .find_map(|el| not_in_bark(el).map(|why| (el, why)))
            {
                out.push((
                    e.kind.clone(),
                    KindError {
                        id: e.id.clone(),
                        at: Some(element.span.start),
                        message: format!(
                            "`say` names the node `{}#{node}`, which can't be a bark: it has {why}",
                            parts[0]
                        ),
                        also: vec![(e.file.clone(), at)],
                        file: Some(dialogue.file.clone()),
                    },
                ));
            }
        }
    }
    out
}

/// Starts a bark, as `say` does; one that can't start does nothing, with a debug entry, or
/// a warning for an absent NPC. Returns whether it started.
pub fn say(
    world: &World,
    npc: u64,
    entry: &str,
    node: &str,
    apply: &mut dyn FnMut(Change),
) -> bool {
    let absent = world
        .try_resource::<Streaming>()
        .is_none_or(|s| matches!(s.resolve(npc), Resolved::Gone | Resolved::Unknown));
    if absent {
        log::warn!("`say` did nothing: the entity {npc:#x} is absent");
        return false;
    }
    let talking = world
        .try_resource::<Conversation>()
        .is_some_and(|c| c.active && (c.owner == npc || c.speakers.contains(&npc)));
    let why = match live(world, npc) {
        None => Some("the NPC isn't live"),
        Some(e) if world.has::<Inert>(e) => Some("the NPC is inert"),
        Some(e) if world.has::<Barking>(e) => Some("the NPC is barking"),
        Some(_) if talking => Some("the NPC is in a conversation"),
        Some(_) => None,
    };
    if let Some(why) = why {
        log::debug!("`say({npc:#x}, {entry}#{node})` did nothing: {why}");
        return false;
    }
    let Some(e) = live(world, npc) else {
        return false;
    };
    let bark = Barking {
        entry: entry.to_owned(),
        node: node.to_owned(),
        at: Some(0),
        line: None,
        waited: None,
    };
    apply(Box::new(move |world| {
        world.insert(e, bark);
    }));
    true
}

/// Cuts off an NPC's bark, as starting a conversation with it does; its clip stops.
pub(super) fn cut(world: &World, e: Entity, apply: &mut dyn FnMut(Change)) {
    let Some(bark) = world.get::<Barking>(e).map(|b| b.clone()) else {
        return;
    };
    if let Some((time, ShownBark { tag: Some(tag), .. })) = &bark.line
        && time.clip.is_some_and(|c| time.elapsed < c)
    {
        let by = world.get::<crate::stream::Persistent>(e).map(|p| p.0);
        send(
            world,
            LineVoice {
                tag: tag.clone(),
                cue: Cue::Stop,
                by,
                bark: true,
            },
        );
    }
    apply(Box::new(move |world| {
        world.remove::<Barking>(e);
    }));
}

/// Passes real time to every shown bark line.
pub(super) fn pass_bark_time(world: &World, dt: Duration) {
    let barking: Vec<Entity> = world
        .query::<(Entity, &Barking)>()
        .map(|(e, _)| e)
        .collect();
    for e in barking {
        if let Some(mut b) = world.get_mut::<Barking>(e) {
            if let Some((time, _)) = b.line.as_mut() {
                time.elapsed += dt;
            }
            if let Some(waited) = b.waited.as_mut() {
                *waited += dt;
            }
        }
    }
}

/// Steps every bark: a line whose clip or reading time is over gives way to the next, and
/// a bark at its node's end stops.
pub(super) fn step_barks(world: &World, apply: &mut dyn FnMut(Change)) {
    let (Some(table), Some(fns)) = (
        world.try_resource::<Dialogues>().map(|d| d.0.clone()),
        fns(world),
    ) else {
        return;
    };
    let settings = settings(world);
    let barking: Vec<(Entity, u64)> = world
        .query::<(Entity, &Barking, &crate::stream::Persistent)>()
        .map(|(e, _, p)| (e, p.0))
        .collect();
    // The clips of every bark's shown or waiting line and of its next line, which the audio
    // layer loads ahead.
    let mut wants = Vec::new();
    for (e, npc) in barking {
        let Some(mut bark) = world.get::<Barking>(e).map(|b| b.clone()) else {
            continue;
        };
        let Some(body) = table.node(&bark.entry, &bark.node).cloned() else {
            apply(Box::new(move |world| {
                world.remove::<Barking>(e);
            }));
            continue;
        };
        let bound = [(
            "speaker".to_owned(),
            mudwright_content::RunValue::Entity(npc),
        )];
        // A bark always advances on its own.
        if let Some((time, ShownBark { tag, .. })) = &bark.line {
            if time.elapsed < time.clip.unwrap_or(time.reading) {
                wants.extend(tag.iter().cloned());
                wants.extend(bark.at.and_then(|i| next_line(&body, i)));
                continue;
            }
            bark.line = None;
            bark.at = bark.at.and_then(|i| after(&body, i));
        }
        while let Some(i) = bark.at {
            let element: &Element = &body[i];
            match element.kind {
                Kind::Line => {
                    wants.extend(element.tag.iter().cloned());
                    wants.extend(next_line(&body, i));
                    // A line whose clip is loading waits for it, then starts with it.
                    let waited = bark.waited.unwrap_or_default();
                    let Some(clip) = line_start(world, element.tag.as_deref(), waited) else {
                        bark.waited = Some(waited);
                        break;
                    };
                    bark.waited = None;
                    if let (Some(tag), Some(_)) = (&element.tag, clip) {
                        send(
                            world,
                            LineVoice {
                                tag: tag.clone(),
                                cue: Cue::Play,
                                by: Some(npc),
                                bark: true,
                            },
                        );
                    }
                    let reading = Duration::from_secs_f32(
                        settings.reading_base
                            + settings.reading_per_char * element.text.chars().count() as f32,
                    );
                    // A bark's line, like a conversation's, is formatted with the globals'
                    // values when it starts (ENG-LOC, Message syntax).
                    bark.line = Some((
                        LineTime {
                            elapsed: Duration::ZERO,
                            clip,
                            reading,
                        },
                        ShownBark {
                            by: npc,
                            text: element.text.clone(),
                            tag: element.tag.clone(),
                            globals: message_globals(world),
                        },
                    ));
                    break;
                }
                Kind::If => {
                    let holds = element.when.as_ref().is_none_or(|c| {
                        eval(&c.tree, &WorldEnv::bound(world, &fns, &bound))
                            == mudwright_content::RunValue::Bool(true)
                    });
                    bark.at = if holds {
                        inside(&body, i).or_else(|| after(&body, i))
                    } else {
                        let otherwise = (i + 1..body.len())
                            .find(|&k| body[k].depth <= element.depth)
                            .filter(|&k| {
                                body[k].depth == element.depth && body[k].kind == Kind::Else
                            });
                        match otherwise {
                            Some(x) => inside(&body, x).or_else(|| after(&body, x)),
                            None => after(&body, i),
                        }
                    };
                }
                // A valid bark has nothing else; anything else ends it.
                _ => bark.at = None,
            }
        }
        if bark.at.is_none() {
            apply(Box::new(move |world| {
                world.remove::<Barking>(e);
            }));
        } else if let Some(mut stored) = world.get_mut::<Barking>(e) {
            *stored = bark;
        }
    }
    want(world, Wanter::Barks, wants);
}

/// The tag of the line after the element at `i`, if the next element is a line with one.
fn next_line(body: &[Element], i: usize) -> Option<String> {
    after(body, i)
        .and_then(|n| body.get(n))
        .filter(|e| e.kind == Kind::Line)
        .and_then(|e| e.tag.clone())
}

/// A bark's shown line, for subtitles.
#[derive(Debug, Clone, PartialEq)]
pub struct ShownBark {
    /// The persistent ID of the NPC that barks it.
    pub by: u64,
    /// Its text in the default language, as its source has it.
    pub text: String,
    /// Its tag, its text key (ENG-LOC, Text keys).
    pub tag: Option<String>,
    /// The message globals' values when it started, which it is formatted with.
    pub globals: GlobalValues,
}

/// The barks being shown, one line per NPC, for subtitles.
pub fn barks(world: &World) -> Vec<ShownBark> {
    world
        .query::<&Barking>()
        .filter_map(|b| b.line.as_ref().map(|(_, line)| line.clone()))
        .collect()
}
