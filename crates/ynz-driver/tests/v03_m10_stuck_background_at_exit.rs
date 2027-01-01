mod support;

fn assert_stopped_with_stuck_task_error(run: &support::RunOutput, no_optimize: bool) {
    assert_eq!(
        run.exit_code, 1,
        "no_optimize={no_optimize}: the stuck tasks must stop the program with exit code 1; stderr:\n{}",
        run.stderr
    );
    assert!(
        run.stderr
            .contains("RUNTIME ERROR: The program stopped because"),
        "no_optimize={no_optimize}: the stop must say what happened; stderr:\n{}",
        run.stderr
    );
}

#[test]
fn medium_exit_stops_with_a_teaching_error_naming_each_stuck_task() {
    support::at_both_optimization_levels(|no_optimize| {
        let run = support::run_plain("exit_stuck_receiver_and_sender.ynz", no_optimize);
        assert_stopped_with_stuck_task_error(&run, no_optimize);
        assert!(
            run.stderr
                .contains("The program stopped because 2 background tasks can never continue"),
            "no_optimize={no_optimize}: stderr:\n{}",
            run.stderr
        );
        assert!(
            run.stderr
                .contains("`collect` is waiting to receive a value"),
            "no_optimize={no_optimize}: the receiving task must be named; stderr:\n{}",
            run.stderr
        );
        assert!(
            run.stderr
                .contains("`deliver` is waiting to send a value to a full channel"),
            "no_optimize={no_optimize}: the sending task must be named; stderr:\n{}",
            run.stderr
        );
        assert!(
            run.stderr.contains("call `.close()` on its channel") && run.stderr.contains("Why:"),
            "no_optimize={no_optimize}: the error must say what to do instead and why; stderr:\n{}",
            run.stderr
        );
        assert_eq!(
            run.stdout, "entrypoint: returning\n",
            "no_optimize={no_optimize}: what the program printed before the stop must still be written"
        );
    });
}

#[test]
fn high_exit_does_not_stop_while_a_sleeping_task_will_still_feed_a_waiting_task() {
    support::at_both_optimization_levels(|no_optimize| {
        support::assert_fixture_prints(
            "exit_waits_for_feeder_that_sleeps.ynz",
            no_optimize,
            "entrypoint: returning\nfeed: sent\ncollect: got 7\n",
            "a task waiting on a channel that a sleeping task will feed is not stuck",
        );
    });
}

#[test]
fn high_exit_does_not_stop_while_a_looping_task_is_still_working() {
    support::at_both_optimization_levels(|no_optimize| {
        support::assert_fixture_prints(
            "exit_waits_for_server_loop_beside_waiting_task.ynz",
            no_optimize,
            "entrypoint: returning\nserve: round 0\nserve: round 1\nserve: round 2\nserve: round 3\nserve: round 4\ncollect: got 5\n",
            "a task waiting on a channel is not stuck while a looping task that will feed it runs",
        );
    });
}

#[test]
fn high_exit_does_not_stop_while_a_cpu_task_is_still_running() {
    support::at_both_optimization_levels(|no_optimize| {
        let run = support::run_plain("exit_stuck_task_after_cpu_task_ends.ynz", no_optimize);
        assert_stopped_with_stuck_task_error(&run, no_optimize);
        assert_eq!(
            run.stdout, "entrypoint: returning\nburn: done\n",
            "no_optimize={no_optimize}: the CPU task must finish before the stuck task is reported; stderr:\n{}",
            run.stderr
        );
        assert!(
            run.stderr
                .contains("The program stopped because 1 background task can never continue")
                && run
                    .stderr
                    .contains("`collect` is waiting to receive a value"),
            "no_optimize={no_optimize}: stderr:\n{}",
            run.stderr
        );
    });
}
