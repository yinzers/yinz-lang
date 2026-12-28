mod support;

use std::process::Command;

use support::{
    assert_host_declines_and_prints_like_no_auto_parallel,
    assert_host_spawns_and_prints_like_no_auto_parallel, at_both_optimization_levels,
    build_source_forming_fused_group, build_source_no_auto_parallel, fixture_source, run_built,
};

fn assert_fixture_host_declines(fixture: &str, expected: &str) {
    assert_host_declines_and_prints_like_no_auto_parallel(
        fixture,
        &fixture_source(fixture),
        expected,
    );
}

fn assert_fixture_host_spawns(fixture: &str, expected: &str) {
    assert_host_spawns_and_prints_like_no_auto_parallel(
        fixture,
        &fixture_source(fixture),
        expected,
    );
}

macro_rules! host_declines_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_fixture_host_declines($fixture, $expected_stdout);
        }
    )+ };
}

macro_rules! host_spawns_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_fixture_host_spawns($fixture, $expected_stdout);
        }
    )+ };
}

host_declines_case! {
    high_tier_a_host_bound_into_a_value_union_let_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_union_slot_value_union.ynz", "ok\n";
    high_tier_a_host_bound_into_a_mixed_union_let_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_union_slot_mixed.ynz", "int\n";
    high_tier_a_host_returned_into_a_mixed_union_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_union_return_mixed.ynz", "int\n";
    high_tier_a_host_member_bound_into_a_union_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_union_member_inside_host.ynz", "int\n55\n";
    high_tier_a_range_held_across_a_host_call_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_range_across_host_call.ynz", "1597\n0\n1\n2\n";
    high_tier_a_host_call_inside_print_in_a_pausing_caller_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_print_host_call_in_pausing_caller.ynz", "1597\n";
    high_tier_a_host_call_inside_an_operator_in_a_pausing_caller_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_host_call_in_binop_in_pausing_caller.ynz", "1598\n";
    high_tier_a_host_call_inside_an_operator_in_a_new_pauser_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_print_host_call_in_new_pauser.ynz", "1598\n";
    high_tier_a_host_returning_a_shape_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_host_returns_shape.ynz", "1597\n";
    high_tier_a_caller_returning_a_shape_declines_its_host_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_new_pauser_returns_shape.ynz", "1599\n";
    high_tier_a_range_held_across_a_hosts_join_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_stored_range_across_join.ynz", "0\n1\n2\n1597\n";
    high_tier_a_redeclared_name_in_a_host_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_shadow_in_host.ynz", "1599\n";
    high_tier_a_nested_let_shadowing_a_host_parameter_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_parameter_shadow_in_host.ynz", "1602\n";
    high_tier_a_map_entry_read_after_a_host_call_declines_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_map_entry_field_after_host_call.ynz", "a\n1597\nb\n1597\n";
}

host_spawns_case! {
    high_tier_a_host_in_an_already_pausing_caller_still_spawns_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_control_host_spawns_in_pausing_caller.ynz", "1597\n";
    high_tier_a_host_in_a_new_pauser_still_spawns_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_control_host_spawns_in_new_pauser.ynz", "1597\n";
    high_tier_an_outer_function_that_calls_a_host_pauses_and_prints_like_no_auto_parallel, "v0_3_c1_host_decision_host_calls_host.ynz", "2584\n";
}

#[test]
fn high_tier_a_map_entry_read_after_a_pausing_call_is_refused_in_both_modes() {
    let fixture = "v0_3_c1_host_decision_map_entry_field_after_pausing_call_refused.ynz";
    let directory = tempfile::tempdir().expect("create temp directory");
    let source = directory.path().join("program.ynz");
    std::fs::write(&source, fixture_source(fixture)).expect("write program");
    for flags in [&[][..], &["--no-auto-parallel"][..]] {
        let output = Command::new(env!("CARGO_BIN_EXE_ynz"))
            .arg("build")
            .arg(&source)
            .args(flags)
            .env("CLICOLOR", "0")
            .output()
            .expect("spawn `ynz build`");
        let diagnostics = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !output.status.success(),
            "{fixture} {flags:?} compiled:\n{diagnostics}"
        );
        assert!(
            !diagnostics.contains("compiler bug"),
            "{fixture} {flags:?}: a refusal must teach, not report a compiler bug:\n{diagnostics}"
        );
        assert!(
            diagnostics
                .contains("a map entry field (`entry.key` or `entry.value`) cannot be read after"),
            "{fixture} {flags:?}: wrong refusal:\n{diagnostics}"
        );
    }
}

#[test]
fn high_tier_a_fused_group_beside_crossing_locals_stays_fused_and_prints_like_no_auto_parallel() {
    let fixture = "v0_3_c1_host_decision_fused_group_beside_crossing_local.ynz";
    let program = fixture_source(fixture);
    at_both_optimization_levels(|no_optimize| {
        let fused_build = build_source_forming_fused_group(&program, fixture, no_optimize);
        let sequential_build = build_source_no_auto_parallel(&program, fixture, no_optimize);
        let fused_run = run_built(&fused_build);
        let sequential_run = run_built(&sequential_build);
        assert_eq!(fused_run.exit_code, 0, "{fixture}: {}", fused_run.stderr);
        assert_eq!(
            fused_run.stdout, sequential_run.stdout,
            "{fixture} (no_optimize={no_optimize}): the fused build prints what --no-auto-parallel does not"
        );
        assert_eq!(fused_run.stdout, "fused\n42\n199990013\n", "{fixture}");
    });
}
