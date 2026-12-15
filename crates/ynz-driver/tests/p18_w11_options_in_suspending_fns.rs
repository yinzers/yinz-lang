mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build, build_sequential,
    run_counted,
};

fn assert_whole_and_sequential_identical(fixture: &str, expected: &str) {
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        assert_built_balanced_and_asan_clean(fixture, &built, expected, no_optimize);
        let sequential = build_sequential(fixture, no_optimize);
        let (run, counters) = run_counted(&sequential);
        assert_eq!(
            run.stdout, expected,
            "{fixture} (no_optimize={no_optimize}): --no-auto-parallel output"
        );
        assert_eq!(
            counters.free, counters.alloc,
            "{fixture} (no_optimize={no_optimize}): --no-auto-parallel must free every allocation: {counters:?}"
        );
    });
}

macro_rules! options_wait_high_case {
    ($($case_name:ident, $fixture:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_whole_and_sequential_identical($fixture, $expected);
        }
    )+ };
}

options_wait_high_case! {
    bug_631_high_options_value_as_parameter_and_return_of_a_function_that_waits, "p18_w11_options_param_return_wait.ynz", "fast-1\nslow-2\nslow-2\nfast-1\n";
    bug_631_high_options_return_of_waiting_functions_in_a_group_a_relay_a_background_and_an_errors_result, "p18_w11_options_group_background_errors_return.ynz", "slow-2\nfast-1\nslow-2\nslow-2-1\nfast-1\n";
}
