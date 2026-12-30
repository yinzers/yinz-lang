use std::collections::HashMap;

use ynz_diagnostics::SourceSpan;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const UNUSED_VARIABLES: &str = "unused-variables";

pub(super) struct UnusedVariables;

impl LintPass for UnusedVariables {
    fn rule(&self) -> &'static str {
        UNUSED_VARIABLES
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::LetBinding]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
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
            format!(
                "Keep the call and delete `{}`, so the line becomes `{}`. The call still runs; only its unused result is dropped.",
                declaration.trim(),
                first_line(value)
            )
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
