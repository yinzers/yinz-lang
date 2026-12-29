mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build, ir_call_count,
};

const RUNTIME_ARRAY_COUNT: &str = "ynz_array_count";

fn assert_length_reads_are_inline_and_print(fixture: &str, expected_stdout: &str) {
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
        assert_eq!(
            ir_call_count(&ir, RUNTIME_ARRAY_COUNT),
            0,
            "{fixture} (no_optimize={no_optimize}): an array length read must be an inline header load, not a {RUNTIME_ARRAY_COUNT} call"
        );
        assert_built_balanced_and_asan_clean(fixture, &built, expected_stdout, no_optimize);
    });
}

macro_rules! inline_length_read_high_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_length_reads_are_inline_and_print($fixture, $expected_stdout);
        }
    )+ };
}

inline_length_read_high_case! {
    high_wrong_length_or_no_fallback_empty_single_and_large_scalar_arrays_match_the_runtime_call, "v0_3_p4247_inline_count_scalar.ynz", "0\n1\n300\n-1\n7\n299\nfalse\ntrue\ntrue\nfalse\n0\n7\n44850\n0\n7\n44850\n[]\n[7]\n3\n4\n3\n";
    high_wrong_length_or_no_fallback_empty_single_and_large_shape_arrays_match_the_runtime_call, "v0_3_p4247_inline_count_shape.ynz", "0\n1\n200\nnone\nada\npart-199\n0\n5\n19900\n0\n5\n19900\n200\n201\nextra\n0\n";
    high_wrong_length_or_no_fallback_struct_of_arrays_array_matches_the_runtime_call, "v0_3_p4247_inline_count_soa.ynz", "2628\n5256\n72\n2628\n";
}
