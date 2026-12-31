use std::path::Path;

use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, ProjectFiles, SourceFile};

const RULE: &str = "unused-exports";

const ENTRYPOINT_FILE: (&str, &str) = (
    "entrypoint.ynz",
    "function entrypoint() -> Nothing {\n  print(1)\n}\n",
);

struct Project {
    directory: tempfile::TempDir,
    db: CompilerDb,
    files: Vec<SourceFile>,
}

fn project_of(files: &[(&str, &str)]) -> Project {
    let directory = tempfile::tempdir().expect("a temporary project folder");
    std::fs::write(
        directory.path().join("yinz.toml"),
        "[project]\nname = \"unused_exports\"\nentry = \"entrypoint.ynz\"\n",
    )
    .expect("write yinz.toml");
    let mut db = CompilerDb::default();
    let mut handles = Vec::new();
    for (name, text) in files {
        let path = directory.path().join(name);
        std::fs::write(&path, text).expect("write a source file");
        let canonical = std::fs::canonicalize(&path).expect("canonical path");
        let handle = SourceFile::new(
            &db,
            canonical.to_string_lossy().into_owned(),
            text.to_string(),
        );
        db.register_source(handle);
        handles.push(handle);
    }
    db.set_project_files(handles.clone());
    Project {
        directory,
        db,
        files: handles,
    }
}

fn unused_exports_of(project: &Project) -> Vec<Diagnostic> {
    ynz_typeck::project_lint_query(&project.db, ProjectFiles::get(&project.db))
        .iter()
        .filter(
            |lint| matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == RULE),
        )
        .cloned()
        .collect()
}

fn count_in(files: &[(&str, &str)]) -> usize {
    let project = project_of(files);
    let lints = unused_exports_of(&project);
    for lint in &lints {
        assert_eq!(lint.severity, Severity::Warning);
    }
    lints.len()
}

macro_rules! unused_exports_case {
    ($($name:ident: $files:expr, $lints:expr;)+) => {
        $(
            #[test]
            fn $name() {
                let files: Vec<(&str, &str)> = $files;
                assert_eq!(count_in(&files), $lints);
            }
        )+
    };
}

const LIBRARY: &str = "export function helper() -> Int {\n  return 1\n}\n";

unused_exports_case! {
    medium_fires_on_an_export_no_file_imports: vec![ENTRYPOINT_FILE, ("lib.ynz", LIBRARY)], 1;
    medium_is_quiet_when_another_file_imports_the_export_by_name: vec![
        ("entrypoint.ynz", "import { helper } from `lib`\n\nfunction entrypoint() -> Nothing {\n  print(helper())\n}\n"),
        ("lib.ynz", LIBRARY)], 0;
    medium_is_quiet_when_the_export_is_imported_under_another_name: vec![
        ("entrypoint.ynz", "import { helper as aid } from `lib`\n\nfunction entrypoint() -> Nothing {\n  print(aid())\n}\n"),
        ("lib.ynz", LIBRARY)], 0;
    medium_is_quiet_when_the_module_is_imported_as_a_namespace: vec![
        ("entrypoint.ynz", "import tools from `lib`\n\nfunction entrypoint() -> Nothing {\n  print(tools.helper())\n}\n"),
        ("lib.ynz", "export function helper() -> Int {\n  return 1\n}\n\nexport function other() -> Int {\n  return 2\n}\n")], 0;
    medium_is_quiet_when_another_file_re_exports_it: vec![
        ("entrypoint.ynz", "import { helper } from `middle`\n\nfunction entrypoint() -> Nothing {\n  print(helper())\n}\n"),
        ("middle.ynz", "export { helper } from `lib`\n"),
        ("lib.ynz", LIBRARY)], 0;
    medium_is_quiet_when_a_used_export_names_it_in_its_signature: vec![
        ("entrypoint.ynz", "import { origin } from `lib`\n\nfunction entrypoint() -> Nothing {\n  print(origin().x)\n}\n"),
        ("lib.ynz", "export shape Point {\n  x: Int\n  y: Int\n}\n\nexport function origin() -> Point {\n  return { x: 0, y: 0 }\n}\n")], 0;
    medium_fires_on_a_shape_whose_only_user_is_an_export_nobody_imports: vec![
        ENTRYPOINT_FILE,
        ("lib.ynz", "export shape Point {\n  x: Int\n  y: Int\n}\n\nexport function origin() -> Point {\n  return { x: 0, y: 0 }\n}\n")], 2;
    medium_fires_on_an_unused_options_type: vec![
        ENTRYPOINT_FILE,
        ("lib.ynz", "export options Mood {\n  happy\n  sad\n}\n")], 1;
    medium_fires_once_per_unused_export_and_not_on_the_used_one: vec![
        ("entrypoint.ynz", "import { helper } from `lib`\n\nfunction entrypoint() -> Nothing {\n  print(helper())\n}\n"),
        ("lib.ynz", "export function helper() -> Int {\n  return 1\n}\n\nexport function spare() -> Int {\n  return 2\n}\n\nexport function extra() -> Int {\n  return 3\n}\n")], 2;
    medium_fires_on_an_export_only_its_own_file_uses: vec![
        ENTRYPOINT_FILE,
        ("lib.ynz", "export function helper() -> Int {\n  return 1\n}\n\nexport function again() -> Int {\n  return helper()\n}\n")], 2;
    medium_is_quiet_on_a_library_with_no_entrypoint: vec![("lib.ynz", LIBRARY)], 0;
    medium_is_quiet_on_a_function_that_is_not_exported: vec![
        ENTRYPOINT_FILE,
        ("lib.ynz", "function helper() -> Int {\n  return 1\n}\n")], 0;
    medium_fires_when_the_only_import_points_at_a_module_that_is_not_in_the_project: vec![
        ("entrypoint.ynz", "import { helper } from `missing`\n\nfunction entrypoint() -> Nothing {\n  print(helper())\n}\n"),
        ("lib.ynz", LIBRARY)], 1;
}

#[test]
fn medium_the_warning_marks_the_export_word_in_the_file_that_holds_it() {
    let project = project_of(&[ENTRYPOINT_FILE, ("lib.ynz", LIBRARY)]);
    let lints = unused_exports_of(&project);
    assert_eq!(lints.len(), 1);
    let lint = &lints[0];
    let library_path = project.files[1].path(&project.db);
    assert_eq!(lint.span.file, library_path);
    assert_eq!(&LIBRARY[lint.span.start..lint.span.end], "export");
    assert!(lint.what.contains("`helper`"), "{}", lint.what);
    assert!(Path::new(&lint.span.file).starts_with(
        std::fs::canonicalize(project.directory.path()).expect("canonical project folder")
    ));
}

#[test]
fn medium_a_project_with_no_files_reports_nothing() {
    let project = project_of(&[]);
    assert!(unused_exports_of(&project).is_empty());
}

#[test]
fn medium_the_rule_is_registered_as_a_warning_and_listed_as_a_project_rule() {
    let entry = ynz_registry::lint_rule_lookup(RULE).expect("the rule is registered");
    assert_eq!(entry.severity, "warning");
    assert!(ynz_typeck::PROJECT_LINT_RULES.contains(&RULE));
}
