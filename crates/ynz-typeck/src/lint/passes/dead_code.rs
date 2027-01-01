use crate::{
    lint::{context::LintContext, node::FunctionDefNode, pass::FunctionLintPass},
    return_paths::DeadCause,
};

use super::dead_statements::report_dead_runs;

const DEAD_CODE: &str = "dead-code";

pub(super) struct DeadCode;

impl FunctionLintPass for DeadCode {
    fn function_rule(&self) -> &'static str {
        DEAD_CODE
    }

    fn visit_function(&self, context: &LintContext, function: &FunctionDefNode) {
        report_dead_runs(context, function, DEAD_CODE, |cause| {
            cause != DeadCause::AfterReturn
        });
    }
}
