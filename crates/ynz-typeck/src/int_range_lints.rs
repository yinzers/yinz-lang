use std::collections::HashMap;

use ynz_diagnostics::{Diagnostic, SourceSpan};

use crate::int_ranges::{FunctionProofs, IntRangeFacts};

pub const INT_OVERFLOW_CHECKS_REMOVED: &str = "int-overflow-checks-removed";

const LONGEST_QUOTED_CALCULATION: usize = 60;
const CALCULATION_WHEN_NOT_QUOTABLE: &str = "a calculation";

pub fn removed_check_lints(
    facts: &IntRangeFacts,
    file_path: &str,
    source_text: &str,
) -> Vec<Diagnostic> {
    facts
        .functions_taught_by_loop_limit
        .iter()
        .map(|function| removed_check_lint(function, file_path, source_text))
        .collect()
}

fn removed_check_lint(function: &FunctionProofs, file_path: &str, source_text: &str) -> Diagnostic {
    let first_removed = SourceSpan::new(
        file_path,
        function.first_removed_start,
        function.first_removed_end,
    );
    let described = describe_removed_checks(function, source_text);
    let vars: HashMap<&str, &str> = HashMap::from([
        ("described", described.as_str()),
        ("function", function.function_name.as_str()),
    ]);
    crate::lints::lint_diagnostic(INT_OVERFLOW_CHECKS_REMOVED, first_removed, &vars).unwrap_or_else(
        || {
            panic!(
                "[[lint_rule]] `{INT_OVERFLOW_CHECKS_REMOVED}` missing from \
                 registry/features.toml: the firing site and the registry drifted"
            )
        },
    )
}

fn describe_removed_checks(function: &FunctionProofs, source_text: &str) -> String {
    let first = quotable_calculation(function, source_text);
    match function.removed_checks {
        0 | 1 => first,
        2 => format!("{first} and 1 other calculation"),
        others => format!("{first} and {} other calculations", others - 1),
    }
}

fn quotable_calculation(function: &FunctionProofs, source_text: &str) -> String {
    let quoted = source_text
        .get(function.first_removed_start..)
        .and_then(|from_start| {
            let length = function.first_removed_end - function.first_removed_start;
            closing_parentheses_end(from_start, length)
        })
        .map(|end| &source_text[function.first_removed_start..function.first_removed_start + end])
        .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|text| !text.is_empty() && text.chars().count() <= LONGEST_QUOTED_CALCULATION);
    match quoted {
        Some(text) => format!("`{text}`"),
        None => CALCULATION_WHEN_NOT_QUOTABLE.to_string(),
    }
}

fn closing_parentheses_end(from_start: &str, length: usize) -> Option<usize> {
    let calculation = from_start.get(..length)?;
    let mut unclosed = 0usize;
    for character in calculation.chars() {
        match character {
            '(' => unclosed += 1,
            ')' => unclosed = unclosed.checked_sub(1)?,
            _ => {}
        }
    }
    let mut end = length;
    for character in from_start.get(length..)?.chars() {
        if unclosed == 0 {
            break;
        }
        match character {
            ')' => unclosed -= 1,
            character if character.is_whitespace() => {}
            _ => return None,
        }
        end += character.len_utf8();
    }
    (unclosed == 0).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proofs(removed_checks: usize, start: usize, end: usize) -> FunctionProofs {
        FunctionProofs {
            function_name: "entrypoint".to_string(),
            removed_checks,
            first_removed_start: start,
            first_removed_end: end,
            ..FunctionProofs::default()
        }
    }

    #[test]
    fn what_names_the_first_calculation_and_counts_the_others() {
        let source = "let total = acc + (i % 7)";
        let function = proofs(3, 12, 25);
        assert_eq!(
            describe_removed_checks(&function, source),
            "`acc + (i % 7)` and 2 other calculations"
        );
    }

    #[test]
    fn what_uses_singular_for_one_other_calculation() {
        let function = proofs(2, 0, 5);
        assert_eq!(
            describe_removed_checks(&function, "x + 1 + 2"),
            "`x + 1` and 1 other calculation"
        );
    }

    #[test]
    fn what_falls_back_to_a_calculation_when_the_span_is_not_quotable() {
        let function = proofs(1, 4, 400);
        assert_eq!(describe_removed_checks(&function, "x + 1"), "a calculation");
    }

    #[test]
    fn what_includes_the_closing_parenthesis_the_span_leaves_out() {
        let function = proofs(1, 0, 12);
        assert_eq!(
            describe_removed_checks(&function, "acc + (i % 7) + 1"),
            "`acc + (i % 7)`"
        );
    }

    #[test]
    fn what_falls_back_when_the_parentheses_cannot_be_balanced() {
        let function = proofs(1, 0, 5);
        assert_eq!(
            describe_removed_checks(&function, "(a + b"),
            "a calculation"
        );
    }

    #[test]
    fn what_joins_a_calculation_written_over_several_lines() {
        let function = proofs(1, 0, 9);
        assert_eq!(describe_removed_checks(&function, "a +\n    b"), "`a + b`");
    }
}
