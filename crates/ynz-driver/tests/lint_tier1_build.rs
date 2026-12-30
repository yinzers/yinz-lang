use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use tempfile::TempDir;

fn build_json(path: &Path) -> (i32, Vec<serde_json::Value>) {
    let output: Output = Command::new(env!("CARGO_BIN_EXE_ynz"))
        .args(["build", "--json"])
        .arg(path)
        .env("CLICOLOR", "0")
        .output()
        .expect("failed to spawn ynz binary");
    let events = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect();
    (output.status.code().unwrap_or(-1), events)
}

fn diagnostic_for_rule<'a>(events: &'a [serde_json::Value], rule: &str) -> &'a serde_json::Value {
    events
        .iter()
        .find(|event| event["type"] == "diagnostic" && event["kind"] == rule)
        .unwrap_or_else(|| panic!("no `{rule}` diagnostic in {events:#?}"))
}

fn build_plain(path: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ynz"))
        .arg("build")
        .arg(path)
        .env("CLICOLOR", "0")
        .output()
        .expect("failed to spawn ynz binary")
}

fn first_quoted_text(text: &str) -> &str {
    text.split('`').nth(1).expect("a fix between backticks")
}

#[test]
fn medium_a_lint_error_fails_the_build_and_its_suggested_name_builds() {
    let directory = TempDir::new().unwrap();
    let source_path = directory.path().join("naming.ynz");
    let program = "shape player { name: String }\n\nfunction entrypoint() -> Nothing {\n  let hero: player = { name: `Ana` }\n  print(hero.name)\n}\n";
    fs::write(&source_path, program).unwrap();

    let plain = build_plain(&source_path);
    assert_ne!(
        plain.status.code(),
        Some(0),
        "a lint error must fail `ynz build`"
    );
    let stderr = String::from_utf8_lossy(&plain.stderr);
    assert!(stderr.contains("type-naming"), "got:\n{stderr}");
    assert!(
        !directory.path().join("naming").exists(),
        "no binary may be left behind"
    );

    let (exit_code, events) = build_json(&source_path);
    assert_eq!(
        exit_code, 1,
        "a lint error must fail the build: {events:#?}"
    );
    let diagnostic = diagnostic_for_rule(&events, "type-naming");
    assert_eq!(diagnostic["severity"], "error");
    let summary = events.last().expect("a summary line");
    assert_eq!(summary["errors"], 1, "got: {events:#?}");

    let suggested = first_quoted_text(diagnostic["data"]["what_instead"].as_str().unwrap());
    fs::write(&source_path, program.replace("player", suggested)).unwrap();
    let (fixed_exit_code, fixed_events) = build_json(&source_path);
    assert_eq!(
        fixed_exit_code, 0,
        "suggested name must build: {fixed_events:#?}"
    );
}

#[test]
fn medium_duplicate_import_suggested_import_builds() {
    let directory = TempDir::new().unwrap();
    let write = |name: &str, text: &str| fs::write(directory.path().join(name), text).unwrap();
    write(
        "yinz.toml",
        "name = \"duplicate-import-test\"\nversion = \"0.0.0\"\nentry = \"main.ynz\"\n",
    );
    write("models.ynz", "export shape Player {\n  name: String\n}\n");
    write("legacy.ynz", "export shape Player {\n  name: String\n}\n");
    let main_path = directory.path().join("main.ynz");
    let second_import = "import { Player } from `legacy`";
    let program = format!(
        "import {{ Player }} from `models`\n{second_import}\n\nfunction entrypoint() -> Nothing {{\n  let hero: Player = {{ name: `Ana` }}\n  print(hero.name)\n}}\n"
    );
    fs::write(&main_path, &program).unwrap();

    let (exit_code, events) = build_json(&main_path);
    assert_eq!(
        exit_code, 1,
        "a duplicate import must fail the build: {events:#?}"
    );
    let diagnostic = diagnostic_for_rule(&events, "duplicate-import-name");
    assert_eq!(diagnostic["severity"], "error");

    let what_instead = diagnostic["data"]["what_instead"].as_str().unwrap();
    let replacement = what_instead
        .strip_prefix("Give the second import another name: `")
        .and_then(|rest| rest.split_once("`, then"))
        .map(|(import, _)| import)
        .expect("the fix is the whole replacement import");
    fs::write(&main_path, program.replace(second_import, replacement)).unwrap();
    let (fixed_exit_code, fixed_events) = build_json(&main_path);
    assert_eq!(
        fixed_exit_code, 0,
        "suggested import must build: {fixed_events:#?}"
    );
}
