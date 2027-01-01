use std::collections::HashMap;

use crate::lint::{
    context::LintContext, node::LintNode, pass::node_lint_pass, references::ConstantCondition,
};

use super::source_view::through_closing_brace;

const CONSTANT_CONDITION: &str = "constant-condition";

pub(super) struct ConstantConditionCheck;

node_lint_pass!(ConstantConditionCheck, CONSTANT_CONDITION, [If, While] => visit_node);

impl ConstantConditionCheck {
    fn visit_node(&self, context: &LintContext, node: &LintNode) {
        let (keyword, condition, statement_span, body_span) = match node {
            LintNode::If(branch) => ("if", branch.condition, branch.span, branch.body.span()),
            LintNode::While(looping) => (
                "while",
                looping.condition,
                looping.span,
                looping.body.span(),
            ),
            _ => return,
        };
        let Some(constant) = context
            .analyses()
            .references
            .constant_condition(condition.span().start)
        else {
            return;
        };
        let loops_on_purpose = keyword == "while" && constant.always;
        if loops_on_purpose {
            return;
        }
        let Some(written_condition) = context.source_text(condition.span()) else {
            return;
        };
        let written_block = through_closing_brace(statement_span, body_span);
        let Some(written_statement) = context.source_text(&written_block) else {
            return;
        };
        let first_line = written_statement
            .lines()
            .next()
            .unwrap_or(written_statement)
            .trim();
        let value = if constant.always { "true" } else { "false" };
        let reason = reason_text(constant);
        let consequence = match (keyword, constant.always) {
            ("if", true) => "the lines inside always run, so the check decides nothing",
            ("if", false) => "the lines inside never run",
            _ => "the loop never runs",
        };
        let fix = match (keyword, constant.always) {
            ("if", true) => format!(
                "Delete the line `{first_line}` and its closing brace, and keep the lines that were inside it."
            ),
            _ => format!(
                "Delete the whole `{keyword}` block that starts with `{first_line}`, or make its condition depend on a value that can change, such as a parameter."
            ),
        };
        let vars = HashMap::from([
            ("condition", written_condition),
            ("value", value),
            ("reason", reason.as_str()),
            ("consequence", consequence),
            ("fix", fix.as_str()),
        ]);
        context.report(CONSTANT_CONDITION, condition.span(), &vars);
    }
}

fn reason_text(constant: &ConstantCondition) -> String {
    let Some(named) = &constant.named_constant else {
        return String::new();
    };
    let named_value = if named.value { "true" } else { "false" };
    format!(
        " (`{}` is a `const` that is always {named_value})",
        named.name
    )
}
