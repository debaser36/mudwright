//! Dialogue (ENG-DLG): the `dialogue` content kind and its source format, the dialogue
//! syntax of `.dlg` files.
//!
//! A topic's or node's body is a flat list of elements in written order, each with its
//! depth below the body's top, so a choice's or a branch's body is the run of deeper
//! elements after it. Schemas don't nest, and this keeps the tree in one list.

use std::sync::Arc;

use mudwright_content::{ContentKind, Field, FieldType, KindRegistry, Schema};

use crate::define::CHARACTER_KIND;

mod check;
mod syntax;
mod tags;

pub use tags::{Tagged, tag_lines, tag_source};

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

/// Registers the `dialogue` kind and the dialogue syntax for `.dlg` files.
pub fn register_dialogue_kind(kinds: &mut KindRegistry) {
    kinds.register(dialogue_kind());
    kinds.register_format(DIALOGUE_EXTENSION, Arc::new(syntax::parse_dialogue));
    kinds.register_check_root(DIALOGUE_KIND, Arc::new(tags::check_tags));
}

#[cfg(test)]
mod tests;
