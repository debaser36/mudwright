//! The cooker's checks against cooked meshes and clips (ENG-ANIM, Skeletons and clips; Worn
//! items): every clip of a clip set against the set's skeleton and the skeleton of every
//! character entry that names the set, and the sockets and hidden parts that characters'
//! equipped starting items need of their bodies. A mesh or clip the source doesn't know skips
//! the checks that need it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use mudwright_content::{Entry, KindError, Value as Content};
use mudwright_render::MeshData;

use super::clip_def::{CLIP_SET_FIELD, CLIP_SET_KIND, ClipSetDef};
use crate::define::{CHARACTER_KIND, ITEM_KIND, SLOT_KIND};
use crate::place::BoundsSource;

/// How many clips an error names before it counts the rest.
const NAMED_CLIPS: usize = 3;

fn error(kind: &str, id: &str, at: usize, message: String) -> (String, KindError) {
    (
        kind.to_owned(),
        KindError {
            id: id.to_owned(),
            at: Some(at),
            message,
            also: Vec::new(),
            file: None,
        },
    )
}

/// `clips` as a list in a message: the first few, and how many more.
fn named(clips: &[&str]) -> String {
    let mut shown: Vec<String> = clips
        .iter()
        .take(NAMED_CLIPS)
        .map(|c| format!("`{c}`"))
        .collect();
    let rest = clips.len().saturating_sub(NAMED_CLIPS);
    if rest > 0 {
        shown.push(format!("{rest} more"));
    }
    match shown.split_last() {
        Some((last, first)) if !first.is_empty() => format!("{} and {last}", first.join(", ")),
        _ => shown.concat(),
    }
}

/// The clips of `set`, each once, in cue order.
fn clips(set: &ClipSetDef) -> Vec<&str> {
    let mut seen = BTreeSet::new();
    set.cues
        .values()
        .map(|c| &*c.clip)
        .filter(|c| seen.insert(*c))
        .collect()
}

/// Why `set`'s clips fail the bone check against `target`, by the rule of binding
/// ([`super::Bound::new`]): `target` lacks the root bone of the set's skeleton,
/// `reference`, or clips share no bones with it. `None` if they fit.
fn misfit(
    set: &ClipSetDef,
    reference: Option<&MeshData>,
    target: &MeshData,
    source: &dyn BoundsSource,
) -> Option<String> {
    let has = |bone: &str| target.bones.iter().any(|b| b.name == bone);
    let all = clips(set);
    if let Some(root) = reference.and_then(|r| r.bones.first())
        && !has(&root.name)
    {
        let failing = if all.is_empty() {
            String::new()
        } else {
            format!(", so the clips {} fail", named(&all))
        };
        return Some(format!(
            "it lacks the root bone `{}` of the set's skeleton `{}`{failing}",
            root.name, set.mesh
        ));
    }
    let failing: Vec<&str> = all
        .into_iter()
        .filter(|c| {
            source.clip(c).is_some_and(|clip| {
                !clip.tracks.is_empty() && !clip.tracks.iter().any(|t| has(&t.bone))
            })
        })
        .collect();
    match failing.len() {
        0 => None,
        1 => Some(format!(
            "the clip {} shares no bones with it",
            named(&failing)
        )),
        _ => Some(format!(
            "the clips {} share no bones with it",
            named(&failing)
        )),
    }
}

/// The number of sets between each clip set and the root of its `extends` chain, so a base
/// set is checked before the sets that extend it.
fn depths(entries: &[&Entry]) -> BTreeMap<String, usize> {
    let extends: BTreeMap<&str, &str> = entries
        .iter()
        .filter(|e| e.kind == CLIP_SET_KIND)
        .filter_map(|e| Some((e.id.as_str(), e.fields.get("extends")?.as_str()?)))
        .collect();
    let mut out = BTreeMap::new();
    for e in entries.iter().filter(|e| e.kind == CLIP_SET_KIND) {
        let mut at = e.id.as_str();
        let mut depth = 0;
        while let Some(next) = extends.get(at) {
            at = next;
            depth += 1;
            if depth > extends.len() {
                break;
            }
        }
        out.insert(e.id.clone(), depth);
    }
    out
}

fn text<'a>(entry: &'a Entry, key: &str) -> Option<&'a str> {
    entry.fields.get(key).and_then(Content::as_str)
}

