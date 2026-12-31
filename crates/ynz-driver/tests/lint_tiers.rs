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

#[test]
fn medium_build_prints_the_warning_and_suggestion_tiers_and_still_succeeds() {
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

#[test]
fn medium_json_summary_counts_each_tier_separately() {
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

#[test]
fn medium_release_build_prints_warnings_but_no_suggestions_and_json_still_counts_them() {
    let output = run_ynz(&["--release"]);
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        output.status.code(),
        Some(0),
        "build must succeed:\n{printed}"
    );
    assert!(printed.contains("Warning:"), "no warning in:\n{printed}");
    assert!(
        !printed.contains("SUGGESTION:"),
        "a release build must not print suggestions:\n{printed}"
    );

    let json_output = run_ynz(&["--release", "--json"]);
    let json_text = String::from_utf8_lossy(&json_output.stdout);
    let summary: serde_json::Value = serde_json::from_str(
        json_text
            .lines()
            .rfind(|line| !line.is_empty())
            .expect("a summary line"),
    )
    .expect("the summary line is JSON");
    assert_eq!(summary["suggestions"], 1, "got: {json_text}");
}
