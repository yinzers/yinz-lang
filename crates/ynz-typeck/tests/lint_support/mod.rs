use ynz_diagnostics::{Diagnostic, DiagnosticKind};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::lint_query;

pub fn lints_for_rule(source_text: &str, rule_id: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), source_text.to_string());
    db.register_source(source);
    lint_query(&db, source)
        .iter()
        .filter(
            |lint| matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == rule_id),
        )
        .cloned()
        .collect()
}
