//! Compile-fail tests of the engine crates' types, run through trybuild. Each `fail` case has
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

// req: ENG-ASSET-053
#[test]
fn owning_handles_stay_on_the_main_thread() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/asset_id_to_job.rs");
    t.compile_fail("tests/ui/fail/owning_handle_to_job.rs");
}

// req: ENG-PLAT-016
#[test]
fn the_snapshot_exposes_no_device_state() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/snapshot_actions.rs");
    t.compile_fail("tests/ui/fail/snapshot_key.rs");
    t.compile_fail("tests/ui/fail/snapshot_device_value.rs");
}

// req: ENG-SAVE-079
#[test]
fn an_effects_entity_parameter_takes_only_a_persistent_id() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/effect_persistent_param.rs");
    t.compile_fail("tests/ui/fail/effect_entity_param.rs");
}
