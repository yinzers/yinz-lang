
mod support;

use support::{
    assert_fixture_balanced_and_asan_clean, assert_fixture_balanced_and_asan_clean_task_then_done,
    assert_source_asan_and_leaks_clean,
};

macro_rules! background_arg_rule_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        #[test]
        fn $case_name() $case_body
    )+ };
}

background_arg_rule_high_case! {
    a_last_use_string_given_to_a_handle_form_task_is_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_string.ynz", "item 7\ngot 1\n"); }
    a_last_use_string_given_to_a_handle_form_task_in_an_if_is_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_string_in_if.ynz", "item 3\ngot 1\n"); }
    a_last_use_string_given_to_a_handle_form_task_in_a_loop_is_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_string_in_loop.ynz", "item 0\ngot 1\nitem 1\ngot 1\n"); }
    two_last_use_strings_given_to_a_handle_form_task_are_each_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_strings_with_int.ynz", "first 3\nsecond 3\ngot 3\n"); }
    a_channel_given_to_a_statement_form_task_leaves_no_reference_behind => { assert_source_asan_and_leaks_clean("v03_p18_c612_channel_given_statement", include_str!("fixtures/v03_p18_c612_channel_given_statement.ynz"), "got 5\ndone 1\n"); }
    a_channel_given_to_a_handle_form_task_leaves_no_reference_behind => { assert_source_asan_and_leaks_clean("v03_p18_c612_channel_given_handle", include_str!("fixtures/v03_p18_c612_channel_given_handle.ynz"), "got 5\ndone 1\n"); }
    an_argument_is_not_copied_before_a_later_argument_runs_in_a_statement_form_spawn => { assert_fixture_balanced_and_asan_clean_task_then_done("v03_p18_c612_evaluation_order_statement.ynz", "4 4\ndone\n"); }
    an_argument_is_not_copied_before_a_later_argument_runs_in_a_handle_form_spawn => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_evaluation_order_handle.ynz", "4 4\ndone 1 4\n"); }
    a_const_string_given_to_a_handle_form_task_is_copied_not_moved => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_const_string_handle.ynz", "lit\ngot 1\n"); }
    a_const_string_given_to_a_statement_form_task_is_copied_not_moved => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_const_string_statement.ynz", "lit\n"); }
}
