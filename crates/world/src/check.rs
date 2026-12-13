//! The save check (ENG-SAVE, Save check and loading; Changed content and mods; Versioning
//! and migration): verify, convert with migration steps and field matching, resolve against
//! current content, and compare mods. Only it creates a checked save, which holds the
//! prepared state, not a path.

use std::collections::{BTreeMap, BTreeSet};

use mudwright_content::RunValue;
use mudwright_core::serial::{EntryRef, Value};

use crate::area::AreaTable;
use crate::ids::PLACED_BIT;
use crate::savefile::{
    BuildInfo, Listing, SaveError, SaveProblem, SavedMod, SchemaEntry, decode_save,
};
use crate::state::{Held, WorldState, decode_body_with, match_to_build};

/// What a migration step edits: the generic records of a save, and its schema table, so a
/// step can rename fields, change types, and move data between components without any old
/// Rust type.
pub struct Migrating<'a> {
    /// The world state as generic records.
    pub state: &'a mut WorldState,
    /// The save's schema table, which a step updates to match what it wrote.
    pub schema: &'a mut Vec<SchemaEntry>,
}

/// A migration step's edit; an error fails the save check.
pub type StepFn = Box<dyn Fn(&mut Migrating<'_>) -> Result<(), String> + Send + Sync>;

/// One entity's links, as the resolve rules read them: ID, spawn entry, carrier, parent.
type Links = (u64, Option<EntryRef>, Option<u64>, Option<u64>);

/// A migration step: it moves a save from game save version `version - 1` to `version`.
pub struct Migration {
    /// The version it produces.
    pub version: u32,
    /// Its name, for errors.
    pub name: String,
    /// The edit; an error fails the save check.
    pub step: StepFn,
}

/// A declared world-state variable: its full name and default.
#[derive(Debug, Clone, PartialEq)]
pub struct Declared {
    /// The full name.
    pub name: String,
    /// The default, whose kind is the variable's type.
    pub default: RunValue,
}

/// What the build and the current content are.
pub struct Current<'a> {
    /// The build's game ID and versions.
    pub build: &'a BuildInfo,
    /// The build's schema table.
    pub schema: &'a [SchemaEntry],
    /// Every region's area table, with the placed-ID index.
    pub tables: &'a BTreeMap<String, AreaTable>,
    /// Whether a content entry exists.
    pub entry_exists: &'a dyn Fn(&EntryRef) -> bool,
    /// The declared variables.
    pub variables: &'a [Declared],
    /// The active mods, in load order.
    pub mods: &'a [SavedMod],
    /// The migration steps, in registration order.
    pub migrations: &'a [Migration],
    /// Whether the check may leave component bytes undecoded when the build and mods are
    /// those of the save: true in release builds, where content doesn't change without a
    /// new build (ENG-SAVE-077).
    pub lazy: bool,
}

/// The differences between a save's mods and the active ones (ENG-SAVE-061).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModChanges {
    /// Mods active now that the save didn't have.
    pub added: Vec<String>,
    /// Mods the save had that aren't active.
    pub removed: Vec<String>,
    /// The mods both have that sit elsewhere among them in the active load order, in the
    /// save's order: both of two swapped mods.
    pub reordered: Vec<String>,
    /// Mods at another version: the ID, the save's version, and the active one.
    pub updated: Vec<(String, String, String)>,
}

impl ModChanges {
    /// Whether nothing differs.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A save that passed the check: the prepared state, ready to install. Only the save check
/// creates one, so a Loading request can't carry an unchecked save (ENG-LOOP-024).
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedSave {
    pub(crate) state: WorldState,
    pub(crate) listing: Listing,
    pub(crate) mods: ModChanges,
    pub(crate) warnings: Vec<String>,
    pub(crate) world_size: u64,
}

impl CheckedSave {
    /// The state to install.
    pub fn state(&self) -> &WorldState {
        &self.state
    }

    /// The uncompressed world state's size, for the size warning (ENG-SAVE-024).
    pub fn world_size(&self) -> u64 {
        self.world_size
    }

    /// The listing, which carries the playthrough the load continues.
    pub fn listing(&self) -> &Listing {
        &self.listing
    }

    /// What changed in the mods since the save, for the load screen's warning.
    pub fn mods(&self) -> &ModChanges {
        &self.mods
    }

