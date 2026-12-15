mod support;

use support::{
    assert_fixture_balanced_and_asan_clean, assert_fixture_balanced_and_asan_clean_task_then_done,
    assert_source_asan_and_leaks_clean, check_named_cases as check_every_case, named_case as case,
};

#[test]
fn high_c612_last_use_string_given_to_handle_form_task_is_leaked_or_freed_twice() {
    check_every_case(vec![
        case("last use string", || {
            assert_fixture_balanced_and_asan_clean(
                "v03_p18_c612_handle_last_use_string.ynz",
                "item 7\ngot 1\n",
            );
        }),
        case("last use string in an if", || {
            assert_fixture_balanced_and_asan_clean(
                "v03_p18_c612_handle_last_use_string_in_if.ynz",
                "item 3\ngot 1\n",
            );
        }),
        case("last use string in a loop", || {
            assert_fixture_balanced_and_asan_clean(
                "v03_p18_c612_handle_last_use_string_in_loop.ynz",
                "item 0\ngot 1\nitem 1\ngot 1\n",
            );
        }),
        case("two last use strings with an int", || {
            assert_fixture_balanced_and_asan_clean(
                "v03_p18_c612_handle_last_use_strings_with_int.ynz",
                "first 3\nsecond 3\ngot 3\n",
            );
        }),
    ]);
}

#[test]
fn high_c612_channel_given_to_task_leaves_a_reference_behind() {
    check_every_case(vec![
        case("statement form", || {
            assert_source_asan_and_leaks_clean(
                "v03_p18_c612_channel_given_statement",
                include_str!("fixtures/v03_p18_c612_channel_given_statement.ynz"),
                "got 5\ndone 1\n",
            );
        }),
        case("handle form", || {
            assert_source_asan_and_leaks_clean(
                "v03_p18_c612_channel_given_handle",
                include_str!("fixtures/v03_p18_c612_channel_given_handle.ynz"),
                "got 5\ndone 1\n",
            );
        }),
    ]);
}

#[test]
fn high_c612_argument_is_copied_before_a_later_argument_runs_in_spawn() {
    check_every_case(vec![
        case("statement form", || {
            assert_fixture_balanced_and_asan_clean_task_then_done(
                "v03_p18_c612_evaluation_order_statement.ynz",
                "4 4\ndone\n",
            );
        }),
        case("handle form", || {
            assert_fixture_balanced_and_asan_clean(
                "v03_p18_c612_evaluation_order_handle.ynz",
                "4 4\ndone 1 4\n",
            );
        }),
    ]);
}

#[test]
fn high_c612_const_string_given_to_task_is_moved_and_freed_instead_of_copied() {
    check_every_case(vec![
        case("handle form", || {
            assert_fixture_balanced_and_asan_clean(
                "v03_p18_c612_const_string_handle.ynz",
                "lit\ngot 1\n",
            );
        }),
        case("statement form", || {
            assert_fixture_balanced_and_asan_clean(
                "v03_p18_c612_const_string_statement.ynz",
                "lit\n",
            );
        }),
    ]);
}
