use ynz_ast::nodes::{Block, Expr, Item, MatchPatternKind, Module, Stmt, StringPart};

use super::{context::LintContext, dispatch::Dispatch, node::LintNode, translate};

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
        match stmt {
            Stmt::Expr(expression) => self.expr(expression),
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => self.expr(value),
            Stmt::If { cond, body, .. } | Stmt::While { cond, body, .. } => {
                self.expr(cond);
                self.nested_block(body);
            }
            Stmt::Match {
                scrutinee,
                arms,
                else_arm,
                ..
            } => {
                self.expr(scrutinee);
                for arm in arms {
                    if let MatchPatternKind::Value(pattern) = &arm.pattern.kind {
                        self.expr(pattern);
                    }
                    self.nested_block(&arm.body);
                }
                if let Some(else_block) = else_arm {
                    self.nested_block(else_block);
                }
            }
            Stmt::For { iter, body, .. } => {
                self.expr(iter);
                self.nested_block(body);
            }
            Stmt::Return { value, .. } => {
                if let Some(returned) = value {
                    self.expr(returned);
                }
            }
            Stmt::FieldAssign { target, value, .. } => {
                self.expr(target);
                self.expr(value);
            }
            Stmt::IndexAssign {
                receiver,
                index,
                value,
                ..
            } => {
                self.expr(receiver);
                self.expr(index);
                self.expr(value);
            }
        }
    }

    fn expr(&self, expr: &'a Expr) {
        self.dispatch(&translate::from_expr(expr));
        match expr {
            Expr::Ident(..)
            | Expr::StringLit(..)
            | Expr::Error(_)
            | Expr::IntLit(..)
            | Expr::NumberLit(..)
            | Expr::BoolLit(..)
            | Expr::SelfValue { .. }
            | Expr::NoneLit { .. } => {}
            Expr::Call(call) => {
                self.expr(&call.callee);
                for argument in &call.args {
                    self.expr(argument);
                }
            }
            Expr::BinOp { lhs, rhs, .. } => {
                self.expr(lhs);
                self.expr(rhs);
            }
            Expr::UnaryOp { operand, .. } => self.expr(operand),
            Expr::MethodCall { receiver, args, .. } => {
                self.expr(receiver);
                for argument in args {
                    self.expr(argument);
                }
            }
            Expr::FieldAccess { receiver, .. } | Expr::PostfixOp { receiver, .. } => {
                self.expr(receiver)
            }
            Expr::StructLit { fields, .. } => {
                for field in fields {
                    self.expr(&field.value);
                }
            }
            Expr::IndexAccess {
                receiver, index, ..
            } => {
                self.expr(receiver);
                self.expr(index);
            }
            Expr::ArrayLit { elements, .. } => {
                for element in elements {
                    self.expr(element);
                }
            }
            Expr::MapLit { entries, .. } => {
                for (key, value) in entries {
                    self.expr(key);
                    self.expr(value);
                }
            }
            Expr::Is { expr: inner, .. } => self.expr(inner),
            Expr::InterpolatedString(parts, _) => {
                for part in parts {
                    if let StringPart::Expr(inner, _) = part {
                        self.expr(inner);
                    }
                }
            }
            Expr::Wait(operand, _) | Expr::Background(operand, _) => self.expr(operand),
        }
    }
}
