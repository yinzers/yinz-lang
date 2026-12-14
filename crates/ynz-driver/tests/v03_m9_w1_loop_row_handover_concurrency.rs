//! W1 (plan #18): the two #572 concurrency cases stop copying. A `for (row in list)` loop in a
//! function that suspends (its body waits or not), and a row passed to `send`, hand the row over
//! when the list is not read again: no `.copy()`, no row copy. The row is held across the wait and
//! its cell blanked where it is taken, from the frame (`HandoverCell::FrameArrayItem`).
//!
//! Each fixture runs at both optimization levels, balanced and ASan-clean, prints what
//! `--no-auto-parallel` prints, and its emitted IR blanks the cell with no row clone.

mod support;

use std::process::Command;
use support::{
    assert_fixture_balanced_and_asan_clean as assert_balanced, at_both_optimization_levels, build,
    fixture_path, run_plain,
};

/// One named test per case; each case is a test the runner names.
macro_rules! concurrency_handover_case {
    ($($case_name:ident, $fixture:literal, $stdout:literal, $row_clone:literal;)+) => { $(
        // bug: a loop row handed over in a suspending function or to `send` is owned twice (double free), freed with its list, leaked, or copied where Rust moves it | tier: High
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
    // case: a loop in a suspending function whose body does not wait
    suspending_function_loop, "v0_3_m9_w1_handover_suspending_loop.ynz", "2\n6\n", "@ynz_array_clone";
    // case: a loop whose body waits, so the row is held across the wait
    suspending_loop_body, "v0_3_m9_w1_handover_suspending_body.ynz", "2\n6\n", "@ynz_array_clone";
    // case: a row passed to `send`
    row_passed_to_send, "v0_3_m9_w1_handover_send.ynz", "2\n6\n", "@ynz_array_clone";
    // case: map rows of a loop whose body waits
    suspending_loop_map_rows, "v0_3_m9_w1_handover_suspending_map_rows.ynz", "2\n4\n", "@ynz_map_clone";
    // case: string rows of a loop whose body waits
    suspending_loop_string_rows, "v0_3_m9_w1_handover_suspending_string_rows.ynz", "A\nC\n2\n", "@ynz_string_clone";
}

/// Build `fixture` with `--no-auto-parallel` and run it: the output the program must match.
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
