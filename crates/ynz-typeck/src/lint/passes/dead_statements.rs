use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::{
    lint::{context::LintContext, node::FunctionDefNode},
    return_paths::DeadCause,
};

use super::source_view::first_line;

pub(super) fn report_dead_runs(
    context: &LintContext,
    function: &FunctionDefNode,
    rule: &str,
    reports_cause: fn(DeadCause) -> bool,
) {
    let runs = function.dead_code_runs(context.analyses().covering_matches);
    for run in runs.iter().filter(|run| reports_cause(run.cause)) {
        let Some(first_written_line) = first_line(context, &run.span) else {
            continue;
        };
        let and_following = match run.statement_count {
            1 => String::new(),
            2 => " and the statement after it".to_string(),
            count => format!(" and the {} statements after it", count - 1),
        };
        let fix = fix_text(run.cause, first_written_line, &and_following);
        let proof = proof_text(run.cause);
        let vars = HashMap::from([
            ("first_line", first_written_line),
            ("and_following", and_following.as_str()),
            ("fix", fix.as_str()),
            ("proof", proof),
        ]);
        let written = context.source_text(&run.span).unwrap_or_default();
        let trimmed_span = SourceSpan::new(
            run.span.file.clone(),
            run.span.start,
            run.span.start + written.trim_end().len(),
        );
        context.report(rule, &trimmed_span, &vars);
    }
}

fn fix_text(cause: DeadCause, first_written_line: &str, and_following: &str) -> String {
    let delete = format!("Delete `{first_written_line}`{and_following}");
    match cause {
        DeadCause::AfterReturn => {
            format!("{delete}, or move the `return` below the code you want to keep.")
        }
        DeadCause::AfterCoveringWhen => format!(
            "{delete}, or take the `return` out of one case of the `when`, so that case carries on to these lines."
        ),
        DeadCause::AfterEndlessLoop => format!(
            "{delete}, or give the loop a condition that can become false, so the loop can end and reach these lines."
        ),
    }
}

fn proof_text(cause: DeadCause) -> &'static str {
    match cause {
        DeadCause::AfterReturn => "A `return` ends the function on the spot.",
        DeadCause::AfterCoveringWhen => {
            "Every case of the `when` above ends with a `return`, and the cases cover every possible value, so the `when` always ends the function."
        }
        DeadCause::AfterEndlessLoop => {
            "A `while (true)` loop has no condition that can turn false, and Yinz has no `break`, so the only way out of it is a `return`."
        }
    }
}
