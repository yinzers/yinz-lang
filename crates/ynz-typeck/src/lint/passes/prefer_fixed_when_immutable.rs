use std::collections::HashMap;

use crate::{
    array_promotion::PromotedArrayLet,
    lint::{FunctionDefNode, FunctionLintPass, LintContext},
};

const PREFER_FIXED_WHEN_IMMUTABLE: &str = "prefer-fixed-when-immutable";
const FIXED_KEYWORD: &str = "Fixed";

pub(super) struct PreferFixedWhenImmutable;

impl FunctionLintPass for PreferFixedWhenImmutable {
    fn function_rule(&self) -> &'static str {
        PREFER_FIXED_WHEN_IMMUTABLE
    }

    fn visit_function(&self, ctx: &LintContext, function: &FunctionDefNode) {
        for promoted in function.promoted_array_lets() {
            let Some(rewritten_annotation) = annotation_written_with_fixed(ctx, &promoted) else {
                continue;
            };
            let vars = HashMap::from([("rewritten_annotation", rewritten_annotation.as_str())]);
            ctx.report(
                PREFER_FIXED_WHEN_IMMUTABLE,
                &promoted.array_keyword_span,
                &vars,
            );
        }
    }
}

fn annotation_written_with_fixed(ctx: &LintContext, promoted: &PromotedArrayLet) -> Option<String> {
    let let_text = ctx.source_text(&promoted.let_span)?;
    let from_name = let_text.get(promoted.name_span.start - promoted.let_span.start..)?;
    let annotation_end = from_name.find('=')?;
    let annotation = from_name[..annotation_end].trim_end();
    let keyword_start = promoted.array_keyword_span.start - promoted.name_span.start;
    let keyword_end = promoted.array_keyword_span.end - promoted.name_span.start;
    Some(format!(
        "{}{FIXED_KEYWORD}{}",
        annotation.get(..keyword_start)?,
        annotation.get(keyword_end..)?
    ))
}
