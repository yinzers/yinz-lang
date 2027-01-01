use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::check_query;

const BIG_RECORD: &str = "shape BigRecord {\n  a: Int\n  b: Int\n  c: Int\n  d: Int\n  e: Int\n  f: Int\n  g: Int\n  h: Int\n  i: Int\n}\n\nfunction process(record: BigRecord) -> Nothing {\n  print(`${record.a}`)\n}\n";

fn large_copy_warnings(entrypoint_body: &str) -> Vec<Diagnostic> {
    let source = format!(
        "{BIG_RECORD}\nfunction entrypoint() -> Nothing {{\n  let value: BigRecord = {{ a: 1, b: 2, c: 3, d: 4, e: 5, f: 6, g: 7, h: 8, i: 9 }}\n{entrypoint_body}\n}}\n"
    );
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "large_background_copy.ynz".to_string(), source.clone());
    db.register_source(sf);
    let check = check_query(&db, sf);
    assert!(
        !check.diagnostics.has_errors(),
        "program must build; program:\n{source}\ndiagnostics: {:#?}",
        check.diagnostics
    );
    check
        .diagnostics
        .iter()
        .filter(|diagnostic| {
            matches!(&diagnostic.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == "large-background-copy")
        })
        .cloned()
        .collect()
}

macro_rules! large_background_copy_case {
    ($name:ident, $entrypoint_body:expr, $expected_warnings:expr) => {
        #[test]
        fn $name() {
            let warnings = large_copy_warnings($entrypoint_body);
            assert_eq!(warnings.len(), $expected_warnings, "got: {warnings:#?}");
            for warning in &warnings {
                assert_eq!(warning.severity, Severity::Suggestion);
                assert!(
                    warning
                        .what
                        .starts_with("Copying 72 bytes into a background task"),
                    "got: {}",
                    warning.what
                );
            }
        }
    };
}

large_background_copy_case!(
    medium_copy_the_compiler_chose_because_the_value_is_read_after_the_spawn_is_flagged,
    "  background process(value)\n  print(`${value.a}`)",
    1
);
large_background_copy_case!(
    medium_explicit_copy_of_a_large_value_is_flagged,
    "  background process(value.copy())",
    1
);
large_background_copy_case!(
    medium_value_not_read_after_the_spawn_is_handed_over_without_a_warning,
    "  background process(value)",
    0
);
