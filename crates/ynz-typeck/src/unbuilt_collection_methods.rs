use ynz_diagnostics::{Diagnostic, SourceSpan};
use ynz_registry::PrimitiveIntrinsicEntry;

use crate::types::{type_name, Type};

pub fn registry_receiver_name(receiver: &Type) -> Option<&'static str> {
    match receiver {
        Type::BuiltinArray { .. } => Some("Array"),
        Type::BuiltinFixed { .. } => Some("Fixed"),
        Type::BuiltinMap { .. } => Some("Map"),
        _ => None,
    }
}

pub fn unbuilt_collection_method(
    receiver: &Type,
    method: &str,
) -> Option<&'static PrimitiveIntrinsicEntry> {
    let receiver_name = registry_receiver_name(receiver)?;
    ynz_registry::primitive_intrinsic_methods(receiver_name, method).find(|entry| !entry.built)
}

pub fn unbuilt_collection_method_diagnostic(
    method_span: &SourceSpan,
    receiver: &Type,
    entry: &PrimitiveIntrinsicEntry,
) -> Diagnostic {
    let receiver_text = type_name(receiver);
    let method = entry.name;
    let instead_sentence = entry
        .not_built_instead
        .expect("the registry build rejects built = false without not_built_instead");
    let what_instead = match entry.not_built_example {
        Some(example) => format!("{instead_sentence} For example:\n{}", example.trim_end()),
        None => instead_sentence.to_string(),
    };
    Diagnostic::error(
        method_span.clone(),
        format!("`{method}` is not built yet on `{receiver_text}`."),
        what_instead,
        format!(
            "Yinz plans `{method}` for `{receiver_text}`, but the working version has not been written yet, \
             so a program that used it could never be turned into something you can run. \
             Stopping here tells you now, before more of your code depends on it. \
             It ships in a later version."
        ),
    )
}
