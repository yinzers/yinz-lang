use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const LONG_PARAMETER_LIST: &str = "long-parameter-list";
const PARAMETER_COUNT_THRESHOLD: usize = 5;

pub(super) struct LongParameterList;

impl LintPass for LongParameterList {
    fn rule(&self) -> &'static str {
        LONG_PARAMETER_LIST
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::FunctionDef]
    }

    fn visit(&self, ctx: &LintContext, node: &LintNode) {
        let LintNode::FunctionDef(function) = node else {
            return;
        };
        if function.parameters.len() < PARAMETER_COUNT_THRESHOLD {
            return;
        }
        let mut shape_fields = Vec::with_capacity(function.parameters.len());
        for parameter in &function.parameters {
            let Some(parameter_type) = ctx.source_text(parameter.type_span) else {
                return;
            };
            shape_fields.push(format!("  {}: {}", parameter.name, parameter_type));
        }
        let shape_fields = shape_fields.join("\n");
        let parameter_count = function.parameters.len().to_string();
        let shape_name = parameters_shape_name(function.name);
        let vars = HashMap::from([
            ("function", function.name),
            ("count", parameter_count.as_str()),
            ("shape_name", shape_name.as_str()),
            ("fields", shape_fields.as_str()),
        ]);
        ctx.report(LONG_PARAMETER_LIST, function.name_span, &vars);
    }
}

fn parameters_shape_name(function_name: &str) -> String {
    let mut characters = function_name.chars();
    let first = characters
        .next()
        .map(|character| character.to_uppercase().collect::<String>())
        .unwrap_or_default();
    format!("{first}{}Parameters", characters.as_str())
}
