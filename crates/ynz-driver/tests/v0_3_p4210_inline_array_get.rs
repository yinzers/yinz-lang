mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build, ir_call_count,
};

const RUNTIME_ARRAY_GET: &str = "ynz_array_get";

fn assert_element_reads_are_inline_and_print(fixture: &str, expected_stdout: &str) {
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
        assert_eq!(
            ir_call_count(&ir, RUNTIME_ARRAY_GET),
            0,
            "{fixture} (no_optimize={no_optimize}): an element read must be an inline load, not a {RUNTIME_ARRAY_GET} call"
        );
        assert_built_balanced_and_asan_clean(fixture, &built, expected_stdout, no_optimize);
    });
}

macro_rules! inline_element_read_high_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_element_reads_are_inline_and_print($fixture, $expected_stdout);
        }
    )+ };
}

inline_element_read_high_case! {
    high_wrong_element_or_no_fallback_int_reads_in_and_out_of_bounds_match_the_runtime_call, "v0_3_p4210_inline_get_int.ynz", "10\n40\n-1\n-1\n-1\n-1\n30\n10\n40\n";
    high_wrong_element_or_no_fallback_float_reads_in_and_out_of_bounds_match_the_runtime_call, "v0_3_p4210_inline_get_float.ynz", "1\n3\n-1\n-1\n";
    high_wrong_element_or_no_fallback_boolean_reads_in_and_out_of_bounds_match_the_runtime_call, "v0_3_p4210_inline_get_bool.ynz", "true\nfalse\ntrue\nfalse\n";
    high_wrong_element_or_no_fallback_string_reads_in_and_out_of_bounds_match_the_runtime_call, "v0_3_p4210_inline_get_string.ynz", "ada 1\ngrace 1\nnone\nnone\n";
    high_wrong_element_or_no_fallback_decimal_reads_in_and_out_of_bounds_match_the_runtime_call, "v0_3_p4210_inline_get_number.ynz", "1.5\n3.125\n9.5\n9.5\n";
    high_wrong_element_or_no_fallback_shape_reads_in_and_out_of_bounds_match_the_runtime_call, "v0_3_p4210_inline_get_shape.ynz", "1 10 1.5 true\n3 30 3.5 true\n-7 -8 0.5 false\n-7 -8 0.5 false\n-7 -8 0.5 false\n";
    high_wrong_element_or_leak_shape_with_string_reads_in_and_out_of_bounds_match_the_runtime_call, "v0_3_p4210_inline_get_shape_string.ynz", "grace 1 85\nnobody 0\nnobody 0\nada 1\ngrace 1\n";
    high_wrong_element_for_loops_contains_and_suspending_loops_read_elements_like_the_runtime_call, "v0_3_p4210_inline_get_loops.ynz", "140\ntrue\nfalse\n24\ntrue\nfalse\n10\n20\n30\n";
}
