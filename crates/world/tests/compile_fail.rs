//! Compile-fail tests of the world crate, run through trybuild.

// req: ENG-SAVE-079
#[test]
fn an_effects_entity_parameter_takes_only_a_persistent_id() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/effect_persistent_param.rs");
    t.compile_fail("tests/ui/fail/effect_entity_param.rs");
}
