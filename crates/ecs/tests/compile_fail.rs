//! Compile-fail tests of the ECS crate, run through trybuild. Each `fail` case has its
//! expected compiler output beside it; the `pass` cases show the same code compiles when used
//! as intended, so a failure comes from the line under test.

// req: ENG-CORE-020
#[test]
fn a_handle_of_another_kind_is_not_an_entity_id() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/entity_id.rs");
    t.compile_fail("tests/ui/fail/handle_as_entity.rs");
}

// req: ENG-CORE-043
#[test]
fn no_structural_change_while_a_query_is_live() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/change_after_query.rs");
    t.compile_fail("tests/ui/fail/spawn_during_query.rs");
    t.compile_fail("tests/ui/fail/resource_during_query.rs");
}

// ENG-ARCH-010's Accept moves the world into a worker job; the worker pool's compile-fail case
// adds the tag. Until then this checks the same `Send` bound through a plain thread.
#[test]
fn the_world_stays_on_its_thread() {
    let t = trybuild::TestCases::new();
    t.compile_fail("tests/ui/fail/world_to_thread.rs");
    t.compile_fail("tests/ui/fail/world_ref_to_thread.rs");
}
