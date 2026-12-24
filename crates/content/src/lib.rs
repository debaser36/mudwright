//! Data content: source formats, content kinds and schemas, validation, the condition
//! language, and localization (ENG-DATA, ENG-LOC). It parses untrusted input, so `unwrap`
//! and `expect` are denied outside tests (ENG-ARCH-043).
#![forbid(clippy::unwrap_used, clippy::expect_used)]

pub mod bindings;
pub mod brush;
pub mod choice;
pub mod condition;
pub mod conflict;
pub mod cooked;
pub mod export;
pub mod index;
pub mod language;
pub mod lines;
pub mod logic;
pub mod message;
pub mod mod_boot;
pub mod mod_cook;
pub mod mods;
pub mod overrides;
mod parallel;
pub mod parse;
pub mod po;
pub mod reload;
mod robust;
pub mod schema;
pub mod stack;
pub mod strings;
#[cfg(test)]
mod testlog;
pub mod text_keys;
pub mod translation;
pub mod validate;
pub mod value;

pub use bindings::{BINDINGS_KIND, bindings_kind, collect_bindings};
pub use brush::{SCATTER_BRUSH_KIND, ScatterPreset, scatter_brush_kind};
pub use choice::{
    Language, VoiceChoice, declared_languages, first_start_language, installed_voices,
    installed_voices_in, voice_language, voice_options,
};
pub use condition::{
    CompareOp, Effect, Expr, MAX_DEPTH, Node, Quantifier, SyntaxError, parse_condition,
    parse_effect,
};
pub use conflict::Conflict;
pub use cooked::{
    CONTENT_PACKAGE_KIND, CookFailure, ReadError, check_translations, cook_content_mode,
    cook_entries, decode, encode, entry_key, read_all, read_entry, read_root,
};
pub use export::{
    ExportText, export_root, po_date, read_lang_files, refresh_po, template, write_po,
};
pub use index::{RootReport, check_root};
pub use language::{LANGUAGE_KIND, LanguageRules, Number, PluralCategory, language_kind};
pub use lines::LineIndex;
pub use logic::{
    ArgCheckFn, Compiled, CompiledCondition, CompiledEffect, EffectSig, EntityName, Env,
    LogicError, LogicRegistry, MESSAGE_GLOBAL_LIMIT, Names, PLACE_ENTITY_KIND, PLAYER_ENTITY,
    QuerySig, RunValue, Scope, Type, compile_condition, compile_effect, eval, report_non_finite,
};
pub use message::{
    Arg, MAX_NESTING, Message, MessageError, MessageFormatter, NoValues, ValueProblem, Values,
    parse_message,
};
pub use mod_boot::{
    BootCook, MOD_PACKAGES_DIR, ModCookSetup, Quit, RECORD_FILE, cook_mod_list,
    cook_mod_list_until, executable_hash, fingerprint, mod_layers, mod_sources,
};
pub use mod_cook::{MODS_INDEX, MODS_PACKAGE, ModCook, build_id, cook_mods};
pub use mods::{
    ConflictPair, FoundMods, Installed, MANIFEST, MOD_LIST_FILE, MODS_DIR, Manifest, ModEntry,
    ModError, ModForm, ModList, ModSetup, ModState, RESERVED_MOD_IDS, Scan, StoredList, StoredMod,
    Unmet, find_mods, find_mods_for_run, is_valid_mod_id, parse_manifest, scan_mod_dirs,
    store_mod_list,
};
pub use overrides::{overrides_from_toml, overrides_to_toml};
pub use parse::{
    ContentError, Entry, KEYWORDS, Merged, ParsedFile, SOURCE_EXTENSIONS, SubEntry, check_parsed,
    is_valid_id, parse_file, parse_source,
};
pub use po::{PoEntry, PoError, PoFile, parse_po};
pub use reload::{
    BatchWindow, ContentStore, LONGEST, QUIET, ReloadReport, SourceWatcher, initial_value,
};
pub use schema::{
    CONDITION_KIND, CheckAllFn, CheckFn, CheckKindsFn, ComponentLogic, ContentKind, Field,
    FieldType, FormatFn, KindError, KindRegistry, MarkFn, RESERVED_KEYS, Schema, TextKeysFn,
    VARS_KIND,
};
pub use stack::{Layer, ModStatus, StackReport, validate_mods_over, validate_stack};
pub use text_keys::{ENGINE_ROOT, GAME_ROOT, TEXT_KIND, TextField, entry_texts, text_kind};
pub use translation::{
    DefaultMessages, LanguageTable, LocProblem, Localizer, PoSource, SendableTable, Translated,
    check_po_files, po_path, same_tag,
};
pub use validate::{Checked, Validated, Variable, validate, validate_entries};
pub use value::{Value, ValueKind};
