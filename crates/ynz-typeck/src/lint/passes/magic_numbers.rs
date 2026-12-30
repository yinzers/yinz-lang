use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{
    context::LintContext,
    node::{ExprRef, LintNode, NodeKind},
    pass::LintPass,
};

use super::source_view::text_between;

const MAGIC_NUMBERS: &str = "magic-numbers";

pub(super) struct MagicNumbers;

impl LintPass for MagicNumbers {
    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::BinaryOp]
    }

    fn rule(&self) -> &'static str {
        MAGIC_NUMBERS
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let LintNode::BinaryOp(operation) = node else {
            return;
        };
        let operator = text_between(context, operation.left.span(), operation.right.span())
            .unwrap_or_default();
        let suffix = if is_comparison(operator) {
            "Limit"
        } else {
            "Amount"
        };
        for (number_side, other_side) in [
            (operation.left, operation.right),
            (operation.right, operation.left),
        ] {
            check_literal(context, number_side, other_side, suffix);
        }
    }
}

fn is_comparison(operator: &str) -> bool {
    operator.contains('<')
        || operator.contains('>')
        || operator.starts_with("==")
        || operator.starts_with("!=")
}

fn check_literal(context: &LintContext, number_side: ExprRef, other_side: ExprRef, suffix: &str) {
    let Some((value, span)) = unnamed_number(context, number_side) else {
        return;
    };
    let stem = operand_name(other_side)
        .or_else(|| context.current_function().map(str::to_string))
        .unwrap_or_else(|| "number".to_string());
    let name = format!("{stem}{suffix}");
    let vars = HashMap::from([("value", value.as_str()), ("name", name.as_str())]);
    context.report(MAGIC_NUMBERS, &span, &vars);
}

fn operand_name(operand: ExprRef) -> Option<String> {
    match operand.node() {
        LintNode::Identifier(identifier) => Some(identifier.name.to_string()),
        LintNode::FieldAccess(access) => Some(access.field.to_string()),
        LintNode::Call(call) => call.callee_name.map(str::to_string),
        LintNode::MethodCall(call) => Some(call.method.to_string()),
        _ => None,
    }
}

fn unnamed_number(
    context: &LintContext<'_>,
    expression: ExprRef<'_>,
) -> Option<(String, SourceSpan)> {
    let (written_span, magnitude) = match expression.node() {
        LintNode::UnaryOp(operation) => {
            let written = context.source_text(operation.span)?;
            if !written.starts_with('-') {
                return None;
            }
            (operation.span, literal_magnitude(operation.operand)?)
        }
        _ => (expression.span(), literal_magnitude(expression)?),
    };
    let is_zero_or_one = magnitude == 0.0 || magnitude == 1.0;
    if is_zero_or_one {
        return None;
    }
    Some((
        context.source_text(written_span)?.to_string(),
        written_span.clone(),
    ))
}

fn literal_magnitude(expression: ExprRef) -> Option<f64> {
    match expression.node() {
        LintNode::IntLiteral(literal) => Some((literal.value as f64).abs()),
        LintNode::NumberLiteral(literal) => Some(
            literal
                .text
                .replace('_', "")
                .parse::<f64>()
                .unwrap_or(f64::NAN),
        ),
        _ => None,
    }
}
