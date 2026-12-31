use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{Block, Expr, FunctionDecl, Stmt};

use crate::{
    int_ranges::{accumulator_spine, mentions_name, SpanKey},
    soa::{LayoutDecisions, LayoutKind},
    types::Type,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatchedLoop {
    pub array_name: String,
    pub accumulators: Vec<String>,
    pub terms_per_iteration: u64,
    pub function_name_start: usize,
    pub header_start: usize,
    pub header_end: usize,
}

pub(crate) struct BatchingInputs<'a> {
    pub expr_types: &'a HashMap<SpanKey, Type>,
    pub layout: &'a LayoutDecisions,
    pub pausing_functions: &'a HashSet<String>,
    pub proven_operations: &'a HashSet<SpanKey>,
}

pub(crate) fn batched_loops_of_function(
    function: &FunctionDecl,
    inputs: &BatchingInputs,
) -> Vec<(SpanKey, BatchedLoop)> {
    if inputs.pausing_functions.contains(&function.name) {
        return Vec::new();
    }
    let mut structure_of_arrays_names: HashSet<&str> = HashSet::new();
    let mut loops: Vec<&Stmt> = Vec::new();
    for_each_statement(&function.body, &mut |statement| match statement {
        Stmt::Let { name, span, .. } if is_structure_of_arrays_binding(inputs.layout, span) => {
            structure_of_arrays_names.insert(name);
        }
        Stmt::For { .. } => loops.push(statement),
        _ => {}
    });
    loops
        .into_iter()
        .filter_map(|statement| {
            let Stmt::For { span, .. } = statement else {
                return None;
            };
            let batched = qualifying_loop(statement, function, inputs, &structure_of_arrays_names)?;
            Some(((span.start, span.end), batched))
        })
        .collect()
}

fn is_structure_of_arrays_binding(
    layout: &LayoutDecisions,
    binding_span: &ynz_diagnostics::SourceSpan,
) -> bool {
    layout.arrays.iter().any(|decision| {
        decision.decl_span == *binding_span && matches!(decision.kind, LayoutKind::Soa { .. })
    })
}

pub(crate) fn for_each_statement<'tree>(block: &'tree Block, visit: &mut impl FnMut(&'tree Stmt)) {
    for statement in &block.stmts {
        visit(statement);
        match statement {
            Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => {
                for_each_statement(body, visit)
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    for_each_statement(&arm.body, visit);
                }
                if let Some(else_body) = else_arm {
                    for_each_statement(else_body, visit);
                }
            }
            _ => {}
        }
    }
}

fn qualifying_loop(
    statement: &Stmt,
    function: &FunctionDecl,
    inputs: &BatchingInputs,
    structure_of_arrays_names: &HashSet<&str>,
) -> Option<BatchedLoop> {
    let Stmt::For {
        var,
        iter,
        body,
        span,
        destructure_pattern: None,
        map_destructure_pattern: None,
        ..
    } = statement
    else {
        return None;
    };
    let Expr::Ident(array_name, _) = iter else {
        return None;
    };
    if !structure_of_arrays_names.contains(array_name.as_str()) || body.stmts.is_empty() {
        return None;
    }

    let mut accumulators: Vec<String> = Vec::new();
    let mut accumulations = Vec::new();
    for body_statement in &body.stmts {
        let Stmt::Assign { target, value, .. } = body_statement else {
            return None;
        };
        if !is_int(inputs, value) {
            return None;
        }
        let mut terms = Vec::new();
        if !accumulator_spine(value, target, &mut terms) || terms.is_empty() {
            return None;
        }
        if !accumulators.contains(target) {
            accumulators.push(target.clone());
        }
        accumulations.push((value, terms));
    }

    let mut terms_per_iteration = 0u64;
    let mut some_check_remains = false;
    for (value, terms) in &accumulations {
        for accumulator_term in terms {
            let term = accumulator_term.term;
            let reads_accumulator = accumulators
                .iter()
                .any(|accumulator| mentions_name(term, accumulator));
            if reads_accumulator || !is_leaf_term(inputs, term, var) {
                return None;
            }
            terms_per_iteration += 1;
        }
        some_check_remains |= chain_operations(value)
            .iter()
            .any(|operation| !inputs.proven_operations.contains(operation));
    }
    if !some_check_remains {
        return None;
    }

    Some(BatchedLoop {
        array_name: array_name.clone(),
        accumulators,
        terms_per_iteration,
        function_name_start: function.name_span.start,
        header_start: span.start,
        header_end: iter.span().end,
    })
}

fn chain_operations(value: &Expr) -> Vec<SpanKey> {
    let mut operations = Vec::new();
    let mut current = value;
    while let Expr::BinOp { lhs, span, .. } = current {
        operations.push((span.start, span.end));
        current = lhs;
    }
    operations
}

fn is_int(inputs: &BatchingInputs, expr: &Expr) -> bool {
    let span = expr.span();
    matches!(
        inputs.expr_types.get(&(span.start, span.end)),
        Some(Type::Int)
    )
}

fn is_leaf_term(inputs: &BatchingInputs, term: &Expr, loop_variable: &str) -> bool {
    if !is_int(inputs, term) {
        return false;
    }
    match term {
        Expr::IntLit(..) => true,
        Expr::Ident(name, _) => name != loop_variable,
        Expr::FieldAccess { receiver, .. } => {
            matches!(receiver.as_ref(), Expr::Ident(name, _) if name == loop_variable)
        }
        _ => false,
    }
}
