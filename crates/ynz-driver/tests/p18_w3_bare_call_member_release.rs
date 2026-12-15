mod support;

use support::assert_fixture_balanced_and_asan_clean;

macro_rules! bare_call_member_high_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_fixture_balanced_and_asan_clean($fixture, $expected_stdout);
        }
    )+ };
}

bare_call_member_high_case! {
    high_leaked_result_a_bare_string_call_in_a_plain_cpu_group_releases_its_result, "p18_w3_bare_call_member_plain.ynz", "45\n";
    high_leaked_result_a_bare_string_call_in_a_fused_group_releases_its_result, "p18_w3_bare_call_member_fused.ynz", "49\n";
    high_leaked_result_bare_calls_of_every_heap_result_kind_in_a_plain_cpu_group_release_their_results, "p18_w3_bare_call_member_kinds_plain.ynz", "45\n";
    high_leaked_result_bare_calls_of_every_heap_result_kind_in_a_fused_group_release_their_results, "p18_w3_bare_call_member_kinds_fused.ynz", "49\n";
}
