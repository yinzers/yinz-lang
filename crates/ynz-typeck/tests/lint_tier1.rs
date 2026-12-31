use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{check_query, lint_query};

fn all_diagnostics(source: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "lint_tier1.ynz".to_string(), source.to_string());
    db.register_source(source_file);
    let mut diagnostics: Vec<Diagnostic> = check_query(&db, source_file)
        .diagnostics
        .iter()
        .cloned()
        .collect();
    diagnostics.extend(lint_query(&db, source_file).iter().cloned());
    diagnostics
}

fn rule_errors(source: &str, rule: &str) -> Vec<Diagnostic> {
    all_diagnostics(source)
        .into_iter()
        .filter(|diagnostic| {
            matches!(&diagnostic.kind, Some(DiagnosticKind::LintRule { rule: fired }) if *fired == rule)
        })
        .inspect(|diagnostic| assert_eq!(diagnostic.severity, Severity::Error))
        .collect()
}

fn builds(source: &str) -> bool {
    !all_diagnostics(source)
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
}

fn first_quoted_text(text: &str) -> &str {
    text.split('`')
        .nth(1)
        .expect("the suggestion names the fix between backticks")
}

fn replace_identifier(source: &str, from: &str, to: &str) -> String {
    let mut rewritten = String::new();
    let mut rest = source;
    while let Some(found) = rest.find(from) {
        let before_is_name = rest[..found]
            .chars()
            .next_back()
            .is_some_and(|character| character.is_alphanumeric() || character == '_');
        let after = &rest[found + from.len()..];
        let after_is_name = after
            .chars()
            .next()
            .is_some_and(|character| character.is_alphanumeric() || character == '_');
        rewritten.push_str(&rest[..found]);
        rewritten.push_str(if before_is_name || after_is_name {
            from
        } else {
            to
        });
        rest = after;
    }
    rewritten.push_str(rest);
    rewritten
}

const ENTRYPOINT: &str = "function entrypoint() -> Nothing {\n  print(`ok`)\n}\n";

macro_rules! naming_case {
    ($test_name:ident, $rule:expr, $program:expr, $written:expr, $suggested:expr) => {
        #[test]
        fn $test_name() {
            let program = format!("{}\n{ENTRYPOINT}", $program);
            let errors = rule_errors(&program, $rule);
            assert_eq!(errors.len(), 1, "got: {errors:#?}");
            assert!(errors[0].what.contains(&format!("`{}`", $written)));
            let suggested = first_quoted_text(&errors[0].what_instead);
            assert_eq!(suggested, $suggested);
            let fixed = replace_identifier(&program, $written, suggested);
            assert!(
                builds(&fixed),
                "the suggested name must build; program:\n{fixed}\ndiagnostics: {:#?}",
                all_diagnostics(&fixed)
            );
        }
    };
}

naming_case!(
    medium_type_naming_lowercase_shape,
    "type-naming",
    "shape player { name: String }",
    "player",
    "Player"
);
naming_case!(
    medium_type_naming_lowercase_options,
    "type-naming",
    "options color { red, green }",
    "color",
    "Color"
);
naming_case!(
    medium_type_naming_snake_case_shape,
    "type-naming",
    "shape sandwich_order { name: String }",
    "sandwich_order",
    "SandwichOrder"
);
naming_case!(
    medium_variable_naming_function,
    "variable-naming",
    "function FetchUser() -> Int { return 1 }",
    "FetchUser",
    "fetchUser"
);
naming_case!(
    medium_variable_naming_parameter,
    "variable-naming",
    "function double(Amount: Int) -> Int { return Amount + Amount }",
    "Amount",
    "amount"
);
naming_case!(
    medium_variable_naming_let,
    "variable-naming",
    "function count() -> Int {\n  let Total = 1\n  return Total\n}",
    "Total",
    "total"
);
naming_case!(
    medium_variable_naming_for_loop_variable,
    "variable-naming",
    "function count() -> Int {\n  let rows: Array<Int> = [1, 2]\n  let sum = 0\n  for (Row in rows) {\n    sum = sum + Row\n  }\n  return sum\n}",
    "Row",
    "row"
);
naming_case!(
    medium_variable_naming_top_level_constant_in_capitals,
    "variable-naming",
    "export const MAX_ORDERS: Int = 10",
    "MAX_ORDERS",
    "maxOrders"
);

