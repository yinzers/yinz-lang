use ynz_diagnostics::{DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::lint_query;

const INT_LOOP_CHECKS_BATCHED: &str = "int-loop-checks-batched";
const ELEMENT_COUNT: usize = 70;

fn program(loop_text: &str) -> String {
    let elements: Vec<String> = (0..ELEMENT_COUNT)
        .map(|position| format!("    {{ x: {position}, y: 1 }}"))
        .collect();
    format!(
        "shape Player {{
  x: Int
  y: Int
}}

function entrypoint() -> Nothing {{
  let players: Array<Player> = [
{}
  ]
  let acc: Int = 0
  {loop_text}
  print(acc.toString())
}}
",
        elements.join(",\n")
    )
}

fn batched_lints_for(source_text: &str) -> Vec<ynz_diagnostics::Diagnostic> {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), source_text.to_string());
    db.register_source(source);
    lint_query(&db, source)
        .iter()
        .filter(|lint| {
            matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == INT_LOOP_CHECKS_BATCHED)
        })
        .cloned()
        .collect()
}

#[test]
fn medium_tier_a_loop_checked_once_after_the_loop_gets_one_suggestion_naming_its_list() {
    let lints = batched_lints_for(&program(
        "for (p in players) {\n    acc = acc + p.x + p.y\n  }",
    ));
    assert_eq!(lints.len(), 1, "lints were {lints:#?}");
    assert_eq!(lints[0].severity, Severity::Suggestion);
    assert!(
        lints[0]
            .what
            .contains("The loop over `players` in `entrypoint` checks for overflow once"),
        "what was {}",
        lints[0].what
    );
}

#[test]
fn medium_tier_a_loop_that_cannot_be_checked_once_gets_no_suggestion() {
    let lints = batched_lints_for(&program(
        "for (p in players) {\n    acc = acc + p.x * p.y\n  }",
    ));
    assert!(lints.is_empty(), "lints were {lints:#?}");
}

#[test]
fn medium_tier_two_qualifying_loops_in_one_function_get_one_suggestion_each() {
    let lints = batched_lints_for(&program(
        "for (p in players) {\n    acc = acc + p.x\n  }\n  for (q in players) {\n    acc = acc - q.y\n  }",
    ));
    assert_eq!(lints.len(), 2, "lints were {lints:#?}");
}
