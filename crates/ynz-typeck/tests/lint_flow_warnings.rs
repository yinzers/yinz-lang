use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{check_query, lint_query};

fn lints_named(rule_name: &str, source: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "flow.ynz".to_string(), source.to_string());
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

fn flagged_text(rule_name: &str, source: &str) -> Vec<String> {
    lints_named(rule_name, source)
        .iter()
        .map(|lint| source[lint.span.start..lint.span.end].to_string())
        .collect()
}

fn placeholders_of(template: &str) -> Vec<String> {
    let mut placeholders = Vec::new();
    let mut rest = template.replace("{{", "").replace("}}", "");
    while let Some((_, after_open)) = rest.split_once('{') {
        let Some((name, after_close)) = after_open.split_once('}') else {
            break;
        };
        placeholders.push(format!("{{{name}}}"));
        rest = after_close.to_string();
    }
    placeholders
}

fn assert_teaches(rule_name: &str, lints: &[Diagnostic], severity: Severity) {
    assert!(!lints.is_empty(), "the rule must fire");
    let entry = ynz_registry::lint_rule_lookup(rule_name).expect("the rule is registered");
    let placeholders: Vec<String> = [
        entry.what_template,
        entry.what_instead_template,
        entry.why_template,
    ]
    .into_iter()
    .flat_map(placeholders_of)
    .collect();
    for lint in lints {
        assert_eq!(lint.severity, severity, "{lint:#?}");
        for text in [&lint.what, &lint.what_instead, &lint.why] {
            assert!(!text.is_empty(), "{lint:#?}");
            for placeholder in &placeholders {
                assert!(
                    !text.contains(placeholder.as_str()),
                    "unfilled placeholder {placeholder} in: {text}"
                );
            }
        }
    }
}

