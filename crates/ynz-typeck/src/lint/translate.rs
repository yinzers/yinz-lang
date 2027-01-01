use ynz_ast::nodes::{
    ConstDecl, Expr, FunctionDecl, ImportDecl, ImportKind, Item, MatchArm, OptionsDecl,
    OwnershipModifier, Param, ReExport, ShapeDecl, Stmt, StringPart,
};

use super::node::{
    ArrayLiteralNode, AssignmentNode, BinaryOpNode, BlockRef, BoolLiteralNode, CallNode,
    ConstDefNode, ExprRef, ExpressionStatementNode, FieldAccessNode, FieldAssignmentNode,
    FieldNode, ForNode, FunctionDefNode, IdentifierNode, IfNode, ImportNode, ImportedName,
    IndexAccessNode, IndexAssignmentNode, IntLiteralNode, InterpolatedStringNode, IsNode,
    LetBindingNode, LintNode, MapLiteralNode, MatchArmNode, MatchNode, MethodCallNode,
    NumberLiteralNode, OptionsDefNode, ParameterNode, ParameterOwnership, PostfixOpNode,
    ReExportNode, ReturnNode, ShapeDefNode, ShapeLiteralNode, SpanOnlyNode, StringLiteralNode,
    TypeRef, UnaryOpNode, WhileNode, WrappedCallNode,
};

pub(super) fn from_item(item: &Item) -> LintNode<'_> {
    match item {
        Item::Function(function) => LintNode::FunctionDef(function_def(function)),
        Item::ShapeDecl(shape) => LintNode::ShapeDef(shape_def(shape)),
        Item::OptionsDecl(options) => LintNode::OptionsDef(options_def(options)),
        Item::ImportDecl(import) => LintNode::Import(import_node(import)),
        Item::ConstDecl(constant) => LintNode::ConstDef(const_def(constant)),
        Item::ReExport(re_export) => LintNode::ReExport(re_export_node(re_export)),
    }
}

fn ownership(modifier: &OwnershipModifier) -> ParameterOwnership {
    match modifier {
        OwnershipModifier::Share => ParameterOwnership::Share,
        OwnershipModifier::Lend => ParameterOwnership::Lend,
        OwnershipModifier::Give => ParameterOwnership::Give,
    }
}

fn parameter(param: &Param) -> ParameterNode<'_> {
    ParameterNode {
        name: &param.name,
        name_span: &param.name_span,
        type_span: &param.ty_span,
        ownership: param.ownership.as_ref().map(ownership),
        span: &param.span,
    }
}

fn function_def(function: &FunctionDecl) -> FunctionDefNode<'_> {
    FunctionDefNode {
        name: &function.name,
        name_span: &function.name_span,
        parameters: function.params.iter().map(parameter).collect(),
        can_fail: function.errors_capable,
        is_exported: function.is_exported,
        declaration: function,
        body: BlockRef(&function.body),
        span: &function.span,
    }
}

fn shape_def(shape: &ShapeDecl) -> ShapeDefNode<'_> {
    ShapeDefNode {
        name: &shape.name,
        name_span: &shape.name_span,
        is_base: shape.is_base,
        is_exported: shape.is_exported,
        fields: shape
            .fields
            .iter()
            .map(|field| FieldNode {
                name: &field.name,
                name_span: &field.name_span,
                type_span: &field.ty_span,
            })
            .collect(),
        follows: shape
            .follows
            .iter()
            .map(|(name, span)| (name.as_str(), span))
            .collect(),
        span: &shape.span,
    }
}

fn options_def(options: &OptionsDecl) -> OptionsDefNode<'_> {
    OptionsDefNode {
        name: &options.name,
        name_span: &options.name_span,
        is_exported: options.is_exported,
        variant_names: options
            .variants
            .iter()
            .map(|(name, _, _)| name.as_str())
            .collect(),
        span: &options.span,
    }
}

