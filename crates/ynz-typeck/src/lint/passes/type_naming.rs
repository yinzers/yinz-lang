use std::collections::HashMap;

use super::naming_case::{starts_with_capital_letter, to_type_name};
use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const TYPE_NAMING: &str = "type-naming";

pub(super) struct TypeNaming;

impl LintPass for TypeNaming {
    fn rule(&self) -> &'static str {
        TYPE_NAMING
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::ShapeDef, NodeKind::OptionsDef]
    }

    fn visit(&self, ctx: &LintContext, node: &LintNode) {
        let (kind, name, name_span) = match node {
            LintNode::ShapeDef(shape) => ("shape", shape.name, shape.name_span),
            LintNode::OptionsDef(options) => ("options", options.name, options.name_span),
            _ => return,
        };
        if starts_with_capital_letter(name) {
            return;
        }
        let suggested = to_type_name(name);
        let vars = HashMap::from([
            ("kind", kind),
            ("name", name),
            ("suggested", suggested.as_str()),
        ]);
        ctx.report(TYPE_NAMING, name_span, &vars);
    }
}
