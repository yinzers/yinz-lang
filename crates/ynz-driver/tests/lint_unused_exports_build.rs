use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use tempfile::TempDir;

const ENTRYPOINT: &str = "function entrypoint() -> Nothing {\n  print(`ok`)\n}\n";
const LIBRARY: &str = "export function used() -> Int {\n  return 1\n}\n\nexport function stray() -> Int {\n  return 2\n}\n";
const ENTRYPOINT_USING_LIBRARY: &str = "import { used } from `library`\n\nfunction entrypoint() -> Nothing {\n  print(`${used()}`)\n}\n";

fn project(entrypoint: &str, library: &str) -> TempDir {
    let directory = tempfile::tempdir().expect("create project directory");
    fs::write(
        directory.path().join("yinz.toml"),
        "entry = \"entrypoint.ynz\"\nname = \"unused_exports_build\"\nversion = \"0.1.0\"\n",
    )
    .expect("write yinz.toml");
    fs::write(directory.path().join("entrypoint.ynz"), entrypoint).expect("write entrypoint");
    fs::write(directory.path().join("library.ynz"), library).expect("write library");
    directory
}

fn ynz_build(extra_arguments: &[&str], target: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_ynz"))
        .arg("build")
        .args(extra_arguments)
        .arg(target)
        .env("CLICOLOR", "0")
        .output()
        .expect("failed to spawn ynz binary")
}

fn printed(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn medium_build_prints_the_unused_export_warning_and_the_fix_builds_without_it() {
    let before = project(ENTRYPOINT_USING_LIBRARY, LIBRARY);
    let output = ynz_build(&[], before.path());
    let text = printed(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(
        text.contains("unused-exports") || text.contains("`stray` is exported"),
        "{text}"
    );
    assert!(text.contains("library.ynz"), "{text}");

    let fixed_library = LIBRARY.replacen("export function stray", "function stray", 1);
    let after = project(ENTRYPOINT_USING_LIBRARY, &fixed_library);
    let output = ynz_build(&[], after.path());
    let text = printed(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("is exported, but no other file"), "{text}");
}

#[test]
fn medium_json_build_reports_the_unused_export_and_a_single_file_build_does_not() {
    let directory = project(ENTRYPOINT_USING_LIBRARY, LIBRARY);
    let output = ynz_build(&["--json"], directory.path());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("unused-exports"),
        "project --json must carry the rule: {stdout}"
    );

    let single_file = directory.path().join("single.ynz");
    fs::write(
        &single_file,
        format!("export function alone() -> Int {{\n  return 1\n}}\n\n{ENTRYPOINT}"),
    )
    .expect("write single file");
    let standalone = tempfile::tempdir().expect("create directory without yinz.toml");
    let standalone_file = standalone.path().join("single.ynz");
    fs::copy(&single_file, &standalone_file).expect("copy single file");
    let output = ynz_build(&[], &standalone_file);
    let text = printed(&output);
    assert!(!text.contains("is exported, but no other file"), "{text}");
}
