use std::collections::HashMap;

use crate::lint::{context::LintContext, node::LintNode, pass::node_lint_pass};

const EMPTY_ERROR_HANDLING: &str = "empty-error-handling";
const FAILED_METHOD: &str = "failed";

pub(super) struct EmptyErrorHandling;

node_lint_pass!(EmptyErrorHandling, EMPTY_ERROR_HANDLING, [If] => visit_node);

impl EmptyErrorHandling {
    fn visit_node(&self, context: &LintContext, node: &LintNode) {
        let LintNode::If(branch) = node else {
            return;
        };
        if branch.body.statement_count() != 0 {
            return;
        }
        let LintNode::MethodCall(check) = branch.condition.node() else {
            return;
        };
        if check.method != FAILED_METHOD || !check.arguments.is_empty() {
            return;
        }
        let Some(checked) = context.source_text(check.receiver.span()) else {
            return;
        };
        let vars = HashMap::from([("checked", checked)]);
        context.report(EMPTY_ERROR_HANDLING, branch.condition.span(), &vars);
    }
}
