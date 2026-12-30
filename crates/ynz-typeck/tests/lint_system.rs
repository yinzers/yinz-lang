use std::collections::HashSet;

use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{builtin_dispatch, lint_query, severity_for_registry_value};

const LEGACY_FIRING_SITE_RULES: [&str; 4] = [
    "large-background-copy",
    "cross-thread-fields-not-padded",
    "prefer-yielding-sleep",
    "array-using-soa-layout",
];

fn lints_for(source: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "lint_system.ynz".to_string(), source.to_string());
    db.register_source(sf);
    lint_query(&db, sf).to_vec()
}

fn program_with_parameters(parameter_count: usize) -> String {
    let parameters: Vec<String> = (0..parameter_count)
        .map(|index| format!("value{index}: Int"))
        .collect();
    format!(
        "function combine({}) -> Int {{\n  return value0\n}}\n\nfunction entrypoint() -> Nothing {{\n  print(`ok`)\n}}\n",
        parameters.join(", ")
    )
}

macro_rules! long_parameter_list_case {
    ($name:ident, $parameter_count:expr, $expected_lints:expr) => {
        #[test]
        fn $name() {
            let lints = lints_for(&program_with_parameters($parameter_count));
            assert_eq!(lints.len(), $expected_lints, "got: {lints:#?}");
            for lint in &lints {
                assert_eq!(lint.severity, Severity::Suggestion);
                assert!(matches!(
                    &lint.kind,
                    Some(DiagnosticKind::LintRule { rule }) if *rule == "long-parameter-list"
                ));
                assert!(
                    lint.what_instead.contains("  value0: Int\n  value1: Int"),
                    "the fix must name the real parameters; got: {}",
                    lint.what_instead
                );
            }
        }
    };
}

long_parameter_list_case!(medium_four_parameters_stay_below_the_threshold, 4, 0);
long_parameter_list_case!(medium_five_parameters_reach_the_threshold, 5, 1);
long_parameter_list_case!(
    medium_seven_parameters_fire_one_lint_not_one_per_parameter,
    7,
    1
);

#[test]
fn medium_lint_query_is_silent_when_the_file_has_errors() {
    let broken = program_with_parameters(5).replace("return value0", "return `text`");
    assert!(lints_for(&broken).is_empty());
}

macro_rules! effective_severity_case {
    ($name:ident, $registry_severity:expr, $expected:expr) => {
        #[test]
        fn $name() {
            assert_eq!(severity_for_registry_value($registry_severity), $expected);
        }
    };
}

effective_severity_case!(
    medium_error_registry_value_stops_the_build_as_an_error,
    "error",
    Severity::Error
);
effective_severity_case!(
    medium_warning_registry_value_stays_a_warning,
    "warning",
    Severity::Warning
);
effective_severity_case!(
    medium_suggestion_registry_value_stays_a_suggestion,
    "suggestion",
    Severity::Suggestion
);

#[test]
fn medium_every_registry_rule_and_every_pass_are_paired() {
    let pass_rules: HashSet<&str> = builtin_dispatch()
        .passes()
        .iter()
        .map(|pass| pass.rule())
        .collect();
    let registry_rules: HashSet<&str> =
        ynz_registry::lint_rules().map(|entry| entry.name).collect();
    for pass_rule in &pass_rules {
        assert!(
            registry_rules.contains(pass_rule),
            "pass `{pass_rule}` has no [[lint_rule]] entry in registry/features.toml"
        );
    }
    for registry_rule in &registry_rules {
        assert!(
            pass_rules.contains(registry_rule) || LEGACY_FIRING_SITE_RULES.contains(registry_rule),
            "[[lint_rule]] `{registry_rule}` has no pass: add a LintPass for it in lint/passes"
        );
    }
}

fn suggested_shape_text(what_instead: &str) -> &str {
    let (_, shape_text) = what_instead
        .split_once(":\n")
        .expect("the suggestion shows the shape after a colon and a line break");
    shape_text
}

#[test]
fn medium_suggested_shape_text_builds_instead_of_failing_on_commas() {
    let lints = lints_for(&program_with_parameters(5));
    let suggested_shape = suggested_shape_text(&lints[0].what_instead);
    let program =
        format!("{suggested_shape}\n\nfunction entrypoint() -> Nothing {{\n  print(`ok`)\n}}\n");
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "suggested_shape.ynz".to_string(), program.clone());
    db.register_source(sf);
    let check = ynz_typeck::check_query(&db, sf);
    assert!(
        !check.diagnostics.has_errors(),
        "the suggested text must build; program:\n{program}\ndiagnostics: {:#?}",
        check.diagnostics
    );
}

fn program_with_body(body_lines: &str) -> String {
    format!("function entrypoint() -> Nothing {{\n{body_lines}\n  print(`ok`)\n}}\n")
}

fn rule_lints(source: &str, rule_name: &str) -> Vec<Diagnostic> {
    lints_for(source)
        .into_iter()
        .filter(|lint| matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == rule_name))
        .collect()
}

fn assert_program_builds(program: &str) {
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "suggested_text.ynz".to_string(), program.to_string());
    db.register_source(sf);
    let check = ynz_typeck::check_query(&db, sf);
    assert!(
        !check.diagnostics.has_errors(),
        "program must build; program:\n{program}\ndiagnostics: {:#?}",
        check.diagnostics
    );
}

macro_rules! avoid_float_for_finance_case {
    ($name:ident, $setup_lines:expr, $declaration:expr, $expected_lints:expr) => {
        #[test]
        fn $name() {
            let source = program_with_body(&format!("{}  {}", $setup_lines, $declaration));
            assert_program_builds(&source);
            let lints = rule_lints(&source, "avoid-float-for-finance");
            assert_eq!(lints.len(), $expected_lints, "got: {lints:#?}");
            for lint in &lints {
                assert_eq!(lint.severity, Severity::Suggestion);
                let fix = lint
                    .what_instead
                    .split('`')
                    .find(|segment| segment.starts_with("let ") || segment.starts_with("const "))
                    .expect("the suggestion writes the fixed declaration in backticks");
                let fixed_source = source.replace($declaration, fix);
                assert_program_builds(&fixed_source);
                assert!(rule_lints(&fixed_source, "avoid-float-for-finance").is_empty());
            }
        }
    };
}

avoid_float_for_finance_case!(
    medium_float_named_price_is_flagged_and_its_fix_builds,
    "",
    "let price: Float = 19.99",
    1
);
avoid_float_for_finance_case!(
    medium_float_const_named_with_a_money_word_inside_camel_case_is_flagged,
    "",
    "const unitTax: Float = 0.07",
    1
);
avoid_float_for_finance_case!(
    medium_float_price_computed_from_another_float_is_not_flagged_because_no_one_line_fix_builds,
    "  let rate: Float = 0.5\n",
    "let price: Float = rate * rate",
    0
);
avoid_float_for_finance_case!(
    medium_float_price_from_a_whole_number_is_not_flagged_because_a_number_cannot_take_one,
    "",
    "let price: Float = 5",
    0
);
avoid_float_for_finance_case!(
    medium_number_named_price_is_the_valid_form,
    "",
    "let price: Number = 19.99",
    0
);
avoid_float_for_finance_case!(
    medium_float_not_named_for_money_stays_quiet,
    "",
    "let gravityPull: Float = 9.81",
    0
);
avoid_float_for_finance_case!(
    medium_money_letters_inside_a_longer_word_are_not_a_money_word,
    "",
    "let syntax: Float = 1.5",
    0
);
