use std::collections::HashMap;

use crate::lint::{context::LintContext, node::FunctionDefNode, pass::FunctionLintPass};

const UNUSED_FUNCTION_PARAMETERS: &str = "unused-function-parameters";
const RECEIVER_PARAMETER: &str = "self";

pub(super) struct UnusedFunctionParameters;

impl FunctionLintPass for UnusedFunctionParameters {
    fn function_rule(&self) -> &'static str {
        UNUSED_FUNCTION_PARAMETERS
    }

    fn visit_function(&self, context: &LintContext, function: &FunctionDefNode) {
        let analyses = context.analyses();
        if function.is_exported || super::is_contract_method(analyses, function.name) {
            return;
        }
        for parameter in &function.parameters {
            let never_read = analyses
                .references
                .is_parameter_unused(parameter.name_span.start);
            if parameter.name == RECEIVER_PARAMETER || !never_read {
                continue;
            }
            let vars = HashMap::from([("name", parameter.name), ("function", function.name)]);
            context.report(UNUSED_FUNCTION_PARAMETERS, parameter.name_span, &vars);
        }
    }
}
