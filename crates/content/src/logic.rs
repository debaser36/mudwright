//! Stage 4 of validation: conditions and effects compile against the index and the
//! registries of query functions and effect types (ENG-DATA, Condition language; Effects in
//! content; ENG-ARCH, Logic in content). Compiled trees are what runs; [`eval`] evaluates one
//! with numbers that can't fail.

use std::collections::{BTreeMap, BTreeSet};

use crate::condition::{CompareOp, Effect, Expr, Node, Quantifier};

/// A value type of the condition language.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Type {
    Bool,
    Int,
    Float,
    /// An entry of a kind.
    Entry(String),
    /// A sub-entry of a kind.
    SubEntry(String),
    /// An entity (ADR-0013).
    Entity,
    /// A logical path of an asset.
    Asset,
    /// A collection a query function returns.
    Collection(Box<Type>),
    /// An entry of one of these kinds that isn't unique, such as what an effect spawns
    /// (ENG-ENT, Entity definitions).
    Template(Vec<String>),
    /// An integer that isn't negative, such as an amount of time to skip: a negative
    /// literal is invalid content.
    Amount,
}

impl Type {
    fn describe(&self) -> String {
        match self {
            Self::Bool => "a boolean".to_owned(),
            Self::Int => "an integer".to_owned(),
            Self::Float => "a float".to_owned(),
            Self::Entry(k) => format!("a `{k}` entry"),
            Self::SubEntry(k) => format!("a `{k}` sub-entry"),
            Self::Entity => "an entity".to_owned(),
            Self::Asset => "an asset path".to_owned(),
            Self::Collection(t) => format!("a collection of {}", t.describe()),
            Self::Template(kinds) => format!("an entry of the kinds {}", kinds.join(", ")),
            Self::Amount => "an integer of 0 or more".to_owned(),
        }
    }
}

/// A registered query function's signature.
#[derive(Debug, Clone, PartialEq)]
pub struct QuerySig {
    /// Its name in content.
    pub name: String,
    /// Its parameter types.
    pub params: Vec<Type>,
    /// What it returns.
    pub returns: Type,
}

/// A registered effect type's signature.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectSig {
    /// Its name in content.
    pub name: String,
    /// Its parameter types.
    pub params: Vec<Type>,
}

/// A check of a literal sub-entry argument of a query function or effect type, beyond its
/// type, such as `told` naming a shared topic: given the argument's kind, entry, and
/// sub-entry, and the index, the error message if it doesn't fit.
pub type ArgCheckFn =
    std::sync::Arc<dyn Fn(&str, &str, &str, &Names) -> Option<String> + Send + Sync>;

#[derive(Clone)]
struct ArgCheck {
    function: String,
    param: usize,
    check: ArgCheckFn,
}

impl std::fmt::Debug for ArgCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ArgCheck({}, {})", self.function, self.param)
    }
}

/// The query functions and effect types the engine and the game register (ENG-ARCH-009).
#[derive(Debug, Clone, Default)]
pub struct LogicRegistry {
    queries: Vec<QuerySig>,
    effects: Vec<EffectSig>,
    arg_checks: Vec<ArgCheck>,
    message_globals: Vec<String>,
}

/// How many message globals a game may register (ENG-LOC, Message syntax).
pub const MESSAGE_GLOBAL_LIMIT: usize = 16;

impl LogicRegistry {
    /// No functions.
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a query function; a duplicate name is a bug and panics.
    pub fn query(&mut self, name: &str, params: Vec<Type>, returns: Type) {
        assert!(
            self.query_index(name).is_none(),
            "query function `{name}` registered twice"
        );
        self.queries.push(QuerySig {
            name: name.to_owned(),
            params,
            returns,
        });
    }

    /// Registers an effect type; a duplicate name is a bug and panics.
    pub fn effect(&mut self, name: &str, params: Vec<Type>) {
        assert!(
            self.effect_index(name).is_none(),
            "effect type `{name}` registered twice"
        );
        self.effects.push(EffectSig {
            name: name.to_owned(),
            params,
        });
    }

    /// Registers the name of a message global, a value every message may read without its
    /// caller passing it; the world layer supplies its value when a message is formatted.
    /// A duplicate name, or more than [`MESSAGE_GLOBAL_LIMIT`], is a bug and panics.
    pub fn message_global(&mut self, name: &str) {
        assert!(
            !self.message_globals.iter().any(|g| g == name),
            "message global `{name}` registered twice"
        );
        assert!(
            self.message_globals.len() < MESSAGE_GLOBAL_LIMIT,
            "more than {MESSAGE_GLOBAL_LIMIT} message globals registered"
        );
        self.message_globals.push(name.to_owned());
    }

