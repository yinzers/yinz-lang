use std::collections::HashMap;

use ynz_diagnostics::{Diagnostic, SourceSpan};

const LARGE_BACKGROUND_COPY: &str = "large-background-copy";

pub(crate) fn diagnostic(span: &SourceSpan, bytes: usize, reason: &str, fix: &str) -> Diagnostic {
    let bytes = bytes.to_string();
    let vars = HashMap::from([("bytes", bytes.as_str()), ("reason", reason), ("fix", fix)]);
    crate::lints::lint_diagnostic(LARGE_BACKGROUND_COPY, span.clone(), &vars).unwrap_or_else(|| {
        panic!(
            "[[lint_rule]] `{LARGE_BACKGROUND_COPY}` missing from registry/features.toml — the firing site and the registry drifted"
        )
    })
}
