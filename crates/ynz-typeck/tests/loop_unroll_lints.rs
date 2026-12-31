mod lint_support;

use lint_support::lints_for_rule;
use ynz_diagnostics::Severity;
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::int_range_query;

const LOOP_UNROLLED_BY_TWO: &str = "loop-unrolled-by-two";

fn program(loop_text: &str) -> String {
    format!(
        "shape Player {{
  x: Int
  y: Int
}}

function sum_fields(players: Array<Player>) -> Int {{
  let acc: Int = 0
  {loop_text}
  return acc
}}

function entrypoint() -> Nothing {{
  let players: Array<Player> = [{{ x: 1, y: 2 }}, {{ x: 3, y: 4 }}]
  print(sum_fields(players).toString())
}}
"
    )
}

fn unrolled_lints_for(source_text: &str) -> Vec<ynz_diagnostics::Diagnostic> {
    lints_for_rule(source_text, LOOP_UNROLLED_BY_TWO)
}

#[test]
fn medium_tier_a_hinted_loop_gets_one_suggestion_naming_the_loop_and_its_function() {
    let lints = unrolled_lints_for(&program(
        "for (p in players) {\n    acc = acc + p.x + p.y\n  }",
    ));
    assert_eq!(lints.len(), 1, "lints were {lints:#?}");
    assert_eq!(lints[0].severity, Severity::Suggestion);
    assert!(
        lints[0].what.contains(
            "The loop `for (p in players)` in `sum_fields` does two turns of its work each time round"
        ),
        "what was {}",
        lints[0].what
    );
    assert!(
        lints[0]
            .why
            .contains("The body of `for (p in players)` makes no calls"),
        "why was {}",
        lints[0].why
    );
}

#[test]
fn medium_tier_a_loop_the_compiler_leaves_alone_gets_no_suggestion() {
    let lints = unrolled_lints_for(&program(
        "for (p in players) {\n    acc = acc + p.x.toString().count()\n  }",
    ));
    assert!(lints.is_empty(), "lints were {lints:#?}");
}

#[test]
fn medium_tier_two_hinted_loops_get_one_suggestion_each_and_match_what_codegen_is_told() {
    let source_text = program(
        "for (p in players) {\n    acc = acc + p.x\n  }\n  let counts: Array<Int> = [1, 2, 3]\n  counts.add(4)\n  let i: Int = 0\n  while (i < 1000) {\n    acc = acc + counts[i % 3]\n    i = i + 1\n  }",
    );
    let lints = unrolled_lints_for(&source_text);
    assert_eq!(lints.len(), 2, "lints were {lints:#?}");

    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), source_text);
    db.register_source(source);
    let hinted = int_range_query(&db, source)
        .unrolled_loops_in_source_order()
        .len();
    assert_eq!(
        lints.len(),
        hinted,
        "the suggestion must fire on exactly the loops codegen is told to run two turns at a time"
    );
}
