//! Starvation proof for the codegen back-edge poll-yield. With exactly one I/O worker
//! (`YNZ_WORKER_THREADS=1`) a sibling task can run before a hot loop finishes only if the loop
//! yields the worker (state-machine function) or never occupies it (plain function, routed to
//! the blocking pool by CPU admission).

mod support;

use support::{build, run_plain_with_env};

/// One named test per hot-loop shape of the `back-edge preemption` scheduler unit; each case is
/// a test the runner names.
macro_rules! backedge_preemption_high_case {
    ($($case_name:ident, $fixture:literal, $hog_done_line:literal;)+) => { $(
        // bug: a wait-free hot loop keeps the only I/O worker until it finishes, so a sibling task starves | tier: High
        #[test]
        fn $case_name() {
            let run = run_plain_with_env(
                $fixture,
                false,
                &[
                    ("YNZ_WORKER_THREADS", "1"),
                    // Liveness budget, not a performance bound: shutdown abandons a blocking-pool hog
                    // still running after the 5s default grace, which a loaded machine can exceed for a
                    // 100M-iteration loop.
                    ("YNZ_SHUTDOWN_TIMEOUT_MS", "120000"),
                ],
            );
            assert_eq!(run.exit_code, 0, "{} must exit 0; stderr:\n{}", $fixture, run.stderr);
            let victim_position = run
                .stdout
                .find("victim ran")
                .unwrap_or_else(|| panic!("stdout must contain `victim ran`; got:\n{}", run.stdout));
            let hog_position = run
                .stdout
                .find($hog_done_line)
                .unwrap_or_else(|| panic!("stdout must contain `{}`; got:\n{}", $hog_done_line, run.stdout));
            assert!(
                victim_position < hog_position,
                "`victim ran` must appear before `{}`; output:\n{}",
                $hog_done_line,
                run.stdout
            );
        }
    )+ };
}

backedge_preemption_high_case! {
    // case: a wait-free hot loop inside a state-machine function never yields the worker (back-edge poll-yield is a no-op)
    sm_hot_loop_yields_worker_to_sibling_task, "v0_3_m7_p6_backedge_starvation_sm.ynz", "hog done";
    sm_nested_short_loops_yield_worker_to_sibling_task, "v0_3_m7_p6_backedge_starvation_nested_sm.ynz", "hog done";
    sm_loop_calling_plain_loop_yields_worker_to_sibling_task, "v0_3_m7_p6_backedge_starvation_sm_calls_plain_loop.ynz", "hog done";
    // case: a plain function's hot loop occupies the I/O worker instead of the blocking pool
    high_budget_flush_before_call_reaches_a_loop_free_callee, "v0_3_m7_p6_backedge_starvation_sm_calls_runtime_helper.ynz", "hog done";
    high_budget_survives_loop_exits, "v0_3_m7_p6_backedge_starvation_sm_calls_early_exit_loop.ynz", "hog done";
    non_sm_hot_loop_relies_on_blocking_pool_routing_not_preemption, "v0_3_m7_p6_backedge_residual_nonsm.ynz", "plain hog done";
}

macro_rules! backedge_output_parity_case {
    ($($case_name:ident, $fixture:literal, $no_optimize:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            let run = run_plain_with_env(
                $fixture,
                $no_optimize,
                &[
                    ("YNZ_WORKER_THREADS", "1"),
                    ("YNZ_SHUTDOWN_TIMEOUT_MS", "120000"),
                ],
            );
            assert_eq!(run.exit_code, 0, "{} must exit 0; stderr:\n{}", $fixture, run.stderr);
            assert_eq!(run.stdout, $expected_stdout, "{} (no_optimize={})", $fixture, $no_optimize);
        }
    )+ };
}

backedge_output_parity_case! {
    high_budget_tick_keeps_single_long_loop_output_at_o2, "v0_3_m7_p6_backedge_starvation_sm.ynz", false, "victim ran\nhog done\nmain done\n";
    high_budget_tick_keeps_single_long_loop_output_at_o0, "v0_3_m7_p6_backedge_starvation_sm.ynz", true, "victim ran\nhog done\nmain done\n";
    high_budget_tick_keeps_nested_short_loops_output_at_o2, "v0_3_m7_p6_backedge_starvation_nested_sm.ynz", false, "victim ran\n534600000\nhog done\nmain done\n";
    high_budget_tick_keeps_nested_short_loops_output_at_o0, "v0_3_m7_p6_backedge_starvation_nested_sm.ynz", true, "victim ran\n534600000\nhog done\nmain done\n";
    high_budget_tick_keeps_sm_loop_calling_plain_loop_output_at_o2, "v0_3_m7_p6_backedge_starvation_sm_calls_plain_loop.ynz", false, "victim ran\n534600000\nhog done\nmain done\n";
    high_budget_tick_keeps_sm_loop_calling_plain_loop_output_at_o0, "v0_3_m7_p6_backedge_starvation_sm_calls_plain_loop.ynz", true, "victim ran\n534600000\nhog done\nmain done\n";
}

fn function_body<'ir>(ir: &'ir str, function_name: &str) -> &'ir str {
    let header = format!("@{function_name}(");
    let start = ir
        .lines()
        .position(|line| line.starts_with("define ") && line.contains(&header))
        .unwrap_or_else(|| panic!("IR must define `{function_name}`; got:\n{ir}"));
    let body_start: usize = ir.lines().take(start).map(|line| line.len() + 1).sum();
    let body_length = ir[body_start..]
        .find("\n}\n")
        .unwrap_or_else(|| panic!("`{function_name}` must end with a closing brace"));
    &ir[body_start..body_start + body_length]
}

// bug: the preempt budget is stored to memory on every loop turn, or a panic exit leaves the spent budget unpublished | tier: High
#[test]
fn high_budget_store_leaves_the_plain_loop_at_o2() {
    let built = build("v0_3_m7_budget_register_copy_plain_loop.ynz", false);
    let ir = std::fs::read_to_string(&built.ir).expect("read emitted IR");
    let member = function_body(&ir, "member");
    let lines: Vec<&str> = member.lines().map(str::trim).collect();
    let budget_stores: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.starts_with("store i64") && line.contains("@ynz_preempt_budget"))
        .map(|(position, _)| position)
        .collect();
    assert!(
        !budget_stores.is_empty(),
        "the loop's ticks must reach the shared count at its exits; IR:\n{member}"
    );
    for position in &budget_stores {
        let next = lines[position + 1];
        assert!(
            next.starts_with("ret ") || next.contains("@ynz_panic_"),
            "a store of the budget may only sit right before a return or a panic call, never in the loop; found `{}` after it in:\n{member}",
            next
        );
    }
    for (position, line) in lines.iter().enumerate() {
        if line.contains("call void @ynz_panic_") {
            assert!(
                lines[position - 1].contains("@ynz_preempt_budget"),
                "a panic exit must publish the spent budget before the panic call; `{line}` in:\n{member}"
            );
        }
    }
}
