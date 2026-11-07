//! Compile-fail tests of the core crate's types, run through trybuild. Each `fail` case has
//! its expected compiler output beside it; the `pass` cases show the same code compiles when
//! used as intended, so a failure comes from the line under test.

// ENG-CORE-020's Accept passes a handle where an entity ID is expected. Entity IDs come with
// the ECS crate, whose compile-fail test carries that tag; this one checks two plain kinds.
#[test]
fn a_handle_of_another_kind_is_rejected() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/handle_of_its_kind.rs");
    t.compile_fail("tests/ui/fail/handle_of_another_kind.rs");
}

// req: ENG-CORE-064
#[test]
fn a_location_without_an_entry_is_rejected() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/location_with_entry.rs");
    t.compile_fail("tests/ui/fail/location_without_entry.rs");
    t.compile_fail("tests/ui/fail/location_literal.rs");
}