/// The cooker's checks of clip sets, slot sockets, and hidden parts against what `source`
/// knows of the cooked meshes and clips (ENG-ANIM-033, ENG-ANIM-034).
pub fn check_skeletons(entries: &[&Entry], source: &dyn BoundsSource) -> Vec<(String, KindError)> {
    let mut out = Vec::new();
    let sets = ClipSetDef::of_entries(entries.iter().copied());
    let by_kind = |kind: &str| -> BTreeMap<&str, &Entry> {
        entries
            .iter()
            .filter(|e| e.kind == kind)
            .map(|e| (e.id.as_str(), *e))
            .collect()
    };
    let (set_entries, slots, items) = (
        by_kind(CLIP_SET_KIND),
        by_kind(SLOT_KIND),
        by_kind(ITEM_KIND),
    );

    // Each set's clips against its own skeleton, once per clip and mesh, on the set that
    // extends the fewest others.
    let depth = depths(entries);
    let mut order: Vec<&str> = set_entries.keys().copied().collect();
    order.sort_by_key(|id| (depth.get(*id).copied().unwrap_or(0), *id));
    let mut checked = BTreeSet::new();
    for id in order {
        let (Some(set), Some(entry)) = (sets.get(id), set_entries.get(id)) else {
            continue;
        };
        let Some(reference) = source.mesh(&set.mesh) else {
            continue;
        };
        let mut own = (**set).clone();
        own.cues
            .retain(|_, c| checked.insert((Arc::clone(&c.clip), Arc::clone(&set.mesh))));
        if let Some(why) = misfit(&own, None, &reference, source) {
            let at = entry
                .fields
                .get("cues")
                .map_or(entry.fields.span.start, |v| v.span.start);
            out.push(error(
                CLIP_SET_KIND,
                id,
                at,
                format!(
                    "the set's clips don't fit its skeleton `{}`: {why}",
                    set.mesh
                ),
            ));
        }
    }

    for character in entries.iter().filter(|e| e.kind == CHARACTER_KIND) {
        let Some(body) = text(character, "body") else {
            continue;
        };
        let Some(mesh) = source.mesh(body) else {
            continue;
        };
        let set = text(character, CLIP_SET_FIELD).and_then(|s| sets.get(s));
        // A body that is its set's own mesh was checked with the set.
        if let Some(set) = set.filter(|s| *s.mesh != *body) {
            let reference = source.mesh(&set.mesh);
            if let Some(why) = misfit(set, reference.as_deref(), &mesh, source) {
                let at = character
                    .fields
                    .get(CLIP_SET_FIELD)
                    .map_or(0, |v| v.span.start);
                out.push(error(
                    CHARACTER_KIND,
                    &character.id,
                    at,
                    format!(
                        "the clip set `{}` doesn't fit the skeleton of the body `{body}`: {why}",
                        set.name
                    ),
                ));
            }
        }
        // A clip set's socket of a name wins over the skeleton's, as when items are placed.
        let has_socket =
            |name: &str| match set.and_then(|s| s.sockets.iter().find(|k| k.name == name)) {
                Some(socket) => mesh.bones.iter().any(|b| b.name == socket.bone),
                None => mesh.sockets.iter().any(|k| k.name == name),
            };
        let mut seen = BTreeSet::new();
        for row in crate::items::rows(character.fields.get("items")) {
            let Some(slot) = row.equipped.as_deref() else {
                continue;
            };
            for field in ["stowed_socket", "wielded_socket"] {
                let Some(socket) = slots.get(slot).and_then(|s| text(s, field)) else {
                    continue;
                };
                if !has_socket(socket) && seen.insert((slot.to_owned(), socket.to_owned())) {
                    out.push(error(
                        CHARACTER_KIND,
                        &character.id,
                        row.at,
                        format!(
                            "the starting item `{}` is equipped in the slot `{slot}`, whose \
                             `{field}` `{socket}` the skeleton of the body `{body}` lacks",
                            row.item
                        ),
                    ));
                }
            }
            let hides = items
                .get(row.item.as_str())
                .and_then(|i| i.fields.get("hides"));
            for part in super::clip_def::texts(hides) {
                let known = mesh.primitives.iter().any(|p| p.name == part);
                if !known && seen.insert((row.item.clone(), part.clone())) {
                    out.push(error(
                        CHARACTER_KIND,
                        &character.id,
                        row.at,
                        format!(
                            "the starting item `{}` hides `{part}`, which isn't a part of the \
                             body `{body}`",
                            row.item
                        ),
                    ));
                }
            }
        }
    }
    out
}