fn import_node(import: &ImportDecl) -> ImportNode<'_> {
    match &import.kind {
        ImportKind::Named(items) => ImportNode {
            source: &import.source,
            names: items
                .iter()
                .map(|item| ImportedName {
                    exported_name: &item.exported_name,
                    local_name: &item.local_name,
                    local_name_span: &item.local_name_span,
                })
                .collect(),
            namespace_name: None,
            namespace_name_span: None,
            span: &import.span,
        },
        ImportKind::Namespace {
            local_name,
            local_name_span,
        } => ImportNode {
            source: &import.source,
            names: Vec::new(),
            namespace_name: Some(local_name),
            namespace_name_span: Some(local_name_span),
            span: &import.span,
        },
    }
}

fn const_def(constant: &ConstDecl) -> ConstDefNode<'_> {
    ConstDefNode {
        name: &constant.name,
        name_span: &constant.name_span,
        is_exported: constant.is_exported,
        value: ExprRef(&constant.value),
        span: &constant.span,
    }
}

fn re_export_node(re_export: &ReExport) -> ReExportNode<'_> {
    ReExportNode {
        source: &re_export.source,
        names: re_export
            .items
            .iter()
            .map(|item| item.name.as_str())
            .collect(),
        span: &re_export.span,
    }
}

fn match_arm(arm: &MatchArm) -> MatchArmNode<'_> {
    MatchArmNode {
        body: BlockRef(&arm.body),
    }
}

pub(super) fn from_stmt(stmt: &Stmt) -> LintNode<'_> {
    match stmt {
        Stmt::Expr(expression) => LintNode::ExpressionStatement(ExpressionStatementNode {
            expression: ExprRef(expression),
            span: expression.span(),
        }),
        Stmt::Let {
            is_const,
            name,
            name_span,
            ty,
            value,
            span,
        } => LintNode::LetBinding(LetBindingNode {
            name,
            name_span,
            is_const: *is_const,
            has_type_annotation: ty.is_some(),
            type_annotation: ty.as_ref().map(TypeRef),
            value: ExprRef(value),
            span,
        }),
        Stmt::Assign {
            target,
            target_span,
            value,
            span,
        } => LintNode::Assignment(AssignmentNode {
            target,
            target_span,
            value: ExprRef(value),
            span,
        }),
        Stmt::If { cond, body, span } => LintNode::If(IfNode {
            condition: ExprRef(cond),
            body: BlockRef(body),
            span,
        }),
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            span,
        } => LintNode::Match(MatchNode {
            scrutinee: ExprRef(scrutinee),
            arms: arms.iter().map(match_arm).collect(),
            else_body: else_arm.as_ref().map(BlockRef),
            span,
        }),
        Stmt::While { cond, body, span } => LintNode::While(WhileNode {
            condition: ExprRef(cond),
            body: BlockRef(body),
            span,
        }),
        Stmt::For {
            var,
            var_span,
            iter,
            body,
            span,
            ..
        } => LintNode::For(ForNode {
            variable: var,
            variable_span: var_span,
            iterable: ExprRef(iter),
            body: BlockRef(body),
            span,
        }),
        Stmt::Return { value, span } => LintNode::Return(ReturnNode {
            value: value.as_ref().map(ExprRef),
            span,
        }),
        Stmt::FieldAssign {
            target,
            value,
            span,
        } => LintNode::FieldAssignment(FieldAssignmentNode {
            target: ExprRef(target),
            value: ExprRef(value),
            span,
        }),
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            span,
        } => LintNode::IndexAssignment(IndexAssignmentNode {
            receiver: ExprRef(receiver),
            index: ExprRef(index),
            value: ExprRef(value),
            span,
        }),
    }
}

