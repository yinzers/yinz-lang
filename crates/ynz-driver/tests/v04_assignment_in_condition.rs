mod support;

use support::compile;

fn assert_exactly_one_teaching_error(fixture_name: &str, keyword: &str) {
    let compiled = compile(fixture_name);
    assert!(!compiled.success, "{fixture_name} must be refused");
    assert_eq!(
        compiled.diagnostics.matches("Error:").count(),
        1,
        "{fixture_name}: the build must print one error and nothing after it:\n{}",
        compiled.diagnostics
    );
    assert!(
        compiled
            .diagnostics
            .contains(&format!("This `{keyword}` condition uses `=`")),
        "{fixture_name}:\n{}",
        compiled.diagnostics
    );
    assert!(
        compiled
            .diagnostics
            .contains("change `score = ...` into `score == ...`"),
        "{fixture_name}:\n{}",
        compiled.diagnostics
    );
}

#[test]
fn medium_assignment_in_an_if_condition_builds_to_exactly_one_error() {
    assert_exactly_one_teaching_error("v0_4_assignment_in_if.ynz", "if");
}

#[test]
fn medium_assignment_in_a_while_condition_builds_to_exactly_one_error() {
    assert_exactly_one_teaching_error("v0_4_assignment_in_while.ynz", "while");
}
