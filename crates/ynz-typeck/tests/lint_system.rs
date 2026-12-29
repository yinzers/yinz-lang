use std::collections::HashSet;

use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{builtin_dispatch, lint_query, severity_for_registry_value};

const LEGACY_FIRING_SITE_RULES: [&str; 3] = [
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
        // bug: the long-parameter-list suggestion fires one parameter too early or too late, or on a clean function, so the sample rule teaches at the wrong time | tier: Medium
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
                    lint.what_instead.contains("value0: Int, value1: Int"),
                    "the fix must name the real parameters; got: {}",
                    lint.what_instead
                );
            }
        }
    };
}

long_parameter_list_case!(four_parameters_fire_no_lint, 4, 0);
long_parameter_list_case!(five_parameters_fire_one_lint, 5, 1);
long_parameter_list_case!(seven_parameters_fire_one_lint, 7, 1);

// bug: lint passes run on a file with type errors, so one mistake also prints suggestions about a half-checked program | tier: Medium
#[test]
fn lint_query_stays_silent_when_the_file_has_errors() {
    let broken = program_with_parameters(5).replace("return value0", "return `text`");
    assert!(lints_for(&broken).is_empty());
}

macro_rules! effective_severity_case {
    ($name:ident, $registry_severity:expr, $expected:expr) => {
        // bug: severity_for_registry_value drops a registry severity (an error rule shows as a suggestion), so a Tier 1 rule would not stop the build | tier: Medium
        #[test]
        fn $name() {
            assert_eq!(severity_for_registry_value($registry_severity), $expected);
        }
    };
}

effective_severity_case!(error_registry_value_is_an_error, "error", Severity::Error);
effective_severity_case!(
    warning_registry_value_is_a_warning,
    "warning",
    Severity::Warning
);
effective_severity_case!(
    suggestion_registry_value_is_a_suggestion,
    "suggestion",
    Severity::Suggestion
);

// bug: a registry rule has neither a pass nor a firing site, or a pass names a rule the registry lacks, so a rule is declared but never fires or fires with no teaching text | tier: Medium
#[test]
fn every_registry_rule_and_every_pass_are_paired() {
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
