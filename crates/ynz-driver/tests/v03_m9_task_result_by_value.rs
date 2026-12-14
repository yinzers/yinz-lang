//! #618: a task hands its result back whole. A CPU-group member returning a 16-byte `Int errors`,
//! a `Number` or a `Number<40>` read after a later `wait` (B4), and a suspending function
//! returning a `Number<40>` or a `Channel<Int>` (N3), each print what `--no-auto-parallel` prints,
//! are clean under AddressSanitizer and free every allocation, at both optimization levels.
//! A `Channel<T>` is not CPU-admissible, so its case is the state-machine wrapper return only.
//!
//! Before: B4 reloaded 8 of the 16 result bytes (a lost ok word crashed, a lost high half printed
//! garbage); N3 hit "SM wrapper-return has no arm".

mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build, build_sequential,
    run_counted,
};

fn spawn_calls(ir_path: &std::path::Path) -> usize {
    std::fs::read_to_string(ir_path)
        .expect("read emitted IR")
        .lines()
        .filter(|line| line.contains("call") && line.contains("@ynz_rt_spawn_blocking_joinable"))
        .count()
}

fn assert_whole_and_sequential_identical(fixture: &str, expected: &str, expected_spawns: usize) {
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        assert_eq!(
            spawn_calls(&built.ir),
            expected_spawns,
            "{fixture} (no_optimize={no_optimize}): the CPU group must fire one spawn per member (0: a state-machine return)"
        );
        assert_built_balanced_and_asan_clean(fixture, &built, expected, no_optimize);
        let sequential = build_sequential(fixture, no_optimize);
        assert_eq!(
            spawn_calls(&sequential.ir),
            0,
            "{fixture}: --no-auto-parallel must spawn nothing"
        );
        let (run, _) = run_counted(&sequential);
        assert_eq!(
            run.stdout, expected,
            "{fixture} (no_optimize={no_optimize}): --no-auto-parallel output"
        );
    });
}

macro_rules! task_result_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        // bug: a task's result loses bytes of its 16-byte value, or a wrapper return has no arm for its type | tier: High
        #[test]
        fn $case_name() $case_body
    )+ };
}

task_result_high_case! {
    // case: the reload kept 8 of the 16 result bytes, so a lost ok word crashed the read
    a_cpu_member_returns_an_int_errors_whole => { assert_whole_and_sequential_identical("v0_3_m9_618_task_result_cpu_int_errors.ynz", "6\n20\n", 2); }
    // case: the reload lost the decimal's high half
    a_cpu_member_returns_a_number_whole => { assert_whole_and_sequential_identical("v0_3_m9_618_task_result_cpu_number.ynz", "6.0\n15.0\n", 2); }
    // case: a number over 34 digits is a heap cell the result word points at
    a_cpu_member_returns_a_number_of_40_digits_whole => { assert_whole_and_sequential_identical("v0_3_m9_618_task_result_cpu_number40.ynz", "6\n15\n", 2); }
    // case: the state-machine wrapper return had no arm for a number over 34 digits
    a_suspending_function_returns_a_number_of_40_digits_whole => { assert_whole_and_sequential_identical("v0_3_m9_618_task_result_suspending_number40.ynz", "0.3333333333333333333333333333333333333333\n", 0); }
    // case: the state-machine wrapper return had no arm for a channel
    a_suspending_function_returns_a_channel_whole => { assert_whole_and_sequential_identical("v0_3_m9_618_task_result_suspending_channel.ynz", "7\n", 0); }
}
