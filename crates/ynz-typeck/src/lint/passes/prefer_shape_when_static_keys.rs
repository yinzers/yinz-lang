use std::collections::HashMap;

use crate::{
    lint::{FunctionDefNode, FunctionLintPass, LintContext},
    static_key_map::{PromotedStaticKeyMap, StaticKeyUse},
    static_key_map_rewrite::{rewritten_region, shape_rewrite_of, ShapeRewrite},
};

const PREFER_SHAPE_WHEN_STATIC_KEYS: &str = "prefer-shape-when-static-keys";

pub(super) struct PreferShapeWhenStaticKeys;

impl FunctionLintPass for PreferShapeWhenStaticKeys {
    fn function_rule(&self) -> &'static str {
        PREFER_SHAPE_WHEN_STATIC_KEYS
    }

    fn visit_function(&self, ctx: &LintContext, function: &FunctionDefNode) {
        if ctx
            .analyses()
            .functions_pausing_with_auto_parallel
            .contains(function.name)
        {
            return;
        }
        let source = ctx.full_source_text();
        for promoted in function.promoted_static_key_maps() {
            let Some(rewrite) = shape_rewrite_of(source, &promoted) else {
                continue;
            };
            let rewritten_let = rewritten_region(
                source,
                &rewrite.edits,
                promoted.let_span.start,
                promoted.let_span.end,
            );
            let (example_before, example_after) = example_use(source, &promoted, &rewrite);
            let vars = HashMap::from([
                ("name", promoted.name.as_str()),
                ("shape_declaration", rewrite.shape_declaration.as_str()),
                ("rewritten_let", rewritten_let.as_str()),
                ("example_before", example_before.as_str()),
                ("example_after", example_after.as_str()),
            ]);
            ctx.report(
                PREFER_SHAPE_WHEN_STATIC_KEYS,
                &promoted.map_keyword_span,
                &vars,
            );
        }
    }
}

fn example_use(
    source: &str,
    promoted: &PromotedStaticKeyMap,
    rewrite: &ShapeRewrite,
) -> (String, String) {
    let first_use: Option<&StaticKeyUse> = promoted.reads.first().or(promoted.writes.first());
    match first_use {
        Some(used) => (
            source[used.span.start..used.span.end].to_string(),
            rewritten_region(source, &rewrite.edits, used.span.start, used.span.end),
        ),
        None => {
            let key = &promoted.keys[0].name;
            (
                format!("{}[`{key}`].or(0)", promoted.name),
                format!("{}.{key}", promoted.name),
            )
        }
    }
}
