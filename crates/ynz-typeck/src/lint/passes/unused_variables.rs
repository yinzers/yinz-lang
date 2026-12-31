use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{context::LintContext, node::LintNode, pass::node_lint_pass};

const UNUSED_VARIABLES: &str = "unused-variables";

pub(super) struct UnusedVariables;

node_lint_pass!(UnusedVariables, UNUSED_VARIABLES, [LetBinding] => visit_node);

impl UnusedVariables {
    fn visit_node(&self, context: &LintContext, node: &LintNode) {
        let LintNode::LetBinding(binding) = node else {
            return;
        };
        let references = context.analyses().references;
        let Some(initializer_calls) =
            references.unused_variable_initializer_calls(binding.name_span.start)
        else {
            return;
        };
        let Some(statement) = context.source_text(binding.span) else {
            return;
        };
        let removal = if initializer_calls {
            let before_value = SourceSpan::new(
                binding.span.file.clone(),
                binding.span.start,
                binding.value.span().start,
            );
            let (Some(declaration), Some(value)) = (
                context.source_text(&before_value),
                context.source_text(binding.value.span()),
            ) else {
                return;
            };
            if matches!(binding.value.node(), LintNode::Background(_)) {
                format!(
                    "Delete `{}`, so the line becomes `{}`. The task then has no handle, so it runs to its end and the program waits for it when `entrypoint` returns. With the handle, the task is stopped when `{}` goes out of scope, so keep the line as it is if you want that.",
                    declaration.trim(),
                    first_line(value),
                    binding.name
                )
            } else {
                format!(
                    "Keep the call and delete `{}`, so the line becomes `{}`. The call still runs; only its unused result is dropped.",
                    declaration.trim(),
                    first_line(value)
                )
            }
        } else {
            format!("Delete the line `{}`.", first_line(statement))
        };
        let vars = HashMap::from([("name", binding.name), ("removal", removal.as_str())]);
        context.report(UNUSED_VARIABLES, binding.name_span, &vars);
    }
}

fn first_line(text: &str) -> String {
    match text.split_once('\n') {
        Some((first, _)) => format!("{} ...", first.trim_end()),
        None => text.to_string(),
    }
}
