use crate::check::is_envelope_union;
use crate::cpu_admission;
use crate::types::{is_bignum, FixedLength, Type, DECIMAL128_MAX_PRECISION};
use ynz_ast::nodes::{Block, Expr};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameHome {
    Int,
    Float,
    Bool,
    Options,
    Decimal128,
    ErrorsDecimal128,
    ErrorsUnion(Vec<Type>),
    ErrorsMaybeUnion(Vec<Type>),
    ErrorsFixed { elem: Type, count: usize },
    ErrorsPlainWord,
    ErrorsOther,
    Shape(String),
    Fixed { elem: Type, count: usize },
    Maybe(Type),
    MaybeUnion(Vec<Type>),
    Union(Vec<Type>),
    Pointer,
    Unsized,
    Other,
}

pub fn frame_home(ty: &Type) -> FrameHome {
    match ty {
        Type::Int => FrameHome::Int,
        Type::Float => FrameHome::Float,
        Type::Bool => FrameHome::Bool,
        Type::Options { .. } => FrameHome::Options,
        Type::Number { precision } if *precision <= DECIMAL128_MAX_PRECISION => {
            FrameHome::Decimal128
        }
        Type::ErrorsCapable { inner } => errors_home(inner),
        Type::Shape { name } => FrameHome::Shape(name.clone()),
        Type::BuiltinFixed {
            elem,
            size: FixedLength::Known(count),
        } => FrameHome::Fixed {
            elem: elem.as_ref().clone(),
            count: *count,
        },
        Type::BuiltinFixed { .. } => FrameHome::Unsized,
        Type::Maybe { inner } => match inner.as_ref() {
            Type::Union { variants } if is_envelope_union(inner) => {
                FrameHome::MaybeUnion(variants.clone())
            }
            payload => FrameHome::Maybe(payload.clone()),
        },
        Type::Union { variants } if is_envelope_union(ty) => FrameHome::Union(variants.clone()),
        Type::String | Type::BuiltinArray { .. } | Type::BuiltinMap { .. } => FrameHome::Pointer,
        _ => FrameHome::Other,
    }
}

fn errors_home(inner: &Type) -> FrameHome {
    match inner {
        Type::Number { precision } if *precision <= DECIMAL128_MAX_PRECISION => {
            FrameHome::ErrorsDecimal128
        }
        Type::Union { variants } if is_envelope_union(inner) => {
            FrameHome::ErrorsUnion(variants.clone())
        }
        Type::BuiltinFixed {
            elem,
            size: FixedLength::Known(count),
        } => FrameHome::ErrorsFixed {
            elem: elem.as_ref().clone(),
            count: *count,
        },
        Type::Maybe { inner: payload } => match payload.as_ref() {
            Type::Union { variants } if is_envelope_union(payload) => {
                FrameHome::ErrorsMaybeUnion(variants.clone())
            }
            _ if errors_ok_is_plain_word(inner) => FrameHome::ErrorsPlainWord,
            _ => FrameHome::ErrorsOther,
        },
        plain if errors_ok_is_plain_word(plain) => FrameHome::ErrorsPlainWord,
        _ => FrameHome::ErrorsOther,
    }
}

pub fn errors_ok_is_plain_word(inner: &Type) -> bool {
    match inner {
        Type::String
        | Type::BuiltinArray { .. }
        | Type::BuiltinMap { .. }
        | Type::Shape { .. }
        | Type::Nothing
        | Type::Int
        | Type::Float
        | Type::Bool
        | Type::Options { .. } => true,
        Type::Number { .. } => is_bignum(inner),
        Type::Maybe { inner: payload } => matches!(
            payload.as_ref(),
            Type::String | Type::Int | Type::Float | Type::Bool | Type::Shape { .. }
        ),
        _ => false,
    }
}

impl FrameHome {
    pub fn stages_an_argument(&self) -> bool {
        matches!(
            self,
            FrameHome::Shape(_)
                | FrameHome::Decimal128
                | FrameHome::Maybe(_)
                | FrameHome::MaybeUnion(_)
                | FrameHome::Fixed { .. }
        )
    }
}

pub const FOR_INDEX_SLOT_PREFIX: &str = "__ynz_for_idx_";
pub const FOR_COLLECTION_SLOT_PREFIX: &str = "__ynz_for_coll_";
pub const FOR_REMOVALS_SLOT_PREFIX: &str = "__ynz_for_removals_";
pub const FOR_TAKEN_SLOT_PREFIX: &str = "__ynz_for_taken_";
pub const FOR_CELL_SLOT_PREFIX: &str = "__ynz_for_cell_";
pub const ARC_TRANSIENT_SLOT_PREFIX: &str = "__ynz_arc_";

