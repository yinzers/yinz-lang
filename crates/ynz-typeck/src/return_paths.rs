use std::collections::HashSet;

use ynz_ast::nodes::{Block, Expr, Stmt};
use ynz_diagnostics::SourceSpan;

pub type CoveringMatches = HashSet<(usize, usize)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeadCause {
    AfterReturn,
    AfterCoveringWhen,
    AfterEndlessLoop,
}

/// The statements of one block that follow a statement which never lets control reach them:
/// `span` runs from the first dead statement to the end of the last, and `statement_count` is how
/// many statements it holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeadRun {
    pub span: SourceSpan,
    pub statement_count: usize,
    pub cause: DeadCause,
}

/// Result of a structural return-path analysis over a block.
pub struct ReturnAnalysis {
    /// True when every possible execution path through the block ends with a `return`.
    pub all_paths_return: bool,
    /// The runs of statements that are structurally unreachable, one run per block.
    pub dead_code: Vec<DeadRun>,
}

fn is_endless_loop(condition: &Expr) -> bool {
    matches!(condition, Expr::BoolLit(true, _))
}

pub fn analyze_return_paths(block: &Block, covering: &CoveringMatches) -> ReturnAnalysis {
    analyze_stmts(&block.stmts, covering)
}

pub fn analyze_stmts(stmts: &[Stmt], covering: &CoveringMatches) -> ReturnAnalysis {
    let mut dead = Vec::new();
    let mut definite_return = false;
    let mut ends_the_block: Option<DeadCause> = None;
    let mut dead_run: Option<DeadRun> = None;

    for stmt in stmts {
        if let Some(cause) = ends_the_block {
            let span = stmt.span();
            match &mut dead_run {
                Some(run) => {
                    run.span.end = span.end;
                    run.statement_count += 1;
                }
                None => {
                    dead_run = Some(DeadRun {
                        span: span.clone(),
                        statement_count: 1,
                        cause,
                    });
                }
            }
            continue;
        }

        match stmt {
            Stmt::Return { .. } => {
                definite_return = true;
                ends_the_block = Some(DeadCause::AfterReturn);
            }
            Stmt::Match {
                arms,
                else_arm,
                span,
                ..
            } => {
                let mut every_arm_returns = true;
                for arm in arms {
                    let inner = analyze_stmts(&arm.body.stmts, covering);
                    dead.extend(inner.dead_code);
                    every_arm_returns &= inner.all_paths_return;
                }
                let every_value_enters_an_arm = match else_arm {
                    Some(else_body) => {
                        let inner = analyze_stmts(&else_body.stmts, covering);
                        dead.extend(inner.dead_code);
                        every_arm_returns &= inner.all_paths_return;
                        true
                    }
                    None => covering.contains(&(span.start, span.end)),
                };
                if every_arm_returns && every_value_enters_an_arm {
                    definite_return = true;
                    ends_the_block = Some(DeadCause::AfterCoveringWhen);
                }
            }
            Stmt::If { body, .. } => {
                let inner = analyze_stmts(&body.stmts, covering);
                dead.extend(inner.dead_code);
            }
            Stmt::While { cond, body, .. } => {
                let inner = analyze_stmts(&body.stmts, covering);
                dead.extend(inner.dead_code);
                if is_endless_loop(cond) {
                    ends_the_block = Some(DeadCause::AfterEndlessLoop);
                }
            }
            Stmt::For { body, .. } => {
                let inner = analyze_stmts(&body.stmts, covering);
                dead.extend(inner.dead_code);
            }
            Stmt::Expr(_) | Stmt::Let { .. } | Stmt::Assign { .. } => {}
            // M4: field assignment — same as a bare expression for return-path purposes.
            Stmt::FieldAssign { .. } => {}
            // M5 P1: index assignment — same as a bare expression for return-path purposes.
            Stmt::IndexAssign { .. } => {}
        }
    }

    dead.extend(dead_run);
    ReturnAnalysis {
        all_paths_return: definite_return,
        dead_code: dead,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ynz_ast::nodes::{Block, Expr, MatchArm, MatchPattern, MatchPatternKind, Stmt};
    use ynz_diagnostics::SourceSpan;

    fn span() -> SourceSpan {
        SourceSpan::new("test.ynz", 0, 1)
    }

    fn err_expr() -> Expr {
        Expr::Error(span())
    }

    fn empty_block() -> Block {
        Block {
            stmts: vec![],
            span: span(),
        }
    }

    fn return_block() -> Block {
        Block {
            stmts: vec![Stmt::Return {
                value: None,
                span: span(),
            }],
            span: span(),
        }
    }

    fn block_of(stmts: Vec<Stmt>) -> Block {
        Block {
            stmts,
            span: span(),
        }
    }

    /// `match x { 1 => return; <else_arm> }`, the one value arm returning.
    fn match_with_returning_arm(else_arm: Option<Block>) -> Stmt {
        let arm = MatchArm {
            pattern: MatchPattern {
                kind: MatchPatternKind::Value(err_expr()),
                span: span(),
            },
            body: return_block(),
            arrow_span: span(),
        };
        Stmt::Match {
            scrutinee: err_expr(),
            arms: vec![arm],
            else_arm,
            span: span(),
        }
    }

    /// One named test per case so the runner names the failing case.
    macro_rules! all_paths_return_case {
        ($test_name:ident, $block:expr, $expected:expr) => {
            // bug: a function with a path that falls off the end is accepted, or one whose every path returns is refused as missing a return | tier: High
            #[test]
            fn $test_name() {
                let result = analyze_return_paths(&$block, &CoveringMatches::new());
                assert_eq!(result.all_paths_return, $expected);
            }
        };
    }

    // Case bug: an empty block is claimed to return.
    all_paths_return_case!(empty_block_does_not_return, empty_block(), false);
    // Case bug: the simplest valid function (one explicit return) is refused.
    all_paths_return_case!(
        single_return_stmt_returns_on_all_paths,
        return_block(),
        true
    );
    // Case bug: a statement after a return (dead code) makes the block stop counting as returning.
    all_paths_return_case!(
        return_followed_by_a_statement_still_returns,
        block_of(vec![
            Stmt::Return {
                value: None,
                span: span()
            },
            Stmt::Expr(err_expr())
        ]),
        true
    );
    // Case bug: `if (cond) { return }` is claimed to cover the false branch.
    all_paths_return_case!(
        simple_if_body_return_does_not_cover_all_paths,
        block_of(vec![Stmt::If {
            cond: err_expr(),
            body: return_block(),
            span: span()
        }]),
        false
    );
    // Case bug: a match whose every arm and else arm return is refused.
    all_paths_return_case!(
        match_with_else_all_arms_return_covers_all_paths,
        block_of(vec![match_with_returning_arm(Some(return_block()))]),
        true
    );
    // Case bug: a match with no else arm is claimed to cover the no-arm-matches path.
    all_paths_return_case!(
        match_without_else_does_not_cover_all_paths,
        block_of(vec![match_with_returning_arm(None)]),
        false
    );

    fn match_whose_arm_falls_through() -> Stmt {
        let arm = MatchArm {
            pattern: MatchPattern {
                kind: MatchPatternKind::Value(err_expr()),
                span: span(),
            },
            body: empty_block(),
            arrow_span: span(),
        };
        Stmt::Match {
            scrutinee: err_expr(),
            arms: vec![arm],
            else_arm: None,
            span: span(),
        }
    }

    fn dead_return_span() -> SourceSpan {
        SourceSpan::new("test.ynz", 5, 6)
    }

    fn return_at_dead_span() -> Stmt {
        Stmt::Return {
            value: None,
            span: dead_return_span(),
        }
    }

    macro_rules! covering_match_case {
        ($test_name:ident, $block:expr, $expected_returns:expr, $expected_dead:expr) => {
            // bug: a `when` that covers every case without `else =>` is refused as falling off the end, a covering `when` with a falling-through arm is claimed to return, or a `return` after a returning one is not reported as dead code | tier: High
            #[test]
            fn $test_name() {
                let covering: CoveringMatches = [(0, 1)].into_iter().collect();
                let analysis = analyze_return_paths(&$block, &covering);
                assert_eq!(analysis.all_paths_return, $expected_returns);
                assert_eq!(analysis.dead_code, $expected_dead);
            }
        };
    }

    covering_match_case!(
        covering_match_with_returning_arms_returns_on_all_paths,
        block_of(vec![match_with_returning_arm(None)]),
        true,
        Vec::<DeadRun>::new()
    );
    covering_match_case!(
        covering_match_with_a_falling_through_arm_does_not_return,
        block_of(vec![match_whose_arm_falls_through()]),
        false,
        Vec::<DeadRun>::new()
    );
    covering_match_case!(
        return_after_a_covering_returning_match_is_dead_code,
        block_of(vec![match_with_returning_arm(None), return_at_dead_span()]),
        true,
        vec![DeadRun {
            span: dead_return_span(),
            statement_count: 1,
            cause: DeadCause::AfterCoveringWhen
        }]
    );

    // Case bug: two statements after a `return` are reported as two runs, or as code that can run.
    covering_match_case!(
        statements_after_a_return_are_one_run_from_the_first_to_the_last,
        block_of(vec![
            Stmt::Return {
                value: None,
                span: span()
            },
            Stmt::Expr(err_expr()),
            return_at_dead_span()
        ]),
        true,
        vec![DeadRun {
            span: SourceSpan::new("test.ynz", 0, 6),
            statement_count: 2,
            cause: DeadCause::AfterReturn
        }]
    );
    // Case bug: code after `while (true)` is treated as reachable, or the endless loop is claimed to return.
    covering_match_case!(
        statement_after_an_endless_loop_is_dead_and_the_loop_does_not_return,
        block_of(vec![
            Stmt::While {
                cond: Expr::BoolLit(true, span()),
                body: empty_block(),
                span: span()
            },
            return_at_dead_span()
        ]),
        false,
        vec![DeadRun {
            span: dead_return_span(),
            statement_count: 1,
            cause: DeadCause::AfterEndlessLoop
        }]
    );
    // Case bug: `while (cond) { return }` is claimed to return though the loop may run zero times.
    all_paths_return_case!(
        while_loop_body_return_does_not_cover_all_paths,
        block_of(vec![Stmt::While {
            cond: err_expr(),
            body: return_block(),
            span: span()
        }]),
        false
    );
    // Case bug: `for (i in range(0, 0)) { return }` is claimed to return though the body may never run.
    all_paths_return_case!(
        for_loop_body_return_does_not_cover_all_paths,
        block_of(vec![Stmt::For {
            var: "i".into(),
            var_span: span(),
            iter: err_expr(),
            body: return_block(),
            span: span(),
            destructure_pattern: None,
            map_destructure_pattern: None,
        }]),
        false
    );
}
