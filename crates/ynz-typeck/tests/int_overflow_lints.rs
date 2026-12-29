use ynz_diagnostics::{DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::lint_query;

const INT_OVERFLOW_CHECKS_REMOVED: &str = "int-overflow-checks-removed";

const COUNTED_LOOP: &str = "
function entrypoint() -> Nothing {
  let reps: Int = 1000
  let i: Int = 0
  let acc: Int = 0
  while (i < reps) {
    acc = acc + (i % 7) + 1
    i = i + 1
  }
  print(acc.toString())
}
";

const PLAIN_COUNTER_LOOP: &str = "
function entrypoint() -> Nothing {
  let i: Int = 0
  while (i < 10) {
    i = i + 1
  }
  print(i.toString())
}
";

const RUNTIME_LIMIT: &str =
    include_str!("../../ynz-driver/tests/int_range_programs/runtime_trip_count.ynz");

const COUNT_LIMITED_ACCUMULATOR: &str = "
function countBigNames(names: Array<String>) -> Int {
  let bigNames: Int = 0
  let i: Int = 0
  while (i < names.count()) {
    if (names[i].or(`x`).endsWith(`A`)) {
      bigNames = bigNames + 1
    }
    i = i + 1
  }
  return bigNames
}

function entrypoint() -> Nothing {
  print(countBigNames([`A`, `B`]).toString())
}
";

fn lints_for(program: &str) -> Vec<ynz_diagnostics::Diagnostic> {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), program.to_string());
    db.register_source(source);
    lint_query(&db, source)
        .iter()
        .filter(|lint| {
            matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == INT_OVERFLOW_CHECKS_REMOVED)
        })
        .cloned()
        .collect()
}

#[test]
fn medium_tier_a_counted_loop_gets_one_suggestion_naming_the_first_calculation_and_the_others() {
    let lints = lints_for(COUNTED_LOOP);
    assert_eq!(lints.len(), 1, "one lint per function: {lints:#?}");
    let lint = &lints[0];
    assert_eq!(lint.severity, Severity::Suggestion);
    assert!(
        matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == INT_OVERFLOW_CHECKS_REMOVED),
        "kind was {:?}",
        lint.kind
    );
    assert!(
        lint.what
            .contains("`acc + (i % 7)` and 1 other calculation in `entrypoint`"),
        "what was {}",
        lint.what
    );
}

#[test]
fn medium_tier_a_counter_that_needs_no_loop_bound_gets_no_lint() {
    let lints = lints_for(PLAIN_COUNTER_LOOP);
    assert!(lints.is_empty(), "lints were {lints:#?}");
}

#[test]
fn medium_tier_a_loop_limit_known_only_while_the_program_runs_gets_no_lint() {
    let lints = lints_for(RUNTIME_LIMIT);
    assert!(lints.is_empty(), "lints were {lints:#?}");
}

#[test]
fn medium_tier_an_accumulator_bounded_only_by_a_count_gets_no_lint() {
    let lints = lints_for(COUNT_LIMITED_ACCUMULATOR);
    assert!(lints.is_empty(), "lints were {lints:#?}");
}

#[test]
fn medium_tier_a_program_with_a_type_error_gets_no_lint() {
    let lints = lints_for("function entrypoint() -> Nothing {\n  let acc: Int = \"text\" + 1\n}\n");
    assert!(lints.is_empty(), "lints were {lints:#?}");
}
