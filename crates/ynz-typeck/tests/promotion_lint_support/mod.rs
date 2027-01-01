use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{BuildModeFlags, CompilerDb, SourceFile};

pub fn source_file_of(db: &mut CompilerDb, file_name: &str, source: &str) -> SourceFile {
    let file = SourceFile::new(db, file_name.to_string(), source.to_string());
    db.register_source(file);
    file
}

pub fn lints_of_error_free_source(file_name: &str, source: &str, rule: &str) -> Vec<Diagnostic> {
    lints_of_error_free_source_in_mode(file_name, source, rule, false)
}

pub fn lints_of_error_free_source_in_mode(
    file_name: &str,
    source: &str,
    rule: &str,
    no_auto_parallel: bool,
) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    db.set_build_mode(BuildModeFlags {
        no_auto_parallel,
        ..BuildModeFlags::default()
    });
    let file = source_file_of(&mut db, file_name, source);
    let check = ynz_typeck::check_query(&db, file);
    assert!(
        !check.diagnostics.has_errors(),
        "the lint is silent on a file with errors, so a quiet case proves nothing; source:\n{source}\n{:#?}",
        check.diagnostics
    );
    ynz_typeck::lint_query(&db, file)
        .iter()
        .filter(
            |lint| matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule: found }) if *found == rule),
        )
        .cloned()
        .collect()
}

pub fn entrypoint_with(body: &str) -> String {
    format!("function entrypoint() -> Nothing {{\n{body}\n}}\n")
}

pub fn assert_only_suggestions(source: &str, lints: &[Diagnostic], expected_count: usize) {
    assert_eq!(
        lints.len(),
        expected_count,
        "lint count for:\n{source}\n{lints:#?}"
    );
    for lint in lints {
        assert_eq!(lint.severity, Severity::Suggestion);
    }
}

pub fn assert_lint_count_is_the_same_in_every_parallel_mode(
    file_name: &str,
    source: &str,
    rule: &str,
) {
    let with_auto_parallel = lints_of_error_free_source_in_mode(file_name, source, rule, false);
    let without_auto_parallel = lints_of_error_free_source_in_mode(file_name, source, rule, true);
    assert_eq!(
        with_auto_parallel.len(),
        without_auto_parallel.len(),
        "the suggestion must not depend on --no-auto-parallel, for:\n{source}\nwith: {with_auto_parallel:#?}\nwithout: {without_auto_parallel:#?}"
    );
}