#[test]
fn medium_naming_rules_stay_quiet_on_the_valid_form() {
    let program = format!(
        "shape Player {{ name: String }}\noptions Color {{ red, green }}\nexport const maxOrders: Int = 10\nfunction fetchUser(amount: Int) -> Int {{\n  let total = amount\n  return total\n}}\n{ENTRYPOINT}"
    );
    assert!(rule_errors(&program, "type-naming").is_empty());
    assert!(rule_errors(&program, "variable-naming").is_empty());
    assert!(builds(&program));
}

#[test]
fn medium_a_naming_error_reaches_the_build_as_an_error_not_a_suggestion() {
    let diagnostics = all_diagnostics(&format!("shape player {{ name: String }}\n{ENTRYPOINT}"));
    assert!(diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error));
    assert!(!diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Suggestion));
}

macro_rules! out_of_bounds_case {
    ($test_name:ident, $body:expr, $expected_errors:expr) => {
        #[test]
        fn $test_name() {
            let program = format!(
                "function entrypoint() -> Nothing {{\n  let items: Fixed<Int> = [1, 2, 3]\n{}  print(`ok`)\n}}\n",
                $body
            );
            let errors = rule_errors(&program, "out-of-bounds-literal");
            assert_eq!(errors.len(), $expected_errors, "got: {errors:#?}");
            for error in &errors {
                let valid_indexes = &error.what_instead;
                assert!(valid_indexes.contains("`0` to `2`"), "got: {valid_indexes}");
            }
        }
    };
}

out_of_bounds_case!(
    medium_out_of_bounds_read_one_past_the_last_item,
    "  let found = items[3]\n",
    1
);
out_of_bounds_case!(
    medium_out_of_bounds_write_one_past_the_last_item,
    "  items[3] = 9\n",
    1
);
out_of_bounds_case!(
    medium_out_of_bounds_read_of_the_last_item_is_fine,
    "  let found = items[2]\n",
    0
);
out_of_bounds_case!(
    medium_out_of_bounds_write_of_the_first_item_is_fine,
    "  items[0] = 9\n",
    0
);

#[test]
fn medium_out_of_bounds_follows_a_written_parameter_length_and_ignores_an_unwritten_one() {
    let fixed_to_three = "function pick(share items: Fixed<Int, 3>) -> Int {\n  let found = items[3]\n  return 1\n}\n";
    let any_length =
        "function pick(share items: Fixed<Int>) -> Int {\n  let found = items[3]\n  return 1\n}\n";
    assert_eq!(
        rule_errors(
            &format!("{fixed_to_three}{ENTRYPOINT}"),
            "out-of-bounds-literal"
        )
        .len(),
        1
    );
    assert!(rule_errors(
        &format!("{any_length}{ENTRYPOINT}"),
        "out-of-bounds-literal"
    )
    .is_empty());
}

#[test]
fn medium_out_of_bounds_suggested_index_builds() {
    let program =
        "function entrypoint() -> Nothing {\n  let items: Fixed<Int> = [1, 2, 3]\n  let found = items[3]\n  print(`ok`)\n}\n";
    let error = &rule_errors(program, "out-of-bounds-literal")[0];
    assert!(error.what_instead.contains("`0` to `2`"));
    assert!(builds(&program.replace("items[3]", "items[2]")));
}