    /// The names of the message globals, in registration order.
    pub fn message_globals(&self) -> Vec<&str> {
        self.message_globals.iter().map(String::as_str).collect()
    }

    fn query_index(&self, name: &str) -> Option<usize> {
        self.queries.iter().position(|q| q.name == name)
    }

    fn effect_index(&self, name: &str) -> Option<usize> {
        self.effects.iter().position(|e| e.name == name)
    }

    /// Registers a check of a query function's or effect type's sub-entry parameter, run
    /// wherever a call passes a literal sub-entry there, in any kind; its error points at
    /// the argument.
    pub fn check_arg(&mut self, function: &str, param: usize, check: ArgCheckFn) {
        self.arg_checks.push(ArgCheck {
            function: function.to_owned(),
            param,
            check,
        });
    }

    /// A query function's signature by index.
    pub fn query_sig(&self, index: usize) -> Option<&QuerySig> {
        self.queries.get(index)
    }

    /// An effect type's signature by its index.
    pub fn effect_sig(&self, index: usize) -> Option<&EffectSig> {
        self.effects.get(index)
    }
}

/// The kind of place entries, whose entities content names as `<place entry>#<name>`
/// (ENG-DATA, Condition language).
pub const PLACE_ENTITY_KIND: &str = "place";
/// The bare name of the player's entity in an entity parameter (ENG-ENT, Entity
/// definitions).
pub const PLAYER_ENTITY: &str = "player";

/// An entity that content names in an entity parameter (ADR-0013).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EntityName {
    /// The player's entity.
    Player,
    /// A unique entry's entity, by its kind and entry ID.
    Unique { kind: String, id: String },
    /// A placed entity, by its place entry and its name there.
    Placed { place: String, name: String },
}

/// A compiled expression: what runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Compiled {
    Bool(bool),
    Int(i64),
    Float(f64),
    Asset(String),
    Entry {
        kind: String,
        id: String,
    },
    SubEntry {
        kind: String,
        entry: String,
        sub: String,
    },
    /// A world-state variable by its full name.
    Var(String),
    /// A name the entry's kind binds for its logic.
    KindName(String),
    /// A named condition by entry ID; it stays a reference (ENG-DATA, Cooked form).
    Named(String),
    /// A quantifier's bound name, by nesting slot.
    Bound(usize),
    /// An entity content names.
    Entity(EntityName),
    /// An integer converted to float.
    ToFloat(Box<Compiled>),
    Call {
        query: usize,
        args: Vec<Compiled>,
    },
    Not(Box<Compiled>),
    Neg(Box<Compiled>),
    And(Box<Compiled>, Box<Compiled>),
    Or(Box<Compiled>, Box<Compiled>),
    Add(Box<Compiled>, Box<Compiled>),
    Sub(Box<Compiled>, Box<Compiled>),
    Compare(CompareOp, Box<Compiled>, Box<Compiled>),
    Quant {
        quantifier: Quantifier,
        collection: Box<Compiled>,
        body: Box<Compiled>,
    },
}

/// A compiled effect.
#[derive(Debug, Clone, PartialEq)]
pub enum CompiledEffect {
    /// An effect type and its arguments.
    Call { effect: usize, args: Vec<Compiled> },
    /// Setting a variable by its full name.
    Assign { var: String, value: Compiled },
}

/// An error of the logic stage at a byte offset in the condition's text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogicError {
    /// The byte offset in the text.
    pub at: usize,
    /// What is wrong.
    pub message: String,
}

/// What names mean while compiling: the index's entries and variables, named conditions,
/// and the current entry's own variables and kind-bound names.
#[derive(Debug, Default)]
pub struct Names {
    /// Entry IDs by kind.
    pub entries: BTreeMap<String, Vec<String>>,
    /// Sub-entry IDs by kind and entry.
    pub sub_entries: BTreeMap<(String, String), Vec<String>>,
    /// Every variable by full name, with its type.
    pub vars: BTreeMap<String, Type>,
    /// Named conditions by ID.
    pub named: Vec<String>,
    /// Unique entries by entry ID, with their kinds.
    pub unique: BTreeMap<String, String>,
    /// Marks that their kinds give sub-entries, such as a topic's `per_entity`, by kind,
    /// entry, and sub-entry.
    pub marks: BTreeMap<(String, String, String), Vec<String>>,
}

