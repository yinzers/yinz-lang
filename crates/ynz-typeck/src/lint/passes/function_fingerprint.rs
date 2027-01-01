use std::{collections::HashMap, fmt::Write};

use ynz_diagnostics::SourceSpan;

use crate::lint::{
    context::LintContext,
    node::{BlockRef, ExprRef, FunctionDefNode, LintNode},
};

use super::source_view::text_between;

pub(super) struct FunctionFingerprint {
    pub text: String,
    pub statement_count: usize,
}

pub(super) fn fingerprint_of(
    context: &LintContext<'_>,
    function: &FunctionDefNode<'_>,
) -> FunctionFingerprint {
    let mut builder = Builder {
        context,
        text: String::new(),
        local_numbers: HashMap::new(),
        next_local_number: 0,
        statement_count: 0,
    };
    builder.signature(function);
    builder.block(function.body);
    FunctionFingerprint {
        text: builder.text,
        statement_count: builder.statement_count,
    }
}

pub(super) fn fingerprint_of_statements(
    context: &LintContext<'_>,
    statements: &[LintNode<'_>],
) -> String {
    let mut builder = Builder {
        context,
        text: String::new(),
        local_numbers: HashMap::new(),
        next_local_number: 0,
        statement_count: 0,
    };
    for statement in statements {
        builder.statement(statement);
    }
    builder.text
}

struct Builder<'context, 'source> {
    context: &'context LintContext<'source>,
    text: String,
    local_numbers: HashMap<String, usize>,
    next_local_number: usize,
    statement_count: usize,
}

impl Builder<'_, '_> {
    fn word(&mut self, word: &str) {
        let _ = write!(self.text, "{}:{} ", word.len(), word);
    }

    fn declare(&mut self, name: &str) {
        self.local_numbers
            .insert(name.to_string(), self.next_local_number);
        self.next_local_number += 1;
    }

    fn name(&mut self, name: &str) {
        match self.local_numbers.get(name) {
            Some(local_number) => {
                let local = format!("local{local_number}");
                self.word(&local);
            }
            None => self.word(name),
        }
    }

    fn text_between(&mut self, earlier: &SourceSpan, later: &SourceSpan) {
        let gap = text_between(self.context, earlier, later).unwrap_or_default();
        self.word(gap);
    }

    fn signature(&mut self, function: &FunctionDefNode<'_>) {
        for parameter in &function.parameters {
            let parameter_type = self
                .context
                .source_text(parameter.type_span)
                .unwrap_or_default();
            self.word(&format!("{:?}", parameter.ownership));
            self.word(parameter_type);
            self.declare(parameter.name);
        }
        let last_written = function
            .parameters
            .last()
            .map_or(function.name_span, |parameter| parameter.span);
        self.text_between(last_written, function.body.span());
    }

    fn block(&mut self, block: BlockRef<'_>) {
        self.word("{");
        for statement in block.statements() {
            self.statement(&statement);
        }
        self.word("}");
    }

    fn statement(&mut self, statement: &LintNode<'_>) {
        self.statement_count += 1;
        match statement {
            LintNode::LetBinding(binding) => {
                self.word(if binding.is_const { "const" } else { "let" });
                self.text_between(binding.name_span, binding.value.span());
                self.expression(binding.value);
                self.declare(binding.name);
            }
            LintNode::Assignment(assignment) => {
                self.word("assign");
                self.name(assignment.target);
                self.expression(assignment.value);
            }
            LintNode::If(branch) => {
                self.word("if");
                self.expression(branch.condition);
                self.block(branch.body);
            }
            LintNode::Match(branching) => {
                self.word("match");
                self.expression(branching.scrutinee);
                let mut previous = branching.scrutinee.span();
                for arm in &branching.arms {
                    self.text_between(previous, arm.body.span());
                    self.block(arm.body);
                    previous = arm.body.span();
                }
                if let Some(else_body) = branching.else_body {
                    self.text_between(previous, else_body.span());
                    self.block(else_body);
                }
            }
            LintNode::While(looping) => {
                self.word("while");
                self.expression(looping.condition);
                self.block(looping.body);
            }
            LintNode::For(looping) => {
                self.word("for");
                self.expression(looping.iterable);
                self.declare(looping.variable);
                self.block(looping.body);
            }
            LintNode::Return(returning) => {
                self.word("return");
                if let Some(value) = returning.value {
                    self.expression(value);
                }
            }
            LintNode::FieldAssignment(assignment) => {
                self.word("assign-field");
                self.expression(assignment.target);
                self.expression(assignment.value);
            }
            LintNode::IndexAssignment(assignment) => {
                self.word("assign-index");
                self.expression(assignment.receiver);
                self.expression(assignment.index);
                self.expression(assignment.value);
            }
            LintNode::ExpressionStatement(statement) => {
                self.word("expression");
                self.expression(statement.expression);
            }
            other => self.word(&format!("other{:?}", other.kind())),
        }
    }

    fn expression(&mut self, expression: ExprRef<'_>) {
        match expression.node() {
            LintNode::Identifier(identifier) => self.name(identifier.name),
            LintNode::StringLiteral(literal) => {
                self.word("string");
                self.word(&String::from_utf8_lossy(literal.bytes));
            }
            LintNode::Call(call) => {
                self.word("call");
                self.expression(call.callee);
                for argument in &call.arguments {
                    self.expression(*argument);
                }
            }
            LintNode::IntLiteral(literal) => self.word(&format!("int{}", literal.value)),
            LintNode::NumberLiteral(literal) => self.word(&format!("number{}", literal.text)),
            LintNode::BoolLiteral(literal) => self.word(&format!("bool{}", literal.value)),
            LintNode::BinaryOp(operation) => {
                self.word("binary");
                self.text_between(operation.left.span(), operation.right.span());
                self.expression(operation.left);
                self.expression(operation.right);
            }
            LintNode::UnaryOp(operation) => {
                let operator = SourceSpan::new(
                    operation.span.file.clone(),
                    operation.span.start,
                    operation.operand.span().start,
                );
                self.word("unary");
                self.word(self.context.source_text(&operator).unwrap_or_default());
                self.expression(operation.operand);
            }
            LintNode::MethodCall(call) => {
                self.word("method");
                self.expression(call.receiver);
                self.word(call.method);
                for argument in &call.arguments {
                    self.expression(*argument);
                }
            }
            LintNode::FieldAccess(access) => {
                self.word("field");
                self.expression(access.receiver);
                self.word(access.field);
            }
            LintNode::ShapeLiteral(literal) => {
                self.word("shape");
                for (field_name, field_value) in
                    literal.field_names.iter().zip(&literal.field_values)
                {
                    self.word(field_name);
                    self.expression(*field_value);
                }
            }
            LintNode::PostfixOp(operation) => {
                self.word("postfix");
                self.expression(operation.receiver);
                let operator = SourceSpan::new(
                    operation.span.file.clone(),
                    operation.receiver.span().end,
                    operation.span.end,
                );
                self.word(self.context.source_text(&operator).unwrap_or_default());
            }
            LintNode::IndexAccess(access) => {
                self.word("index");
                self.expression(access.receiver);
                self.expression(access.index);
            }
            LintNode::ArrayLiteral(literal) => {
                self.word("array");
                for element in &literal.elements {
                    self.expression(*element);
                }
            }
            LintNode::MapLiteral(literal) => {
                self.word("map");
                for (key, value) in &literal.entries {
                    self.expression(*key);
                    self.expression(*value);
                }
            }
            LintNode::Is(check) => {
                self.word("is");
                self.expression(check.expression);
                for type_name in &check.type_names {
                    self.word(type_name);
                }
            }
            LintNode::InterpolatedString(string) => {
                self.word("interpolated");
                let mut written_up_to = string.span.start;
                for part in &string.interpolated {
                    let before =
                        SourceSpan::new(string.span.file.clone(), written_up_to, part.span().start);
                    self.word(self.context.source_text(&before).unwrap_or_default());
                    self.expression(*part);
                    written_up_to = part.span().end;
                }
                let rest =
                    SourceSpan::new(string.span.file.clone(), written_up_to, string.span.end);
                self.word(self.context.source_text(&rest).unwrap_or_default());
            }
            LintNode::Wait(wrapped) => {
                self.word("wait");
                self.expression(wrapped.operand);
            }
            LintNode::Background(wrapped) => {
                self.word("background");
                self.expression(wrapped.operand);
            }
            other => self.word(&format!("other{:?}", other.kind())),
        }
    }
}
