mod support;

use support::{
    assert_asan_clean_and_prints_at_both_levels, assert_fixture_prints,
    assert_prints_and_asan_clean_at_both_levels, assert_refused_with, assert_strings_balanced,
    at_both_optimization_levels, build, run_counted,
};

const CONDITION_READS_THE_PAYLOAD: &str = "the narrowed `if` body must read the variant payload";

macro_rules! union_condition_narrowing_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        #[test]
        fn $case_name() $case_body
    )+ };
}

union_condition_narrowing_high_case! {
    high_an_is_condition_body_reads_the_envelope_tag_instead_of_the_variant_field => {
        at_both_optimization_levels(|no_optimize| {
            assert_fixture_prints(
                "v0_3_m9_union_if_narrow_field_read.ynz",
                no_optimize,
                "5.0\n3.0\nend\n",
                CONDITION_READS_THE_PAYLOAD,
            );
        });
    }
    high_a_negated_or_joined_is_condition_narrows_the_wrong_binding_or_variant => {
        at_both_optimization_levels(|no_optimize| {
            assert_fixture_prints(
                "v0_3_m9_union_if_narrow_forms.ynz",
                no_optimize,
                "5.0\n3.0\n5.0\n3.0\n5.0\n3.0\n4.0\nnot a triangle\nend\n",
                CONDITION_READS_THE_PAYLOAD,
            );
        });
    }
    high_a_binding_copied_out_of_an_is_condition_body_reads_past_the_envelope => {
        assert_prints_and_asan_clean_at_both_levels(
            "v0_3_m9_union_if_narrow_payload_copy.ynz",
            "round\n5.0\n78.5\nt\n",
            CONDITION_READS_THE_PAYLOAD,
        );
    }
    high_an_is_condition_body_in_a_suspending_function_reads_the_envelope_after_the_resume => {
        assert_prints_and_asan_clean_at_both_levels(
            "v0_3_m9_union_if_narrow_sm_host.ynz",
            "round\n5.0\nround\nround\n5.0\nround\nresumed\n5.0\nround\nround\nend\n",
            CONDITION_READS_THE_PAYLOAD,
        );
    }
    high_a_narrowed_binding_passed_where_the_union_is_expected_gets_the_payload_not_the_envelope => {
        assert_asan_clean_and_prints_at_both_levels(
            "v0_3_m9_union_if_narrow_union_slot.ynz",
            "tiny\ntrue\ntiny\ntiny\ntiny\ntiny\ntrue\nend\n",
        );
    }
    high_an_or_condition_narrows_and_lets_a_read_of_the_wrong_variant_compile => {
        assert_refused_with(
            "v0_3_m9_union_if_narrow_or_refused.ynz",
            &["values do not have fields"],
        );
    }
    high_the_condition_form_allocates_and_frees_differently_from_the_arm_form => {
        at_both_optimization_levels(|no_optimize| {
            let condition_form = build("v0_3_m9_union_if_narrow_payload_copy.ynz", no_optimize);
            let arm_form = build("v0_3_m9_union_if_narrow_payload_copy_arm_form.ynz", no_optimize);
            let (condition_run, condition_counters) = run_counted(&condition_form);
            let (arm_run, arm_counters) = run_counted(&arm_form);
            assert_eq!(condition_run.stdout, arm_run.stdout);
            assert_strings_balanced("condition form", &condition_counters, no_optimize);
            assert_eq!(
                format!("{condition_counters:?}"),
                format!("{arm_counters:?}"),
                "no_optimize={no_optimize}: the `if (x is Foo)` form must allocate and free exactly what the `is Foo =>` arm does"
            );
        });
    }
    high_an_early_return_leaves_the_union_unnarrowed_so_the_tail_reads_the_envelope_tag => {
        at_both_optimization_levels(|no_optimize| {
            assert_fixture_prints(
                "v0_3_m9_union_tail_narrow_forms.ynz",
                no_optimize,
                "5.0\n0.0\n0.0\n3.0\n8.0\n0.0\n0.0\n5.0\n5.0\n2.0\n1.0\n5.0\n2.0\n5.0\n3.0\n1.0\n0.0\n3.0\nend\n",
                CONDITION_READS_THE_PAYLOAD,
            );
        });
    }
    high_a_binding_copied_out_of_an_early_return_tail_reads_past_the_envelope => {
        assert_prints_and_asan_clean_at_both_levels(
            "v0_3_m9_union_tail_narrow_payload_copy.ynz",
            "round\n5.0\n78.5\nt\n",
            CONDITION_READS_THE_PAYLOAD,
        );
    }
    high_an_early_return_tail_in_a_suspending_function_reads_the_envelope_after_the_resume => {
        assert_prints_and_asan_clean_at_both_levels(
            "v0_3_m9_union_tail_narrow_sm_host.ynz",
            "round\n5.0\nround\nresumed\n5.0\nround\nround\nend\n",
            CONDITION_READS_THE_PAYLOAD,
        );
    }
    high_a_tail_narrowed_binding_passed_where_the_union_is_expected_gets_the_payload_not_the_envelope => {
        assert_asan_clean_and_prints_at_both_levels(
            "v0_3_m9_union_tail_narrow_union_slot.ynz",
            "tiny\ntrue\ntiny\ntiny\ntiny\ntiny\ntrue\nend\n",
        );
    }
    high_an_early_return_inside_a_nested_block_narrows_the_union_after_that_block_ends => {
        assert_refused_with(
            "v0_3_m9_union_tail_narrow_scope_refused.ynz",
            &["values do not have fields"],
        );
    }
    high_the_early_return_form_allocates_and_frees_differently_from_the_arm_form => {
        at_both_optimization_levels(|no_optimize| {
            let tail_form = build("v0_3_m9_union_tail_narrow_payload_copy.ynz", no_optimize);
            let arm_form = build("v0_3_m9_union_tail_narrow_payload_copy_arm_form.ynz", no_optimize);
            let (tail_run, tail_counters) = run_counted(&tail_form);
            let (arm_run, arm_counters) = run_counted(&arm_form);
            assert_eq!(tail_run.stdout, arm_run.stdout);
            assert_strings_balanced("early-return form", &tail_counters, no_optimize);
            assert_eq!(
                format!("{tail_counters:?}"),
                format!("{arm_counters:?}"),
                "no_optimize={no_optimize}: the early-return form must allocate and free exactly what the `is Foo =>` arm does"
            );
        });
    }
    high_the_right_side_of_an_and_or_or_reads_the_envelope_tag_instead_of_the_variant_field => {
        at_both_optimization_levels(|no_optimize| {
            assert_fixture_prints(
                "v0_3_m9_union_condition_and_rhs.ynz",
                no_optimize,
                "true\nfalse\ntrue\ntrue\n5.0\nboth\nend\n",
                CONDITION_READS_THE_PAYLOAD,
            );
        });
    }
    high_a_narrowed_right_side_passed_to_calls_or_resumed_after_a_wait_reads_the_envelope => {
        assert_prints_and_asan_clean_at_both_levels(
            "v0_3_m9_union_condition_and_rhs_flows.ynz",
            "true\nfalse\ntrue\nfalse\nend\n",
            CONDITION_READS_THE_PAYLOAD,
        );
    }
    high_a_union_field_read_names_the_check_that_would_allow_it => {
        assert_refused_with(
            "v0_3_m9_union_if_narrow_or_refused.ynz",
            &["until you know which type they hold", "if (value is Circle)"],
        );
    }
    high_a_read_after_an_assignment_inside_its_is_arm_reads_the_old_payload_slot => {
        assert_refused_with(
            "v0_3_m9_union_assign_in_arm_refused.ynz",
            &["was changed above", "no longer be a `Circle`"],
        );
    }
    high_a_read_after_an_assignment_inside_its_is_condition_body_reads_the_old_payload_slot => {
        assert_refused_with(
            "v0_3_m9_union_assign_in_if_body_refused.ynz",
            &["was changed above", "no longer be a `Circle`"],
        );
    }
    high_a_read_after_an_assignment_in_the_early_return_tail_reads_the_old_payload_slot => {
        assert_refused_with(
            "v0_3_m9_union_assign_after_early_return_refused.ynz",
            &["was changed above", "no longer be a `Circle`"],
        );
    }
    high_an_assignment_outside_every_check_or_to_a_shadowing_binding_must_still_compile => {
        at_both_optimization_levels(|no_optimize| {
            assert_fixture_prints(
                "v0_3_m9_union_assign_outside_the_check.ynz",
                no_optimize,
                "5.0\nreassigned\nshadow\n3.0\nend\n",
                CONDITION_READS_THE_PAYLOAD,
            );
        });
    }
    high_an_assignment_inside_a_loop_in_the_narrowed_region_reads_the_old_payload_slot_next_pass => {
        assert_refused_with(
            "v0_3_m9_union_assign_in_loop_refused.ynz",
            &["cannot be changed inside a loop here", "checked that it is a `Circle`"],
        );
    }
    high_an_assignment_that_is_the_last_use_in_a_narrowed_region_must_still_replace_and_release_the_union => {
        at_both_optimization_levels(|no_optimize| {
            let program = build("v0_3_m9_union_assign_as_last_use.ynz", no_optimize);
            let (run, counters) = run_counted(&program);
            assert_eq!(run.stdout, "1.0\ncircle2\nsquare5\nend\n", "no_optimize={no_optimize}");
            assert_strings_balanced("assign as last use", &counters, no_optimize);
        });
        assert_asan_clean_and_prints_at_both_levels(
            "v0_3_m9_union_assign_as_last_use.ynz",
            "1.0\ncircle2\nsquare5\nend\n",
        );
    }
}
