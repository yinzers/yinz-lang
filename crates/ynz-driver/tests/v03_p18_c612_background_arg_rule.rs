//! Plan #18, card #612: `background` takes each argument by one rule that typeck records and
//! codegen reads. A binding the spawn consumes (the handle form `let h = background f(x)` as well
//! as the statement form) is moved to the task once; a channel the spawn gives away is moved, not
//! shared; every argument is evaluated, left to right, before any is copied or shared.

mod support;

use support::{
    assert_fixture_balanced_and_asan_clean, assert_fixture_balanced_and_asan_clean_task_then_done,
    assert_source_asan_and_leaks_clean,
};

/// One named test per shape of the `background argument rule` run unit; each case is a test the
/// runner names.
macro_rules! background_arg_rule_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        // bug: a `background` argument is freed twice, leaked, shared when given, or read before an earlier argument's side effect | tier: High
        #[test]
        fn $case_name() $case_body
    )+ };
}

background_arg_rule_high_case! {
    // case: N1, `let h = background shout(label)` with a last-use string: the handle form recorded Copy and never consumed the binding while codegen moved it uncopied (string_free 3 > alloc 2)
    a_last_use_string_given_to_a_handle_form_task_is_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_string.ynz", "item 7\ngot 1\n"); }
    // case: the same last-use string in the body of an `if`
    a_last_use_string_given_to_a_handle_form_task_in_an_if_is_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_string_in_if.ynz", "item 3\ngot 1\n"); }
    // case: the same in a `while` body, one new string per pass (libc double free abort on main)
    a_last_use_string_given_to_a_handle_form_task_in_a_loop_is_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_string_in_loop.ynz", "item 0\ngot 1\nitem 1\ngot 1\n"); }
    // case: two last-use strings and an Int in one handle-form spawn
    two_last_use_strings_given_to_a_handle_form_task_are_each_freed_once => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_handle_last_use_strings_with_int.ynz", "first 3\nsecond 3\ngot 3\n"); }
    // case: N5, a `give` channel of a statement-form spawn took one counted reference too many (144 bytes leaked under LeakSanitizer on main; the alloc counters cannot see an Arc)
    a_channel_given_to_a_statement_form_task_leaves_no_reference_behind => { assert_source_asan_and_leaks_clean("v03_p18_c612_channel_given_statement", include_str!("fixtures/v03_p18_c612_channel_given_statement.ynz"), "got 5\ndone 1\n"); }
    // case: N5 through the handle form
    a_channel_given_to_a_handle_form_task_leaves_no_reference_behind => { assert_source_asan_and_leaks_clean("v03_p18_c612_channel_given_handle", include_str!("fixtures/v03_p18_c612_channel_given_handle.ynz"), "got 5\ndone 1\n"); }
    // case: #544, `show(rows, bump(rows))` with `bump(lend rows)`: the task got `rows` copied before `bump` ran (`3 4`); a plain call reads the bumped array (`4 4`)
    an_argument_is_not_copied_before_a_later_argument_runs_in_a_statement_form_spawn => { assert_fixture_balanced_and_asan_clean_task_then_done("v03_p18_c612_evaluation_order_statement.ynz", "4 4\ndone\n"); }
    // case: #544 through the handle form
    an_argument_is_not_copied_before_a_later_argument_runs_in_a_handle_form_spawn => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_evaluation_order_handle.ynz", "4 4\ndone 1 4\n"); }
    // case: a `const` string is never consumed by the spawn, so it must be copied for the task, not handed over (string_free 3 > alloc 2 before `48a3bf35dc9f`)
    a_const_string_given_to_a_handle_form_task_is_copied_not_moved => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_const_string_handle.ynz", "lit\ngot 1\n"); }
    // case: the same const string through the statement form
    a_const_string_given_to_a_statement_form_task_is_copied_not_moved => { assert_fixture_balanced_and_asan_clean("v03_p18_c612_const_string_statement.ynz", "lit\n"); }
}
