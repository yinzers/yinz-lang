use crate::nodes::{Block, Expr, MatchPatternKind, Stmt};

impl Stmt {
    pub fn child_exprs(&self) -> Vec<&Expr> {
        match self {
            Stmt::Expr(expression) => vec![expression],
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => vec![value],
            Stmt::If { cond, .. } | Stmt::While { cond, .. } => vec![cond],
            Stmt::Match {
                scrutinee, arms, ..
            } => {
                let mut all = vec![scrutinee];
                all.extend(arms.iter().filter_map(|arm| match &arm.pattern.kind {
                    MatchPatternKind::Value(pattern) => Some(pattern),
                    MatchPatternKind::Is(_) | MatchPatternKind::OptionName(_) => None,
                }));
                all
            }
            Stmt::For { iter, .. } => vec![iter],
            Stmt::Return { value, .. } => value.iter().collect(),
            Stmt::FieldAssign { target, value, .. } => vec![target.as_ref(), value],
            Stmt::IndexAssign {
                receiver,
                index,
                value,
                ..
            } => vec![receiver.as_ref(), index.as_ref(), value],
        }
    }

    pub fn child_blocks(&self) -> Vec<&Block> {
        match self {
            Stmt::IndexAssign { .. }
            | Stmt::FieldAssign { .. }
            | Stmt::Return { .. }
            | Stmt::Assign { .. }
            | Stmt::Let { .. }
            | Stmt::Expr(_) => Vec::new(),
            Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => {
                vec![body]
            }
            Stmt::Match { arms, else_arm, .. } => arms
                .iter()
                .map(|arm| &arm.body)
                .chain(else_arm.iter())
                .collect(),
        }
    }
}