pub(super) fn from_expr(expr: &Expr) -> LintNode<'_> {
    match expr {
        Expr::Ident(name, span) => LintNode::Identifier(IdentifierNode { name, span }),
        Expr::StringLit(bytes, span) => LintNode::StringLiteral(StringLiteralNode { bytes, span }),
        Expr::Call(call) => LintNode::Call(CallNode {
            callee: ExprRef(&call.callee),
            callee_name: match &call.callee {
                Expr::Ident(name, _) => Some(name.as_str()),
                _ => None,
            },
            arguments: call.args.iter().map(ExprRef).collect(),
            span: &call.span,
        }),
        Expr::Error(span) => LintNode::ParseError(SpanOnlyNode { span }),
        Expr::IntLit(value, span) => LintNode::IntLiteral(IntLiteralNode {
            value: *value,
            span,
        }),
        Expr::NumberLit(text, span) => LintNode::NumberLiteral(NumberLiteralNode { text, span }),
        Expr::BoolLit(value, span) => LintNode::BoolLiteral(BoolLiteralNode {
            value: *value,
            span,
        }),
        Expr::BinOp { lhs, rhs, span, .. } => LintNode::BinaryOp(BinaryOpNode {
            left: ExprRef(lhs),
            right: ExprRef(rhs),
            span,
        }),
        Expr::UnaryOp { operand, span, .. } => LintNode::UnaryOp(UnaryOpNode {
            operand: ExprRef(operand),
            span,
        }),
        Expr::MethodCall {
            receiver,
            method,
            method_span,
            args,
            span,
        } => LintNode::MethodCall(MethodCallNode {
            receiver: ExprRef(receiver),
            method,
            method_span,
            arguments: args.iter().map(ExprRef).collect(),
            span,
        }),
        Expr::FieldAccess {
            receiver,
            field,
            field_span,
            span,
        } => LintNode::FieldAccess(FieldAccessNode {
            receiver: ExprRef(receiver),
            field,
            field_span,
            span,
        }),
        Expr::StructLit { fields, span } => LintNode::ShapeLiteral(ShapeLiteralNode {
            field_names: fields.iter().map(|field| field.name.as_str()).collect(),
            field_values: fields.iter().map(|field| ExprRef(&field.value)).collect(),
            span,
        }),
        Expr::PostfixOp { receiver, span, .. } => LintNode::PostfixOp(PostfixOpNode {
            receiver: ExprRef(receiver),
            span,
        }),
        Expr::SelfValue { span } => LintNode::SelfValue(SpanOnlyNode { span }),
        Expr::NoneLit { span } => LintNode::NoneLiteral(SpanOnlyNode { span }),
        Expr::IndexAccess {
            receiver,
            index,
            span,
        } => LintNode::IndexAccess(IndexAccessNode {
            receiver: ExprRef(receiver),
            index: ExprRef(index),
            span,
        }),
        Expr::ArrayLit { elements, span } => LintNode::ArrayLiteral(ArrayLiteralNode {
            elements: elements.iter().map(ExprRef).collect(),
            span,
        }),
        Expr::MapLit { entries, span } => LintNode::MapLiteral(MapLiteralNode {
            entries: entries
                .iter()
                .map(|(key, value)| (ExprRef(key), ExprRef(value)))
                .collect(),
            span,
        }),
        Expr::Is { expr, types, span } => LintNode::Is(IsNode {
            expression: ExprRef(expr),
            type_names: types.iter().map(|listed| listed.name.as_str()).collect(),
            span,
        }),
        Expr::InterpolatedString(parts, span) => {
            LintNode::InterpolatedString(InterpolatedStringNode {
                interpolated: parts
                    .iter()
                    .filter_map(|part| match part {
                        StringPart::Expr(inner, _) => Some(ExprRef(inner)),
                        StringPart::Lit(..) => None,
                    })
                    .collect(),
                span,
            })
        }
        Expr::Wait(operand, span) => LintNode::Wait(WrappedCallNode {
            operand: ExprRef(operand),
            span,
        }),
        Expr::Background(operand, span) => LintNode::Background(WrappedCallNode {
            operand: ExprRef(operand),
            span,
        }),
    }
}
