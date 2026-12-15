mod support;

use support::{assert_built_balanced_and_asan_clean, at_both_optimization_levels};

fn assert_crossing_reads_back_in_every_build(fixture: &str, expected_stdout: &str) {
    at_both_optimization_levels(|no_optimize| {
        for environment in [&[][..], &[("YNZ_NO_AUTO_PARALLEL", "1")][..]] {
            let built = support::build_with_environment(fixture, no_optimize, environment);
            assert_built_balanced_and_asan_clean(fixture, &built, expected_stdout, no_optimize);
        }
    });
}

macro_rules! wait_crossing_high_case {
    ($($case_name:ident => $fixture:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_crossing_reads_back_in_every_build($fixture, $expected);
        }
    )+ };
}

wait_crossing_high_case! {
    a_maybe_held_across_a_wait_reads_back => "v0_3_w6_maybe_crossing.ynz", "20\n-1\nbob\nnone\ncrate 7\nno parcel\n2\n3\n";
    a_union_held_across_a_wait_reads_back => "v0_3_w6_union_crossing.ynz", "circle wheel 2.5\nsquare 4\n1\n2\n3\n3\n9\n";
    a_fixed_list_held_across_a_wait_reads_back => "v0_3_w6_fixed_crossing.ynz", "1\n20\n3\n1.5\ntrue\n2.25\nAMY\nBOB\n24\ncrate\nbox\n9\n";
    a_shape_holding_shapes_held_across_a_wait_reads_back => "v0_3_w6_nested_shape_crossing.ynz", "ann\nelm\n4\nbob\noak\n10\n2\n3\n";
    a_for_over_a_fixed_list_with_a_wait_in_its_body_walks_every_cell => "v0_3_w6_fixed_loop_wait.ynz", "1\n2\n3\nAMY\nBOB\n6\n3\nAMY\n";
    a_returned_or_reassigned_value_held_across_a_wait_reads_back => "v0_3_w6_wait_result_crossing.ynz", "circle slow 1\nsquare 5\none 1\nno parcel\n2.5\ncircle again 3\ncircle extra 4\nsquare 6\none 1\none 1\n";
    a_shape_with_aggregate_fields_and_a_shape_parameter_cross_a_wait => "v0_3_w6_shape_fields_and_params_crossing.ynz", "square 3\nfalse\ncircle ring 2\nann@elm4\n10\nbob@oak10\ncircle wrap 1.5\nzed\n2\npine\nash\nfir\n";
    values_held_across_a_cpu_group_join_read_back => "v0_3_w6_cpu_group_crossing.ynz", "46368\n75025\nin\n1\n2\nbob\n6\nY\ncircle ring\n";
    a_maybe_union_errors_result_held_across_a_wait_reads_back => "v0_3_w6_maybe_union_errors_crossing.ynz", "big kept 7\ntiny\nfalse\nfalse\ntrue\nend\n";
    a_received_fixed_list_held_across_a_wait_reads_back => "v0_3_w6_fixed_errors_crossing.ynz", "2\nann\nbob\n30\nend\n";
    a_maybe_int_local_held_across_a_wait_reads_back => "v0_3_m3a_p1_maybe_crossing_local.ynz", "42\n";
    a_union_local_held_across_a_wait_is_usable_after_it => "v0_3_m3a_p1_union_crossing_local.ynz", "used\n";
    a_nested_shape_local_held_across_a_wait_reads_its_nested_field => "v0_3_m3a_p1_nested_shape_crossing.ynz", "42\n";
    a_fixed_int_local_held_across_a_wait_is_walked_after_it => "v0_3_m3a_p3_fixed_crossing_local.ynz", "10\n20\n30\n";
    a_for_over_a_fixed_boolean_list_with_a_wait_walks_every_cell => "v0_3_m3a_p3_fixed_bool_iter.ynz", "true\nfalse\ntrue\n";
    a_for_over_a_fixed_string_list_with_a_wait_walks_every_cell => "v0_3_m3a_p3_fixed_string_iter.ynz", "amy\nbob\ncarol\n";
    a_for_over_nested_shapes_with_a_wait_reads_the_nested_field => "v0_3_m3a_p3_for_nested_shape.ynz", "ann\n1\nbob\n3\n";
    a_fixed_list_handed_to_a_suspending_callee_survives_its_wait => "v0_3_m6_fixed_arg_suspending_call.ynz", "9\n";
}