    /// The warnings the check logged.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

fn compare_mods(saved: &[SavedMod], active: &[SavedMod]) -> ModChanges {
    let ids = |m: &[SavedMod]| m.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
    let (s, a) = (ids(saved), ids(active));
    let common_s: Vec<&String> = s.iter().filter(|i| a.contains(i)).collect();
    let common_a: Vec<&String> = a.iter().filter(|i| s.contains(i)).collect();
    ModChanges {
        added: a.iter().filter(|i| !s.contains(i)).cloned().collect(),
        removed: s.iter().filter(|i| !a.contains(i)).cloned().collect(),
        reordered: common_s
            .iter()
            .zip(&common_a)
            .filter(|(x, y)| x != y)
            .map(|(x, _)| (*x).clone())
            .collect(),
        updated: saved
            .iter()
            .filter_map(|m| {
                active
                    .iter()
                    .find(|x| x.id == m.id && x.version != m.version)
                    .map(|x| (m.id.clone(), m.version.clone(), x.version.clone()))
            })
            .collect(),
    }
}

/// One warning per row of the rules, with a count and the first 10 IDs.
fn row_warning(what: &str, ids: &[u64]) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let first: Vec<String> = ids.iter().take(10).map(|i| format!("{i:#x}")).collect();
    Some(format!("{} {what}: {}", ids.len(), first.join(", ")))
}

fn refers_to_gone(v: &Value, exists: &dyn Fn(&EntryRef) -> bool) -> bool {
    match v {
        Value::EntryRef(r) => !exists(r),
        Value::List(items) => items.iter().any(|i| refers_to_gone(i, exists)),
        Value::Struct(fields) => fields.iter().any(|(_, v)| refers_to_gone(v, exists)),
        _ => false,
    }
}

fn same_type(a: &RunValue, b: &RunValue) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
        && match (a, b) {
            (RunValue::Entry(k, _), RunValue::Entry(l, _)) => k == l,
            _ => true,
        }
}

