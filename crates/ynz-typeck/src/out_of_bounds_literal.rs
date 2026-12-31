use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::Expr;
use ynz_diagnostics::Diagnostic;

use crate::{lints::lint_diagnostic, types::Type};

const OUT_OF_BOUNDS_LITERAL: &str = "out-of-bounds-literal";

#[derive(Clone, Copy)]
pub(crate) enum IndexAccessKind {
    Read,
    Write,
}

pub(crate) fn out_of_bounds_literal_error(
    receiver_type: &Type,
    receiver: &Expr,
    index: &Expr,
    access: IndexAccessKind,
    promoted_array_names: &HashSet<String>,
) -> Option<Diagnostic> {
    if matches!(receiver, Expr::Ident(name, _) if promoted_array_names.contains(name)) {
        return None;
    }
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
    let consequence = match access {
        IndexAccessKind::Read => "a read gives `none` every time",
        IndexAccessKind::Write => "a write stops the program",
    };
    let vars = HashMap::from([
        ("index", index_text.as_str()),
        ("length", length_text.as_str()),
        ("valid_indexes", valid_indexes.as_str()),
        ("consequence", consequence),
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
