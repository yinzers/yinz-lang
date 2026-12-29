//! Card #4338: a `for` over a `Fixed<T>` function parameter, for each element kind, is clean under
//! AddressSanitizer, prints the right values and (where the elements own heap) frees every
//! allocation, at both optimization levels.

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

macro_rules! fixed_param_iteration_case {
    ($($case_name:ident => $runner:ident($fixture:literal, $expected:literal);)+) => { $(
        #[test]
        fn $case_name() {
            $runner($fixture, $expected);
        }
    )+ };
}

fixed_param_iteration_case! {
    medium_for_over_unsized_fixed_float_parameter_sums_each_length => assert_clean_and_prints("v0_3_m9_c4338_fixed_param_for_float.ynz", "3.75\n61\n");
    medium_for_over_unsized_fixed_string_parameter_lists_each_length => assert_balanced("v0_3_m9_c4338_fixed_param_for_string.ynz", "A\nbb\n2\nx\nY\nzz\n3\n");
    medium_for_over_unsized_fixed_shape_parameter_reads_each_length => assert_balanced("v0_3_m9_c4338_fixed_param_for_shape.ynz", "A\nbb\n3\nC\ndd\ne\n28\n");
    medium_shape_loop_variable_of_fixed_parameter_read_after_wait_is_not_garbage_or_segfault => assert_balanced("v0_3_m9_c4338_fixed_param_for_shape_after_wait.ynz", "A\nbb\n3\n");
}
