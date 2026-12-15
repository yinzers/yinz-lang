mod support;

use support::assert_prints_and_asan_clean_at_both_levels;

macro_rules! cpu_member_argument_cases {
    ($($case_name:ident, $fixture:literal, $stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_prints_and_asan_clean_at_both_levels(
                $fixture,
                $stdout,
                "the group must decline and run sequentially with the sequential output",
            );
        }
    )+ };
}

cpu_member_argument_cases! {
    high_group_spawns_a_cpu_member_whose_float_argument_is_undeliverable_instead_of_declining, "v0_3_x4_cpu_member_float_arg.ynz", "1000\n2000\n";
    high_group_spawns_a_cpu_member_given_an_int_literal_for_a_float_parameter_instead_of_declining, "v0_3_x4_cpu_member_float_literal_arg.ynz", "1000\n2000\n";
    high_group_spawns_a_cpu_member_whose_string_argument_is_undeliverable_instead_of_declining, "v0_3_x4_cpu_member_string_arg.ynz", "5000\n6000\n";
    high_group_spawns_a_cpu_member_whose_boolean_argument_is_undeliverable_instead_of_declining, "v0_3_x4_cpu_member_boolean_arg.ynz", "1000\n2000\n";
    high_fused_group_spawns_a_float_argument_cpu_member_instead_of_declining, "v0_3_x4_fused_cpu_member_float_arg.ynz", "1000\n5\n";
    high_group_with_a_deliverable_number_argument_prints_something_other_than_the_sequential_output, "v0_3_x4_cpu_member_number_arg_still_spawns.ynz", "1000\n2000\n";
}
