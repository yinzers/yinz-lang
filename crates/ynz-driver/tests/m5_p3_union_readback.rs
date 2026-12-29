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

macro_rules! union_readback_table_high_case {
    ($($case_name:ident => ($fixture_name:literal, $expected_stdout:literal))+) => { $(
        // bug: a union stored in an array or map reads back a stale stack pointer or leaks | tier: High
        #[test]
        fn $case_name() {
            assert_readback_correct_balanced_and_asan_clean($fixture_name, $expected_stdout);
        }
    )+ };
}

union_readback_table_high_case! {
    m5_p3_sweep_union_readback_array => ("m5_p3_sweep_union_readback_array.ynz", "circle 3 round\nsquare 4\n32\n")
    m5_p3_sweep_union_readback_map => ("m5_p3_sweep_union_readback_map.ynz", "circle 3 round\n32\n")
}
