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

macro_rules! task_result_cases {
    ($($case_name:ident, $fixture:literal, $expected:literal, $expected_spawns:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_whole_and_sequential_identical($fixture, $expected, $expected_spawns);
        }
    )+ };
}

task_result_cases! {
    high_cpu_member_returning_an_int_errors_loses_or_leaks_its_result, "v0_3_m9_618_task_result_cpu_int_errors.ynz", "6\n20\n", 2;
    high_cpu_member_returning_a_number_loses_or_leaks_its_result, "v0_3_m9_618_task_result_cpu_number.ynz", "6.0\n15.0\n", 2;
    high_cpu_member_returning_a_number_of_40_digits_truncates_or_leaks_its_result, "v0_3_m9_618_task_result_cpu_number40.ynz", "6\n15\n", 2;
    high_suspending_function_returning_a_number_of_40_digits_truncates_or_leaks_its_result, "v0_3_m9_618_task_result_suspending_number40.ynz", "0.3333333333333333333333333333333333333333\n", 0;
    high_suspending_function_returning_a_channel_loses_or_leaks_it, "v0_3_m9_618_task_result_suspending_channel.ynz", "7\n", 0;
}
