use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{FunctionDefNode, LintNode, NodeKind},
    pass::LintPass,
};

use super::function_fingerprint::fingerprint_of;

const DUPLICATE_CODE: &str = "duplicate-code";
const SMALLEST_DUPLICATED_STATEMENTS: usize = 5;

pub(super) struct DuplicateCode;

#[derive(Default)]
struct FirstFunctionByFingerprint(HashMap<String, String>);

impl LintPass for DuplicateCode {
    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::FunctionDef]
    }

    fn rule(&self) -> &'static str {
        DUPLICATE_CODE
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        if let LintNode::FunctionDef(function) = node {
            report_if_repeated(context, function);
        }
    }
}

fn report_if_repeated(context: &LintContext, function: &FunctionDefNode) {
    let fingerprint = fingerprint_of(context, function);
    if fingerprint.statement_count < SMALLEST_DUPLICATED_STATEMENTS {
        return;
    }
    let original = context.with_file_state(|seen: &mut FirstFunctionByFingerprint| {
        match seen.0.get(&fingerprint.text) {
            Some(original) => Some(original.clone()),
            None => {
                seen.0
                    .insert(fingerprint.text.clone(), function.name.to_string());
                None
            }
        }
    });
    let Some(original) = original else {
        return;
    };
    let statements = fingerprint.statement_count.to_string();
    let vars = HashMap::from([
        ("function", function.name),
        ("original", original.as_str()),
        ("statements", statements.as_str()),
    ]);
    context.report(DUPLICATE_CODE, function.name_span, &vars);
}
