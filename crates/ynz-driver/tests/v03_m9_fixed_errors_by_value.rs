mod support;

use support::{
    assert_asan_clean_and_prints, assert_fixture_balanced_and_asan_clean,
    at_both_optimization_levels,
};

fn assert_clean_and_prints(fixture: &str, expected: &str) {
    at_both_optimization_levels(|no_optimize| {
        assert_asan_clean_and_prints(fixture, no_optimize, expected);
    });
}

macro_rules! fixed_errors_cases {
    ($($case_name:ident, $check:ident, $fixture:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            $check($fixture, $expected);
        }
    )+ };
}

fixed_errors_cases! {
    high_sync_fixed_errors_result_loses_its_count_or_items, assert_clean_and_prints, "v0_3_m9_470_fixed_errors_sync.ynz", "3\n30\n";
    high_sync_fixed_errors_result_of_strings_is_released_twice_or_never, assert_fixture_balanced_and_asan_clean, "v0_3_m9_470_fixed_errors_strings_sync.ynz", "2\nB\n";
    high_sync_errors_function_misreads_a_fixed_errors_callee, assert_clean_and_prints, "v0_3_m9_470_fixed_errors_propagated_sync.ynz", "3\n4\n";
    high_suspending_fixed_errors_result_loses_its_count_or_items, assert_clean_and_prints, "v0_3_m9_470_fixed_errors_suspending.ynz", "3\n30\n";
    high_failed_suspending_fixed_errors_call_skips_its_fallback, assert_clean_and_prints, "v0_3_m9_470_fixed_errors_suspending_failing.ynz", "3\n3\n";
    high_imported_fixed_errors_result_loses_its_count_or_items, assert_clean_and_prints, "v0_3_m9_470_fixed_errors_imported", "3\n60\n3\n30\n";
    high_background_fixed_errors_result_never_reaches_the_parent_or_leaks, assert_fixture_balanced_and_asan_clean, "v0_3_m9_470_fixed_errors_background.ynz", "2\nB\n";
    high_unreceived_background_fixed_errors_result_leaks, assert_fixture_balanced_and_asan_clean, "v0_3_m9_470_fixed_errors_background_unreceived.ynz", "done\n";
    high_failed_background_fixed_errors_task_skips_its_fallback_or_leaks, assert_fixture_balanced_and_asan_clean, "v0_3_m9_470_fixed_errors_background_failing.ynz", "2\ny\n";
    high_unreceived_failed_background_fixed_errors_task_leaks_its_error, assert_fixture_balanced_and_asan_clean, "v0_3_m9_470_fixed_errors_background_failing_unreceived.ynz", "done\n";
}
