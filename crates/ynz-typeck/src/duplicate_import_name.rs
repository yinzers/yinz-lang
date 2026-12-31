use std::collections::{HashMap, HashSet};

use ynz_diagnostics::{Diagnostic, SourceSpan};

use crate::lints::lint_diagnostic;

const DUPLICATE_IMPORT_NAME: &str = "duplicate-import-name";

pub(crate) enum DuplicateImport<'a> {
    Named { exported: &'a str },
    Namespace,
}

pub(crate) fn duplicate_import_name_error(
    span: SourceSpan,
    local: &str,
    module: &str,
    duplicate: DuplicateImport,
    bound_names: &HashSet<String>,
) -> Diagnostic {
    let new_name = first_unbound_name(local, bound_names);
    let replacement = match duplicate {
        DuplicateImport::Named { exported } => {
            format!("import {{ {exported} as {new_name} }} from `{module}`")
        }
        DuplicateImport::Namespace => format!("import {new_name} from `{module}`"),
    };
    let vars = HashMap::from([
        ("name", local),
        ("new_name", new_name.as_str()),
        ("replacement", replacement.as_str()),
    ]);
    lint_diagnostic(DUPLICATE_IMPORT_NAME, span, &vars).unwrap_or_else(|| {
        panic!(
            "[[lint_rule]] `{DUPLICATE_IMPORT_NAME}` missing from registry/features.toml — \
             the firing site and the registry drifted"
        )
    })
}

fn first_unbound_name(local: &str, bound_names: &HashSet<String>) -> String {
    (2..)
        .map(|suffix| format!("{local}{suffix}"))
        .find(|candidate| !bound_names.contains(candidate))
        .expect("an unbound numbered name always exists")
}
