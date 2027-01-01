use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};
use crate::narrow::check_is_always_true;

const PREFER_NO_REDUNDANT_IS: &str = "prefer-no-redundant-is";

pub(super) struct PreferNoRedundantIs;

impl LintPass for PreferNoRedundantIs {
    fn rule(&self) -> &'static str {
        PREFER_NO_REDUNDANT_IS
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::Is]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let LintNode::Is(check) = node else {
            return;
        };
        let [checked_variant] = check.type_names[..] else {
            return;
        };
        let checked_span = check.expression.span();
        let Some(checked_type) = context
            .analyses()
            .expr_types
            .get(&(checked_span.start, checked_span.end))
        else {
            return;
        };
        if !check_is_always_true(checked_type, checked_variant) {
            return;
        }
        let Some(checked) = context.source_text(checked_span) else {
            return;
        };
        let vars = HashMap::from([("checked", checked), ("variant", checked_variant)]);
        context.report(PREFER_NO_REDUNDANT_IS, check.span, &vars);
    }
}
