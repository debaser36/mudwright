//! Data content: source formats, content kinds and schemas, validation, the condition
//! language, and localization (ENG-DATA, ENG-LOC). It parses untrusted input, so `unwrap`
//! and `expect` are denied outside tests (ENG-ARCH-043).
#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod condition;
pub mod index;
pub mod lines;
pub mod logic;
pub mod parse;
mod robust;
pub mod schema;
pub mod strings;
pub mod value;

pub use condition::{
    CompareOp, Effect, Expr, MAX_DEPTH, Node, Quantifier, SyntaxError, parse_condition,
    parse_effect,
};
pub use index::{RootReport, check_root};
pub use lines::LineIndex;
pub use logic::{
    Compiled, CompiledCondition, CompiledEffect, EffectSig, Env, LogicError, LogicRegistry, Names,
    QuerySig, RunValue, Scope, Type, compile_condition, compile_effect, eval,
};
pub use parse::{ContentError, Entry, KEYWORDS, ParsedFile, SubEntry, is_valid_id, parse_file};
pub use schema::{ContentKind, Field, FieldType, KindRegistry, RESERVED_KEYS, Schema};
pub use value::{Value, ValueKind};
