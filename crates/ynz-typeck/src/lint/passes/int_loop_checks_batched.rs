use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{FunctionDefNode, FunctionLintPass, LintContext};

const INT_LOOP_CHECKS_BATCHED: &str = "int-loop-checks-batched";

pub(super) struct IntLoopChecksBatched;

impl FunctionLintPass for IntLoopChecksBatched {
    fn function_rule(&self) -> &'static str {
        INT_LOOP_CHECKS_BATCHED
    }

    fn visit_function(&self, ctx: &LintContext, function: &FunctionDefNode) {
        for batched in ctx.analyses().int_ranges.batched_loops_in_source_order() {
            if batched.function_name_start != function.name_span.start {
                continue;
            }
            let loop_header = SourceSpan::new(
                function.name_span.file.clone(),
                batched.header_start,
                batched.header_end,
            );
            let vars: HashMap<&str, &str> = HashMap::from([
                ("array", batched.array_name.as_str()),
                ("function", function.name),
            ]);
            ctx.report(INT_LOOP_CHECKS_BATCHED, &loop_header, &vars);
        }
    }
}
