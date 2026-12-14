mod support;

use support::assert_fixture_balanced_and_asan_clean;

macro_rules! early_return_high_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_fixture_balanced_and_asan_clean($fixture, $expected_stdout);
        }
    )+ };
}

early_return_high_case! {
    return_inside_a_wait_free_state_machine_array_loop_releases_the_loop_copy_on_first_pass_last_pass_and_no_match, "p18_w2_loop_copy_return_array.ynz", "abcdef-2\nxyz-3\nnone\n";
    return_from_the_inner_of_two_nested_loops_releases_the_copy_of_each_loop, "p18_w2_loop_copy_return_nested.ynz", "c-3\nd-4\nnone\n";
    return_inside_a_map_loop_releases_the_key_and_value_copies, "p18_w2_loop_copy_return_map.ynz", "sam\nnone\n";
    return_releases_a_shape_copy_embedded_in_the_frame_whether_the_wait_is_above_the_loop_first_in_the_body_or_before_the_return, "p18_w2_loop_copy_return_shape.ynz", "b-2\nnone\nb-2\nnone\nb-2\nnone\n";
    return_after_a_wait_in_the_loop_body_releases_the_copy_held_across_the_wait, "p18_w2_loop_copy_return_across_wait.ynz", "abcdef-2\nxyz-3\nnone\n";
}
