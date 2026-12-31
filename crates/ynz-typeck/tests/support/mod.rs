// Helpers shared by the typeck tests that check ownership programs (`transfer_record.rs`,
// `revive_paths.rs`): one place for running a program, reading its errors, the use-after-give
// assertions and the one-named-test-per-program macro, so the two files cannot drift apart.

// Each test crate compiles this module on its own and uses a different subset of the helpers, so
// a helper one of them leaves unused is not dead code.
#![allow(dead_code)]

use ynz_ast::nodes::{FunctionDecl, Item};
use ynz_diagnostics::{Diagnostic, Severity};
use ynz_parser::{parse_query, CompilerDb, SourceFile};
use ynz_typeck::{check_query, CheckOutput};

/// A callee that takes ownership of its argument (`give`), for programs that give a binding away.
pub const EAT: &str = "function eat(give rows: Array<Int>) -> Nothing {
  print(rows.count().toString())
}\n";

pub fn check_as_written(program: &str) -> CheckOutput {
    let db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "test.ynz".to_string(), program.to_string());
    (*check_query(&db, source_file)).clone()
}

pub fn run(source: &str) -> CheckOutput {
    // Every program needs an `entrypoint`; the cases under test are the other functions.
    let program = format!("{source}\nfunction entrypoint() -> Nothing {{\n}}\n");
    let output = check_as_written(&program);
    // Every program checked here must leave a whole transfer record (a hole is a checker bug).
    assert_eq!(
        output.typed_module.transfers.internal_errors(),
        Vec::<String>::new(),
        "the transfer record has holes for:\n{program}"
    );
    output
}

pub fn error_diagnostics(output: &CheckOutput) -> Vec<&Diagnostic> {
    output
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .collect()
}

pub fn errors(output: &CheckOutput) -> Vec<String> {
    error_diagnostics(output)
        .into_iter()
        .map(|diagnostic| format!("{diagnostic:?}"))
        .collect()
}

pub fn checked_clean(program: &str) -> CheckOutput {
    let output = check_as_written(program);
    let found = errors(&output);
    assert!(found.is_empty(), "must check clean: {found:#?}\n{program}");
    output
}

pub fn parsed_function(program: &str, name: &str) -> FunctionDecl {
    let db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "test.ynz".to_string(), program.to_string());
    parse_query(&db, source_file)
        .module
        .items
        .iter()
        .find_map(|item| match item {
            Item::Function(function) if function.name == name => Some(function.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the program defines `{name}`"))
}

pub fn assert_accepted(source: &str) {
    let found = errors(&run(source));
    assert!(found.is_empty(), "expected accepted, got {found:#?}");
}

/// The program must be rejected with the use-after-give text.
pub fn assert_use_after_give(source: &str) {
    let found = errors(&run(source));
    assert!(
        found
            .iter()
            .any(|message| message.contains("was already given away")),
        "expected a use-after-give for:\n{source}\ngot {found:#?}"
    );
}

/// One named test per program: `cases!(check; name: source, "bug it catches (High)";)` expands to
/// `#[test] fn name() { check(&source) }` with the bug line as its doc.
#[allow(unused_macros)]
macro_rules! cases {
    ($check:ident; $($case:ident: $source:expr, $bug:literal;)+) => {
        $(
            // bug: typeck mis-decides who owns a value after a hand-over (accepts a use of a given-away value, refuses a correct program, or infers copy where give is needed) | tier: High
            #[doc = $bug]
            #[test]
            fn $case() {
                $check(&$source);
            }
        )+
    };
}

/// The program must be rejected with an error that contains `needle`.
pub fn assert_rejected_with(source: &str, needle: &str) {
    let found = errors(&run(source));
    assert!(
        found.iter().any(|message| message.contains(needle)),
        "expected an error containing {needle:?} for:\n{source}\ngot {found:#?}"
    );
}

pub fn in_memory_source(label: &str, src: &str) -> (CompilerDb, SourceFile) {
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(
        &db,
        format!("/tmp/ynz_{label}_{}.ynz", src.len()),
        src.to_string(),
    );
    db.register_source(source_file);
    (db, source_file)
}

pub fn assert_type_checks(db: &CompilerDb, source_file: SourceFile, src: &str) {
    let errors: Vec<_> = check_query(db, source_file)
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| format!("{diagnostic:?}"))
        .collect();
    assert!(
        errors.is_empty(),
        "the case source must type-check: {errors:?}\n{src}"
    );
}
