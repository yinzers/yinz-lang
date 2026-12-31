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

macro_rules! node_lint_pass {
    ($pass:ty, $rule:expr, [$($variant:ident),+ $(,)?] => $visit_node:ident) => {
        impl $crate::lint::pass::LintPass for $pass {
            fn rule(&self) -> &'static str {
                $rule
            }

            fn interested_in(&self) -> &'static [$crate::lint::node::NodeKind] {
                &[$($crate::lint::node::NodeKind::$variant),+]
            }

            fn visit(
                &self,
                ctx: &$crate::lint::context::LintContext,
                node: &$crate::lint::node::LintNode,
            ) {
                self.$visit_node(ctx, node);
            }
        }
    };
}

pub(crate) use node_lint_pass;
