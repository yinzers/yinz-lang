use std::collections::HashMap;

use ynz_ast::nodes::Expr;
use ynz_diagnostics::Diagnostic;

use crate::{lints::lint_diagnostic, types::Type};

const OUT_OF_BOUNDS_LITERAL: &str = "out-of-bounds-literal";

pub(crate) fn out_of_bounds_literal_error(
    receiver_type: &Type,
    index: &Expr,
) -> Option<Diagnostic> {
    let Type::BuiltinFixed { size, .. } = receiver_type else {
        return None;
    };
    let length = size.known()?;
    let Expr::IntLit(literal_index, index_span) = index else {
        return None;
    };
    if usize::try_from(*literal_index).is_ok_and(|position| position < length) {
        return None;
    }
    let index_text = literal_index.to_string();
    let length_text = length.to_string();
    let valid_indexes = match length {
        0 => "the list is empty, so no index fits: add items to it, or remove this access"
            .to_string(),
        _ => format!("`0` to `{}`", length - 1),
    };
    let vars = HashMap::from([
        ("index", index_text.as_str()),
        ("length", length_text.as_str()),
        ("valid_indexes", valid_indexes.as_str()),
    ]);
    Some(
        lint_diagnostic(OUT_OF_BOUNDS_LITERAL, index_span.clone(), &vars).unwrap_or_else(|| {
            panic!(
                "[[lint_rule]] `{OUT_OF_BOUNDS_LITERAL}` missing from registry/features.toml — \
                 the firing site and the registry drifted"
            )
        }),
    )
}
