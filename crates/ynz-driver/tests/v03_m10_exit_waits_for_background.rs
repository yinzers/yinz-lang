mod support;

#[test]
fn medium_exit_waits_for_a_suspending_handleless_task_instead_of_losing_its_output() {
    support::at_both_optimization_levels(|no_optimize| {
        support::assert_fixture_prints(
            "exit_waits_for_suspending_background.ynz",
            no_optimize,
            "entrypoint: returning\nworker: after sleep\nworker: done\n",
            "the program must wait for a suspending fire-and-forget task",
        );
    });
}

#[test]
fn medium_exit_waits_for_a_cpu_task_past_the_old_five_second_cut_off() {
    support::at_both_optimization_levels(|no_optimize| {
        support::assert_fixture_prints(
            "exit_waits_for_cpu_background.ynz",
            no_optimize,
            "entrypoint: returning\nburn: done\n",
            "the program must wait for a CPU fire-and-forget task with no deadline",
        );
    });
}

#[test]
fn medium_a_handle_dropped_at_entrypoint_return_stops_its_task_instead_of_being_waited_for() {
    support::at_both_optimization_levels(|no_optimize| {
        support::assert_fixture_prints(
            "exit_stops_handled_background.ynz",
            no_optimize,
            "entrypoint: returning\n",
            "a task whose handle is dropped at entrypoint's return must be stopped, not waited for",
        );
    });
}

#[test]
fn medium_a_runtime_error_stops_the_program_without_waiting_for_tasks() {
    support::at_both_optimization_levels(|no_optimize| {
        let run = support::run_plain("exit_after_runtime_error_does_not_wait.ynz", no_optimize);
        assert_ne!(
            run.exit_code, 0,
            "no_optimize={no_optimize}: the division by zero must stop the program with a failure"
        );
        assert!(
            !run.stdout.contains("worker: done"),
            "no_optimize={no_optimize}: the program waited for the background task after a runtime error; stdout:\n{}",
            run.stdout
        );
    });
}