impl Names {
    /// The index of validated entries, as validation built it, for logic compiled after
    /// validation, such as the debug console's (ENG-DIAG, Console commands).
    pub fn of<'a>(
        entries: impl IntoIterator<Item = &'a crate::Checked>,
        kinds: &crate::KindRegistry,
    ) -> Self {
        let mut names = Self::default();
        for c in entries {
            names.add_entry(&c.entry, kinds);
            for v in &c.vars {
                names.vars.insert(v.full_name.clone(), v.ty.clone());
            }
        }
        names
    }

    /// Adds an entry's ID, sub-entries, marks, and what its kind and fields name, but not its
    /// variables.
    pub fn add_entry(&mut self, entry: &crate::parse::Entry, kinds: &crate::KindRegistry) {
        self.entries
            .entry(entry.kind.clone())
            .or_default()
            .push(entry.id.clone());
        for sub in &entry.sub_entries {
            self.sub_entries
                .entry((entry.kind.clone(), entry.id.clone()))
                .or_default()
                .push(sub.id.clone());
        }
        for marks in kinds.sub_marks(&entry.kind) {
            for (sub, mark) in marks(entry) {
                self.marks
                    .entry((entry.kind.clone(), entry.id.clone(), sub))
                    .or_default()
                    .push(mark);
            }
        }
        if entry.kind == crate::CONDITION_KIND {
            self.named.push(entry.id.clone());
        }
        // A unique entry's ID names its entity (ENG-ENT, Entity definitions).
        if entry.fields.get("unique").and_then(crate::Value::as_bool) == Some(true) {
            self.unique.insert(entry.id.clone(), entry.kind.clone());
        }
    }

    /// Whether a sub-entry carries a mark.
    pub fn marked(&self, kind: &str, entry: &str, sub: &str, mark: &str) -> bool {
        self.marks
            .get(&(kind.to_owned(), entry.to_owned(), sub.to_owned()))
            .is_some_and(|m| m.iter().any(|x| x == mark))
    }
}

/// The entry a condition belongs to.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    /// Its kind.
    pub kind: String,
    /// Its ID.
    pub id: String,
    /// Names its kind binds for its logic, with their types (ADR-0013).
    pub kind_names: Vec<(String, Type)>,
}

struct Compiler<'a> {
    logic: &'a LogicRegistry,
    names: &'a Names,
    scope: &'a Scope,
    bound: Vec<(String, Type)>,
    in_quantifier: bool,
    named_used: Vec<(String, usize)>,
    named_in_quantifier: Vec<(String, usize)>,
}

fn err<T>(at: usize, message: impl Into<String>) -> Result<T, LogicError> {
    Err(LogicError {
        at,
        message: message.into(),
    })
}

