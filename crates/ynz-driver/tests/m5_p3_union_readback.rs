mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build, build_sequential,
};

fn assert_readback_correct_balanced_and_asan_clean(fixture: &str, expected_stdout: &str) {
    at_both_optimization_levels(|no_optimize| {
        let default_build = build(fixture, no_optimize);
        assert_built_balanced_and_asan_clean(fixture, &default_build, expected_stdout, no_optimize);
        let sequential_build = build_sequential(fixture, no_optimize);
        assert_built_balanced_and_asan_clean(
            fixture,
            &sequential_build,
            expected_stdout,
            no_optimize,
        );
    });
}

#[test]
fn high_an_array_of_unions_built_in_a_callee_reads_back_by_value_not_through_the_dead_frame() {
    assert_readback_correct_balanced_and_asan_clean(
        "m5_p3_sweep_union_readback_array.ynz",
        "circle 3 round\nsquare 4\nsquare 4\n1\n",
    );
}

#[test]
fn high_a_map_of_unions_built_in_a_callee_reads_back_by_value_not_through_the_dead_frame() {
    assert_readback_correct_balanced_and_asan_clean(
        "m5_p3_sweep_union_readback_map.ynz",
        "circle 3 round\nsquare 4\n1\n",
    );
}
