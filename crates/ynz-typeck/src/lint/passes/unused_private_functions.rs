use std::collections::HashMap;

use crate::lint::{context::LintContext, node::FunctionDefNode, pass::FunctionLintPass};

const UNUSED_PRIVATE_FUNCTIONS: &str = "unused-private-functions";
const PROGRAM_ENTRY_FUNCTION: &str = "entrypoint";

pub(super) struct UnusedPrivateFunctions;

impl FunctionLintPass for UnusedPrivateFunctions {
    fn function_rule(&self) -> &'static str {
        UNUSED_PRIVATE_FUNCTIONS
    }

    fn visit_function(&self, context: &LintContext, function: &FunctionDefNode) {
        let analyses = context.analyses();
        let reachable_from_outside = function.is_exported
            || function.name == PROGRAM_ENTRY_FUNCTION
            || super::is_contract_method(analyses, function.name);
        if reachable_from_outside || analyses.references.is_value_used(function.name) {
            return;
        }
        let vars = HashMap::from([("name", function.name)]);
        context.report(UNUSED_PRIVATE_FUNCTIONS, function.name_span, &vars);
    }
}
