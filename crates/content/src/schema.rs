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

/// The content kind registry, complete after startup.
#[derive(Debug, Default)]
pub struct KindRegistry {
    kinds: Vec<ContentKind>,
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
    /// `when`, and `vars`, whose entries declare variables that belong to no single entry
    /// and have no fields besides their `vars` table (ENG-DATA, World-state variables).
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

    /// A kind by name.
    pub fn get(&self, name: &str) -> Option<&ContentKind> {
        self.kinds.iter().find(|k| k.name == name)
    }
}
