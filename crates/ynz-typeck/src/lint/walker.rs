use ynz_ast::nodes::{Block, Expr, Item, Module, Stmt};

use super::{context::LintContext, dispatch::Dispatch, node::LintNode, translate};
use crate::string_ownership::children;

pub(super) fn walk_module<'a>(module: &'a Module, dispatch: &Dispatch, ctx: &LintContext<'a>) {
    let walker = Walker { dispatch, ctx };
    for item in &module.items {
        walker.item(item);
    }
}

struct Walker<'w, 'a> {
    dispatch: &'w Dispatch,
    ctx: &'w LintContext<'a>,
}

impl<'a> Walker<'_, 'a> {
    fn dispatch(&self, node: &LintNode) {
        for pass in self.dispatch.passes_for(node.kind()) {
            pass.visit(self.ctx, node);
        }
    }

    fn item(&self, item: &'a Item) {
        self.dispatch(&translate::from_item(item));
        match item {
            Item::Function(function) => {
                self.ctx.enter_function(&function.name);
                self.statements(&function.body);
                self.ctx.leave_function();
            }
            Item::ConstDecl(constant) => self.expr(&constant.value),
            Item::ShapeDecl(shape) => {
                for field in &shape.fields {
                    if let Some(default) = &field.default {
                        self.expr(default);
                    }
                }
            }
            Item::OptionsDecl(_) | Item::ImportDecl(_) | Item::ReExport(_) => {}
        }
    }

    fn statements(&self, block: &'a Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
    }

    fn nested_block(&self, block: &'a Block) {
        self.ctx.enter_block();
        self.statements(block);
        self.ctx.leave_block();
    }

    fn stmt(&self, stmt: &'a Stmt) {
        self.dispatch(&translate::from_stmt(stmt));
        for child in stmt.child_exprs() {
            self.expr(child);
        }
        for block in stmt.child_blocks() {
            self.nested_block(block);
        }
    }

    fn expr(&self, expr: &'a Expr) {
        self.dispatch(&translate::from_expr(expr));
        for child in children(expr) {
            self.expr(child);
        }
    }
}
