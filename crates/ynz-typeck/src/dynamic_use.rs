use ynz_ast::nodes::{ReceiverKind, Type as AstType};
use ynz_diagnostics::{Diagnostic, SourceSpan};

use crate::shapes::{ContractSigDef, SelfUse, ShapeTable};
use crate::types::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicPlace {
    Parameter,
    Local,
    ReturnType,
    ShapeField,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Enclosure {
    Written,
    ArrayItem,
    Maybe,
    MapPart,
    UnionChoice,
    Channel,
    FixedList,
    Other,
}

#[derive(Debug, PartialEq, Eq)]
enum ContractRefusal {
    SelfAfterReceiver {
        method: String,
        use_of_self: SelfUse,
    },
    GiveReceiver {
        method: String,
    },
    CanFail {
        method: String,
    },
}

pub fn shape_follows_contract(shape_table: &ShapeTable, shape: &str, contract: &str) -> bool {
    shape_table
        .get(shape)
        .map(|definition| {
            definition
                .follows
                .iter()
                .any(|followed| followed == contract)
        })
        .unwrap_or(false)
}

pub fn shape_widens_to_dynamic(shape_table: &ShapeTable, expected: &Type, actual: &Type) -> bool {
    match (expected, actual) {
        (Type::Dynamic { contract }, Type::Shape { name }) => {
            shape_follows_contract(shape_table, name, contract)
        }
        _ => false,
    }
}

pub fn dynamic_annotation_diagnostics(
    annotation: &AstType,
    place: DynamicPlace,
    shape_table: &ShapeTable,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    walk_annotation(
        annotation,
        place,
        Enclosure::Written,
        shape_table,
        &mut diagnostics,
    );
    diagnostics
}

fn walk_annotation(
    annotation: &AstType,
    place: DynamicPlace,
    enclosure: Enclosure,
    shape_table: &ShapeTable,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match annotation {
        AstType::Dynamic { contract, span } => {
            if let Some(refusal) = contract_refusal(shape_table, contract) {
                diagnostics.push(contract_refusal_diagnostic(
                    span,
                    contract,
                    &refusal,
                    shape_table,
                ));
            }
            let admitted = matches!(place, DynamicPlace::Parameter | DynamicPlace::Local)
                && matches!(enclosure, Enclosure::Written | Enclosure::ArrayItem);
            if !admitted && shape_table.contains(contract) {
                diagnostics.push(position_diagnostic(
                    span,
                    contract,
                    place,
                    enclosure,
                    shape_table,
                ));
            }
        }
        AstType::Generic { name, args, .. } => {
            let child = match (name.to_ascii_lowercase().as_str(), enclosure) {
                ("array", Enclosure::Written) => Enclosure::ArrayItem,
                ("array", _) => Enclosure::Other,
                ("map" | "mapentry", _) => Enclosure::MapPart,
                ("fixed", _) => Enclosure::FixedList,
                ("channel", _) => Enclosure::Channel,
                _ => Enclosure::Other,
            };
            for argument in args {
                walk_annotation(argument, place, child, shape_table, diagnostics);
            }
        }
        AstType::Maybe { inner, .. } => {
            walk_annotation(inner, place, Enclosure::Maybe, shape_table, diagnostics)
        }
        AstType::Union { variants, .. } => {
            for variant in variants {
                walk_annotation(
                    variant,
                    place,
                    Enclosure::UnionChoice,
                    shape_table,
                    diagnostics,
                );
            }
        }
        AstType::ErrorCapable { inner, .. } => {
            walk_annotation(inner, place, enclosure, shape_table, diagnostics)
        }
        AstType::Sensitive(inner) => {
            walk_annotation(inner, place, Enclosure::Other, shape_table, diagnostics)
        }
        AstType::AnonShape { fields, .. } => {
            for field in fields {
                walk_annotation(
                    &field.ty,
                    DynamicPlace::ShapeField,
                    Enclosure::Other,
                    shape_table,
                    diagnostics,
                );
            }
        }
        _ => {}
    }
}

fn contract_refusal(shape_table: &ShapeTable, contract: &str) -> Option<ContractRefusal> {
    let definition = shape_table.get(contract)?;
    let first_refusal = |sig: &ContractSigDef| {
        if let Some(use_of_self) = &sig.self_use {
            Some(ContractRefusal::SelfAfterReceiver {
                method: sig.name.clone(),
                use_of_self: use_of_self.clone(),
            })
        } else if sig.receiver == Some(ReceiverKind::Give) {
            Some(ContractRefusal::GiveReceiver {
                method: sig.name.clone(),
            })
        } else if matches!(sig.ret_ty, Type::ErrorsCapable { .. }) {
            Some(ContractRefusal::CanFail {
                method: sig.name.clone(),
            })
        } else {
            None
        }
    };
    definition.contract_sigs.iter().find_map(first_refusal)
}

fn followers_of(shape_table: &ShapeTable, contract: &str) -> Vec<String> {
    let mut followers: Vec<String> = shape_table
        .shapes
        .values()
        .filter(|definition| {
            definition
                .follows
                .iter()
                .any(|followed| followed == contract)
        })
        .map(|definition| definition.name.clone())
        .collect();
    followers.sort();
    followers
}

fn example_kinds(shape_table: &ShapeTable, contract: &str) -> (String, String) {
    let followers = followers_of(shape_table, contract);
    match followers.as_slice() {
        [first, second, ..] => (first.clone(), second.clone()),
        _ => ("one kind".to_string(), "another kind".to_string()),
    }
}

fn contract_refusal_diagnostic(
    span: &SourceSpan,
    contract: &str,
    refusal: &ContractRefusal,
    shape_table: &ShapeTable,
) -> Diagnostic {
    match refusal {
        ContractRefusal::SelfAfterReceiver {
            method,
            use_of_self,
        } => {
            let (first, second) = example_kinds(shape_table, contract);
            let how_self_is_used = match use_of_self {
                SelfUse::Parameter { name } => format!("takes `{name}: Self`"),
                SelfUse::ReturnValue => "gives back a `Self`".to_string(),
            };
            Diagnostic::error(
                span.clone(),
                format!(
                    "`dynamic {contract}` can't be used, because `{method}` {how_self_is_used}, \
                     and `Self` means \"the very same kind of value as the first one\"."
                ),
                format!(
                    "Write a function that works on one kind of value at a time, and keep one \
                     kind in each list: `function findMax<T follows {contract}>(share items: \
                     Array<T>) -> Maybe<T>`. To keep different kinds in one list, use a contract \
                     that never writes `Self` after the first parameter."
                ),
                format!(
                    "Values behind `dynamic {contract}` can be different kinds, such as `{first}` \
                     and `{second}`, and `{method}` has no way to match a `{first}` with a \
                     `{second}`. A function written like `findMax` is made again for each kind, \
                     so both values are always the same kind."
                ),
            )
        }
        ContractRefusal::GiveReceiver { method } => Diagnostic::error(
            span.clone(),
            format!(
                "`dynamic {contract}` can't be used yet, because `{method}` is written with \
                 `give self`."
            ),
            format!(
                "Change `{method}` to `share self` or `lend self`, or call `{method}` on the \
                 kind itself. Using `give self` through `dynamic` ships in a later version."
            ),
            "`give self` uses the value up, and Yinz can't yet keep track of a `dynamic` value \
             that has been used up, so it stops you here instead of risking a crash.",
        ),
        ContractRefusal::CanFail { method } => Diagnostic::error(
            span.clone(),
            format!(
                "`dynamic {contract}` can't be used yet, because `{method}` can fail (it is \
                 written with `errors`)."
            ),
            format!(
                "Return a `Maybe` when having no answer is normal, or call `{method}` on the \
                 kind itself. A function that can fail, called through `dynamic`, ships in a \
                 later version."
            ),
            "Yinz can't yet pass a failure back through a call on a `dynamic` value, so it \
             stops you here instead of losing the failure.",
        ),
    }
}

fn position_diagnostic(
    span: &SourceSpan,
    contract: &str,
    place: DynamicPlace,
    enclosure: Enclosure,
    shape_table: &ShapeTable,
) -> Diagnostic {
    let followers = followers_of(shape_table, contract);
    let example_kind = followers
        .first()
        .cloned()
        .unwrap_or_else(|| "the kind itself".to_string());
    if place == DynamicPlace::ReturnType {
        return Diagnostic::error(
            span.clone(),
            format!("A `dynamic {contract}` can't be handed back from a function yet."),
            format!(
                "Hand back the kind itself (for example `-> {example_kind}`), or keep the \
                 `dynamic {contract}` as something the function receives, a local value, or an \
                 item in an `Array`. Handing one back ships in a later version."
            ),
            "A `dynamic` value only lives inside the function that created it, so there would be \
             nothing left to hand back once that function ends.",
        );
    }
    let where_written = match (place, enclosure) {
        (DynamicPlace::ShapeField, _) => "stored in a field of a shape",
        (_, Enclosure::Maybe) => "stored inside a `Maybe`",
        (_, Enclosure::MapPart) => "used as a `Map` key or value",
        (_, Enclosure::UnionChoice) => "used as one choice of a union (`A | B`)",
        (_, Enclosure::Channel) => "sent through a channel",
        (_, Enclosure::FixedList) => "kept in a `Fixed` list",
        _ => "used in this place",
    };
    Diagnostic::error(
        span.clone(),
        format!("A `dynamic {contract}` can't be {where_written} yet."),
        format!(
            "Keep it as something a function receives, a local value, or an item in an `Array`, \
             or store the kind itself (for example `{example_kind}`). Using it here ships in a \
             later version."
        ),
        "Yinz can only look after a `dynamic` value in those three places so far, so it stops \
         you here instead of risking a crash.",
    )
}

pub fn dynamic_not_followed_diagnostic(
    span: &SourceSpan,
    shape: &str,
    contract: &str,
    what_is_stored: &str,
) -> Diagnostic {
    Diagnostic::error(
        span.clone(),
        format!("`{shape}` can't be {what_is_stored} as a `dynamic {contract}`, because it doesn't follow `{contract}`."),
        format!(
            "Add `follows {contract}` to `shape {shape}`, and write the functions `{contract}` \
             lists for it."
        ),
        format!(
            "A `dynamic {contract}` only holds kinds that have promised to have the functions \
             `{contract}` lists, so every call on it finds a function to run."
        ),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DynamicWidening {
    pub shape: String,
    pub contract: String,
}
