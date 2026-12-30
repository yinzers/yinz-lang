mod support;

use support::{build_source, run_built};
use ynz_diagnostics::DiagnosticKind;
use ynz_parser::{CompilerDb, SourceFile};

const PROGRAM: &str = "function entrypoint() -> Nothing {
  let nums: Array<Int> = [4, 5, 6]
  nums[1] = 50
  let total: Int = 0
  for (n in nums) {
    total = total + n
  }
  print(total)
  print(nums.count())
}
";

fn suggested_annotation(program: &str) -> String {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(
        &db,
        "prefer_fixed_driver.ynz".to_string(),
        program.to_string(),
    );
    db.register_source(source);
    let lints = ynz_typeck::lint_query(&db, source);
    let lint = lints
        .iter()
        .find(|lint| matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == "prefer-fixed-when-immutable"))
        .expect("the program has a never-grown Array, so the lint fires");
    let (_, after_open) = lint
        .what_instead
        .split_once("annotation: `")
        .expect("the suggestion quotes the rewritten annotation");
    let (annotation, _) = after_open
        .split_once("`.")
        .expect("the suggestion closes the quoted annotation");
    annotation.to_string()
}

#[test]
fn medium_program_written_as_the_lint_suggests_builds_and_prints_the_same() {
    let annotation = suggested_annotation(PROGRAM);
    let applied = PROGRAM.replace("nums: Array<Int>", &annotation);
    assert_ne!(applied, PROGRAM, "the suggestion must change the source");
    let before = run_built(&build_source(PROGRAM, "prefer_fixed_before", true));
    let after = run_built(&build_source(&applied, "prefer_fixed_after", true));
    assert_eq!(after.exit_code, 0, "stderr: {}", after.stderr);
    assert_eq!(after.stdout, before.stdout);
    assert_eq!(after.stdout, "60\n3\n");
}
