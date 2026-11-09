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

// req: ENG-ARCH-010
#[test]
fn the_world_stays_on_the_main_thread() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/owned_input_to_job.rs");
    t.compile_fail("tests/ui/fail/world_to_job.rs");
    t.compile_fail("tests/ui/fail/world_ref_to_job.rs");
}

#[test]
fn a_serializable_component_cant_hold_a_runtime_entity_id() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/serial_persistent_id.rs");
    t.compile_fail("tests/ui/fail/serial_entity_field.rs");
}
