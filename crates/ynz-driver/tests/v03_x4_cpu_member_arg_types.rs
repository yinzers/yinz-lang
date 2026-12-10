//! Plan #18 card X4 (B1): a CPU-group member whose argument type the 8-byte spawn ctx cannot carry
//! is declined, so the function runs sequentially and prints what `--no-auto-parallel` prints. The
//! run is checked plain and under AddressSanitizer, at -O2 and -O0, because a program that used to
//! die in the LLVM verifier must now run, and run clean.

mod support;

use support::assert_prints_and_asan_clean_at_both_levels;

macro_rules! undeliverable_member_argument_case {
    ($test_name:ident, fixture: $fixture:expr, stdout: $stdout:expr) => {
        // bug: a CPU or fused group admitted a member whose argument is a Float, String, Boolean or a literal typed to another param, so codegen passed the callee an i64 where it expects another LLVM type and the compiler failed with "Call parameter type does not match function signature" on a program the sequential build runs | tier: High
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
