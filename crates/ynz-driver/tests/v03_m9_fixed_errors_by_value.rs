mod support;

use support::{
    assert_asan_clean_and_prints, assert_fixture_balanced_and_asan_clean as assert_balanced,
    at_both_optimization_levels,
};

fn assert_clean_and_prints(fixture: &str, expected: &str) {
    at_both_optimization_levels(|no_optimize| {
        assert_asan_clean_and_prints(fixture, no_optimize, expected);
    });
}

macro_rules! fixed_errors_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        #[test]
        fn $case_name() $case_body
    )+ };
}

fixed_errors_high_case! {
    a_sync_fixed_errors_result_keeps_its_count_and_items => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_sync.ynz", "3\n30\n"); }
    a_sync_fixed_errors_result_of_strings_is_released_once => { assert_balanced("v0_3_m9_470_fixed_errors_strings_sync.ynz", "2\nB\n"); }
    a_sync_errors_function_reads_a_fixed_errors_callee => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_propagated_sync.ynz", "3\n4\n"); }
    a_suspending_fixed_errors_result_keeps_its_count_and_items => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_suspending.ynz", "3\n30\n"); }
    a_failed_suspending_fixed_errors_call_falls_back => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_suspending_failing.ynz", "3\n3\n"); }
    an_imported_fixed_errors_result_keeps_its_count_and_items => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_imported", "3\n60\n3\n30\n"); }
    a_background_fixed_errors_result_reaches_the_parent => { assert_balanced("v0_3_m9_470_fixed_errors_background.ynz", "2\nB\n"); }
    an_unreceived_background_fixed_errors_result_is_released => { assert_balanced("v0_3_m9_470_fixed_errors_background_unreceived.ynz", "done\n"); }
    a_failed_background_fixed_errors_task_falls_back => { assert_balanced("v0_3_m9_470_fixed_errors_background_failing.ynz", "2\ny\n"); }
    an_unreceived_failed_background_fixed_errors_task_drops_its_error => { assert_balanced("v0_3_m9_470_fixed_errors_background_failing_unreceived.ynz", "done\n"); }
}
