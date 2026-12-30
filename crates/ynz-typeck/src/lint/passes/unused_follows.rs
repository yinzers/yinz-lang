use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const UNUSED_FOLLOWS: &str = "unused-follows";

pub(super) struct UnusedFollows;

impl LintPass for UnusedFollows {
    fn rule(&self) -> &'static str {
        UNUSED_FOLLOWS
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::ShapeDef]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let LintNode::ShapeDef(shape) = node else {
            return;
        };
        let analyses = context.analyses();
        let references = analyses.references;
        if shape.is_exported || references.is_named_in_exported_signature(shape.name) {
            return;
        }
        for (contract, contract_span) in &shape.follows {
            let Some(method_names) = analyses.contract_methods.get(*contract) else {
                continue;
            };
            let contract_in_use = references.is_contract_taken_dynamically(contract)
                || method_names
                    .iter()
                    .any(|method| references.is_value_used(method));
            if contract_in_use {
                continue;
            }
            let vars = HashMap::from([("shape", shape.name), ("contract", *contract)]);
            context.report(UNUSED_FOLLOWS, contract_span, &vars);
        }
    }
}
