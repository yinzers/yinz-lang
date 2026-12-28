//! `--kernel` as a build mode: it switches auto-parallelization off and the scheduler's
//! keywords off, and changes nothing else. Both build switches are compiler inputs, so the
//! flags reach the compiler through the CLI, never through the environment.

mod support;

use std::process::Command;

use support::{build, build_with_arguments, ir_call_count, run_built};

const GROUP_FIXTURE: &str = "v0_3_m3d_accumulator_crossing.ynz";
const CPU_SPAWN_SYMBOL: &str = "ynz_rt_spawn_blocking_joinable";

// bug: `--kernel` leaves auto-parallelization on (the CPU group still spawns onto a scheduler that kernel mode does not have), or changes what the program prints | tier: High
#[test]
fn high_kernel_build_runs_a_default_group_sequentially_with_the_same_output() {
    let default_build = build(GROUP_FIXTURE, true);
    let default_ir = std::fs::read_to_string(&default_build.ir).expect("read default IR");
    assert!(
        ir_call_count(&default_ir, CPU_SPAWN_SYMBOL) >= 2,
        "the default build must form the CPU group this test is about, or it proves nothing"
    );

    let kernel_build = build_with_arguments(GROUP_FIXTURE, true, &["--kernel"]);
    let kernel_ir = std::fs::read_to_string(&kernel_build.ir).expect("read kernel IR");
    assert_eq!(
        ir_call_count(&kernel_ir, CPU_SPAWN_SYMBOL),
        0,
        "--kernel must not spawn the group's members; IR:\n{kernel_ir}"
    );

    let default_run = run_built(&default_build);
    let kernel_run = run_built(&kernel_build);
    assert_eq!(kernel_run.exit_code, 0, "stderr: {}", kernel_run.stderr);
    assert_eq!(kernel_run.stdout, default_run.stdout);
}

// bug: the kernel-mode error cites a design document that is not in the repository, so a user told to read it finds nothing | tier: Low
#[test]
fn a_kernel_mode_error_cites_no_document() {
    let directory = tempfile::tempdir().expect("create temp directory");
    let source = directory.path().join("program.ynz");
    std::fs::write(
        &source,
        "function entrypoint() -> Nothing {\n  wait sleep(1)\n}\n",
    )
    .expect("write program");

    let output = Command::new(env!("CARGO_BIN_EXE_ynz"))
        .args(["build", "--kernel"])
        .arg(&source)
        .env("CLICOLOR", "0")
        .output()
        .expect("spawn `ynz build --kernel`");
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(output.status.code(), Some(1), "stderr:\n{stderr}");
    assert!(
        stderr.contains("not available in --kernel mode"),
        "--kernel must reach the checker; stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("no-runtime-mode") && !stderr.contains(".md"),
        "the error must be self-contained; stderr:\n{stderr}"
    );
}
