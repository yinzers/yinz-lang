mod support;

use support::{
    assert_fixture_balanced_and_asan_clean as assert_balanced, assert_fixture_prints,
    assert_refused_with, at_both_optimization_levels,
};

#[test]
fn medium_custom_iterable_over_a_list_field_cannot_return_its_items_as_a_maybe() {
    assert_balanced("v0_3_m9_some_iterates_list_field.ynz", "10\n20\n30\n7\n");
}

#[test]
fn medium_some_of_a_string_is_leaked_or_freed_twice() {
    assert_balanced(
        "v0_3_m9_some_string_payload.ynz",
        "ann\nbo\ncy\nnone\nsolo\ndirect\ntemporary\nlocal\n",
    );
}

#[test]
fn medium_some_of_a_shape_is_leaked_or_freed_twice() {
    assert_balanced(
        "v0_3_m9_some_shape_payload.ynz",
        "hi\nthere\nfalse\none\n5\n",
    );
}

#[test]
fn medium_some_of_a_list_a_map_or_a_stored_field_is_leaked_or_freed_twice() {
    assert_balanced(
        "v0_3_m9_some_stored_and_container_payloads.ynz",
        "3\n1\n2\ninner\ntag\nchanged\n",
    );
}

#[test]
fn medium_some_of_a_maybe_is_accepted_without_a_teaching_error() {
    assert_refused_with(
        "v0_3_m9_some_refused_maybe.ynz",
        &[
            "`some` turns a plain value into a `Maybe`, but `found` is already a `Maybe<Int>`.",
            "Use `found` as it is",
        ],
    );
}

#[test]
fn medium_some_of_an_item_inside_a_list_is_accepted_without_copy_advice() {
    assert_refused_with(
        "v0_3_m9_some_refused_borrowed_element.ynz",
        &[
            "it is handed to `some(words[0])`",
            "Give away a copy instead: `words[0].copy()`",
        ],
    );
}

#[test]
fn medium_built_in_some_shadows_a_function_the_program_defines_as_some() {
    at_both_optimization_levels(|no_optimize| {
        assert_fixture_prints(
            "v0_3_m9_some_user_function.ynz",
            no_optimize,
            "1\n0\n",
            "a function the program defines as `some` must keep being the one called",
        );
    });
}
