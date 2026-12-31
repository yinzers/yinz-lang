use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{Block, Expr, FunctionDecl, Stmt};

use crate::{int_loop_batching::for_each_statement, int_ranges::SpanKey, types::Type};

pub const LARGEST_TRIP_BOUND_LEFT_TO_FULL_UNROLLING: u128 = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnrolledLoop {
    pub function_name_start: usize,
    pub header_start: usize,
    pub header_end: usize,
    pub body_start: usize,
}

pub(crate) struct UnrollInputs<'a> {
    pub expr_types: &'a HashMap<SpanKey, Type>,
    pub pausing_functions: &'a HashSet<String>,
    pub batched_loops: &'a HashSet<SpanKey>,
    pub trip_bounds: &'a HashMap<SpanKey, u128>,
}

pub(crate) fn unrolled_loops_of_function(
    function: &FunctionDecl,
    inputs: &UnrollInputs,
) -> Vec<(SpanKey, UnrolledLoop)> {
    if inputs.pausing_functions.contains(&function.name) {
        return Vec::new();
    }
    let mut unrolled = Vec::new();
    for_each_statement(&function.body, &mut |statement| {
        let Some((span, header_end, body, walks_a_list)) = loop_parts(inputs, statement) else {
            return;
        };
        let span_key = (span.start, span.end);
        let has_small_trip_bound = inputs
            .trip_bounds
            .get(&span_key)
            .is_some_and(|trips| *trips <= LARGEST_TRIP_BOUND_LEFT_TO_FULL_UNROLLING);
        if inputs.batched_loops.contains(&span_key)
            || has_small_trip_bound
            || !is_call_free_block(inputs, body)
            || !(walks_a_list || block_reads_a_list_element(body))
        {
            return;
        }
        unrolled.push((
            span_key,
            UnrolledLoop {
                function_name_start: function.name_span.start,
                header_start: span.start,
                header_end,
                body_start: body.span.start,
            },
        ));
    });
    unrolled
}

fn loop_parts<'tree>(
    inputs: &UnrollInputs,
    statement: &'tree Stmt,
) -> Option<(
    &'tree ynz_diagnostics::SourceSpan,
    usize,
    &'tree Block,
    bool,
)> {
    match statement {
        Stmt::While { cond, body, span } => is_call_free_expression(inputs, cond).then(|| {
            (
                span,
                cond.span().end,
                body,
                expression_reads_a_list_element(cond),
            )
        }),
        Stmt::For {
            iter,
            body,
            span,
            destructure_pattern: None,
            map_destructure_pattern: None,
            ..
        } => {
            let walks_a_list = is_array_name(inputs, iter);
            (walks_a_list || is_range_call(inputs, iter))
                .then(|| (span, iter.span().end, body, walks_a_list))
        }
        _ => None,
    }
}

fn is_array_name(inputs: &UnrollInputs, expr: &Expr) -> bool {
    matches!(expr, Expr::Ident(..))
        && matches!(
            type_of(inputs, expr),
            Some(Type::BuiltinArray { elem })
                if matches!(elem.as_ref(), Type::Int | Type::Float | Type::Bool | Type::Shape { .. })
        )
}

fn is_range_call(inputs: &UnrollInputs, expr: &Expr) -> bool {
    let Expr::Call(call) = expr else {
        return false;
    };
    matches!(&call.callee, Expr::Ident(name, _) if name == "range")
        && (1..=2).contains(&call.args.len())
        && call
            .args
            .iter()
            .all(|argument| type_of(inputs, argument) == Some(&Type::Int))
}

fn type_of<'a>(inputs: &'a UnrollInputs, expr: &Expr) -> Option<&'a Type> {
    let span = expr.span();
    inputs.expr_types.get(&(span.start, span.end))
}

fn is_array_type(inputs: &UnrollInputs, expr: &Expr) -> bool {
    matches!(
        type_of(inputs, expr),
        Some(Type::BuiltinArray { .. } | Type::BuiltinFixed { .. })
    )
}

fn is_plain_number_or_flag(inputs: &UnrollInputs, expr: &Expr) -> bool {
    matches!(
        type_of(inputs, expr),
        Some(Type::Int | Type::Float | Type::Bool)
    )
}

fn is_call_free_block(inputs: &UnrollInputs, block: &Block) -> bool {
    block.stmts.iter().all(|statement| match statement {
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
            is_call_free_expression(inputs, value)
        }
        Stmt::If { cond, body, .. } => {
            is_call_free_expression(inputs, cond) && is_call_free_block(inputs, body)
        }
        _ => false,
    })
}

fn is_call_free_expression(inputs: &UnrollInputs, expr: &Expr) -> bool {
    if !is_plain_number_or_flag(inputs, expr) {
        return false;
    }
    match expr {
        Expr::IntLit(..) | Expr::NumberLit(..) | Expr::BoolLit(..) | Expr::Ident(..) => true,
        Expr::BinOp { lhs, rhs, .. } => {
            is_call_free_expression(inputs, lhs) && is_call_free_expression(inputs, rhs)
        }
        Expr::UnaryOp { operand, .. } => is_call_free_expression(inputs, operand),
        Expr::FieldAccess { receiver, .. } => is_field_path(receiver),
        Expr::IndexAccess {
            receiver, index, ..
        } => {
            matches!(receiver.as_ref(), Expr::Ident(..))
                && is_array_type(inputs, receiver)
                && is_call_free_expression(inputs, index)
        }
        Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } => {
            method == "count"
                && args.is_empty()
                && matches!(receiver.as_ref(), Expr::Ident(..))
                && (is_array_type(inputs, receiver)
                    || matches!(type_of(inputs, receiver), Some(Type::String)))
        }
        _ => false,
    }
}

fn block_reads_a_list_element(block: &Block) -> bool {
    block.stmts.iter().any(|statement| match statement {
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
            expression_reads_a_list_element(value)
        }
        Stmt::If { cond, body, .. } => {
            expression_reads_a_list_element(cond) || block_reads_a_list_element(body)
        }
        _ => false,
    })
}

fn expression_reads_a_list_element(expr: &Expr) -> bool {
    match expr {
        Expr::IndexAccess { .. } => true,
        Expr::BinOp { lhs, rhs, .. } => {
            expression_reads_a_list_element(lhs) || expression_reads_a_list_element(rhs)
        }
        Expr::UnaryOp { operand, .. } => expression_reads_a_list_element(operand),
        _ => false,
    }
}

fn is_field_path(receiver: &Expr) -> bool {
    match receiver {
        Expr::Ident(..) => true,
        Expr::FieldAccess { receiver, .. } => is_field_path(receiver),
        _ => false,
    }
}
