use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{ExprRef, LintNode, NodeKind},
    pass::LintPass,
};

use super::source_view::{lowercase_first, uppercase_first};

const SINGLE_LETTER_VARIABLES: &str = "single-letter-variables";
const VERBS_THAT_ONLY_FETCH: [&str; 10] = [
    "get",
    "fetch",
    "load",
    "read",
    "find",
    "compute",
    "calculate",
    "make",
    "create",
    "build",
];

pub(super) struct SingleLetterVariables;

impl LintPass for SingleLetterVariables {
    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::LetBinding]
    }

    fn rule(&self) -> &'static str {
        SINGLE_LETTER_VARIABLES
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let LintNode::LetBinding(binding) = node else {
            return;
        };
        if binding.name.chars().count() != 1 {
            return;
        }
        let Some(better_name) = name_from_initializer(binding.value) else {
            return;
        };
        let Some(initializer) = context.source_text(binding.value.span()) else {
            return;
        };
        let keyword = if binding.is_const { "const" } else { "let" };
        let vars = HashMap::from([
            ("name", binding.name),
            ("better_name", better_name.as_str()),
            ("keyword", keyword),
            ("initializer", initializer),
        ]);
        context.report(SINGLE_LETTER_VARIABLES, binding.name_span, &vars);
    }
}

fn name_from_initializer(initializer: ExprRef) -> Option<String> {
    let name = match initializer.node() {
        LintNode::FieldAccess(access) => access.field.to_string(),
        LintNode::Call(call) => without_fetching_verb(call.callee_name?)?,
        LintNode::MethodCall(call) => {
            let method_name = without_fetching_verb(call.method)?;
            match call.receiver.node() {
                LintNode::Identifier(receiver) => {
                    format!("{}{}", receiver.name, uppercase_first(&method_name))
                }
                _ => method_name,
            }
        }
        _ => return None,
    };
    (name.chars().count() > 1).then_some(name)
}

fn without_fetching_verb(function_name: &str) -> Option<String> {
    for verb in VERBS_THAT_ONLY_FETCH {
        let Some(rest) = function_name.strip_prefix(verb) else {
            continue;
        };
        if rest.starts_with(|character: char| character.is_uppercase()) {
            return Some(lowercase_first(rest));
        }
    }
    Some(function_name.to_string())
}