pub fn arc_transient_name(group: u32) -> String {
    format!("{ARC_TRANSIENT_SLOT_PREFIX}{group}")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WalkedPlace {
    Binding(String),
    Field(Vec<String>),
}

pub fn assigned_walked_place(iter: &Expr, body: &Block) -> Option<WalkedPlace> {
    match iter {
        Expr::Ident(name, _) => body
            .stmts
            .iter()
            .any(|stmt| cpu_admission::stmt_assigns_name(stmt, name))
            .then(|| WalkedPlace::Binding(name.clone())),
        Expr::FieldAccess { .. } => {
            let path = cpu_admission::place_path(iter)?;
            body.stmts
                .iter()
                .any(|stmt| cpu_admission::stmt_assigns_field_path(stmt, &path))
                .then(|| WalkedPlace::Field(path.into_iter().map(str::to_string).collect()))
        }
        _ => None,
    }
}

pub fn suspending_for_slot_names(
    loop_number: usize,
    iter: &Expr,
    body: &Block,
    iter_ty: Option<&Type>,
) -> Vec<String> {
    let mut names = vec![format!("{FOR_INDEX_SLOT_PREFIX}{loop_number}")];
    if !matches!(
        iter_ty,
        Some(Type::BuiltinArray { .. } | Type::BuiltinMap { .. })
    ) {
        return names;
    }
    names.push(format!("{FOR_COLLECTION_SLOT_PREFIX}{loop_number}"));
    names.push(format!("{FOR_REMOVALS_SLOT_PREFIX}{loop_number}"));
    match assigned_walked_place(iter, body) {
        None => {}
        Some(WalkedPlace::Binding(_)) => {
            names.push(format!("{FOR_TAKEN_SLOT_PREFIX}{loop_number}"));
        }
        Some(WalkedPlace::Field(_)) => {
            names.push(format!("{FOR_TAKEN_SLOT_PREFIX}{loop_number}"));
            names.push(format!("{FOR_CELL_SLOT_PREFIX}{loop_number}"));
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn maybe_of(inner: Type) -> Type {
        Type::Maybe {
            inner: Box::new(inner),
        }
    }

    fn errors_of(inner: Type) -> Type {
        Type::ErrorsCapable {
            inner: Box::new(inner),
        }
    }

    #[test]
    fn high_frame_home_classifies_every_kind_f1_f2_556() {
        let figure = Type::Union {
            variants: vec![
                Type::Shape {
                    name: "Circle".into(),
                },
                Type::Shape {
                    name: "Square".into(),
                },
            ],
        };
        let figure_variants = vec![
            Type::Shape {
                name: "Circle".into(),
            },
            Type::Shape {
                name: "Square".into(),
            },
        ];
        let table = [
            (Type::Int, FrameHome::Int, false),
            (Type::Float, FrameHome::Float, false),
            (Type::Bool, FrameHome::Bool, false),
            (
                Type::Options {
                    name: "Status".into(),
                },
                FrameHome::Options,
                false,
            ),
            (Type::String, FrameHome::Pointer, false),
            (Type::Number { precision: 34 }, FrameHome::Decimal128, true),
            (Type::Number { precision: 35 }, FrameHome::Other, false),
            (
                Type::Shape { name: "P".into() },
                FrameHome::Shape("P".into()),
                true,
            ),
            (
                Type::BuiltinFixed {
                    elem: Box::new(Type::Int),
                    size: FixedLength::Known(3),
                },
                FrameHome::Fixed {
                    elem: Type::Int,
                    count: 3,
                },
                true,
            ),
            (
                Type::BuiltinFixed {
                    elem: Box::new(Type::Int),
                    size: FixedLength::Unknown,
                },
                FrameHome::Unsized,
                false,
            ),
            (
                Type::BuiltinArray {
                    elem: Box::new(Type::Int),
                },
                FrameHome::Pointer,
                false,
            ),
            (
                errors_of(Type::Number { precision: 34 }),
                FrameHome::ErrorsDecimal128,
                false,
            ),
            (errors_of(Type::String), FrameHome::ErrorsPlainWord, false),
            (
                errors_of(Type::Number { precision: 35 }),
                FrameHome::ErrorsPlainWord,
                false,
            ),
            (
                errors_of(figure.clone()),
                FrameHome::ErrorsUnion(figure_variants.clone()),
                false,
            ),
            (
                errors_of(maybe_of(figure.clone())),
                FrameHome::ErrorsMaybeUnion(figure_variants.clone()),
                false,
            ),
            (
                errors_of(Type::BuiltinFixed {
                    elem: Box::new(Type::Int),
                    size: FixedLength::Known(3),
                }),
                FrameHome::ErrorsFixed {
                    elem: Type::Int,
                    count: 3,
                },
                false,
            ),
            (maybe_of(Type::String), FrameHome::Maybe(Type::String), true),
            (
                maybe_of(figure.clone()),
                FrameHome::MaybeUnion(vec![
                    Type::Shape {
                        name: "Circle".into(),
                    },
                    Type::Shape {
                        name: "Square".into(),
                    },
                ]),
                true,
            ),
        ];
        for (ty, home, stages) in table {
            let found = frame_home(&ty);
            assert_eq!(found, home, "home of {ty:?}");
            assert_eq!(found.stages_an_argument(), stages, "staging of {ty:?}");
        }
    }
}
