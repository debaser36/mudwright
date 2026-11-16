//! The `dialogue` kind's check function (ENG-DLG, The dialogue kind): topics and nodes share
//! one ID space, every jump names a node of the entry, every label is defined, and the
//! extra speakers' labels are distinct and not reserved.

use std::collections::BTreeSet;

use mudwright_content::{Entry, Value, ValueKind};

/// The labels every topic and node has.
const RESERVED: [&str; 2] = ["speaker", "player"];

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    match v.get(key).map(|l| &l.kind) {
        Some(ValueKind::Array(items)) => items,
        _ => &[],
    }
}

fn text<'a>(v: &'a Value, key: &str) -> Option<(&'a str, usize)> {
    let field = v.get(key)?;
    Some((field.as_str()?, field.span.start))
}

/// The extra speakers' labels of a topic, with the problems among them.
fn speaker_labels<'a>(topic: &'a Value, out: &mut Vec<(usize, String)>) -> BTreeSet<&'a str> {
    let mut labels = BTreeSet::new();
    for speaker in list(topic, "with") {
        let Some((label, at)) = text(speaker, "label") else {
            continue;
        };
        if RESERVED.contains(&label) {
            out.push((
                at,
                format!("an extra speaker can't have the label `{label}`, which the conversation's owner or the player has; give it another with `as <label>`"),
            ));
        } else if !labels.insert(label) {
            out.push((
                at,
                format!("two extra speakers have the label `{label}`; give one another with `as <label>`"),
            ));
        }
    }
    labels
}

/// Checks a body's labels and jumps.
fn check_body(
    body: &[Value],
    labels: &BTreeSet<&str>,
    nodes: &BTreeSet<&str>,
    out: &mut Vec<(usize, String)>,
) {
    for e in body {
        match e.get("kind").and_then(Value::as_str) {
            Some("line") => {
                if let Some((label, at)) = text(e, "label")
                    && !RESERVED.contains(&label)
                    && !labels.contains(label)
                {
                    out.push((
                        at,
                        format!("the label `{label}` is neither `speaker`, `player`, nor an extra speaker's"),
                    ));
                }
            }
            Some("jump") => {
                if let Some((target, at)) = text(e, "target")
                    && target != "end"
                    && !nodes.contains(target)
                {
                    out.push((at, format!("`-> {target}` names no node of this entry")));
                }
            }
            _ => {}
        }
    }
}

/// The check function of the `dialogue` kind.
pub(super) fn check_dialogue(entry: &Entry) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let topics = list(&entry.fields, "topics");
    let nodes = list(&entry.fields, "nodes");
    let topic_ids: BTreeSet<&str> = topics
        .iter()
        .filter_map(|t| text(t, "id"))
        .map(|t| t.0)
        .collect();
    let mut node_ids = BTreeSet::new();
    for n in nodes {
        let Some((id, at)) = text(n, "id") else {
            continue;
        };
        if topic_ids.contains(id) {
            out.push((
                at,
                format!("the node `{id}` has a topic's ID; topics and nodes share one ID space"),
            ));
        }
        node_ids.insert(id);
    }
    // A node can be reached from any topic, so it may use any topic's labels.
    let mut every_label = BTreeSet::new();
    for t in topics {
        let labels = speaker_labels(t, &mut out);
        check_body(list(t, "body"), &labels, &node_ids, &mut out);
        every_label.extend(labels);
    }
    for n in nodes {
        check_body(list(n, "body"), &every_label, &node_ids, &mut out);
    }
    out
}
