use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

use super::source_view::{block_statement, first_line, first_line_span};

const MAX_NESTING_DEPTH: &str = "max-nesting-depth";
const MAX_NESTING_LEVELS: u32 = 4;

pub(super) struct MaxNestingDepth;

impl LintPass for MaxNestingDepth {
    fn rule(&self) -> &'static str {
        MAX_NESTING_DEPTH
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[
            NodeKind::If,
            NodeKind::While,
            NodeKind::For,
            NodeKind::Match,
        ]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        if context.block_depth() != MAX_NESTING_LEVELS {
            return;
        }
        let Some((label, span)) = block_statement(node) else {
            return;
        };
        let Some(header) = first_line(context, &span) else {
            return;
        };
        let Some(header_span) = first_line_span(context, &span) else {
            return;
        };
        let Some(function) = context.current_function() else {
            return;
        };
        let limit = MAX_NESTING_LEVELS.to_string();
        let vars = HashMap::from([
            ("function", function),
            ("limit", limit.as_str()),
            ("block", label),
            ("header", header),
        ]);
        context.report(MAX_NESTING_DEPTH, &header_span, &vars);
    }
}
