use std::collections::HashMap;

use ynz_ast::nodes::Expr;
use ynz_diagnostics::Diagnostic;

use crate::{lints::lint_diagnostic, types::Type};

const OUT_OF_BOUNDS_LITERAL: &str = "out-of-bounds-literal";

struct KnownLength {
    length: usize,
    container: &'static str,
    units: &'static str,
    one_unit: &'static str,
    empty_advice: &'static str,
}

fn known_length(receiver_type: &Type, known_text_length: Option<usize>) -> Option<KnownLength> {
    match receiver_type {
        Type::BuiltinFixed { size, .. } => Some(KnownLength {
            length: size.known()?,
            container: "list",
            units: "items",
            one_unit: "an item",
            empty_advice:
                "the list is empty, so no index fits: add items to it, or remove this access",
        }),
        Type::String => Some(KnownLength {
            length: known_text_length?,
            container: "string",
            units: "characters",
            one_unit: "a character",
            empty_advice: "the string is empty, so no index fits: remove this access",
        }),
        _ => None,
    }
}

pub(crate) fn out_of_bounds_literal_error(
    receiver_type: &Type,
    known_text_length: Option<usize>,
    index: &Expr,
) -> Option<Diagnostic> {
    let KnownLength {
        length,
        container,
        units,
        one_unit,
        empty_advice,
    } = known_length(receiver_type, known_text_length)?;
    let Expr::IntLit(literal_index, index_span) = index else {
        return None;
    };
    if usize::try_from(*literal_index).is_ok_and(|position| position < length) {
        return None;
    }
    let index_text = literal_index.to_string();
    let length_text = length.to_string();
    let valid_indexes = match length {
        0 => empty_advice.to_string(),
        _ => format!("`0` to `{}`", length - 1),
    };
    let vars = HashMap::from([
        ("index", index_text.as_str()),
        ("length", length_text.as_str()),
        ("valid_indexes", valid_indexes.as_str()),
        ("container", container),
        ("units", units),
        ("one_unit", one_unit),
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
