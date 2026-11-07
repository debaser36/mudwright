//! Compile-fail tests of the platform crate, run through trybuild. Each `fail` case has its
//! expected compiler output beside it; the `pass` case shows the same code compiles when used
//! as intended, so a failure comes from the line under test.

// req: ENG-PLAT-016
#[test]
fn the_snapshot_exposes_no_device_state() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/snapshot_actions.rs");
    t.compile_fail("tests/ui/fail/snapshot_key.rs");
    t.compile_fail("tests/ui/fail/snapshot_device_value.rs");
}
