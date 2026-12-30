use super::{
    context::LintContext,
    node::{FunctionDefNode, LintNode, NodeKind},
};

pub trait LintPass: Send + Sync {
    fn rule(&self) -> &'static str;
    fn interested_in(&self) -> &'static [NodeKind];
    fn visit(&self, ctx: &LintContext, node: &LintNode);
}

pub trait FunctionLintPass: Send + Sync {
    fn function_rule(&self) -> &'static str;
    fn visit_function(&self, ctx: &LintContext, function: &FunctionDefNode);
}

impl<Pass: FunctionLintPass> LintPass for Pass {
    fn rule(&self) -> &'static str {
        self.function_rule()
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::FunctionDef]
    }

    fn visit(&self, ctx: &LintContext, node: &LintNode) {
        if let LintNode::FunctionDef(function) = node {
            self.visit_function(ctx, function);
        }
    }
}
