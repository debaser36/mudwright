//! Content kinds and their schemas (ENG-DATA, Content kinds).

/// The engine's kind of named conditions.
pub const CONDITION_KIND: &str = "condition";
/// The engine's kind of variables that belong to no single entry.
pub const VARS_KIND: &str = "vars";

/// The keys every kind's TOML reserves; no schema can redefine them.
pub const RESERVED_KEYS: [&str; 4] = ["id", "replace", "patch", "vars"];

/// A schema field type, from the closed set of ENG-DATA, Content kinds.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldType {
    Bool,
    Int,
    Float,
    /// A string that players don't see.
    Text,
    /// A string players see, in the default language.
    PlayerText,
    /// An entry of the named kind.
    EntryRef(String),
    /// A sub-entry, `<entry>#<sub-entry>`, of the named kind.
    SubEntryRef(String),
    /// A logical path of an asset.
    AssetPath,
    /// A condition in the condition language.
    Condition,
    /// A list of effects, one string each.
    Effects,
    /// A list of one element type.
    List(Box<FieldType>),
    /// A list of sub-entries: tables with an `id` and the fields of their schema.
    SubEntries(Schema),
    /// A table with its own fields.
    Table(Schema),
    /// A table whose keys the kind's check function validates, with values of one type.
    Map(Box<FieldType>),
    /// A table of components by registered name, each value in its component's form,
    /// which the kind's check function validates (ENG-ARCH-015).
    Components,
}

impl FieldType {
    /// The type's name, for errors.
    pub fn name(&self) -> String {
        match self {
            Self::Bool => "a boolean".to_owned(),
            Self::Int => "an integer".to_owned(),
            Self::Float => "a float".to_owned(),
            Self::Text | Self::PlayerText => "a string".to_owned(),
            Self::EntryRef(kind) => format!("a `{kind}` entry ID"),
            Self::SubEntryRef(kind) => format!("a `{kind}` sub-entry reference"),
            Self::AssetPath => "an asset path".to_owned(),
            Self::Condition => "a condition".to_owned(),
            Self::Effects => "a list of effects".to_owned(),
            Self::List(_) | Self::SubEntries(_) => "a list".to_owned(),
            Self::Table(_) | Self::Map(_) => "a table".to_owned(),
            Self::Components => "a table of components".to_owned(),
        }
    }
}

/// One field of a schema.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    /// The key.
    pub name: String,
    /// The type.
    pub ty: FieldType,
    /// Whether an entry must have it.
    pub required: bool,
}

impl Field {
    /// A required field.
    pub fn required(name: &str, ty: FieldType) -> Self {
        Self {
            name: name.to_owned(),
            ty,
            required: true,
        }
    }

    /// An optional field.
    pub fn optional(name: &str, ty: FieldType) -> Self {
        Self {
            name: name.to_owned(),
            ty,
            required: false,
        }
    }
}

/// The fields of an entry, a sub-entry, or a table.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Schema {
    /// The fields, in declaration order.
    pub fields: Vec<Field>,
}

impl Schema {
    /// A schema of these fields.
    pub fn new(fields: Vec<Field>) -> Self {
        Self { fields }
    }

    /// A field by key.
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == name)
    }
}

/// A kind's check function, for rules its schema can't express (stage 5): each problem as
/// the byte offset in the entry's file and a message.
pub type CheckFn =
    std::sync::Arc<dyn Fn(&crate::parse::Entry) -> Vec<(usize, String)> + Send + Sync>;

/// A registered content kind.
#[derive(Clone)]
pub struct ContentKind {
    /// The name, also the TOML array name.
    pub name: String,
    /// The schema of its entries.
    pub schema: Schema,
    /// The cook version, bumped by hand when its cooked form changes.
    pub cook_version: u32,
    /// The check function, if the kind has rules beyond its schema.
    pub check: Option<CheckFn>,
}

impl std::fmt::Debug for ContentKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContentKind")
            .field("name", &self.name)
            .field("schema", &self.schema)
            .field("cook_version", &self.cook_version)
            .finish_non_exhaustive()
    }
}

