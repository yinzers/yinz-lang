mod support;

use support::assert_prints_and_asan_clean_at_both_levels;

macro_rules! undeliverable_member_argument_case {
    ($test_name:ident, fixture: $fixture:expr, stdout: $stdout:expr) => {
        #[test]
        fn $test_name() {
            assert_prints_and_asan_clean_at_both_levels(
                $fixture,
                $stdout,
                "the group must decline and run sequentially with the sequential output",
            );
        }
    };
}

undeliverable_member_argument_case!(
    a_float_argument_group_runs_sequentially,
    fixture: "v0_3_x4_cpu_member_float_arg.ynz",
    stdout: "1000\n2000\n"
);
undeliverable_member_argument_case!(
    an_int_literal_to_a_float_param_group_runs_sequentially,
    fixture: "v0_3_x4_cpu_member_float_literal_arg.ynz",
    stdout: "1000\n2000\n"
);
undeliverable_member_argument_case!(
    a_string_argument_group_runs_sequentially,
    fixture: "v0_3_x4_cpu_member_string_arg.ynz",
    stdout: "5000\n6000\n"
);
undeliverable_member_argument_case!(
    a_boolean_argument_group_runs_sequentially,
    fixture: "v0_3_x4_cpu_member_boolean_arg.ynz",
    stdout: "1000\n2000\n"
);
undeliverable_member_argument_case!(
    a_fused_group_with_a_float_cpu_member_runs_sequentially,
    fixture: "v0_3_x4_fused_cpu_member_float_arg.ynz",
    stdout: "1000\n5\n"
);
undeliverable_member_argument_case!(
    a_number_argument_group_prints_the_same,
    fixture: "v0_3_x4_cpu_member_number_arg_still_spawns.ynz",
    stdout: "1000\n2000\n"
);
