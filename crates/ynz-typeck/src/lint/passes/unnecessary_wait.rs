use std::collections::HashMap;

use crate::lint::{context::LintContext, node::LintNode, pass::node_lint_pass};

const UNNECESSARY_WAIT: &str = "unnecessary-wait";
const CALLS_THAT_NEVER_SUSPEND: [&str; 4] = ["print", "range", "sleepBlocking", "sensitive"];

pub(super) struct UnnecessaryWait;

node_lint_pass!(UnnecessaryWait, UNNECESSARY_WAIT, [Wait] => visit_node);

impl UnnecessaryWait {
    fn visit_node(&self, context: &LintContext, node: &LintNode) {
        let LintNode::Wait(wrapped) = node else {
            return;
        };
        let LintNode::Call(call) = wrapped.operand.node() else {
            return;
        };
        let Some(callee) = call.callee_name else {
            return;
        };
        let never_suspends = CALLS_THAT_NEVER_SUSPEND.contains(&callee)
            || context.analyses().non_suspending_functions.contains(callee);
        if !never_suspends {
            return;
        }
        let Some(written_call) = context.source_text(call.span) else {
            return;
        };
        let vars = HashMap::from([("callee", callee), ("call", written_call)]);
        context.report(UNNECESSARY_WAIT, call.span, &vars);
    }
}
