use std::collections::HashSet;

use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{builtin_dispatch, lint_query, severity_for_registry_value};

const LEGACY_FIRING_SITE_RULES: [&str; 6] = [
    "cross-thread-fields-not-padded",
    "prefer-yielding-sleep",
    "array-using-soa-layout",
    "duplicate-import-name",
    "out-of-bounds-literal",
    "out-of-precision-literal",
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
    let sum: Vec<String> = (0..parameter_count)
        .map(|index| format!("value{index}"))
        .collect();
    let arguments: Vec<String> = (0..parameter_count)
        .map(|index| index.to_string())
        .collect();
    format!(
        "function combine({}) -> Int {{\n  return {}\n}}\n\nfunction entrypoint() -> Nothing {{\n  print(`${{combine({})}}`)\n}}\n",
        parameters.join(", "),
        sum.join(" + "),
        arguments.join(", ")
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

const PREFER_FIXED: &str = "prefer-fixed-when-immutable";

fn prefer_fixed_lints(source: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(
        &db,
        "prefer_fixed_check.ynz".to_string(),
        source.to_string(),
    );
    db.register_source(sf);
    let check = ynz_typeck::check_query(&db, sf);
    assert!(
        !check.diagnostics.has_errors(),
        "the lint is silent on a file with errors, so a quiet case proves nothing; source:\n{source}\n{:#?}",
        check.diagnostics
    );
    lints_for(source)
        .into_iter()
        .filter(|lint| matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == PREFER_FIXED))
        .collect()
}

fn array_to_fixed_hint_count(source: &str) -> usize {
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "prefer_fixed_hint.ynz".to_string(), source.to_string());
    db.register_source(sf);
    ynz_typeck::array_to_fixed_promotion_hints(&db, sf).len()
}

const NEVER_GROWN: &str =
    "function entrypoint() -> Nothing {\n  let nums: Array<Int> = [1, 2, 3]\n  print(nums[0].or(0))\n}\n";

macro_rules! prefer_fixed_matches_the_hint_case {
    ($($name:ident: $source:expr, $lints:expr;)+) => {
        $(
            #[test]
            fn $name() {
                let source: &str = $source;
                assert_eq!(prefer_fixed_lints(source).len(), $lints, "lint count for:\n{source}");
                assert_eq!(
                    array_to_fixed_hint_count(source),
                    $lints,
                    "the hint and the lint read one analysis, so their counts must agree for:\n{source}"
                );
            }
        )+
    };
}

prefer_fixed_matches_the_hint_case! {
    medium_prefer_fixed_fires_on_a_never_grown_array: NEVER_GROWN, 1;
    medium_prefer_fixed_fires_once_per_promoted_array_of_each_scalar_kind:
        "function entrypoint() -> Nothing {\n  let ints: Array<Int> = [1]\n  let floats: Array<Float> = [1.5]\n  let flags: Array<Boolean> = [true]\n  print(ints.count() + floats.count() + flags.count())\n}\n", 3;
    medium_prefer_fixed_is_quiet_on_a_grown_array:
        "function entrypoint() -> Nothing {\n  let nums: Array<Int> = [1, 2, 3]\n  nums.add(4)\n}\n", 0;
    medium_prefer_fixed_is_quiet_when_the_array_is_passed_on:
        "function total(share xs: Array<Int>) -> Int { return 0 }\n\nfunction entrypoint() -> Nothing {\n  let nums: Array<Int> = [1, 2, 3]\n  print(total(nums))\n}\n", 0;
    medium_prefer_fixed_is_quiet_on_an_array_of_strings:
        "function entrypoint() -> Nothing {\n  let names: Array<String> = [`a`, `b`]\n  print(names.count())\n}\n", 0;
    medium_prefer_fixed_is_quiet_on_an_empty_array:
        "function entrypoint() -> Nothing {\n  let nums: Array<Int> = []\n  nums.add(1)\n}\n", 0;
    medium_prefer_fixed_is_quiet_in_a_generic_function:
        "function firstOr<T>(share value: T) -> Int {\n  let nums: Array<Int> = [1, 2, 3]\n  return nums.first().or(0)\n}\n\nfunction entrypoint() -> Nothing {\n  print(firstOr(1))\n}\n", 0;
    medium_prefer_fixed_is_quiet_on_an_array_already_written_as_fixed:
        "function entrypoint() -> Nothing {\n  let nums: Fixed<Int> = [1, 2, 3]\n  print(nums[0].or(0))\n}\n", 0;
}

fn apply_suggested_annotation(source: &str, lint: &Diagnostic) -> String {
    let (_, after_open) = lint
        .what_instead
        .split_once("annotation: `")
        .expect("the suggestion quotes the rewritten annotation after `annotation: `");
    let (rewritten, _) = after_open
        .split_once("`.")
        .expect("the rewritten annotation ends at the closing backtick and full stop");
    let (name, _) = rewritten
        .split_once(':')
        .expect("the rewritten annotation starts with the binding name");
    let original_start = source
        .find(&format!("{name}: Array<"))
        .expect("the source writes the annotation the lint rewrites");
    let original_end = original_start
        + source[original_start..]
            .find('>')
            .expect("the original annotation closes")
        + 1;
    format!(
        "{}{rewritten}{}",
        &source[..original_start],
        &source[original_end..]
    )
}

#[test]
fn medium_prefer_fixed_suggestion_builds_and_silences_the_lint() {
    let lints = prefer_fixed_lints(NEVER_GROWN);
    let applied = apply_suggested_annotation(NEVER_GROWN, &lints[0]);
    assert!(
        applied.contains("let nums: Fixed<Int> = [1, 2, 3]"),
        "got:\n{applied}"
    );
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, "applied_fixed.ynz".to_string(), applied.clone());
    db.register_source(sf);
    let check = ynz_typeck::check_query(&db, sf);
    assert!(
        !check.diagnostics.has_errors(),
        "the suggested text must build; program:\n{applied}\ndiagnostics: {:#?}",
        check.diagnostics
    );
    assert!(prefer_fixed_lints(&applied).is_empty());
}

#[test]
fn medium_prefer_fixed_says_the_same_words_as_the_hint_hover() {
    let hover = ynz_registry::muted_hint_domain_lookup("array_to_fixed_promotion")
        .expect("the array_to_fixed_promotion hint domain is registered");
    let lint = ynz_registry::lint_rule_lookup(PREFER_FIXED).expect("the rule is registered");
    assert_eq!(
        lint.what_template,
        hover
            .hover_what
            .expect("the hint domain has its own hover WHAT")
    );
    assert_eq!(
        lint.why_template,
        hover
            .hover_why
            .expect("the hint domain has its own hover WHY")
    );
    for shared in [
        "Write `Fixed` instead of `Array` in the annotation",
        "If you do need to add items later, keep `Array`.",
    ] {
        assert!(
            lint.what_instead_template.contains(shared),
            "lint lacks: {shared}"
        );
        assert!(
            hover
                .hover_what_instead
                .expect("the hint domain has its own hover WHAT INSTEAD")
                .contains(shared),
            "hover lacks: {shared}"
        );
    }
}
