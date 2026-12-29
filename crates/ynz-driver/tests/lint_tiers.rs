use std::{
    path::PathBuf,
    process::{Command, Output},
};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/v04_lint_tiers.ynz")
}

fn run_ynz(extra_arguments: &[&str]) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ynz"));
    command.arg("build");
    command.args(extra_arguments);
    command.arg(fixture());
    command.env("CLICOLOR", "0");
    command.output().expect("failed to spawn ynz binary")
}

// bug: `ynz build` drops the warning or the suggestion tier from its output, or fails the build on either, so a user sees fewer than three tiers | tier: Medium
#[test]
fn build_prints_warnings_and_suggestions_and_still_succeeds() {
    let output = run_ynz(&[]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let printed = format!("{stdout}{stderr}");
    assert_eq!(
        output.status.code(),
        Some(0),
        "build must succeed:\n{printed}"
    );
    assert!(
        printed.contains("Warning:"),
        "no warning tier in:\n{printed}"
    );
    assert!(
        printed.contains("SUGGESTION:") && printed.contains("long-parameter-list"),
        "no suggestion tier in:\n{printed}"
    );
}

// bug: `ynz build --json` miscounts the suggestion tier or reports it under another severity, so tooling cannot tell the three tiers apart | tier: Medium
#[test]
fn json_summary_counts_each_tier_separately() {
    let output = run_ynz(&["--json"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let events: Vec<serde_json::Value> = stdout
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect();
    let summary = events.last().expect("a summary line");
    assert_eq!(summary["errors"], 0, "got: {stdout}");
    assert_eq!(summary["warnings"], 1, "got: {stdout}");
    assert_eq!(summary["suggestions"], 1, "got: {stdout}");
    let suggestion_lines = events
        .iter()
        .filter(|event| event["type"] == "diagnostic" && event["severity"] == "suggestion")
        .count();
    assert_eq!(suggestion_lines, 1, "got: {stdout}");
}
