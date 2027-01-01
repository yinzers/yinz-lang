use std::collections::HashMap;

use crate::lint::{context::LintContext, node::LintNode, pass::node_lint_pass};

use super::source_view::first_line;

const MUTABLE_WHEN_CONST_SUFFICES: &str = "mutable-when-const-suffices";
const LET_KEYWORD: &str = "let";
const CONST_KEYWORD: &str = "const";

pub(super) struct MutableWhenConstSuffices;

node_lint_pass!(MutableWhenConstSuffices, MUTABLE_WHEN_CONST_SUFFICES, [LetBinding] => visit_node);

impl MutableWhenConstSuffices {
    fn visit_node(&self, context: &LintContext, node: &LintNode) {
        let LintNode::LetBinding(binding) = node else {
            return;
        };
        let promoted = context
            .analyses()
            .let_to_const_hints
            .iter()
            .find_map(|hint| {
                hint.keyword_span
                    .as_ref()
                    .filter(|keyword| keyword.start == binding.span.start)
            });
        let Some(keyword_span) = promoted else {
            return;
        };
        let Some(written_line) = first_line(context, binding.span) else {
            return;
        };
        let Some(after_keyword) = written_line.strip_prefix(LET_KEYWORD) else {
            return;
        };
        let rewritten_line = format!("{CONST_KEYWORD}{after_keyword}");
        let vars = HashMap::from([
            ("name", binding.name),
            ("rewritten_line", rewritten_line.as_str()),
        ]);
        context.report(MUTABLE_WHEN_CONST_SUFFICES, keyword_span, &vars);
    }
}
