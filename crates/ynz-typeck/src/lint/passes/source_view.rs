use ynz_diagnostics::SourceSpan;

use crate::lint::{context::LintContext, node::LintNode};

pub(super) fn line_count(text: &str) -> usize {
    text.lines().count()
}

pub(super) fn first_line<'a>(context: &LintContext<'a>, span: &SourceSpan) -> Option<&'a str> {
    let text = context.source_text(span)?;
    text.lines().next().map(str::trim)
}

pub(super) fn first_line_span(context: &LintContext, span: &SourceSpan) -> Option<SourceSpan> {
    let first_line_length = context.source_text(span)?.lines().next()?.len();
    Some(SourceSpan::new(
        span.file.clone(),
        span.start,
        span.start + first_line_length,
    ))
}

pub(super) fn text_between<'a>(
    context: &LintContext<'a>,
    earlier: &SourceSpan,
    later: &SourceSpan,
) -> Option<&'a str> {
    let gap = SourceSpan::new(earlier.file.clone(), earlier.end, later.start);
    context.source_text(&gap).map(str::trim)
}

pub(super) fn lowercase_first(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_lowercase().chain(characters).collect(),
        None => String::new(),
    }
}

pub(super) fn uppercase_first(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

pub(super) fn block_statement(node: &LintNode<'_>) -> Option<(&'static str, SourceSpan)> {
    match node {
        LintNode::If(statement) => Some((
            "`if` check",
            through_closing_brace(statement.span, statement.body.span()),
        )),
        LintNode::While(statement) => Some((
            "`while` loop",
            through_closing_brace(statement.span, statement.body.span()),
        )),
        LintNode::For(statement) => Some((
            "`for` loop",
            through_closing_brace(statement.span, statement.body.span()),
        )),
        LintNode::Match(statement) => {
            let last_body = statement
                .else_body
                .or_else(|| statement.arms.last().map(|arm| arm.body))
                .map_or(statement.span, |body| body.span());
            Some(("`match`", through_closing_brace(statement.span, last_body)))
        }
        _ => None,
    }
}

pub(super) fn through_closing_brace(statement: &SourceSpan, last_body: &SourceSpan) -> SourceSpan {
    SourceSpan::new(statement.file.clone(), statement.start, last_body.end)
}

pub(super) fn statement_span<'a>(node: &LintNode<'a>) -> Option<&'a SourceSpan> {
    match node {
        LintNode::ExpressionStatement(statement) => Some(statement.span),
        LintNode::LetBinding(statement) => Some(statement.span),
        LintNode::Assignment(statement) => Some(statement.span),
        LintNode::Return(statement) => Some(statement.span),
        LintNode::FieldAssignment(statement) => Some(statement.span),
        LintNode::IndexAssignment(statement) => Some(statement.span),
        LintNode::If(statement) => Some(statement.span),
        LintNode::While(statement) => Some(statement.span),
        LintNode::For(statement) => Some(statement.span),
        LintNode::Match(statement) => Some(statement.span),
        _ => None,
    }
}
