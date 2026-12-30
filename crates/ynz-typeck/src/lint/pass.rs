use super::{context::LintContext, node::LintNode, node::NodeKind};

pub trait LintPass: Send + Sync {
    fn rule(&self) -> &'static str;
    fn interested_in(&self) -> &'static [NodeKind];
    fn visit(&self, ctx: &LintContext, node: &LintNode);
}