/// Applies the rules for content that changed since the save, in table order; an entity
/// counts once, in the first row it matches. Returns the warnings, or an error for an
/// active region that is gone.
pub fn resolve(state: &mut WorldState, cur: &Current<'_>) -> Result<Vec<String>, SaveError> {
    if !cur.tables.contains_key(&state.region) {
        return Err(SaveError::new(
            SaveProblem::RegionGone,
            format!(
                "the save's active region `{}` no longer exists",
                state.region
            ),
        ));
    }
    let index: BTreeSet<u64> = cur
        .tables
        .values()
        .flat_map(|t| t.placed.keys().copied())
        .collect();
    let mut warnings = Vec::new();
    let mut dropped: BTreeSet<u64> = BTreeSet::new();
    let records: Vec<Links> = state
        .entities()
        .map(|r| (r.id, r.entry.clone(), r.carrier, r.parent))
        .collect();
    // 1. Placed entities whose ID isn't in the index.
    let gone_placed: Vec<u64> = records
        .iter()
        .filter(|(id, ..)| id & PLACED_BIT != 0 && !index.contains(id))
        .map(|(id, ..)| *id)
        .collect();
    dropped.extend(&gone_placed);
    warnings.extend(row_warning(
        "placed entities whose content is gone were dropped",
        &gone_placed,
    ));
    // 2. Destroyed-record entries not in the index.
    state.destroyed.retain(|id| index.contains(id));
    // 3. Entities spawned from an entry that is gone.
    let gone_spawned: Vec<u64> = records
        .iter()
        .filter(|(id, entry, ..)| {
            !dropped.contains(id) && entry.as_ref().is_some_and(|e| !(cur.entry_exists)(e))
        })
        .map(|(id, ..)| *id)
        .collect();
    dropped.extend(&gone_spawned);
    warnings.extend(row_warning(
        "spawned entities whose entry is gone were dropped",
        &gone_spawned,
    ));
    // 4 and 5. Carried entities whose carrier was dropped, and children whose parent was,
    // down the chain.
    for (row, pick) in [
        (
            "carried entities whose carrier was dropped were dropped too",
            0,
        ),
        ("children whose parent was dropped were dropped too", 1),
    ] {
        let mut ids = Vec::new();
        loop {
            let more: Vec<u64> = records
                .iter()
                .filter(|(id, _, carrier, parent)| {
                    let up = if pick == 0 { *carrier } else { *parent };
                    !dropped.contains(id) && up.is_some_and(|u| dropped.contains(&u))
                })
                .map(|(id, ..)| *id)
                .collect();
            if more.is_empty() {
                break;
            }
            dropped.extend(&more);
            ids.extend(more);
        }
        warnings.extend(row_warning(row, &ids));
    }
    for records in state.sections.values_mut() {
        records.retain(|r| !dropped.contains(&r.id));
    }
    state.sections.retain(|_, r| !r.is_empty());
    state.area_record.retain(|id, held| {
        !dropped.contains(id) && !matches!(held, Held::Carrier(c) if dropped.contains(c))
    });
    // 6 to 8. Variables.
    let declared: BTreeMap<&str, &RunValue> = cur
        .variables
        .iter()
        .map(|d| (d.name.as_str(), &d.default))
        .collect();
    let mut undeclared = Vec::new();
    let mut retyped = Vec::new();
    let mut emptied = Vec::new();
    let mut vars: Vec<(String, RunValue)> = Vec::new();
    for (name, value) in std::mem::take(&mut state.variables) {
        match declared.get(name.as_str()) {
            None => undeclared.push(name),
            Some(default) if !same_type(&value, default) => {
                retyped.push(name.clone());
                vars.push((name, (*default).clone()));
            }
            Some(default) => match &value {
                RunValue::Entry(k, id)
                    if !(cur.entry_exists)(&EntryRef {
                        kind: k.clone(),
                        id: id.clone(),
                    }) =>
                {
                    emptied.push(format!("{name} held `{id}`"));
                    vars.push((name, (*default).clone()));
                }
                _ => vars.push((name, value)),
            },
        }
    }
    // A variable declared after the save starts at its default, with no warning.
    for d in cur.variables {
        if !vars.iter().any(|(n, _)| *n == d.name) {
            vars.push((d.name.clone(), d.default.clone()));
        }
    }
    state.variables = vars;
    for (what, list) in [
        ("variables no longer declared were dropped", undeclared),
        (
            "variables whose type changed reset to their defaults",
            retyped,
        ),
        (
            "reference variables whose entry is gone reset to their defaults",
            emptied,
        ),
    ] {
        if !list.is_empty() {
            warnings.push(format!(
                "{} {what}: {}",
                list.len(),
                list.iter().take(10).cloned().collect::<Vec<_>>().join(", ")
            ));
        }
    }
    // 9. Components with an entry reference to a gone entry leave the delta.
    let mut left = Vec::new();
    for records in state.sections.values_mut() {
        for r in records {
            let before = r.components.len();
            r.components
                .retain(|(_, v)| !refers_to_gone(v, cur.entry_exists));
            if r.components.len() != before {
                left.push(r.id);
            }
        }
    }
    warnings.extend(row_warning(
        "entities had components referring to gone entries, which take content's values",
        &left,
    ));
    // 10. Deferred effects whose entry is gone; the ones after them still run, in order.
    let mut gone_effects = Vec::new();
    state.effects.retain(|e| {
        let gone = e.entry.split_once(':').is_some_and(|(kind, id)| {
            !(cur.entry_exists)(&EntryRef {
                kind: kind.to_owned(),
                id: id.to_owned(),
            })
        });
        if gone {
            gone_effects.push(format!("`{}` of `{}`", e.name, e.entry));
        }
        !gone
    });
    if !gone_effects.is_empty() {
        warnings.push(format!(
            "{} deferred effects whose entry is gone were dropped: {}",
            gone_effects.len(),
            gone_effects
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    Ok(warnings)
}

/// Runs the save check on a file's bytes.
pub fn check_save(bytes: &[u8], cur: &Current<'_>) -> Result<CheckedSave, SaveError> {
    // 1. Verify.
    let file = decode_save(bytes, cur.build)?;
    // 2. Convert: decode under the save's schema, run the steps after its version in
    // version order, then match fields to the build.
    let mut schema = file.schema.clone();
    // A release build with the save's own build and mods has nothing to match or resolve
    // in components, so it decodes none.
    let unchanged = cur.lazy
        && file.save_version == cur.build.save_version
        && schema.as_slice() == cur.schema
        && compare_mods(&file.mods, cur.mods).is_empty();
    let world_size = file.body.len() as u64;
    let mut state = decode_body_with(&file.body, &schema, unchanged)?;
    let mut steps: Vec<&Migration> = cur
        .migrations
        .iter()
        .filter(|m| m.version > file.save_version && m.version <= cur.build.save_version)
        .collect();
    steps.sort_by_key(|m| m.version);
    for m in steps {
        let mut migrating = Migrating {
            state: &mut state,
            schema: &mut schema,
        };
        (m.step)(&mut migrating).map_err(|e| {
            SaveError::new(
                SaveProblem::MigrationFailed,
                format!("the migration step `{}` failed: {e}", m.name),
            )
        })?;
    }
    let mut warnings = match_to_build(&mut state, &schema, cur.schema);
    // 3. Resolve against current content.
    warnings.extend(resolve(&mut state, cur)?);
    for w in &warnings {
        log::warn!("{w}");
    }
    // 4. Compare mods.
    Ok(CheckedSave {
        mods: compare_mods(&file.mods, cur.mods),
        listing: file.listing,
        state,
        warnings,
        world_size,
    })
}

#[cfg(test)]
mod tests;
