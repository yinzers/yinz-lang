use ynz_codegen::codegen_query;
use ynz_diagnostics::DiagnosticKind;
use ynz_parser::{CompilerDb, SourceFile};

const INT_OVERFLOW_CHECKS_REMOVED: &str = "int-overflow-checks-removed";
const INT_LOOP_CHECKS_BATCHED: &str = "int-loop-checks-batched";
const LOOP_UNROLLED_BY_TWO: &str = "loop-unrolled-by-two";

const COUNTED_LOOP: &str =
    include_str!("../../ynz-driver/tests/int_range_programs/counted_loop.ynz");

fn lints_riding_the_codegen_query_bucket(source_text: &str, rule_id: &str) -> usize {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), source_text.to_string());
    db.register_source(source);

    let output = codegen_query(&db, source);

    assert!(
        !output.diagnostics.has_errors(),
        "the program must compile clean; got: {:#?}",
        output.diagnostics
    );
    output
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(&diagnostic.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == rule_id)
        })
        .count()
}

#[test]
fn medium_tier_the_overflow_check_lint_reaches_the_codegen_query_diagnostic_bucket() {
    let lints = lints_riding_the_codegen_query_bucket(COUNTED_LOOP, INT_OVERFLOW_CHECKS_REMOVED);
    assert_eq!(
        lints, 1,
        "exactly one lint must ride codegen_query's bucket"
    );
}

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
    let lints =
        lints_riding_the_codegen_query_bucket(&batched_loop_program(), INT_LOOP_CHECKS_BATCHED);
    assert_eq!(
        lints, 1,
        "exactly one lint must ride codegen_query's bucket"
    );
}

const RANGE_LOOP: &str = "function entrypoint() -> Nothing {
  let values: Array<Int> = [1, 2, 3]
  values.add(4)
  let acc: Int = 0
  for (i in range(0, 1000)) {
    acc = acc + values[i % 3]
  }
  print(acc.toString())
}
";

#[test]
fn medium_tier_the_two_turns_lint_reaches_the_codegen_query_diagnostic_bucket() {
    let lints = lints_riding_the_codegen_query_bucket(RANGE_LOOP, LOOP_UNROLLED_BY_TWO);
    assert_eq!(
        lints, 1,
        "exactly one lint must ride codegen_query's bucket"
    );
}
