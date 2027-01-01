use crate::{
    lint::{context::LintContext, node::FunctionDefNode, pass::FunctionLintPass},
    return_paths::DeadCause,
};

use super::dead_statements::report_dead_runs;

const UNREACHABLE_AFTER_RETURN: &str = "unreachable-after-return";

pub(super) struct UnreachableAfterReturn;

impl FunctionLintPass for UnreachableAfterReturn {
    fn function_rule(&self) -> &'static str {
        UNREACHABLE_AFTER_RETURN
    }

    fn visit_function(&self, context: &LintContext, function: &FunctionDefNode) {
        report_dead_runs(context, function, UNREACHABLE_AFTER_RETURN, |cause| {
            cause == DeadCause::AfterReturn
        });
    }
}