fn assert_builds(source: &str) {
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

const SHADOWING_PROGRAM: &str = r#"
function addBonus(score: Int) -> Int {
  if (score > 10) {
    let score = 10
    return score
  }
  return score
}

function entrypoint() -> Nothing {
  let total = 1
  if (total > 0) {
    let total = 2
    print(`${total}`)
  }
  for (turn in range(0, 2)) {
    for (turn in range(0, 2)) {
      print(`${turn}`)
    }
  }
  print(`${total} ${addBonus(5)}`)
}
"#;

// bug: a name redeclared in an inner block goes unreported, or one lint fires for a name that hides nothing | tier: Medium
#[test]
fn medium_shadowed_variables_fire_on_inner_redeclarations_of_parameters_variables_and_loop_variables(
) {
    let lints = lints_named("shadowed-variables", SHADOWING_PROGRAM);
    assert_teaches("shadowed-variables", &lints, Severity::Warning);
    assert_eq!(
        flagged_text("shadowed-variables", SHADOWING_PROGRAM),
        ["score", "total", "turn"]
    );
    assert!(
        lints[0].what.contains("a parameter named `score`"),
        "{}",
        lints[0].what
    );
    assert!(
        lints[1].what.contains("a variable named `total`"),
        "{}",
        lints[1].what
    );
    assert!(
        lints[2].what.contains("a loop variable named `turn`"),
        "{}",
        lints[2].what
    );
    assert!(
        lints[1].what_instead.contains("`total2`"),
        "{}",
        lints[1].what_instead
    );
    assert!(
        lints[1]
            .what_instead
            .contains("`total = ...` without `let`"),
        "{}",
        lints[1].what_instead
    );
    assert!(
        !lints[2].what_instead.contains("without `let`"),
        "a loop variable has no `let` to drop: {}",
        lints[2].what_instead
    );
}

const DISTINCT_NAMES_PROGRAM: &str = r#"
function entrypoint() -> Nothing {
  let total = 1
  if (total > 0) {
    let bonus = 2
    print(`${bonus}`)
  }
  for (turn in range(0, 2)) {
    print(`${turn}`)
  }
  for (turn in range(0, 2)) {
    print(`${turn}`)
  }
  print(`${total}`)
}
"#;

// bug: distinct names, sequential loops that reuse one variable name, or a redeclaration in the same block are reported as hiding another variable | tier: Medium
#[test]
fn medium_shadowed_variables_stay_quiet_on_distinct_names_and_sequential_loops() {
    assert!(lints_named("shadowed-variables", DISTINCT_NAMES_PROGRAM).is_empty());
}

const CONST_SUFFICES_PROGRAM: &str = r#"
function entrypoint() -> Nothing {
  let maxHealth = 100
  let health = 100
  health = health - 1
  print(`${maxHealth} ${health}`)
}
"#;

// bug: a `let` that is never changed gets no suggestion to write `const`, or a `let` that is reassigned gets one | tier: Medium
#[test]
fn medium_mutable_when_const_suffices_fires_on_a_let_nothing_changes() {
    let lints = lints_named("mutable-when-const-suffices", CONST_SUFFICES_PROGRAM);
    assert_teaches("mutable-when-const-suffices", &lints, Severity::Suggestion);
    assert_eq!(
        flagged_text("mutable-when-const-suffices", CONST_SUFFICES_PROGRAM),
        ["let"]
    );
    assert!(
        lints[0].what.contains("`maxHealth`"),
        "only the unchanged binding is named: {}",
        lints[0].what
    );
    assert!(
        lints[0].what_instead.contains("`const maxHealth = 100`"),
        "{}",
        lints[0].what_instead
    );
    assert_builds(&CONST_SUFFICES_PROGRAM.replace("let maxHealth", "const maxHealth"));
}

const EMPTY_HANDLING_PROGRAM: &str = r#"
function safeDivide(total: Int, games: Int) -> Int errors {
  return total / games
}

function ignoresFailure(total: Int, games: Int) -> Nothing {
  let average = safeDivide(total, games)
  if (average.failed()) {
  }
  print(`done`)
}

function reactsToFailure(total: Int, games: Int) -> Nothing {
  let average = safeDivide(total, games)
  if (average.failed()) {
    print(average.message)
    return
  }
  print(`${average}`)
}

function entrypoint() -> Nothing {
  ignoresFailure(10, 0)
  reactsToFailure(10, 2)
}
"#;

// bug: a `.failed()` check with an empty block goes unreported, or a check that reacts to the failure is reported | tier: Medium
#[test]
fn medium_empty_error_handling_fires_on_an_empty_failed_block_only() {
    let lints = lints_named("empty-error-handling", EMPTY_HANDLING_PROGRAM);
    assert_teaches("empty-error-handling", &lints, Severity::Warning);
    assert_eq!(
        flagged_text("empty-error-handling", EMPTY_HANDLING_PROGRAM),
        ["average.failed()"]
    );
    assert!(
        lints[0].what_instead.contains("`print(average.message)`"),
        "{}",
        lints[0].what_instead
    );
}

const IDENTICAL_BRANCHES_PROGRAM: &str = r#"
function sameEverywhere(code: Int) -> Nothing {
  when (code) {
    200 => print(`handled`)
    404 => print(`handled`)
    else => print(`handled`)
  }
}

function differentCases(code: Int) -> Nothing {
  when (code) {
    200 => print(`ok`)
    else => print(`not ok`)
  }
}

function sameReturn(flag: Boolean) -> Int {
  if (flag) {
    return 7
  }
  return 7
}

function differentReturn(flag: Boolean) -> Int {
  if (flag) {
    return 7
  }
  return 8
}

function entrypoint() -> Nothing {
  sameEverywhere(200)
  differentCases(200)
  print(`${sameReturn(true)} ${differentReturn(true)}`)
}
"#;

// bug: a branch whose every way does the same thing goes unreported, or branches that differ are reported | tier: Medium
#[test]
fn medium_identical_branches_fire_when_every_way_does_the_same_thing() {
    let lints = lints_named("identical-branches", IDENTICAL_BRANCHES_PROGRAM);
    assert_teaches("identical-branches", &lints, Severity::Warning);
    let flagged = flagged_text("identical-branches", IDENTICAL_BRANCHES_PROGRAM);
    assert_eq!(flagged.len(), 2, "{flagged:#?}");
    assert!(flagged[0].starts_with("when (code)"), "{}", flagged[0]);
    assert!(flagged[1].starts_with("if (flag)"), "{}", flagged[1]);
    assert!(
        lints[0].what_instead.contains("`print(`handled`)`"),
        "{}",
        lints[0].what_instead
    );
    assert!(
        lints[1].what_instead.contains("`return 7`"),
        "{}",
        lints[1].what_instead
    );
}

const CONSTANT_CONDITION_PROGRAM: &str = r#"
function entrypoint() -> Nothing {
  const debug = false
  const verbose = true
  let count = 0
  if (debug) {
    print(`debug`)
  }
  if (not verbose) {
    print(`quiet`)
  }
  if (true) {
    print(`always`)
  }
  while (false) {
    print(`never`)
  }
  while (true) {
    count = count + 1
    if (count > 2) {
      return
    }
  }
}
"#;

// bug: an `if` or `while` whose answer is fixed before the program runs goes unreported, an endless `while (true)` is reported, or a condition that can change is reported | tier: Medium
#[test]
fn medium_constant_conditions_fire_on_fixed_answers_and_skip_while_true() {
    let lints = lints_named("constant-condition", CONSTANT_CONDITION_PROGRAM);
    assert_teaches("constant-condition", &lints, Severity::Warning);
    assert_eq!(
        flagged_text("constant-condition", CONSTANT_CONDITION_PROGRAM),
        ["debug", "not verbose", "true", "false"]
    );
    assert!(
        lints[0]
            .what
            .contains("always false (`debug` is a `const` that is always false)"),
        "{}",
        lints[0].what
    );
    assert!(lints[0].what.contains("never run"), "{}", lints[0].what);
    assert!(lints[2].what.contains("always run"), "{}", lints[2].what);
    assert!(
        lints[2]
            .what_instead
            .contains("keep the lines that were inside it"),
        "{}",
        lints[2].what_instead
    );
}

const UNNECESSARY_WAIT_PROGRAM: &str = r#"
function double(value: Int) -> Int {
  return value * 2
}

function pause(milliseconds: Int) -> Nothing {
  wait sleep(milliseconds)
}

function entrypoint() -> Nothing {
  let doubled = wait double(4)
  wait print(`${doubled}`)
  wait pause(1)
  wait sleep(1)
}
"#;

// bug: a `wait` on a call that cannot suspend goes unreported, or a `wait` on a call that can suspend is reported | tier: Medium
#[test]
fn medium_unnecessary_wait_fires_on_calls_that_cannot_suspend() {
    let lints = lints_named("unnecessary-wait", UNNECESSARY_WAIT_PROGRAM);
    assert_teaches("unnecessary-wait", &lints, Severity::Warning);
    assert_eq!(
        flagged_text("unnecessary-wait", UNNECESSARY_WAIT_PROGRAM),
        ["double(4)", "print(`${doubled}`)"]
    );
    assert!(
        lints[0].what.contains("This `wait` is redundant"),
        "{}",
        lints[0].what
    );
    assert!(
        lints[0].what_instead.contains("call `double(4)` directly"),
        "{}",
        lints[0].what_instead
    );
}

// bug: a fix the lint teaches (drop the `wait`, write `const`, write the branch once) still triggers the same lint or does not build | tier: Medium
#[test]
fn medium_taught_fixes_build_and_stay_quiet() {
    let without_wait = UNNECESSARY_WAIT_PROGRAM
        .replace("wait double(4)", "double(4)")
        .replace("wait print(", "print(");
    assert_builds(&without_wait);
    assert!(lints_named("unnecessary-wait", &without_wait).is_empty());

    let with_const = CONST_SUFFICES_PROGRAM.replace("let maxHealth", "const maxHealth");
    assert!(lints_named("mutable-when-const-suffices", &with_const).is_empty());

    let written_once = IDENTICAL_BRANCHES_PROGRAM.replace(
        "  if (flag) {\n    return 7\n  }\n  return 7\n",
        "  return 7\n",
    );
    assert_builds(&written_once);
    assert_eq!(
        lints_named("identical-branches", &written_once).len(),
        1,
        "only the `when` is left"
    );

    let renamed = SHADOWING_PROGRAM.replace(
        "let total = 2\n    print(`${total}`)",
        "let total2 = 2\n    print(`${total2}`)",
    );
    assert_builds(&renamed);
    assert_eq!(lints_named("shadowed-variables", &renamed).len(), 2);

    let changing_condition =
        CONSTANT_CONDITION_PROGRAM.replace("const debug = false", "let debug = false");
    assert_builds(&changing_condition);
    assert_eq!(
        lints_named("constant-condition", &changing_condition).len(),
        3
    );
}

const UNREACHABLE_PROGRAM: &str = r#"
function finish() -> String {
  return `done`
  print(`after return`)
  print(`and again`)
}

function fine(flag: Boolean) -> Nothing {
  if (flag) {
    return
  }
  print(`three`)
}

function entrypoint() -> Nothing {
  print(finish())
  fine(true)
}
"#;

// bug: statements after a `return` go unreported, are reported once each instead of once per block, or a `return` inside an `if` condemns the lines after the `if` | tier: Medium
#[test]
fn medium_unreachable_after_return_fires_once_per_block() {
    let lints = lints_named("unreachable-after-return", UNREACHABLE_PROGRAM);
    assert_teaches("unreachable-after-return", &lints, Severity::Warning);
    assert_eq!(
        flagged_text("unreachable-after-return", UNREACHABLE_PROGRAM),
        ["print(`after return`)\n  print(`and again`)"]
    );
    assert!(
        lints[0]
            .what_instead
            .contains("`print(`after return`)` and the 1 statements after it"),
        "{}",
        lints[0].what_instead
    );
    assert!(lints_named("dead-code", UNREACHABLE_PROGRAM).is_empty());
}

const DEAD_CODE_PROGRAM: &str = r#"
options Status { active, banned }

function label(status: Status) -> String {
  when (status) {
    active => return `on`
    banned => return `off`
  }
  return `never`
}

function partial(status: Status) -> String {
  when (status) {
    active => return `on`
    banned => print(`off`)
  }
  return `reachable`
}

function spin() -> Nothing {
  while (true) {
    print(`again`)
  }
  print(`never`)
}

function entrypoint() -> Nothing {
  print(label(Status.active))
  print(partial(Status.banned))
}
"#;

// bug: code after a `when` that returns in every case or after `while (true)` goes unreported, or code after a `when` with a falling-through case is reported | tier: Medium
#[test]
fn medium_dead_code_fires_after_a_covering_returning_when_and_an_endless_loop() {
    let lints = lints_named("dead-code", DEAD_CODE_PROGRAM);
    assert_teaches("dead-code", &lints, Severity::Warning);
    assert_eq!(
        flagged_text("dead-code", DEAD_CODE_PROGRAM),
        ["return `never`", "print(`never`)"]
    );
    assert!(
        lints[0]
            .why
            .contains("Every case of the `when` above ends with a `return`"),
        "{}",
        lints[0].why
    );
    assert!(lints[1].why.contains("`while (true)`"), "{}", lints[1].why);
    assert!(lints_named("unreachable-after-return", DEAD_CODE_PROGRAM).is_empty());
}
