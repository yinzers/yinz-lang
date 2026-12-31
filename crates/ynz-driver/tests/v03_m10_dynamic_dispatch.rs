mod support;

use support::{
    assert_fixture_balanced_and_asan_clean, assert_heap_balanced, assert_strings_balanced,
    at_both_optimization_levels, build, ir_call_count, run_built, run_counted, unoptimized_ir,
};

const PARAMETER_OUTPUT: &str = "9\ncat:tom\n2.5\ntrue\nnow:renamed\nrenamed\n";
const LOCAL_OUTPUT: &str = "9\nfirst:tom\n7\nsecond:kit\n";
const ARRAY_OUTPUT: &str = "2\n9\ncat:tom\n3\ncat:kit\n";

#[test]
fn medium_a_call_on_a_dynamic_parameter_stopped_with_dispatch_not_yet_lowered() {
    assert_fixture_balanced_and_asan_clean("v0_3_m10_dynamic_parameter.ynz", PARAMETER_OUTPUT);
}

#[test]
fn medium_a_call_on_a_dynamic_local_stopped_with_dispatch_not_yet_lowered() {
    assert_fixture_balanced_and_asan_clean("v0_3_m10_dynamic_local.ynz", LOCAL_OUTPUT);
}

#[test]
fn medium_a_call_on_a_dynamic_array_element_stopped_with_dispatch_not_yet_lowered() {
    assert_fixture_balanced_and_asan_clean("v0_3_m10_dynamic_array.ynz", ARRAY_OUTPUT);
}

#[test]
fn medium_a_dynamic_call_goes_through_the_table_and_a_static_call_stays_direct() {
    let dynamic_ir = unoptimized_ir("v0_3_m10_dynamic_parameter.ynz");
    assert_eq!(
        ir_call_count(&dynamic_ir, "\"speak@program.ynz\""),
        0,
        "a call on a `dynamic Speaker` must not name `speak` directly"
    );
    let static_ir = unoptimized_ir("v0_3_m10_dynamic_static_default.ynz");
    assert_eq!(
        ir_call_count(&static_ir, "\"speak@program.ynz\""),
        1,
        "a call on a `Cat` must stay one direct call"
    );
}

#[test]
fn medium_a_static_call_on_a_following_shape_still_runs_without_dispatch() {
    at_both_optimization_levels(|no_optimize| {
        let built = build("v0_3_m10_dynamic_static_default.ynz", no_optimize);
        let run = run_built(&built);
        assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
        assert_eq!(run.stdout, "9\n", "no_optimize={no_optimize}");
    });
}

#[test]
fn medium_two_shapes_in_two_files_following_one_imported_contract_were_refused_as_not_defined() {
    let fixture = "v0_3_m10_dynamic_two_shapes";
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        let (run, counters) = run_counted(&built);
        assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
        assert_eq!(
            run.stdout, "9\nhello tom\n6\nhello rex the dog\n2\ncrowd tom\ncrowd rex the dog\n",
            "no_optimize={no_optimize}: each shape must reach its own file's functions"
        );
        assert_heap_balanced(fixture, &counters, no_optimize);
        assert_strings_balanced(fixture, &counters, no_optimize);
    });
}
