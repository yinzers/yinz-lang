use std::collections::HashMap;

use crate::lint::{
    context::LintContext,
    node::{BlockRef, FunctionDefNode, IfNode, LintNode, MatchNode},
    pass::FunctionLintPass,
};

use super::{
    function_fingerprint::fingerprint_of_statements,
    source_view::{first_line, through_closing_brace},
};

const IDENTICAL_BRANCHES: &str = "identical-branches";

pub(super) struct IdenticalBranches;

impl FunctionLintPass for IdenticalBranches {
    fn function_rule(&self) -> &'static str {
        IDENTICAL_BRANCHES
    }

    fn visit_function(&self, context: &LintContext, function: &FunctionDefNode) {
        check_block(context, function.body);
    }
}

fn statements_of(block: BlockRef) -> Vec<LintNode> {
    block.statements().collect()
}

fn check_block(context: &LintContext, block: BlockRef) {
    let statements = statements_of(block);
    for (position, statement) in statements.iter().enumerate() {
        match statement {
            LintNode::Match(branching) => {
                check_multi_case_branches(context, branching);
                for arm in &branching.arms {
                    check_block(context, arm.body);
                }
                if let Some(else_body) = branching.else_body {
                    check_block(context, else_body);
                }
            }
            LintNode::If(branch) => {
                check_return_repeated_after_if(context, branch, statements.get(position + 1));
                check_block(context, branch.body);
            }
            LintNode::While(looping) => check_block(context, looping.body),
            LintNode::For(looping) => check_block(context, looping.body),
            _ => {}
        }
    }
}

fn check_multi_case_branches(context: &LintContext, branching: &MatchNode) {
    let Some(else_body) = branching.else_body else {
        return;
    };
    let mut bodies: Vec<BlockRef> = branching.arms.iter().map(|arm| arm.body).collect();
    bodies.push(else_body);
    let first_fingerprint = fingerprint_of_statements(context, &statements_of(bodies[0]));
    let all_identical = bodies
        .iter()
        .skip(1)
        .all(|body| fingerprint_of_statements(context, &statements_of(*body)) == first_fingerprint);
    if !all_identical {
        return;
    }
    let (Some(condition), Some(kept_lines)) = (
        context.source_text(branching.scrutinee.span()),
        body_text(context, bodies[0]),
    ) else {
        return;
    };
    let branches = "Every case of this `when`, including `else =>`, does";
    let fix = if branching.scrutinee.contains_call() {
        format!(
            "Keep the call and delete the `when`: write `{condition}` on a line of its own, then one copy of the lines every case runs: `{kept_lines}`."
        )
    } else {
        format!(
            "Delete the whole `when` and keep one copy of the lines every case runs: `{kept_lines}`."
        )
    };
    let vars = HashMap::from([
        ("branches", branches),
        ("condition", condition),
        ("fix", fix.as_str()),
    ]);
    let written = through_closing_brace(branching.span, else_body.span());
    context.report(IDENTICAL_BRANCHES, &written, &vars);
}

fn check_return_repeated_after_if(
    context: &LintContext,
    branch: &IfNode,
    following: Option<&LintNode>,
) {
    let inside = statements_of(branch.body);
    let [LintNode::Return(_)] = inside.as_slice() else {
        return;
    };
    let Some(after @ LintNode::Return(_)) = following else {
        return;
    };
    let after_return = std::slice::from_ref(after);
    if fingerprint_of_statements(context, &inside)
        != fingerprint_of_statements(context, after_return)
    {
        return;
    }
    let (Some(condition), Some(kept_lines), Some(header)) = (
        context.source_text(branch.condition.span()),
        body_text(context, branch.body),
        first_line(context, branch.span),
    ) else {
        return;
    };
    let branches = "The lines inside this `if` and the `return` right after it do";
    let fix = if branch.condition.contains_call() {
        format!(
            "Keep the call and delete the `if`: write `{condition}` on a line of its own in place of `{header}` and its closing brace, and keep the one `{kept_lines}` after it."
        )
    } else {
        format!(
            "Delete `{header}` and its closing brace, and keep the one `{kept_lines}` after it."
        )
    };
    let vars = HashMap::from([
        ("branches", branches),
        ("condition", condition),
        ("fix", fix.as_str()),
    ]);
    let written = through_closing_brace(branch.span, branch.body.span());
    context.report(IDENTICAL_BRANCHES, &written, &vars);
}

fn body_text<'a>(context: &LintContext<'a>, body: BlockRef) -> Option<&'a str> {
    let text = context.source_text(body.span())?.trim();
    let inner = text.strip_prefix('{').unwrap_or(text);
    let inner = inner.strip_suffix('}').unwrap_or(inner);
    Some(inner.trim())
}