/// An error a check across entries found in one entry: its ID, the byte offset in its file
/// where the problem is, if known, and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KindError {
    /// The entry's ID.
    pub id: String,
    /// The byte offset in the entry's file.
    pub at: Option<usize>,
    /// What is wrong.
    pub message: String,
    /// Other places the error concerns, as (file, byte offset), which its message names by
    /// line and column, such as the other use of a duplicate.
    pub also: Vec<(String, usize)>,
    /// The file `at` is in, when it isn't the entry's own, such as the dialogue file of a
    /// node that a `say` elsewhere names.
    pub file: Option<String>,
}

/// A check across all active entries of one kind, for rules no single entry can decide,
/// such as IDs derived from several entries colliding (ENG-DATA, Validation stage 5).
pub type CheckAllFn =
    std::sync::Arc<dyn Fn(&[&crate::parse::Entry]) -> Vec<KindError> + Send + Sync>;

/// A check across the active entries of every kind, for rules that relate entries of
/// several kinds, such as a unique entry placed by a place entry: each problem with the
/// kind of the entry it is in.
pub type CheckKindsFn =
    std::sync::Arc<dyn Fn(&[&crate::parse::Entry]) -> Vec<(String, KindError)> + Send + Sync>;

/// A source format's parser: a file's name and text to its entries, each checked by stage 2
/// through [`crate::parse::check_parsed`].
pub type FormatFn =
    std::sync::Arc<dyn Fn(&str, &str, &KindRegistry) -> crate::parse::ParsedFile + Send + Sync>;

/// The marks a kind gives its entry's sub-entries, as (sub-entry ID, mark), for argument
/// checks (see [`crate::LogicRegistry::check_arg`]).
pub type MarkFn =
    std::sync::Arc<dyn Fn(&crate::parse::Entry) -> Vec<(String, String)> + Send + Sync>;

/// The content kind registry, complete after startup.
#[derive(Default)]
pub struct KindRegistry {
    kinds: Vec<ContentKind>,
    formats: Vec<(String, FormatFn)>,
    checks_root: Vec<(String, CheckAllFn)>,
    sub_marks: Vec<(String, MarkFn)>,
    checks_across: Vec<(String, CheckAllFn)>,
    checks_kinds: Vec<CheckKindsFn>,
    bound: Vec<(String, Vec<(String, crate::logic::Type)>)>,
    uncooked: Vec<(String, String)>,
    left_out: Vec<String>,
    component_logic: Vec<(String, ComponentLogic)>,
    text_keys: Vec<(String, TextKeysFn)>,
}

/// A kind's own text keys, for kinds whose player-visible text isn't keyed by kind, entry,
/// sub-entry, and field (ENG-LOC, Text keys), such as dialogue lines keyed by line tag.
pub type TextKeysFn =
    std::sync::Arc<dyn Fn(&crate::parse::Entry) -> Vec<crate::text_keys::TextField> + Send + Sync>;

/// The logic in a component's content form: its condition and effect-list fields, and the
/// names they bind (ADR-0013), such as a trigger's entering entity.
#[derive(Debug, Clone, Default)]
pub struct ComponentLogic {
    /// The fields that hold logic, typed [`FieldType::Condition`] or [`FieldType::Effects`], and
    /// entry references, typed [`FieldType::EntryRef`], which are checked like the entry's own.
    pub fields: Schema,
    /// The names its logic binds, besides those the entry's kind binds.
    pub names: Vec<(String, crate::logic::Type)>,
}

impl std::fmt::Debug for KindRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let across: Vec<&str> = self.checks_across.iter().map(|(k, _)| k.as_str()).collect();
        f.debug_struct("KindRegistry")
            .field("kinds", &self.kinds)
            .field("checks_across", &across)
            .field("component_logic", &self.component_logic)
            .finish()
    }
}

