use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{FunctionDefNode, FunctionLintPass, LintContext};

const LOOP_UNROLLED_BY_TWO: &str = "loop-unrolled-by-two";

pub(super) struct LoopUnrolledByTwo;

impl FunctionLintPass for LoopUnrolledByTwo {
    fn function_rule(&self) -> &'static str {
        LOOP_UNROLLED_BY_TWO
    }

    fn visit_function(&self, ctx: &LintContext, function: &FunctionDefNode) {
        for unrolled in ctx.analyses().int_ranges.unrolled_loops_in_source_order() {
            if unrolled.function_name_start != function.name_span.start {
                continue;
            }
            let loop_header = SourceSpan::new(
                function.name_span.file.clone(),
                unrolled.header_start,
                unrolled.header_end,
            );
            let loop_text = SourceSpan::new(
                function.name_span.file.clone(),
                unrolled.header_start,
                unrolled.body_start,
            );
            let Some(header_text) = ctx.source_text(&loop_text) else {
                continue;
            };
            let vars: HashMap<&str, &str> = HashMap::from([
                (
                    "loop",
                    header_text.trim_end().trim_end_matches('{').trim_end(),
                ),
                ("function", function.name),
            ]);
            ctx.report(LOOP_UNROLLED_BY_TWO, &loop_header, &vars);
        }
    }
}