macro_rules! precision_case {
    ($test_name:ident, $written:expr, $expected_errors:expr) => {
        #[test]
        fn $test_name() {
            let program = format!(
                "function entrypoint() -> Nothing {{\n  let value: Number<{}> = 1.0\n  print(`ok`)\n}}\n",
                $written
            );
            assert_eq!(
                rule_errors(&program, "out-of-precision-literal").len(),
                $expected_errors
            );
        }
    };
}

precision_case!(medium_precision_4096_is_the_largest_allowed, 4096, 0);
precision_case!(medium_precision_4097_is_one_past_the_cap, 4097, 1);
precision_case!(medium_precision_0_is_below_the_smallest, 0, 1);
precision_case!(medium_precision_1_is_the_smallest_allowed, 1, 0);

#[test]
fn medium_precision_suggested_number_builds() {
    for written in ["4097", "0"] {
        let program = format!(
            "function entrypoint() -> Nothing {{\n  let value: Number<{written}> = 1.0\n  print(`ok`)\n}}\n"
        );
        let error = &rule_errors(&program, "out-of-precision-literal")[0];
        let suggested = first_quoted_text(&error.what_instead);
        let fixed = program.replace(&format!("Number<{written}>"), suggested);
        assert!(builds(&fixed), "suggestion `{suggested}` must build");
    }
}

#[test]
fn medium_out_of_bounds_checks_an_array_the_compiler_stores_as_fixed() {
    let program = "function entrypoint() -> Nothing {\n  let ints: Array<Int> = [4, 5, 6]\n  print(ints[9])\n  print(ints.count())\n}\n";
    assert_eq!(rule_errors(program, "out-of-bounds-literal").len(), 1);
}

macro_rules! out_of_bounds_text_case {
    ($test_name:ident, $body:expr, $expected_errors:expr) => {
        #[test]
        fn $test_name() {
            let program = format!(
                "function entrypoint() -> Nothing {{\n  const word = `Ada`\n  let changing = `Ada`\n{}  print(`ok`)\n}}\n",
                $body
            );
            let errors = rule_errors(&program, "out-of-bounds-literal");
            assert_eq!(errors.len(), $expected_errors, "got: {errors:#?}");
            for error in &errors {
                assert!(error.what.contains("this string"), "got: {}", error.what);
                assert!(
                    error.what_instead.contains("`0` to `2`"),
                    "got: {}",
                    error.what_instead
                );
            }
        }
    };
}

out_of_bounds_text_case!(
    medium_out_of_bounds_const_string_read_one_past_the_last_character,
    "  let found = word[3]\n",
    1
);
out_of_bounds_text_case!(
    medium_out_of_bounds_string_literal_read_one_past_the_last_character,
    "  let found = `Ada`[3]\n",
    1
);
out_of_bounds_text_case!(
    medium_out_of_bounds_const_string_read_of_the_last_character_is_fine,
    "  let found = word[2]\n",
    0
);
out_of_bounds_text_case!(
    medium_out_of_bounds_string_in_a_let_is_not_checked_because_it_may_change,
    "  let found = changing[3]\n",
    0
);

#[test]
fn medium_out_of_bounds_text_counts_characters_not_bytes() {
    let program = "function entrypoint() -> Nothing {\n  const word = `café`\n  let found = word[3]\n  let missing = word[4]\n  print(`ok`)\n}\n";
    let errors = rule_errors(program, "out-of-bounds-literal");
    assert_eq!(errors.len(), 1, "got: {errors:#?}");
    assert!(errors[0].what.contains("holds 4 characters"));
}

#[test]
fn medium_out_of_bounds_empty_const_string_has_no_valid_index() {
    let program = "function entrypoint() -> Nothing {\n  const nothing = ``\n  let found = nothing[0]\n  print(`ok`)\n}\n";
    let errors = rule_errors(program, "out-of-bounds-literal");
    assert_eq!(errors.len(), 1, "got: {errors:#?}");
    assert!(errors[0].what_instead.contains("the string is empty"));
}
