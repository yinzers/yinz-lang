mod support;

use std::process::Command;
use support::{
    assert_fixture_balanced_and_asan_clean as assert_balanced, at_both_optimization_levels, build,
    fixture_path, run_plain,
};

macro_rules! concurrency_handover_case {
    ($($case_name:ident, $fixture:literal, $stdout:literal, $row_clone:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_balanced($fixture, $stdout);
            at_both_optimization_levels(|no_optimize| {
                let built = build($fixture, no_optimize);
                let ir = std::fs::read_to_string(&built.ir).expect("read emitted IR");
                let blanks_cell = ir
                    .lines()
                    .any(|line| line.contains("call") && line.contains("@ynz_array_blank_cell"));
                assert!(
                    blanks_cell,
                    "{} (no_optimize={no_optimize}): the row's cell must be blanked where it is taken",
                    $fixture
                );
                let cloning_call = ir
                    .lines()
                    .find(|line| line.contains("call") && line.contains($row_clone));
                assert_eq!(
                    cloning_call, None,
                    "{} (no_optimize={no_optimize}): a row was cloned where Rust moves it",
                    $fixture
                );
            });
            assert_eq!(
                run_without_auto_parallel($fixture),
                $stdout,
                "{}: output differs from `--no-auto-parallel`",
                $fixture
            );
            assert_eq!(run_plain($fixture, false).stdout, $stdout, "{}", $fixture);
        }
    )+ };
}

concurrency_handover_case! {
    high_row_double_freed_in_suspending_function_loop, "v0_3_m9_w1_handover_suspending_loop.ynz", "2\n6\n", "@ynz_array_clone";
    high_row_double_freed_when_loop_body_waits, "v0_3_m9_w1_handover_suspending_body.ynz", "2\n6\n", "@ynz_array_clone";
    high_row_double_freed_when_sent, "v0_3_m9_w1_handover_send.ynz", "2\n6\n", "@ynz_array_clone";
    high_map_row_double_freed_when_loop_body_waits, "v0_3_m9_w1_handover_suspending_map_rows.ynz", "2\n4\n", "@ynz_map_clone";
    high_string_row_double_freed_when_loop_body_waits, "v0_3_m9_w1_handover_suspending_string_rows.ynz", "A\nC\n2\n", "@ynz_string_clone";
}

fn run_without_auto_parallel(fixture: &str) -> String {
    let directory = tempfile::tempdir().expect("create temp directory");
    let source = directory.path().join("program.ynz");
    std::fs::copy(fixture_path(fixture), &source).expect("copy fixture");
    let build_output = Command::new(env!("CARGO_BIN_EXE_ynz"))
        .arg("build")
        .arg("--no-auto-parallel")
        .arg(&source)
        .env("CLICOLOR", "0")
        .output()
        .expect("spawn `ynz build --no-auto-parallel`");
    assert!(
        build_output.status.success(),
        "{fixture}: build failed:\n{}",
        String::from_utf8_lossy(&build_output.stderr)
    );
    let run_output = Command::new(directory.path().join("program"))
        .output()
        .expect("run the `--no-auto-parallel` binary");
    assert!(run_output.status.success(), "{fixture}: run failed");
    String::from_utf8_lossy(&run_output.stdout).into_owned()
}
