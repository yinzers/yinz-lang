use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{
    context::LintContext, node::LintNode, pass::node_lint_pass, references::OuterDeclaration,
};

const SHADOWED_VARIABLES: &str = "shadowed-variables";

pub(super) struct ShadowedVariables;

node_lint_pass!(ShadowedVariables, SHADOWED_VARIABLES, [LetBinding, For] => visit_node);

impl ShadowedVariables {
    fn visit_node(&self, context: &LintContext, node: &LintNode) {
        match node {
            LintNode::LetBinding(binding) => {
                let reassign_hint = format!(
                    " If you meant to change the value that already exists, write `{} = ...` without `let`.",
                    binding.name
                );
                let reassign_hint = if binding.is_const {
                    String::new()
                } else {
                    reassign_hint
                };
                report_if_redeclared(context, binding.name, binding.name_span, &reassign_hint);
            }
            LintNode::For(looping) => {
                report_if_redeclared(context, looping.variable, looping.variable_span, "");
            }
            _ => {}
        }
    }
}

fn report_if_redeclared(
    context: &LintContext,
    name: &str,
    name_span: &SourceSpan,
    reassign_hint: &str,
) {
    let Some(outer) = context
        .analyses()
        .references
        .outer_declaration_of_redeclared_name(name_span.start)
    else {
        return;
    };
    let outer_kind = match outer {
        OuterDeclaration::Parameter => "a parameter",
        OuterDeclaration::Variable => "a variable",
        OuterDeclaration::LoopVariable => "a loop variable",
    };
    let suggestion = format!("{name}2");
    let vars = HashMap::from([
        ("name", name),
        ("outer_kind", outer_kind),
        ("suggestion", suggestion.as_str()),
        ("reassign_hint", reassign_hint),
    ]);
    context.report(SHADOWED_VARIABLES, name_span, &vars);
}