impl Compiler<'_> {
    fn own_var(&self, short: &str) -> Option<(String, Type)> {
        let full = format!("{}.{}.{short}", self.scope.kind, self.scope.id);
        self.names.vars.get(&full).map(|t| (full, t.clone()))
    }

    /// A bare name outside a reference parameter: a bound name, a kind-bound name, a
    /// variable of the entry, or a named condition, exactly one of them (ENG-DATA-046).
    fn bare(&self, name: &str, at: usize) -> Result<(Compiled, Type), LogicError> {
        let mut found: Vec<(&str, Compiled, Type)> = Vec::new();
        if let Some(slot) = self.bound.iter().rposition(|(n, _)| n == name) {
            found.push((
                "a quantifier's bound name",
                Compiled::Bound(slot),
                self.bound[slot].1.clone(),
            ));
        }
        if let Some((_, t)) = self.scope.kind_names.iter().find(|(n, _)| n == name) {
            found.push((
                "a name the kind binds",
                Compiled::KindName(name.to_owned()),
                t.clone(),
            ));
        }
        if let Some((full, t)) = self.own_var(name) {
            found.push(("a variable of this entry", Compiled::Var(full), t));
        }
        if self.names.named.iter().any(|n| n == name) {
            found.push((
                "a named condition",
                Compiled::Named(name.to_owned()),
                Type::Bool,
            ));
        }
        match found.len() {
            0 => err(at, format!("unknown name `{name}`")),
            1 => {
                let (_, c, t) = found.remove(0);
                Ok((c, t))
            }
            _ => err(
                at,
                format!(
                    "`{name}` could mean {}: rename one",
                    found
                        .iter()
                        .map(|(what, _, _)| *what)
                        .collect::<Vec<_>>()
                        .join(" or ")
                ),
            ),
        }
    }

    /// An argument for a parameter of type `want`.
    fn arg(&mut self, node: &Node, want: &Type) -> Result<Compiled, LogicError> {
        if let (Expr::Name { parts, sub }, Type::Entry(kind) | Type::SubEntry(kind)) =
            (&node.expr, want)
            && parts.len() == 1
        {
            let id = &parts[0];
            let is_entry = self
                .names
                .entries
                .get(kind)
                .is_some_and(|ids| ids.contains(id));
            let holder = self.bare(id, node.at).ok();
            match (want, sub) {
                (Type::Entry(_), None) => {
                    if is_entry && holder.is_some() {
                        return err(
                            node.at,
                            format!(
                                "`{id}` could mean a `{kind}` entry or another name: rename one"
                            ),
                        );
                    }
                    if is_entry {
                        return Ok(Compiled::Entry {
                            kind: kind.clone(),
                            id: id.clone(),
                        });
                    }
                }
                (Type::SubEntry(_), Some(s)) => {
                    let subs = self.names.sub_entries.get(&(kind.clone(), id.clone()));
                    if subs.is_some_and(|l| l.contains(s)) {
                        return Ok(Compiled::SubEntry {
                            kind: kind.clone(),
                            entry: id.clone(),
                            sub: s.clone(),
                        });
                    }
                    return err(node.at, format!("no `{kind}` sub-entry `{id}#{s}`"));
                }
                _ => {}
            }
        }
        if let (Expr::Name { parts, sub: None }, Type::Template(kinds)) = (&node.expr, want)
            && parts.len() == 1
        {
            let id = &parts[0];
            let found: Vec<&String> = kinds
                .iter()
                .filter(|k| {
                    self.names
                        .entries
                        .get(*k)
                        .is_some_and(|ids| ids.contains(id))
                })
                .collect();
            return match found.as_slice() {
                [] => err(
                    node.at,
                    format!("`{id}` is no entry of the kinds {}", kinds.join(", ")),
                ),
                [kind] if self.names.unique.contains_key(id) => err(
                    node.at,
                    format!("the unique entry `{id}` can't be spawned; place it instead"),
                ),
                [kind] => Ok(Compiled::Entry {
                    kind: (*kind).clone(),
                    id: id.clone(),
                }),
                several => err(
                    node.at,
                    format!(
                        "`{id}` names entries of several kinds: {}",
                        several
                            .iter()
                            .map(|k| k.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ),
            };
        }
        if let (Expr::Name { parts, sub }, Type::Entity) = (&node.expr, want)
            && parts.len() == 1
        {
            let id = &parts[0];
            match sub {
                Some(name) => {
                    let place = (PLACE_ENTITY_KIND.to_owned(), id.clone());
                    if self
                        .names
                        .sub_entries
                        .get(&place)
                        .is_some_and(|l| l.contains(name))
                    {
                        return Ok(Compiled::Entity(EntityName::Placed {
                            place: id.clone(),
                            name: name.clone(),
                        }));
                    }
                    return err(node.at, format!("no placed entity `{id}#{name}`"));
                }
                None => {
                    let named = if id == PLAYER_ENTITY {
                        Some(EntityName::Player)
                    } else {
                        self.names.unique.get(id).map(|kind| EntityName::Unique {
                            kind: kind.clone(),
                            id: id.clone(),
                        })
                    };
                    if let Some(named) = named {
                        if self.bare(id, node.at).is_ok() {
                            return err(
                                node.at,
                                format!("`{id}` could mean an entity or another name: rename one"),
                            );
                        }
                        return Ok(Compiled::Entity(named));
                    }
                }
            }
        }
        if *want == Type::Amount {
            let negative = match &node.expr {
                Expr::Int(i) => *i < 0,
                Expr::Neg(inner) => matches!(inner.expr, Expr::Int(i) if i > 0),
                _ => false,
            };
            if negative {
                return err(node.at, "a negative amount; it must be 0 or more");
            }
            let (c, t) = self.expr(node)?;
            return self.coerce(c, &t, &Type::Int, node.at);
        }
        if let (Expr::Asset(path), Type::Asset) = (&node.expr, want) {
            return Ok(Compiled::Asset(path.clone()));
        }
        let (c, t) = self.expr(node)?;
        self.coerce(c, &t, want, node.at)
    }

    /// Matches a type to the one wanted; an integer converts to float, nothing else does
    /// (ENG-DATA-051).
    fn coerce(
        &self,
        c: Compiled,
        have: &Type,
        want: &Type,
        at: usize,
    ) -> Result<Compiled, LogicError> {
        if have == want {
            Ok(c)
        } else if *have == Type::Int && *want == Type::Float {
            Ok(Compiled::ToFloat(Box::new(c)))
        } else {
            err(
                at,
                format!("expected {}, found {}", want.describe(), have.describe()),
            )
        }
    }

    /// An argument, with the checks registered for its parameter.
    fn checked_arg(
        &mut self,
        function: &str,
        param: usize,
        node: &Node,
        want: &Type,
    ) -> Result<Compiled, LogicError> {
        let c = self.arg(node, want)?;
        if let Compiled::SubEntry { kind, entry, sub } = &c {
            for check in self
                .logic
                .arg_checks
                .iter()
                .filter(|k| k.function == function && k.param == param)
            {
                if let Some(message) = (check.check)(kind, entry, sub, self.names) {
                    return err(node.at, message);
                }
            }
        }
        Ok(c)
    }

    fn call(
        &mut self,
        name: &str,
        args: &[Node],
        at: usize,
    ) -> Result<(Compiled, Type), LogicError> {
        let Some(index) = self.logic.query_index(name) else {
            return err(at, format!("unknown query function `{name}`"));
        };
        let sig = self.logic.queries[index].clone();
        if args.len() != sig.params.len() {
            return err(
                at,
                format!(
                    "`{name}` takes {} arguments, not {}",
                    sig.params.len(),
                    args.len()
                ),
            );
        }
        let mut out = Vec::new();
        for (i, (a, p)) in args.iter().zip(&sig.params).enumerate() {
            out.push(self.checked_arg(name, i, a, p)?);
        }
        Ok((
            Compiled::Call {
                query: index,
                args: out,
            },
            sig.returns,
        ))
    }

    fn numbers(
        &mut self,
        a: &Node,
        b: &Node,
        at: usize,
    ) -> Result<(Compiled, Compiled, Type), LogicError> {
        let (ca, ta) = self.expr(a)?;
        let (cb, tb) = self.expr(b)?;
        match (&ta, &tb) {
            (Type::Int, Type::Int) => Ok((ca, cb, Type::Int)),
            (Type::Float, Type::Float) => Ok((ca, cb, Type::Float)),
            // An integer literal converts where the other operand is a float.
            (Type::Int, Type::Float) if matches!(a.expr, Expr::Int(_)) => {
                Ok((Compiled::ToFloat(Box::new(ca)), cb, Type::Float))
            }
            (Type::Float, Type::Int) if matches!(b.expr, Expr::Int(_)) => {
                Ok((ca, Compiled::ToFloat(Box::new(cb)), Type::Float))
            }
            _ => err(
                at,
                format!(
                    "expected two numbers of one type, found {} and {}",
                    ta.describe(),
                    tb.describe()
                ),
            ),
        }
    }

    fn expr(&mut self, node: &Node) -> Result<(Compiled, Type), LogicError> {
        let at = node.at;
        match &node.expr {
            Expr::Bool(b) => Ok((Compiled::Bool(*b), Type::Bool)),
            Expr::Int(i) => Ok((Compiled::Int(*i), Type::Int)),
            Expr::Float(f) => Ok((Compiled::Float(*f), Type::Float)),
            Expr::Asset(_) => err(
                at,
                "an asset path is allowed only where a parameter expects an asset",
            ),
            Expr::Name { parts, sub: None } if parts.len() == 1 => {
                let (c, t) = self.bare(&parts[0], at)?;
                if let Compiled::Named(id) = &c {
                    self.named_used.push((id.clone(), at));
                    if self.in_quantifier {
                        self.named_in_quantifier.push((id.clone(), at));
                    }
                }
                Ok((c, t))
            }
            Expr::Name { parts, sub: None } => {
                let full = parts.join(".");
                match self.names.vars.get(&full) {
                    Some(t) => Ok((Compiled::Var(full), t.clone())),
                    None => err(at, format!("unknown variable `{full}`")),
                }
            }
            Expr::Name { .. } => err(
                at,
                "a sub-entry reference is allowed only as a call argument",
            ),
            Expr::Call { name, args } => self.call(name, args, at),
            Expr::Not(a) => {
                let (c, t) = self.expr(a)?;
                Ok((
                    Compiled::Not(Box::new(self.coerce(c, &t, &Type::Bool, a.at)?)),
                    Type::Bool,
                ))
            }
            Expr::Neg(a) => {
                let (c, t) = self.expr(a)?;
                if !matches!(t, Type::Int | Type::Float) {
                    return err(at, format!("expected a number, found {}", t.describe()));
                }
                Ok((Compiled::Neg(Box::new(c)), t))
            }
            Expr::And(a, b) | Expr::Or(a, b) => {
                let (ca, ta) = self.expr(a)?;
                let ca = self.coerce(ca, &ta, &Type::Bool, a.at)?;
                let (cb, tb) = self.expr(b)?;
                let cb = self.coerce(cb, &tb, &Type::Bool, b.at)?;
                let c = if matches!(node.expr, Expr::And(..)) {
                    Compiled::And(Box::new(ca), Box::new(cb))
                } else {
                    Compiled::Or(Box::new(ca), Box::new(cb))
                };
                Ok((c, Type::Bool))
            }
            Expr::Add(a, b) | Expr::Sub(a, b) => {
                let (ca, cb, t) = self.numbers(a, b, at)?;
                let c = if matches!(node.expr, Expr::Add(..)) {
                    Compiled::Add(Box::new(ca), Box::new(cb))
                } else {
                    Compiled::Sub(Box::new(ca), Box::new(cb))
                };
                Ok((c, t))
            }
            Expr::Compare(op, a, b) => {
                if matches!(op, CompareOp::Eq | CompareOp::Ne) {
                    let (ca, ta) = self.expr(a)?;
                    let (cb, tb) = self.expr(b)?;
                    let (ca, cb) = match (&ta, &tb) {
                        (Type::Int, Type::Float) if matches!(a.expr, Expr::Int(_)) => {
                            (Compiled::ToFloat(Box::new(ca)), cb)
                        }
                        (Type::Float, Type::Int) if matches!(b.expr, Expr::Int(_)) => {
                            (ca, Compiled::ToFloat(Box::new(cb)))
                        }
                        _ if ta == tb && !matches!(ta, Type::Collection(_)) => (ca, cb),
                        _ => {
                            return err(
                                at,
                                format!("can't compare {} with {}", ta.describe(), tb.describe()),
                            );
                        }
                    };
                    return Ok((
                        Compiled::Compare(*op, Box::new(ca), Box::new(cb)),
                        Type::Bool,
                    ));
                }
                let (ca, cb, _) = self.numbers(a, b, at)?;
                Ok((
                    Compiled::Compare(*op, Box::new(ca), Box::new(cb)),
                    Type::Bool,
                ))
            }
            Expr::Quant {
                quantifier,
                bound,
                collection,
                body,
            } => {
                if self.in_quantifier {
                    return err(at, "a quantifier can't contain another quantifier");
                }
                self.in_quantifier = true;
                let (cc, tc) = self.expr(collection)?;
                let Type::Collection(elem) = tc else {
                    return err(
                        collection.at,
                        format!("expected a collection, found {}", tc.describe()),
                    );
                };
                self.bound.push((bound.clone(), *elem));
                let (cb, tb) = self.expr(body)?;
                let cb = self.coerce(cb, &tb, &Type::Bool, body.at)?;
                self.bound.pop();
                self.in_quantifier = false;
                let t = if *quantifier == Quantifier::Count {
                    Type::Int
                } else {
                    Type::Bool
                };
                Ok((
                    Compiled::Quant {
                        quantifier: *quantifier,
                        collection: Box::new(cc),
                        body: Box::new(cb),
                    },
                    t,
                ))
            }
        }
    }
}

/// A compiled condition and the named conditions it uses, with their offsets.
#[derive(Debug, Clone, PartialEq)]
pub struct CompiledCondition {
    /// The tree.
    pub tree: Compiled,
    /// The named conditions it refers to, for the cycle and quantifier checks.
    pub named: Vec<(String, usize)>,
    /// Whether it contains a quantifier.
    pub has_quantifier: bool,
    /// The named conditions it uses inside a quantifier, which may contain none
    /// (ENG-DATA-043).
    pub named_in_quantifier: Vec<(String, usize)>,
}

fn has_quantifier(c: &Compiled) -> bool {
    match c {
        Compiled::Quant { .. } => true,
        Compiled::ToFloat(a) | Compiled::Not(a) | Compiled::Neg(a) => has_quantifier(a),
        Compiled::And(a, b)
        | Compiled::Or(a, b)
        | Compiled::Add(a, b)
        | Compiled::Sub(a, b)
        | Compiled::Compare(_, a, b) => has_quantifier(a) || has_quantifier(b),
        Compiled::Call { args, .. } => args.iter().any(has_quantifier),
        _ => false,
    }
}

/// Compiles a condition: it must be a boolean (ENG-ARCH-009).
pub fn compile_condition(
    node: &Node,
    logic: &LogicRegistry,
    names: &Names,
    scope: &Scope,
) -> Result<CompiledCondition, LogicError> {
    let mut c = Compiler {
        logic,
        names,
        scope,
        bound: Vec::new(),
        in_quantifier: false,
        named_used: Vec::new(),
        named_in_quantifier: Vec::new(),
    };
    let (tree, t) = c.expr(node)?;
    let tree = c.coerce(tree, &t, &Type::Bool, node.at)?;
    Ok(CompiledCondition {
        has_quantifier: has_quantifier(&tree),
        tree,
        named: c.named_used,
        named_in_quantifier: c.named_in_quantifier,
    })
}

/// Compiles one effect: a registered effect type, or an assignment to a declared variable.
pub fn compile_effect(
    effect: &Effect,
    logic: &LogicRegistry,
    names: &Names,
    scope: &Scope,
) -> Result<CompiledEffect, LogicError> {
    let mut c = Compiler {
        logic,
        names,
        scope,
        bound: Vec::new(),
        in_quantifier: false,
        named_used: Vec::new(),
        named_in_quantifier: Vec::new(),
    };
    match effect {
        Effect::Call(node) => {
            let Expr::Call { name, args } = &node.expr else {
                return err(node.at, "an effect is a call or an assignment");
            };
            let Some(index) = logic.effect_index(name) else {
                return err(node.at, format!("unknown effect type `{name}`"));
            };
            let sig = logic.effects[index].clone();
            if args.len() != sig.params.len() {
                return err(
                    node.at,
                    format!(
                        "`{name}` takes {} arguments, not {}",
                        sig.params.len(),
                        args.len()
                    ),
                );
            }
            let mut out = Vec::new();
            for (i, (a, p)) in args.iter().zip(&sig.params).enumerate() {
                out.push(c.checked_arg(name, i, a, p)?);
            }
            Ok(CompiledEffect::Call {
                effect: index,
                args: out,
            })
        }
        Effect::Assign { name, at, value } => {
            let (full, want) = if name.len() == 1 {
                match c.own_var(&name[0]) {
                    Some(v) => v,
                    None => return err(*at, format!("unknown variable `{}`", name[0])),
                }
            } else {
                let full = name.join(".");
                match names.vars.get(&full) {
                    Some(t) => (full, t.clone()),
                    None => return err(*at, format!("unknown variable `{full}`")),
                }
            };
            let (v, t) = c.expr(value)?;
            let v = c.coerce(v, &t, &want, value.at)?;
            Ok(CompiledEffect::Assign {
                var: full,
                value: v,
            })
        }
    }
}

/// A run-time value.
#[derive(Debug, Clone, PartialEq)]
pub enum RunValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Asset(String),
    Entry(String, String),
    SubEntry(String, String, String),
    Entity(u64),
    Collection(Vec<RunValue>),
}

