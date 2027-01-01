use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use tempfile::TempDir;

const ENTRYPOINT: &str = "function entrypoint() -> Nothing {\n  print(`ok`)\n}\n";
const LIBRARY: &str = "export function used() -> Int {\n  return 1\n}\n\nexport function stray() -> Int {\n  return 2\n}\n";
const LIBRARY_WITHOUT_STRAY: &str = "export function used() -> Int {\n  return 1\n}\n";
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

    let after = project(ENTRYPOINT_USING_LIBRARY, LIBRARY_WITHOUT_STRAY);
    let output = ynz_build(&[], after.path());
    let text = printed(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("is exported, but no other file"), "{text}");
    assert!(!text.contains("Warning"), "{text}");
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

#[test]
fn medium_the_advice_for_an_unused_constant_deletes_it_and_the_build_is_clean() {
    let library_with_constant = format!("export const limit = 3\n\n{LIBRARY_WITHOUT_STRAY}");
    let before = project(ENTRYPOINT_USING_LIBRARY, &library_with_constant);
    let text = printed(&ynz_build(&[], before.path()));
    assert!(text.contains("The constant `limit` is exported"), "{text}");
    assert!(text.contains("Delete `limit`."), "{text}");

    let private_constant = library_with_constant.replacen("export const", "const", 1);
    let broken = project(ENTRYPOINT_USING_LIBRARY, &private_constant);
    let output = ynz_build(&[], broken.path());
    assert_ne!(
        output.status.code(),
        Some(0),
        "removing `export` must not be the advice"
    );

    let after = project(ENTRYPOINT_USING_LIBRARY, LIBRARY_WITHOUT_STRAY);
    let output = ynz_build(&[], after.path());
    let text = printed(&output);
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!text.contains("Warning"), "{text}");
}
