//! Compile-fail tests of the assets crate, run through trybuild.

// req: ENG-ASSET-053
#[test]
fn owning_handles_stay_on_the_main_thread() {
    let t = trybuild::TestCases::new();
    t.pass("tests/ui/pass/asset_id_to_job.rs");
    t.compile_fail("tests/ui/fail/owning_handle_to_job.rs");
}