/// What evaluation reads from the world: query functions, variables, kind-bound names,
/// and named conditions.
pub trait Env {
    /// Calls a query function. A non-finite float it returns is clamped by [`eval`].
    fn query(&self, index: usize, args: &[RunValue]) -> RunValue;
    /// A variable's value.
    fn var(&self, full_name: &str) -> RunValue;
    /// A kind-bound name's value.
    fn kind_name(&self, name: &str) -> RunValue;
    /// A named condition's compiled tree.
    fn named(&self, id: &str) -> Option<&Compiled>;
    /// The entity a name gives, as an entity value; an environment without entities gives
    /// false, which every query function takes as absent.
    fn entity(&self, _name: &EntityName) -> RunValue {
        RunValue::Bool(false)
    }
    /// A query function's name, for the error about a non-finite result; an environment
    /// built on a [`LogicRegistry`] answers from its signatures.
    fn query_name(&self, index: usize) -> String {
        format!("query function #{index}")
    }
}

/// Reports a query function that returned a non-finite float: one error per function and
/// process run (ENG-DATA, Condition language). Returns whether this call reported it.
pub fn report_non_finite(function: &str) -> bool {
    static REPORTED: std::sync::Mutex<BTreeSet<String>> = std::sync::Mutex::new(BTreeSet::new());
    let mut reported = REPORTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !reported.insert(function.to_owned()) {
        return false;
    }
    log::error!(
        "the query function `{function}` returned a float that isn't finite; it is clamped"
    );
    true
}

