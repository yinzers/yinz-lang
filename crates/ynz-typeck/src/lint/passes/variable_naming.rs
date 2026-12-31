use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use super::naming_case::{starts_with_capital_letter, to_lowercase_name};
use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const VARIABLE_NAMING: &str = "variable-naming";

pub(super) struct VariableNaming;

impl LintPass for VariableNaming {
    fn rule(&self) -> &'static str {
        VARIABLE_NAMING
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[
            NodeKind::FunctionDef,
            NodeKind::ConstDef,
            NodeKind::LetBinding,
            NodeKind::For,
            NodeKind::Import,
        ]
    }

    fn visit(&self, ctx: &LintContext, node: &LintNode) {
        match node {
            LintNode::FunctionDef(function) => {
                report_if_capitalized(ctx, "function", function.name, function.name_span);
                for parameter in &function.parameters {
                    report_if_capitalized(ctx, "parameter", parameter.name, parameter.name_span);
                }
            }
            LintNode::ConstDef(constant) => {
                report_if_capitalized(ctx, "constant", constant.name, constant.name_span);
            }
            LintNode::LetBinding(binding) => {
                let kind = if binding.is_const {
                    "constant"
                } else {
                    "variable"
                };
                report_if_capitalized(ctx, kind, binding.name, binding.name_span);
            }
            LintNode::For(for_loop) => {
                report_if_capitalized(ctx, "variable", for_loop.variable, for_loop.variable_span);
            }
            LintNode::Import(import) => {
                if let (Some(name), Some(name_span)) =
                    (import.namespace_name, import.namespace_name_span)
                {
                    report_if_capitalized(ctx, "module", name, name_span);
                }
            }
            _ => {}
        }
    }
}

fn report_if_capitalized(ctx: &LintContext, kind: &str, name: &str, name_span: &SourceSpan) {
    if !starts_with_capital_letter(name) {
        return;
    }
    let suggested = to_lowercase_name(name);
    let vars = HashMap::from([
        ("kind", kind),
        ("name", name),
        ("suggested", suggested.as_str()),
    ]);
    ctx.report(VARIABLE_NAMING, name_span, &vars);
}
