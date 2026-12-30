use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const UNUSED_PRIVATE_TYPES: &str = "unused-private-types";

pub(super) struct UnusedPrivateTypes;

impl LintPass for UnusedPrivateTypes {
    fn rule(&self) -> &'static str {
        UNUSED_PRIVATE_TYPES
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::ShapeDef, NodeKind::OptionsDef]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let (kind, name, name_span, is_exported): (&str, &str, &SourceSpan, bool) = match node {
            LintNode::ShapeDef(shape) => ("shape", shape.name, shape.name_span, shape.is_exported),
            LintNode::OptionsDef(options) => (
                "options",
                options.name,
                options.name_span,
                options.is_exported,
            ),
            _ => return,
        };
        if is_exported || context.analyses().references.is_name_used(name) {
            return;
        }
        let vars = HashMap::from([("kind", kind), ("name", name)]);
        context.report(UNUSED_PRIVATE_TYPES, name_span, &vars);
    }
}
