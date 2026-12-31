use std::collections::HashSet;

use ynz_ast::nodes::{Block, Expr, FunctionDecl, Stmt, Type as AstType};
use ynz_diagnostics::SourceSpan;

use crate::release_plan::{nested_blocks, stmt_own_exprs};
use crate::string_ownership::children;

const METHODS_A_FIXED_LIST_FOLLOWS: [&str; 5] = ["count", "get", "first", "last", "set"];

#[derive(Clone, Debug, PartialEq)]
pub struct PromotedArrayLet {
    pub name: String,
    pub let_span: SourceSpan,
    pub name_span: SourceSpan,
    pub array_keyword_span: SourceSpan,
    pub length: usize,
}

pub fn promoted_array_lets_of_function(function: &FunctionDecl) -> Vec<PromotedArrayLet> {
    if function.generics.is_empty() {
        promoted_array_lets(&function.body)
    } else {
        Vec::new()
    }
}

pub fn promoted_array_lets(body: &Block) -> Vec<PromotedArrayLet> {
    let mut candidates = Vec::new();
    let mut unfollowable_names = HashSet::new();
    visit_block(body, &mut candidates, &mut unfollowable_names);
    candidates
        .into_iter()
        .filter(|(name, _)| !unfollowable_names.contains(name))
        .map(|(_, promoted)| promoted)
        .collect()
}

fn visit_block(
    block: &Block,
    candidates: &mut Vec<(String, PromotedArrayLet)>,
    unfollowable_names: &mut HashSet<String>,
) {
    for stmt in &block.stmts {
        visit_stmt(stmt, candidates, unfollowable_names);
        for nested in nested_blocks(stmt) {
            visit_block(nested, candidates, unfollowable_names);
        }
    }
}

fn visit_stmt(
    stmt: &Stmt,
    candidates: &mut Vec<(String, PromotedArrayLet)>,
    unfollowable_names: &mut HashSet<String>,
) {
    match stmt {
        Stmt::Let {
            name,
            name_span,
            ty: Some(annotation),
            value: Expr::ArrayLit { elements, .. },
            span,
            ..
        } if !elements.is_empty() => {
            if let Some(array_keyword_span) = scalar_array_keyword_span(annotation) {
                candidates.push((
                    name.clone(),
                    PromotedArrayLet {
                        name: name.clone(),
                        let_span: span.clone(),
                        name_span: name_span.clone(),
                        array_keyword_span,
                        length: elements.len(),
                    },
                ));
            }
        }
        Stmt::Assign { target, .. } => {
            unfollowable_names.insert(target.clone());
        }
        Stmt::For {
            iter: Expr::Ident(..),
            ..
        } => return,
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } if matches!(receiver.as_ref(), Expr::Ident(..)) => {
            note_unfollowable_uses(index, unfollowable_names);
            note_unfollowable_uses(value, unfollowable_names);
            return;
        }
        _ => {}
    }
    for expr in stmt_own_exprs(stmt) {
        note_unfollowable_uses(expr, unfollowable_names);
    }
}

fn scalar_array_keyword_span(annotation: &AstType) -> Option<SourceSpan> {
    let AstType::Generic {
        name,
        name_span,
        args,
        ..
    } = annotation
    else {
        return None;
    };
    let is_scalar_array = name == "Array"
        && matches!(
            args.as_slice(),
            [AstType::Int | AstType::Float | AstType::Bool]
        );
    is_scalar_array.then(|| name_span.clone())
}

fn note_unfollowable_uses(expr: &Expr, unfollowable_names: &mut HashSet<String>) {
    match expr {
        Expr::Ident(name, _) => {
            unfollowable_names.insert(name.clone());
        }
        Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } if matches!(receiver.as_ref(), Expr::Ident(..))
            && METHODS_A_FIXED_LIST_FOLLOWS.contains(&method.as_str()) =>
        {
            for arg in args {
                note_unfollowable_uses(arg, unfollowable_names);
            }
        }
        Expr::IndexAccess {
            receiver, index, ..
        } if matches!(receiver.as_ref(), Expr::Ident(..)) => {
            note_unfollowable_uses(index, unfollowable_names);
        }
        _ => {
            for child in children(expr) {
                note_unfollowable_uses(child, unfollowable_names);
            }
        }
    }
}
