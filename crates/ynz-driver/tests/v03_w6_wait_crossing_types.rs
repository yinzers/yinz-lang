//! v0.3-W6 (#622): a `maybe`, a union, a `fixed` list and a shape that holds a shape each cross a
//! `wait` and read back what they held (data integrity). Each fixture binds its values before a
//! `wait` and reads them after it, over every payload kind the type has. A case builds the program
//! as shipped and as `--no-auto-parallel`, at -O2 and at -O0, and each build must print the
//! expected text, free every allocation it made, and be clean under AddressSanitizer.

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
        // bug: a value held across a `wait` is read from a resume function's dead stack (a wrong value, a use after free) or leaks, silently at exit 0 | tier: High
        #[test]
        fn $case_name() {
            assert_crossing_reads_back_in_every_build($fixture, $expected);
        }
    )+ };
}

wait_crossing_high_case! {
    // case: a `maybe` of a value, a string, an array, a shape and `none`, bound before two `wait`s and read after
    a_maybe_held_across_a_wait_reads_back => "v0_3_w6_maybe_crossing.ynz", "20\n-1\nbob\nnone\ncrate 7\nno parcel\n2\n3\n";
    // case: a union of shape variants that own a string, a union of a heap value and nothing, and a union of plain values
    a_union_held_across_a_wait_reads_back => "v0_3_w6_union_crossing.ynz", "circle wheel 2.5\nsquare 4\n1\n2\n3\n3\n9\n";
    // case: a `fixed` list of plain values, a decimal, strings and shapes, one cell changed after the `wait`
    a_fixed_list_held_across_a_wait_reads_back => "v0_3_w6_fixed_crossing.ynz", "1\n20\n3\n1.5\ntrue\n2.25\nAMY\nBOB\n24\ncrate\nbox\n9\n";
    // case: a shape holding a shape holding a shape, a nested field changed after the `wait`
    a_shape_holding_shapes_held_across_a_wait_reads_back => "v0_3_w6_nested_shape_crossing.ynz", "ann\nelm\n4\nbob\noak\n10\n2\n3\n";
    // case: a `for` over a `fixed` list whose body waits walks every cell once and leaves the list readable
    a_for_over_a_fixed_list_with_a_wait_in_its_body_walks_every_cell => "v0_3_w6_fixed_loop_wait.ynz", "1\n2\n3\nAMY\nBOB\n6\n3\nAMY\n";
    // case: a union and a `maybe` a suspending call returns, a union reassigned after a `wait`, a union held by a `for` variable
    a_returned_or_reassigned_value_held_across_a_wait_reads_back => "v0_3_w6_wait_result_crossing.ynz", "circle slow 1\nsquare 5\none 1\nno parcel\n2.5\ncircle again 3\ncircle extra 4\nsquare 6\none 1\none 1\n";
    // case: a shape whose fields hold a union, a `maybe`, a `fixed` list and a shape, a shape parameter, a shape-holding `for` variable
    a_shape_with_aggregate_fields_and_a_shape_parameter_cross_a_wait => "v0_3_w6_shape_fields_and_params_crossing.ynz", "square 3\nfalse\ncircle ring 2\nann@elm4\n10\nbob@oak10\ncircle wrap 1.5\nzed\n2\npine\nash\nfir\n";
    // case: every one of those types held across the join of an automatic CPU group, which promotes its host now that they cross
    values_held_across_a_cpu_group_join_read_back => "v0_3_w6_cpu_group_crossing.ynz", "46368\n75025\nin\n1\n2\nbob\n6\nY\ncircle ring\n";
    // case: an `errors` result holding a `maybe` of a union (a hit on each variant, a miss, a failed call) bound before two `wait`s and read after
    a_maybe_union_errors_result_held_across_a_wait_reads_back => "v0_3_w6_maybe_union_errors_crossing.ynz", "big kept 7\ntiny\nfalse\nfalse\ntrue\nend\n";
    // case: a `fixed` list of strings and of ints a background task returned, received before a `wait` and read after it, and one never read
    a_received_fixed_list_held_across_a_wait_reads_back => "v0_3_w6_fixed_errors_crossing.ynz", "2\nann\nbob\n30\nend\n";
}
