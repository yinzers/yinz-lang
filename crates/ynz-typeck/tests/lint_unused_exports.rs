use std::path::Path;

use ynz_diagnostics::Diagnostic;
use ynz_parser::{CompilerDb, ProjectFiles, SourceFile};
use ynz_typeck::{check_query, project_lint_query};

const ENTRYPOINT_FILE: &str = "entrypoint.ynz";
const ENTRYPOINT_THAT_CALLS_NOTHING: &str =
    "function entrypoint() -> Nothing {\n  print(`ok`)\n}\n";
const LIBRARY_WITH_ONE_EXPORT: &str = "export function helper() -> Int {\n  return 1\n}\n";

struct Project {
    directory: tempfile::TempDir,
    db: CompilerDb,
    files: Vec<SourceFile>,
}

fn project(files: &[(&str, &str)]) -> Project {
    let directory = tempfile::tempdir().expect("create project directory");
    std::fs::write(
        directory.path().join("yinz.toml"),
        "entry = \"entrypoint.ynz\"\nname = \"unused_exports_test\"\nversion = \"0.1.0\"\n",
    )
    .expect("write yinz.toml");
    let mut db = CompilerDb::default();
    let mut handles = Vec::new();
    for (file_name, text) in files {
        let path = directory.path().join(file_name);
        std::fs::write(&path, text).expect("write source file");
        let canonical = std::fs::canonicalize(&path).expect("canonicalize source file");
        let handle = SourceFile::new(&db, canonical.display().to_string(), text.to_string());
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

impl Project {
    fn unused_export_warnings(&self) -> Vec<Diagnostic> {
        project_lint_query(&self.db, ProjectFiles::get(&self.db)).to_vec()
    }

    fn flagged_names(&self) -> Vec<String> {
        self.unused_export_warnings()
            .iter()
            .map(|warning| {
                let after_tick = warning.what.split('`').nth(1).expect("a name in backticks");
                after_tick.to_string()
            })
            .collect()
    }

    fn error_messages(&self) -> Vec<String> {
        self.files
            .iter()
            .flat_map(|&file| {
                check_query(&self.db, file)
                    .diagnostics
                    .iter()
                    .filter(|d| d.severity == ynz_diagnostics::Severity::Error)
                    .map(|d| format!("{}: {}", d.span.file, d.what))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn has_no_errors(&self) -> bool {
        self.files
            .iter()
            .all(|&file| !check_query(&self.db, file).diagnostics.has_errors())
    }

    fn path(&self) -> &Path {
        self.directory.path()
    }
}

fn entrypoint_importing(import_line: &str, body: &str) -> String {
    format!("{import_line}\n\nfunction entrypoint() -> Nothing {{\n{body}\n}}\n")
}

#[test]
fn medium_unused_export_in_a_project_with_an_entrypoint_is_flagged_on_the_export_word() {
    let project = project(&[
        (ENTRYPOINT_FILE, ENTRYPOINT_THAT_CALLS_NOTHING),
        ("library.ynz", LIBRARY_WITH_ONE_EXPORT),
    ]);
    let warnings = project.unused_export_warnings();
    assert_eq!(warnings.len(), 1, "{warnings:#?}");
    let warning = &warnings[0];
    assert_eq!(warning.severity, ynz_diagnostics::Severity::Warning);
    assert_eq!(
        &LIBRARY_WITH_ONE_EXPORT[warning.span.start..warning.span.end],
        "export"
    );
    for text in [&warning.what, &warning.what_instead, &warning.why] {
        assert!(
            !text.is_empty() && !text.contains('{') && !text.contains('}'),
            "{text}"
        );
    }
    assert!(project.path().join("library.ynz").exists());
}

#[test]
fn medium_a_project_with_no_entrypoint_is_a_library_and_is_never_flagged() {
    let project = project(&[
        ("library.ynz", LIBRARY_WITH_ONE_EXPORT),
        ("other_library.ynz", LIBRARY_WITH_ONE_EXPORT),
    ]);
    assert_eq!(project.flagged_names(), Vec::<String>::new());
}

#[test]
fn medium_the_fix_the_warning_gives_builds_and_clears_the_warning() {
    let library = "export function used() -> Int {\n  return 1\n}\n\nexport function helper() -> Int {\n  return 2\n}\n";
    let before = project(&[
        (
            ENTRYPOINT_FILE,
            &entrypoint_importing("import { used } from `library`", "  print(`${used()}`)"),
        ),
        ("library.ynz", library),
    ]);
    assert_eq!(before.flagged_names(), vec!["helper".to_string()]);
    let fixed_library = library.replacen("export function helper", "function helper", 1);
    let after = project(&[
        (
            ENTRYPOINT_FILE,
            &entrypoint_importing("import { used } from `library`", "  print(`${used()}`)"),
        ),
        ("library.ynz", &fixed_library),
    ]);
    assert!(after.has_no_errors(), "{:#?}", after.error_messages());
    assert_eq!(after.flagged_names(), Vec::<String>::new());
}

#[test]
fn medium_the_only_export_of_a_file_warns_that_the_file_needs_an_entrypoint_without_it() {
    let project = project(&[
        (ENTRYPOINT_FILE, ENTRYPOINT_THAT_CALLS_NOTHING),
        ("library.ynz", LIBRARY_WITH_ONE_EXPORT),
    ]);
    let without_other_exports = project.unused_export_warnings();
    assert!(without_other_exports[0]
        .what_instead
        .contains("delete the file"));
    let two_exports = format!("{LIBRARY_WITH_ONE_EXPORT}export const LIMIT = 3\n");
    let project = self::project(&[
        (ENTRYPOINT_FILE, ENTRYPOINT_THAT_CALLS_NOTHING),
        ("library.ynz", &two_exports),
    ]);
    for warning in project.unused_export_warnings() {
        assert!(!warning.what_instead.contains("delete the file"));
    }
}

fn assert_nothing_flagged_when_entrypoint_is(importing: &str) {
    let project = project(&[
        (ENTRYPOINT_FILE, importing),
        (
            "library.ynz",
            "export function helper() -> Int {\n  return 1\n}\n",
        ),
    ]);
    assert!(project.has_no_errors(), "{:#?}", project.error_messages());
    assert_eq!(project.flagged_names(), Vec::<String>::new());
}

#[test]
fn medium_an_export_imported_by_name_is_not_flagged() {
    assert_nothing_flagged_when_entrypoint_is(&entrypoint_importing(
        "import { helper } from `library`",
        "  print(`${helper()}`)",
    ));
}

#[test]
fn medium_every_export_of_a_module_imported_as_a_namespace_is_not_flagged() {
    assert_nothing_flagged_when_entrypoint_is(&entrypoint_importing(
        "import library from `library`",
        "  print(`ok`)",
    ));
}

#[test]
fn medium_an_export_that_another_file_re_exports_is_not_flagged() {
    let project = project(&[
        (ENTRYPOINT_FILE, ENTRYPOINT_THAT_CALLS_NOTHING),
        ("front.ynz", "export { helper } from `library`\n"),
        ("library.ynz", LIBRARY_WITH_ONE_EXPORT),
    ]);
    assert!(project.has_no_errors(), "{:#?}", project.error_messages());
    assert_eq!(project.flagged_names(), Vec::<String>::new());
}

#[test]
fn medium_a_shape_named_only_in_the_signature_of_a_used_export_is_not_flagged_but_a_stray_one_is() {
    let library = "export shape Point {\n  x: Int\n  y: Int\n}\n\
                   export shape Corner {\n  at: Point\n}\n\
                   export shape Stray {\n  n: Int\n}\n\
                   export function origin() -> Corner {\n  return { at: { x: 0, y: 0 } }\n}\n";
    let project = project(&[
        (
            ENTRYPOINT_FILE,
            &entrypoint_importing(
                "import { origin } from `library`",
                "  let corner = origin()\n  print(`${corner.at.x}`)",
            ),
        ),
        ("library.ynz", library),
    ]);
    assert!(project.has_no_errors(), "{:#?}", project.error_messages());
    assert_eq!(project.flagged_names(), vec!["Stray".to_string()]);
}

#[test]
fn medium_each_kind_of_unused_export_is_flagged_with_its_own_kind_word() {
    let library = "export function helper() -> Int {\n  return 1\n}\n\
                   export shape Point {\n  x: Int\n}\n\
                   export options Direction {\n  north\n  south\n}\n\
                   export const LIMIT = 3\n";
    let project = project(&[
        (ENTRYPOINT_FILE, ENTRYPOINT_THAT_CALLS_NOTHING),
        ("library.ynz", library),
    ]);
    let kinds: Vec<String> = project
        .unused_export_warnings()
        .iter()
        .map(|warning| warning.what.clone())
        .collect();
    assert_eq!(kinds.len(), 4, "{kinds:#?}");
    for expected in [
        "The function `helper`",
        "The shape `Point`",
        "The options `Direction`",
        "The constant `LIMIT`",
    ] {
        assert!(
            kinds.iter().any(|what| what.starts_with(expected)),
            "{expected} missing from {kinds:#?}"
        );
    }
}

#[test]
fn medium_a_file_with_an_error_silences_the_project_pass_instead_of_guessing() {
    let project = project(&[
        (ENTRYPOINT_FILE, ENTRYPOINT_THAT_CALLS_NOTHING),
        ("library.ynz", LIBRARY_WITH_ONE_EXPORT),
        (
            "broken.ynz",
            "export function broken() -> Int {\n  return `text`\n}\n",
        ),
    ]);
    assert_eq!(project.flagged_names(), Vec::<String>::new());
}
