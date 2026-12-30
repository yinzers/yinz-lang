use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const AVOID_FLOAT_FOR_FINANCE: &str = "avoid-float-for-finance";

const MONEY_WORDS: [&str; 17] = [
    "price", "prices", "cost", "costs", "money", "salary", "wage", "wages", "payment", "payments",
    "tax", "fee", "fees", "revenue", "invoice", "discount", "currency",
];

pub(super) struct AvoidFloatForFinance;

impl LintPass for AvoidFloatForFinance {
    fn rule(&self) -> &'static str {
        AVOID_FLOAT_FOR_FINANCE
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::LetBinding]
    }

    fn visit(&self, ctx: &LintContext, node: &LintNode) {
        let LintNode::LetBinding(binding) = node else {
            return;
        };
        let is_float = binding
            .type_annotation
            .is_some_and(|annotation| annotation.is_float());
        if !is_float || !names_money(binding.name) {
            return;
        }
        if !matches!(binding.value.node(), LintNode::NumberLiteral(_)) {
            return;
        }
        let Some(initializer) = ctx.source_text(binding.value.span()) else {
            return;
        };
        let keyword = if binding.is_const { "const" } else { "let" };
        let fix = format!("{keyword} {}: Number = {initializer}", binding.name);
        let vars = HashMap::from([("name", binding.name), ("fix", fix.as_str())]);
        ctx.report(AVOID_FLOAT_FOR_FINANCE, binding.name_span, &vars);
    }
}

fn names_money(identifier: &str) -> bool {
    split_camel_case_words(identifier)
        .iter()
        .any(|word| MONEY_WORDS.contains(&word.as_str()))
}

fn split_camel_case_words(identifier: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for character in identifier.chars() {
        if character == '_' {
            words.push(String::new());
            continue;
        }
        match words.last_mut() {
            Some(word) if !character.is_uppercase() => word.push(character),
            _ => words.push(character.to_lowercase().collect()),
        }
    }
    words
}