/// A float that is finite: a non-finite result clamps to the largest finite value of its
/// sign (ENG-DATA-036).
fn finite(f: f64) -> f64 {
    if f.is_nan() {
        0.0
    } else {
        f.clamp(f64::MIN, f64::MAX)
    }
}

/// Evaluates a compiled tree. Integer arithmetic saturates and float results stay finite,
/// so content can't make evaluation fail (ENG-DATA-029, ENG-DATA-036).
pub fn eval(c: &Compiled, env: &dyn Env) -> RunValue {
    let mut bound = Vec::new();
    eval_in(c, env, &mut bound)
}

fn eval_in(c: &Compiled, env: &dyn Env, bound: &mut Vec<RunValue>) -> RunValue {
    use RunValue as V;
    let num = |v: V| -> (Option<i64>, f64) {
        match v {
            V::Int(i) => (Some(i), i as f64),
            V::Float(f) => (None, f),
            _ => (Some(0), 0.0),
        }
    };
    match c {
        Compiled::Bool(b) => V::Bool(*b),
        Compiled::Int(i) => V::Int(*i),
        Compiled::Float(f) => V::Float(*f),
        Compiled::Asset(a) => V::Asset(a.clone()),
        Compiled::Entry { kind, id } => V::Entry(kind.clone(), id.clone()),
        Compiled::SubEntry { kind, entry, sub } => {
            V::SubEntry(kind.clone(), entry.clone(), sub.clone())
        }
        Compiled::Var(name) => env.var(name),
        Compiled::KindName(name) => env.kind_name(name),
        Compiled::Named(id) => env
            .named(id)
            .map_or(V::Bool(false), |t| eval_in(t, env, bound)),
        Compiled::Bound(slot) => bound.get(*slot).cloned().unwrap_or(V::Bool(false)),
        Compiled::Entity(name) => env.entity(name),
        Compiled::ToFloat(a) => V::Float(num(eval_in(a, env, bound)).1),
        Compiled::Call { query, args } => {
            let args: Vec<V> = args.iter().map(|a| eval_in(a, env, bound)).collect();
            match env.query(*query, &args) {
                V::Float(f) if !f.is_finite() => {
                    report_non_finite(&env.query_name(*query));
                    V::Float(finite(f))
                }
                v => v,
            }
        }
        Compiled::Not(a) => V::Bool(!matches!(eval_in(a, env, bound), V::Bool(true))),
        Compiled::Neg(a) => match eval_in(a, env, bound) {
            V::Int(i) => V::Int(i.saturating_neg()),
            V::Float(f) => V::Float(-f),
            v => v,
        },
        Compiled::And(a, b) => V::Bool(
            matches!(eval_in(a, env, bound), V::Bool(true))
                && matches!(eval_in(b, env, bound), V::Bool(true)),
        ),
        Compiled::Or(a, b) => V::Bool(
            matches!(eval_in(a, env, bound), V::Bool(true))
                || matches!(eval_in(b, env, bound), V::Bool(true)),
        ),
        Compiled::Add(a, b) | Compiled::Sub(a, b) => {
            let add = matches!(c, Compiled::Add(..));
            let (x, y) = (num(eval_in(a, env, bound)), num(eval_in(b, env, bound)));
            match (x.0, y.0) {
                (Some(i), Some(j)) => V::Int(if add {
                    i.saturating_add(j)
                } else {
                    i.saturating_sub(j)
                }),
                _ => V::Float(finite(if add { x.1 + y.1 } else { x.1 - y.1 })),
            }
        }
        Compiled::Compare(op, a, b) => {
            let (x, y) = (eval_in(a, env, bound), eval_in(b, env, bound));
            let ordering = match (&x, &y) {
                (V::Int(i), V::Int(j)) => i.partial_cmp(j),
                (V::Float(i), V::Float(j)) => i.partial_cmp(j),
                _ => None,
            };
            V::Bool(match op {
                CompareOp::Eq => x == y,
                CompareOp::Ne => x != y,
                CompareOp::Lt => ordering.is_some_and(|o| o.is_lt()),
                CompareOp::Le => ordering.is_some_and(|o| o.is_le()),
                CompareOp::Gt => ordering.is_some_and(|o| o.is_gt()),
                CompareOp::Ge => ordering.is_some_and(|o| o.is_ge()),
            })
        }
        Compiled::Quant {
            quantifier,
            collection,
            body,
        } => {
            let items = match eval_in(collection, env, bound) {
                V::Collection(items) => items,
                _ => Vec::new(),
            };
            let mut count = 0i64;
            for item in items {
                bound.push(item);
                let hit = matches!(eval_in(body, env, bound), V::Bool(true));
                bound.pop();
                match quantifier {
                    Quantifier::Any if hit => return V::Bool(true),
                    Quantifier::All if !hit => return V::Bool(false),
                    Quantifier::Count if hit => count = count.saturating_add(1),
                    _ => {}
                }
            }
            match quantifier {
                Quantifier::Any => V::Bool(false),
                Quantifier::All => V::Bool(true),
                Quantifier::Count => V::Int(count),
            }
        }
    }
}

#[cfg(test)]
mod tests;
