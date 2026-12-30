use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{FunctionDefNode, LintNode, NodeKind},
    pass::LintPass,
};

use super::source_view::{
    block_statement, first_line, line_count, statement_span, through_closing_brace,
};

const MAX_FUNCTION_LENGTH: &str = "max-function-length";
const MAX_FUNCTION_LINES: usize = 50;
const SMALLEST_EXTRACTABLE_BLOCK_LINES: usize = 5;

pub(super) struct MaxFunctionLength;

impl LintPass for MaxFunctionLength {
    fn rule(&self) -> &'static str {
        MAX_FUNCTION_LENGTH
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::FunctionDef]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let LintNode::FunctionDef(function) = node else {
            return;
        };
        let written = through_closing_brace(function.span, function.body.span());
        let Some(function_text) = context.source_text(&written) else {
            return;
        };
        let lines = line_count(function_text);
        if lines <= MAX_FUNCTION_LINES {
            return;
        }
        let Some(extraction) = extraction_advice(context, function) else {
            return;
        };
        let line_total = lines.to_string();
        let limit = MAX_FUNCTION_LINES.to_string();
        let vars = HashMap::from([
            ("function", function.name),
            ("lines", line_total.as_str()),
            ("limit", limit.as_str()),
            ("extraction", extraction.as_str()),
        ]);
        context.report(MAX_FUNCTION_LENGTH, function.name_span, &vars);
    }
}

fn extraction_advice(context: &LintContext, function: &FunctionDefNode) -> Option<String> {
    let mut largest_block: Option<(&str, &str, usize)> = None;
    let mut statement_headers = Vec::new();
    for statement in function.body.statements() {
        let Some(span) = statement_span(&statement) else {
            continue;
        };
        let header = first_line(context, span)?;
        statement_headers.push(header);
        let Some((label, block_span)) = block_statement(&statement) else {
            continue;
        };
        let block_lines = line_count(context.source_text(&block_span)?);
        let is_larger = largest_block.map_or(true, |(_, _, lines)| block_lines > lines);
        if is_larger {
            largest_block = Some((label, header, block_lines));
        }
    }
    if let Some((label, header, block_lines)) = largest_block {
        if block_lines >= SMALLEST_EXTRACTABLE_BLOCK_LINES {
            return Some(format!(
                "Move the {label} that starts at `{header}` ({block_lines} lines) into its own function, name that function for what the {label} does, and call it from `{}`.",
                function.name
            ));
        }
    }
    let middle_header = statement_headers.get(statement_headers.len() / 2)?;
    Some(format!(
        "Move the steps from `{middle_header}` down to the end of `{function_name}` into their own function, name it for what those steps do, and call it from `{function_name}`.",
        function_name = function.name
    ))
}
