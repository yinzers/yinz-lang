//! P18 W2 (P4): a `return` inside a `for` loop of a function that waits releases the copy the loop
//! made for its variable. Each fixture builds the program at both optimization levels, checks its
//! output, that every heap allocation and string is freed, and that AddressSanitizer is clean.

mod support;

use support::assert_fixture_balanced_and_asan_clean;

macro_rules! early_return_high_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        // bug: an early `return` inside a loop of a suspending function leaks the loop variable's copy, silently at exit 0 | tier: High (data integrity)
        #[test]
        fn $case_name() {
            assert_fixture_balanced_and_asan_clean($fixture, $expected_stdout);
        }
    )+ };
}

early_return_high_case! {
    // case: the state-machine array loop (a wait-free body in a function that waits) never registers its string copy, so a `return` skips its release; first pass, last pass and no match
    array_copy_in_wait_free_body, "p18_w2_loop_copy_return_array.ynz", "abcdef-2\nxyz-3\nnone\n";
    // case: a return from the inner of two nested loops must release the copy of each loop
    nested_loops, "p18_w2_loop_copy_return_nested.ynz", "c-3\nd-4\nnone\n";
    // case: a map loop's key and value copies are open at a `return`
    map_entry_copies, "p18_w2_loop_copy_return_map.ynz", "sam\nnone\n";
    // case: a shape copy embedded in the frame is released by a `return`, whether the wait is above the loop, first in the body or before the return
    shape_embedded_in_the_frame, "p18_w2_loop_copy_return_shape.ynz", "b-2\nnone\nb-2\nnone\nb-2\nnone\n";
    // case: a `return` after a `wait` in the body releases the copy held across the wait
    return_after_a_wait_in_the_body, "p18_w2_loop_copy_return_across_wait.ynz", "abcdef-2\nxyz-3\nnone\n";
}
