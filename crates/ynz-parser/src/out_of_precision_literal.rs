use std::collections::HashMap;

use ynz_diagnostics::{lint_rule::lint_diagnostic, Diagnostic, SourceSpan};

const OUT_OF_PRECISION_LITERAL: &str = "out-of-precision-literal";
const LARGEST_PRECISION: i64 = 4096;
const DEFAULT_PRECISION: i64 = 34;

pub(crate) fn out_of_precision_literal_error(
    span: SourceSpan,
    written_precision: i64,
) -> Diagnostic {
    let suggested_precision = if written_precision > LARGEST_PRECISION {
        LARGEST_PRECISION
    } else {
        DEFAULT_PRECISION
    };
    let written = written_precision.to_string();
    let suggested = suggested_precision.to_string();
    let vars = HashMap::from([
        ("written", written.as_str()),
        ("suggested", suggested.as_str()),
    ]);
    lint_diagnostic(OUT_OF_PRECISION_LITERAL, span, &vars).unwrap_or_else(|| {
        panic!(
            "[[lint_rule]] `{OUT_OF_PRECISION_LITERAL}` missing from registry/features.toml — \
             the firing site and the registry drifted"
        )
    })
}
