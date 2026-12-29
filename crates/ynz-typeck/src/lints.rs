use std::collections::HashMap;

use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity, SourceSpan};
use ynz_registry::LintRuleEntry;

pub fn effective_severity(rule: &LintRuleEntry) -> Severity {
    severity_for_registry_value(rule.severity)
}

pub fn severity_for_registry_value(registry_severity: &str) -> Severity {
    match registry_severity {
        "error" => Severity::Error,
        "warning" => Severity::Warning,
        _ => Severity::Suggestion,
    }
}

pub fn lint_diagnostic(
    rule_name: &str,
    span: SourceSpan,
    vars: &HashMap<&str, &str>,
) -> Option<Diagnostic> {
    let entry = ynz_registry::lint_rule_lookup(rule_name)?;
    let (what, what_instead, why) = ynz_registry::lint_rule_diagnostic_parts(rule_name, vars)?;
    Some(
        Diagnostic::new(effective_severity(entry), span, what, what_instead, why)
            .with_kind(DiagnosticKind::LintRule { rule: entry.name }),
    )
}
