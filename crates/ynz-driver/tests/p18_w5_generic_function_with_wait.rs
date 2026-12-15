mod support;

use support::{
    assert_built_balanced_and_asan_clean_printing_one_of, assert_refused_with,
    at_both_optimization_levels, build, build_sequential, run_counted,
};

const BACKGROUND_ORDERS: [&str; 24] = [
    "done-1\ndone-2\ndone-3\ndone-4\n",
    "done-1\ndone-2\ndone-4\ndone-3\n",
    "done-1\ndone-3\ndone-2\ndone-4\n",
    "done-1\ndone-3\ndone-4\ndone-2\n",
    "done-1\ndone-4\ndone-2\ndone-3\n",
    "done-1\ndone-4\ndone-3\ndone-2\n",
    "done-2\ndone-1\ndone-3\ndone-4\n",
    "done-2\ndone-1\ndone-4\ndone-3\n",
    "done-2\ndone-3\ndone-1\ndone-4\n",
    "done-2\ndone-3\ndone-4\ndone-1\n",
    "done-2\ndone-4\ndone-1\ndone-3\n",
    "done-2\ndone-4\ndone-3\ndone-1\n",
    "done-3\ndone-1\ndone-2\ndone-4\n",
    "done-3\ndone-1\ndone-4\ndone-2\n",
    "done-3\ndone-2\ndone-1\ndone-4\n",
    "done-3\ndone-2\ndone-4\ndone-1\n",
    "done-3\ndone-4\ndone-1\ndone-2\n",
    "done-3\ndone-4\ndone-2\ndone-1\n",
    "done-4\ndone-1\ndone-2\ndone-3\n",
    "done-4\ndone-1\ndone-3\ndone-2\n",
    "done-4\ndone-2\ndone-1\ndone-3\n",
    "done-4\ndone-2\ndone-3\ndone-1\n",
    "done-4\ndone-3\ndone-1\ndone-2\n",
    "done-4\ndone-3\ndone-2\ndone-1\n",
];

fn assert_whole_and_sequential_identical(fixture: &str, accepted: &[&str]) {
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        assert_built_balanced_and_asan_clean_printing_one_of(
            fixture,
            &built,
            accepted,
            no_optimize,
        );
        let sequential = build_sequential(fixture, no_optimize);
        let (run, counters) = run_counted(&sequential);
        assert!(
            accepted.contains(&run.stdout.as_str()),
            "{fixture} (no_optimize={no_optimize}): --no-auto-parallel output {:?} is none of {accepted:?}",
            run.stdout
        );
        assert_eq!(
            counters.free, counters.alloc,
            "{fixture} (no_optimize={no_optimize}): --no-auto-parallel must free every allocation: {counters:?}"
        );
    });
}

macro_rules! generic_wait_high_case {
    ($($case_name:ident, $fixture:literal, $accepted:expr;)+) => { $(
        #[test]
        fn $case_name() {
            assert_whole_and_sequential_identical($fixture, &$accepted);
        }
    )+ };
}

generic_wait_high_case! {
    bug_500_high_generic_function_with_a_wait_returns_its_argument_for_int_float_bool_number_string_and_array_type_arguments, "p18_w5_generic_wait_returns_value.ynz", ["7\n2.5\ntrue\n1.5\nhello-1\na-1\nb-2\n"];
    bug_500_high_generic_function_keeps_a_string_local_across_a_wait_for_int_string_array_and_shape_type_arguments, "p18_w5_generic_wait_holds_locals.ynz", ["tag-1-5\ntag-2-5\ntag-3-5\ntag-4-5\n"];
    bug_500_high_generic_function_releases_a_given_parameter_and_a_local_of_type_parameter_type_across_a_wait, "p18_w5_generic_wait_give_and_local.ynz", ["one-x\n7\ntwo-x\nstr-2\nthree-x\na-1\nb-2\nfour-x\n8\n5\n5\n"];
    bug_500_high_generic_function_with_a_wait_joins_an_independent_group_beside_a_plain_suspending_call, "p18_w5_generic_wait_independent_group.ynz", ["5\n6\n2.5\n"];
    bug_704_high_background_of_a_generic_function_with_a_wait_runs_the_instance_of_each_type_argument, "p18_w5_generic_wait_background.ynz", BACKGROUND_ORDERS;
    bug_704_high_handle_form_background_of_a_generic_function_collects_its_int_for_int_string_array_and_shape_type_arguments, "p18_w5_generic_handle_counts.ynz", ["1\n2\n3\n4\n"];
    bug_704_high_handle_form_background_of_a_generic_function_collects_a_value_of_the_type_argument_for_int_string_and_array_type_arguments, "p18_w5_generic_handle_returns_item.ynz", ["7\nhello-1\na-1\nb-2\n"];
}

#[test]
fn bug_500_high_suspending_generic_instance_returning_a_shape_is_refused_at_the_call() {
    assert_refused_with(
        "p18_w5_generic_wait_shape_return_refused.ynz",
        &["A suspending function cannot yet return `Point` by value."],
    );
}

#[test]
fn bug_500_high_suspending_generic_call_inside_a_larger_expression_is_refused() {
    assert_refused_with(
        "p18_w5_generic_wait_nested_call_refused.ynz",
        &["`pause` is a suspending call inside a larger expression."],
    );
}
