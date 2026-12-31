use ynz_codegen::codegen_query;
use ynz_diagnostics::DiagnosticKind;
use ynz_parser::{CompilerDb, SourceFile};

const INT_OVERFLOW_CHECKS_REMOVED: &str = "int-overflow-checks-removed";

const COUNTED_LOOP: &str =
    include_str!("../../ynz-driver/tests/int_range_programs/counted_loop.ynz");

#[test]
fn medium_tier_the_overflow_check_lint_reaches_the_codegen_query_diagnostic_bucket() {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), COUNTED_LOOP.to_string());
    db.register_source(source);

    let output = codegen_query(&db, source);

    assert!(
        !output.diagnostics.has_errors(),
        "the program must compile clean; got: {:#?}",
        output.diagnostics
    );
    let lints = output
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(&diagnostic.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == INT_OVERFLOW_CHECKS_REMOVED)
        })
        .count();
    assert_eq!(
        lints, 1,
        "exactly one lint must ride codegen_query's bucket"
    );
}

const INT_LOOP_CHECKS_BATCHED: &str = "int-loop-checks-batched";

fn batched_loop_program() -> String {
    let elements: Vec<String> = (0..70)
        .map(|position| format!("    {{ x: {position}, y: 1 }}"))
        .collect();
    format!(
        "shape Player {{\n  x: Int\n  y: Int\n}}\n\nfunction entrypoint() -> Nothing {{\n  let players: Array<Player> = [\n{}\n  ]\n  let acc: Int = 0\n  for (p in players) {{\n    acc = acc + p.x + p.y\n  }}\n  print(acc.toString())\n}}\n",
        elements.join(",\n")
    )
}

#[test]
fn medium_tier_the_batched_loop_lint_reaches_the_codegen_query_diagnostic_bucket() {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), batched_loop_program());
    db.register_source(source);

    let output = codegen_query(&db, source);

    assert!(
        !output.diagnostics.has_errors(),
        "the program must compile clean; got: {:#?}",
        output.diagnostics
    );
    let lints = output
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(&diagnostic.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == INT_LOOP_CHECKS_BATCHED)
        })
        .count();
    assert_eq!(
        lints, 1,
        "exactly one lint must ride codegen_query's bucket"
    );
}