fn check_reserved(kind: &str, schema: &Schema, nested: bool) {
    for field in &schema.fields {
        // Sub-entries reserve `id` too; tables only the entry-level keys at the top.
        if !nested && RESERVED_KEYS.contains(&field.name.as_str()) || nested && field.name == "id" {
            panic!(
                "content kind `{kind}` redefines the reserved key `{}`",
                field.name
            );
        }
        if let FieldType::SubEntries(sub) = &field.ty {
            check_reserved(kind, sub, true);
        }
    }
}

impl KindRegistry {
    /// No kinds.
    pub fn new() -> Self {
        Self::default()
    }

    /// The engine's own kinds: `condition`, whose entries are named conditions held in
    /// `when`, `vars`, whose entries declare variables that belong to no single entry
    /// and have no fields besides their `vars` table (ENG-DATA, World-state variables),
    /// `text`, whose entries hold the messages code shows (ENG-LOC, Text keys), `language`, and the editor's
    /// `scatter_brush` presets, which the cooker leaves out (ENG-EDIT, Scenery scatter brush).
    pub fn with_engine_kinds() -> Self {
        let mut kinds = Self::new();
        kinds.register(ContentKind {
            name: CONDITION_KIND.to_owned(),
            schema: Schema::new(vec![Field::required("when", FieldType::Condition)]),
            cook_version: 1,
            check: None,
        });
        kinds.register(ContentKind {
            name: VARS_KIND.to_owned(),
            schema: Schema::default(),
            cook_version: 1,
            check: None,
        });
        kinds.register(crate::text_keys::text_kind());
        kinds.register(crate::language::language_kind());
        kinds.register(crate::brush::scatter_brush_kind());
        kinds.leave_out(crate::brush::SCATTER_BRUSH_KIND);
        kinds.register_text_keys(
            crate::text_keys::TEXT_KIND,
            std::sync::Arc::new(crate::text_keys::text_entry_keys),
        );
        kinds
    }

    /// Registers a kind. A duplicate name, or a schema that redefines a reserved key, is a
    /// bug and panics, naming the kind and the key (ENG-DATA-047).
    pub fn register(&mut self, kind: ContentKind) {
        assert!(
            self.get(&kind.name).is_none(),
            "content kind `{}` registered twice",
            kind.name
        );
        check_reserved(&kind.name, &kind.schema, false);
        self.kinds.push(kind);
    }

    /// Gives a registered kind its own text keys in place of the derived ones.
    pub fn register_text_keys(&mut self, kind: &str, keys: TextKeysFn) {
        assert!(
            self.get(kind).is_some(),
            "content kind `{kind}` isn't registered"
        );
        self.text_keys.push((kind.to_owned(), keys));
    }

    /// A kind's own text keys, if it has them.
    pub fn text_keys(&self, kind: &str) -> Option<&TextKeysFn> {
        self.text_keys
            .iter()
            .find(|(k, _)| k == kind)
            .map(|(_, f)| f)
    }

    /// A kind by name.
    pub fn get(&self, name: &str) -> Option<&ContentKind> {
        self.kinds.iter().find(|k| k.name == name)
    }

    /// Adds a check across all entries of a registered kind.
    pub fn register_check_across(&mut self, kind: &str, check: CheckAllFn) {
        assert!(
            self.get(kind).is_some(),
            "a check across entries of the unregistered kind `{kind}`"
        );
        self.checks_across.push((kind.to_owned(), check));
    }

    /// Marks a field of a kind as one the cooker leaves out of cooked content, such as a
    /// character's notes for the editor (ENG-ENT, Entity definitions).
    pub fn leave_uncooked(&mut self, kind: &str, field: &str) {
        self.uncooked.push((kind.to_owned(), field.to_owned()));
    }

    /// Marks a kind whose entries the cooker leaves out of cooked content whole, such as the
    /// editor's scatter brush presets (ENG-EDIT, Scenery scatter brush).
    pub fn leave_out(&mut self, kind: &str) {
        self.left_out.push(kind.to_owned());
    }

