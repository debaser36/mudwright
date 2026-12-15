use super::*;
use crate::index::check_root;
use crate::schema::{Field, KindRegistry};

// req: ENG-MOD-012, ENG-MOD-013
#[test]
fn paths_overlap_when_equal_or_one_inside_the_other() {
    assert!(overlaps("a.b", "a.b"));
    assert!(overlaps("a", "a.b"));
    assert!(overlaps("steps#s1.goal", "steps"));
    assert!(overlaps("", "anything.at.all"));
    assert!(!overlaps("a.b", "a.c"));
    assert!(!overlaps("ab", "a"));
    assert!(!overlaps("steps#s1", "steps#s2"));
}

// req: ENG-MOD-012, ENG-MOD-013
#[test]
fn a_patch_changes_the_leaf_paths_its_merge_writes() {
    let mut kinds = KindRegistry::with_engine_kinds();
    kinds.register(crate::schema::ContentKind {
        name: "quest".to_owned(),
        schema: Schema::new(vec![
            Field::optional("tags", FieldType::List(Box::new(FieldType::Text))),
            Field::optional("components", FieldType::Components),
            Field::optional(
                "steps",
                FieldType::SubEntries(Schema::new(vec![Field::optional("goal", FieldType::Text)])),
            ),
        ]),
        cook_version: 1,
        check: None,
    });
    let files = vec![(
        "q.toml".to_owned(),
        "[[quest]]\nid = \"hunt\"\npatch = true\ntags = [\"z\"]\n\
         components = { game_track = { color = \"blue\", icon = { size = 2 } } }\n\
         steps = [{ id = \"s1\", goal = \"Find\" }, { id = \"s3\" }]\n"
            .to_owned(),
    )];
    let root = check_root(&files, &kinds);
    let entry = &root.entries[&("quest".to_owned(), "hunt".to_owned())];
    let mut paths = Changes::of(entry, &kinds.get("quest").unwrap().schema);
    paths.sort();
    assert_eq!(
        paths,
        [
            "components.game_track.color",
            "components.game_track.icon",
            "steps#s1.goal",
            "steps#s3",
            "tags",
        ]
    );
}

// req: ENG-MOD-013
#[test]
fn a_change_conflicts_with_the_latest_overlapping_one_once_per_pair() {
    let key = ("item".to_owned(), "sword".to_owned());
    let mut changes = Changes::default();
    assert!(
        changes
            .add(&key, "a", vec!["x.damage".to_owned(), "x.speed".to_owned()])
            .is_empty()
    );
    // B's replacement overlaps both of A's paths: one conflict, at the whole entry.
    let b = changes.add(&key, "b", vec![String::new()]);
    assert_eq!(b.len(), 1);
    assert_eq!((b[0].path.as_str(), b[0].earlier.as_str()), ("", "a"));
    // C's patch conflicts with B, the latest overlapping change, not with A.
    let c = changes.add(&key, "c", vec!["x.damage".to_owned()]);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].earlier, "b");
    assert_eq!(c[0].later, "c");
    // Another entry is unaffected.
    let other = ("item".to_owned(), "axe".to_owned());
    assert!(changes.add(&other, "d", vec![String::new()]).is_empty());
}
