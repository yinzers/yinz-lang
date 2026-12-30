use ynz_diagnostics::{Diagnostic, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::lint_query;

fn lints_for_rule(source: &str, rule: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "unused_warnings.ynz".to_string(), source.to_string());
    db.register_source(sf);
    lint_query(&db, sf)
        .iter()
        .filter(|lint| lint.kind_name_is(rule))
        .cloned()
        .collect()
}

trait RuleFilter {
    fn kind_name_is(&self, rule: &str) -> bool;
}

impl RuleFilter for Diagnostic {
    fn kind_name_is(&self, rule: &str) -> bool {
        self.kind
            .as_ref()
            .is_some_and(|kind| kind.kind_name() == rule)
    }
}

fn flagged_text(source: &str, rule: &str) -> Vec<String> {
    lints_for_rule(source, rule)
        .iter()
        .map(|lint| source[lint.span.start..lint.span.end].to_string())
        .collect()
}

fn assert_teaches(lints: &[Diagnostic]) {
    for lint in lints {
        assert_eq!(lint.severity, Severity::Warning, "{lint:#?}");
        assert!(!lint.what.is_empty(), "{lint:#?}");
        assert!(!lint.what_instead.is_empty(), "{lint:#?}");
        assert!(!lint.why.is_empty(), "{lint:#?}");
        for text in [&lint.what, &lint.what_instead, &lint.why] {
            assert!(
                !text.contains('{') && !text.contains('}'),
                "unfilled placeholder in: {text}"
            );
        }
    }
}

const VARIABLES_PROGRAM: &str = r#"
function fetch() -> Int {
  return 1
}

function entrypoint() -> Nothing {
  let neverRead = 5
  let resultDropped = fetch()
  let readLater = fetch()
  let readAfterWait = 7
  wait sleep(1)
  let reassignedOnly = 1
  reassignedOnly = 2
  print(`${readLater} ${readAfterWait}`)
}
"#;

#[test]
fn medium_unused_variables_fire_on_never_read_lets_and_stay_quiet_on_reads_across_wait() {
    let lints = lints_for_rule(VARIABLES_PROGRAM, "unused-variables");
    assert_teaches(&lints);
    assert_eq!(
        flagged_text(VARIABLES_PROGRAM, "unused-variables"),
        ["neverRead", "resultDropped", "reassignedOnly"]
    );
    assert!(
        lints[0]
            .what_instead
            .contains("Delete the line `let neverRead = 5`"),
        "{}",
        lints[0].what_instead
    );
    assert!(
        lints[1].what_instead.contains("the line becomes `fetch()`"),
        "the call must be kept: {}",
        lints[1].what_instead
    );
}

const FUNCTIONS_PROGRAM: &str = r#"
shape Greeter {
  greet(share self) -> String
}

shape English follows Greeter {
  name: String
}

function greet(share self: English) -> String {
  return self.name
}

function neverCalled() -> Int {
  return 1
}

function calledOnce() -> Int {
  return 2
}

export function offeredToOtherFiles() -> Int {
  return 3
}

function entrypoint() -> Nothing {
  let english: English = { name: `hi` }
  print(`${calledOnce()} ${english.name}`)
}
"#;

#[test]
fn medium_unused_private_functions_skip_called_exported_entry_and_contract_functions() {
    let lints = lints_for_rule(FUNCTIONS_PROGRAM, "unused-private-functions");
    assert_teaches(&lints);
    assert_eq!(
        flagged_text(FUNCTIONS_PROGRAM, "unused-private-functions"),
        ["neverCalled"]
    );
}

const TYPES_PROGRAM: &str = r#"
shape NeverMade {
  size: Int
}

options NeverPicked { first, second }

shape Used {
  size: Int
}

shape Parent {
  size: Int
}

shape Child extends Parent {
  extra: Int
}

options Picked { first, second }

export shape OfferedToOtherFiles {
  size: Int
}

function entrypoint() -> Nothing {
  let used: Used = { size: 1 }
  let child: Child = { size: 1, extra: 2 }
  print(`${used.size} ${child.extra} ${Picked.first.toString()}`)
}
"#;

#[test]
fn medium_unused_private_types_fire_on_unreferenced_shapes_and_options_only() {
    let lints = lints_for_rule(TYPES_PROGRAM, "unused-private-types");
    assert_teaches(&lints);
    assert_eq!(
        flagged_text(TYPES_PROGRAM, "unused-private-types"),
        ["NeverMade", "NeverPicked"]
    );
    assert!(lints[1].what.contains("options"), "{}", lints[1].what);
}

const PARAMETERS_PROGRAM: &str = r#"
shape Greeter {
  greet(share self, loud: Boolean) -> String
}

shape English follows Greeter {
  name: String
}

function greet(share self: English, loud: Boolean) -> String {
  return self.name
}

function addUp(first: Int, second: Int, ignored: Int) -> Int {
  return first + second
}

function readAfterWait(delay: Int, later: Int) -> Int {
  wait sleep(delay)
  return later
}

export function offeredToOtherFiles(unusedHere: Int) -> Int {
  return 1
}

function entrypoint() -> Nothing {
  let english: English = { name: `hi` }
  let waited = readAfterWait(1, 2)
  print(`${addUp(1, 2, 3)} ${waited} ${greet(english, true)} ${offeredToOtherFiles(1)}`)
}
"#;

#[test]
fn medium_unused_function_parameters_skip_exported_contract_bound_and_read_after_wait() {
    let lints = lints_for_rule(PARAMETERS_PROGRAM, "unused-function-parameters");
    assert_teaches(&lints);
    assert_eq!(
        flagged_text(PARAMETERS_PROGRAM, "unused-function-parameters"),
        ["ignored"]
    );
    assert!(lints[0].what.contains("`addUp`"), "{}", lints[0].what);
}

const FOLLOWS_PROGRAM: &str = r#"
shape Greeter {
  greet(share self) -> String
}

shape Counter {
  count(share self) -> Int
}

shape Never follows Counter {
  total: Int
}

shape English follows Greeter {
  name: String
}

function count(share self: Never) -> Int {
  return self.total
}

function greet(share self: English) -> String {
  return self.name
}

function entrypoint() -> Nothing {
  let english: English = { name: `hi` }
  let never: Never = { total: 1 }
  print(`${english.name} ${never.total}`)
}
"#;

#[test]
fn medium_unused_follows_fire_only_when_no_contract_method_is_called_or_taken_dynamically() {
    let lints = lints_for_rule(FOLLOWS_PROGRAM, "unused-follows");
    assert_teaches(&lints);
    assert_eq!(
        flagged_text(FOLLOWS_PROGRAM, "unused-follows"),
        ["Counter", "Greeter"]
    );

    let taken_dynamically = format!(
        "{FOLLOWS_PROGRAM}\nfunction greetAll(listener: dynamic Greeter) -> Nothing {{\n  print(`quiet`)\n}}\n"
    );
    assert_eq!(
        flagged_text(&taken_dynamically, "unused-follows"),
        ["Counter"]
    );
}
