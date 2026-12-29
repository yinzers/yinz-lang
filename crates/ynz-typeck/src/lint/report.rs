use std::collections::HashMap;

use ynz_diagnostics::{Diagnostic, SourceSpan};

pub(super) fn rule_diagnostic(
    rule: &str,
    span: &SourceSpan,
    vars: &HashMap<&str, &str>,
) -> Diagnostic {
    match crate::lints::lint_diagnostic(rule, span.clone(), vars) {
        Some(diagnostic) => diagnostic,
        None => Diagnostic::error(
            span.clone(),
            format!("The compiler tried to report the lint rule `{rule}`, which it does not have."),
            "This is a compiler bug. Please report it with the source file attached.",
            "Every lint rule the compiler can report is listed once in its rule list, and this one was reported without being listed.",
        ),
    }
}
