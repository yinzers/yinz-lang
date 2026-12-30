use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const UNUSED_FUNCTION_PARAMETERS: &str = "unused-function-parameters";
const RECEIVER_PARAMETER: &str = "self";

pub(super) struct UnusedFunctionParameters;

impl LintPass for UnusedFunctionParameters {
    fn rule(&self) -> &'static str {
        UNUSED_FUNCTION_PARAMETERS
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::FunctionDef]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let LintNode::FunctionDef(function) = node else {
            return;
        };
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
