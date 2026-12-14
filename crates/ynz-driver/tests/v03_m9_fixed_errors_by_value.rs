//! #470: a `Fixed<T> errors` result keeps its length and items through every call boundary, is
//! clean under AddressSanitizer and, where it owns heap, frees every allocation exactly once, at
//! both optimization levels. One case per boundary: a sync call, a suspending call (success and
//! failure), an imported call, and a `background` task (received, unreceived, failed, failed and
//! unreceived).
//!
//! Before: the ok word pointed into the callee's dead stack frame, so `count()` read 0 and every
//! item read `none` in both `--no-auto-parallel` and the default mode.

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
        // bug: a `Fixed<T> errors` result reads count 0 or `none` through the callee's dead frame, leaks its items, or frees them twice | tier: High
        #[test]
        fn $case_name() $case_body
    )+ };
}

fixed_errors_high_case! {
    // case: the sync call's ok word was the callee's dead stack
    a_sync_fixed_errors_result_keeps_its_count_and_items => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_sync.ynz", "3\n30\n"); }
    // case: the strings of a sync result were released twice or never
    a_sync_fixed_errors_result_of_strings_is_released_once => { assert_balanced("v0_3_m9_470_fixed_errors_strings_sync.ynz", "2\nB\n"); }
    // case: a function that reads a `Fixed errors` callee and returns its own result
    a_sync_errors_function_reads_a_fixed_errors_callee => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_propagated_sync.ynz", "3\n4\n"); }
    // case: the suspending callee's return region died with its frame
    a_suspending_fixed_errors_result_keeps_its_count_and_items => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_suspending.ynz", "3\n30\n"); }
    // case: a failed suspending call read the success cells
    a_failed_suspending_fixed_errors_call_falls_back => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_suspending_failing.ynz", "3\n3\n"); }
    // case: an imported function's `Fixed<T, N> errors` return could not be written
    an_imported_fixed_errors_result_keeps_its_count_and_items => { assert_clean_and_prints("v0_3_m9_470_fixed_errors_imported", "3\n60\n3\n30\n"); }
    // case: the handle cell of a task's `Fixed errors` result lost its items
    a_background_fixed_errors_result_reaches_the_parent => { assert_balanced("v0_3_m9_470_fixed_errors_background.ynz", "2\nB\n"); }
    // case: the strings of an unreceived task result leaked
    an_unreceived_background_fixed_errors_result_is_released => { assert_balanced("v0_3_m9_470_fixed_errors_background_unreceived.ynz", "done\n"); }
    // case: a failed task's completion released the error word as a cell, or kept the error object
    a_failed_background_fixed_errors_task_falls_back => { assert_balanced("v0_3_m9_470_fixed_errors_background_failing.ynz", "2\ny\n"); }
    // case: an unreceived failed task leaked its error object
    an_unreceived_failed_background_fixed_errors_task_drops_its_error => { assert_balanced("v0_3_m9_470_fixed_errors_background_failing_unreceived.ynz", "done\n"); }
}