    /// Whether the cooker leaves a kind's entries out.
    pub fn is_left_out(&self, kind: &str) -> bool {
        self.left_out.iter().any(|k| k == kind)
    }

    /// The fields of a kind the cooker leaves out.
    pub fn uncooked(&self, kind: &str) -> Vec<&str> {
        self.uncooked
            .iter()
            .filter(|(k, _)| k == kind)
            .map(|(_, f)| f.as_str())
            .collect()
    }

    /// Binds names for a kind's logic, such as `user` and `item` for an item's use block
    /// (ADR-0013).
    pub fn bind_names(&mut self, kind: &str, names: Vec<(String, crate::logic::Type)>) {
        self.bound.push((kind.to_owned(), names));
    }

    /// The names a kind binds for its logic.
    pub fn bound_names(&self, kind: &str) -> Vec<(String, crate::logic::Type)> {
        self.bound
            .iter()
            .filter(|(k, _)| k == kind)
            .flat_map(|(_, n)| n.iter().cloned())
            .collect()
    }

    /// Registers the logic in a component's content form: wherever a component table sets
    /// the component, these fields compile as conditions and effect lists, at the path
    /// `<component table's path>.<component>.<field>`.
    pub fn register_component_logic(&mut self, component: &str, logic: ComponentLogic) {
        self.component_logic.push((component.to_owned(), logic));
    }

    /// The logic in a component's content form, if it has any.
    pub fn component_logic(&self, component: &str) -> Option<&ComponentLogic> {
        self.component_logic
            .iter()
            .find(|(c, _)| c == component)
            .map(|(_, l)| l)
    }

    /// Registers the marks a kind gives sub-entries, collected with the index (stage 3).
    pub fn register_sub_marks(&mut self, kind: &str, marks: MarkFn) {
        self.sub_marks.push((kind.to_owned(), marks));
    }

    /// The mark functions of a kind.
    pub fn sub_marks(&self, kind: &str) -> impl Iterator<Item = &MarkFn> {
        self.sub_marks
            .iter()
            .filter(move |(k, _)| k == kind)
            .map(|(_, f)| f)
    }

    /// Registers a check across one content root's entries of a kind, for a rule that holds
    /// within a root, such as unique line tags (ENG-DLG, Line tags). It runs with stage 3,
    /// once per root, and an entry it reports is invalid.
    pub fn register_check_root(&mut self, kind: &str, check: CheckAllFn) {
        self.checks_root.push((kind.to_owned(), check));
    }

    /// The checks across one content root, with their kinds.
    pub fn checks_root(&self) -> impl Iterator<Item = (&str, &CheckAllFn)> {
        self.checks_root.iter().map(|(k, c)| (k.as_str(), c))
    }

    /// Registers the parser of a source format other than the general one, for files with
    /// that extension (ENG-DATA, Source formats).
    ///
    /// # Panics
    ///
    /// For an extension already registered, or the general format's.
    pub fn register_format(&mut self, extension: &str, parse: FormatFn) {
        assert!(
            extension != "toml" && !self.formats.iter().any(|(e, _)| e == extension),
            "the source format `.{extension}` is registered twice"
        );
        self.formats.push((extension.to_owned(), parse));
    }

    /// The parser for a file, by its extension; `None` for the general format.
    pub fn format_for(&self, file: &str) -> Option<&FormatFn> {
        let (_, extension) = file.rsplit_once('.')?;
        self.formats
            .iter()
            .find(|(e, _)| e == extension)
            .map(|(_, f)| f)
    }

    pub fn register_check_kinds(&mut self, check: CheckKindsFn) {
        self.checks_kinds.push(check);
    }

    /// The checks across the entries of every kind.
    pub fn checks_kinds(&self) -> impl Iterator<Item = &CheckKindsFn> {
        self.checks_kinds.iter()
    }

    /// The checks across entries, with their kinds.
    pub fn checks_across(&self) -> impl Iterator<Item = (&str, &CheckAllFn)> {
        self.checks_across.iter().map(|(k, c)| (k.as_str(), c))
    }
}
