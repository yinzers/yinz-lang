use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{FunctionDefNode, FunctionLintPass, LintContext};

const STRING_APPENDED_IN_PLACE: &str = "string-appended-in-place";

pub(super) struct StringAppendedInPlace;

impl FunctionLintPass for StringAppendedInPlace {
    fn function_rule(&self) -> &'static str {
        STRING_APPENDED_IN_PLACE
    }

    fn visit_function(&self, ctx: &LintContext, function: &FunctionDefNode) {
        if ctx
            .analyses()
            .functions_pausing_with_auto_parallel
            .contains(function.name)
        {
            return;
        }
        for promoted in function.promoted_string_appends() {
            let Some(statement_text) = ctx.source_text(&promoted.first_loop_append_span) else {
                continue;
            };
            let written_line = statement_text.trim_end();
            let written_span = SourceSpan {
                start: promoted.first_loop_append_span.start,
                end: promoted.first_loop_append_span.start + written_line.len(),
                ..promoted.first_loop_append_span.clone()
            };
            let vars = HashMap::from([
                ("name", promoted.name.as_str()),
                ("written_line", written_line),
            ]);
            ctx.report(STRING_APPENDED_IN_PLACE, &written_span, &vars);
        }
    }
}
