use ynz_diagnostics::{Diagnostic, DiagnosticKind};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{check_query, lint_query};

pub fn assert_builds(source: &str) {
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "builds.ynz".to_string(), source.to_string());
    db.register_source(source_file);
    let check = check_query(&db, source_file);
    assert!(
        !check.diagnostics.has_errors(),
        "the program must build; program:\n{source}\ndiagnostics: {:#?}",
        check.diagnostics
    );
}

pub fn lints_of_built_program(rule_name: &str, source: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "built.ynz".to_string(), source.to_string());
    db.register_source(source_file);
    let check = check_query(&db, source_file);
    assert!(
        !check.diagnostics.has_errors(),
        "the program must build for lints to run; program:\n{source}\ndiagnostics: {:#?}",
        check.diagnostics
    );
    lint_query(&db, source_file)
        .iter()
        .filter(|lint| {
            matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == rule_name)
        })
        .cloned()
        .collect()
}
