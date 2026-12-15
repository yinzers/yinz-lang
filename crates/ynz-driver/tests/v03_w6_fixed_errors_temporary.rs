mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build, build_sequential,
    run_counted,
};

const EXPECTED: &str = "3\n31\n4\n3\n4\n";

#[test]
fn medium_fixed_errors_temporary_in_a_suspending_statement_leaks_its_cells() {
    let fixture = "v0_3_w6_fixed_errors_temporary.ynz";
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        assert_built_balanced_and_asan_clean(fixture, &built, EXPECTED, no_optimize);
        let sequential = build_sequential(fixture, no_optimize);
        let (run, _) = run_counted(&sequential);
        assert_eq!(
            run.stdout, EXPECTED,
            "{fixture} (no_optimize={no_optimize}): --no-auto-parallel output"
        );
    });
}
