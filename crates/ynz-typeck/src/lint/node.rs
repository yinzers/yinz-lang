use ynz_ast::nodes::{Block, Expr, FunctionDecl, Stmt, Type};
use ynz_diagnostics::SourceSpan;

use crate::array_promotion::{promoted_array_lets_of_function, PromotedArrayLet};
use crate::return_paths::{analyze_return_paths, CoveringMatches, DeadRun};
use crate::static_key_map::{promoted_static_key_maps_of_function, PromotedStaticKeyMap};
use crate::string_append::{promoted_string_appends_of_function, PromotedStringAppend};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeKind {
    FunctionDef,
    ShapeDef,
    OptionsDef,
    Import,
    ConstDef,
    ReExport,
    ExpressionStatement,
    LetBinding,
    Assignment,
    If,
    Match,
    While,
    For,
    Return,
    FieldAssignment,
    IndexAssignment,
    Identifier,
    StringLiteral,
    Call,
    ParseError,
    IntLiteral,
    NumberLiteral,
    BoolLiteral,
    BinaryOp,
    UnaryOp,
    MethodCall,
    FieldAccess,
    ShapeLiteral,
    PostfixOp,
    SelfValue,
    NoneLiteral,
    IndexAccess,
    ArrayLiteral,
    MapLiteral,
    Is,
    InterpolatedString,
    Wait,
    Background,
}

impl NodeKind {
    pub const ALL: [NodeKind; 38] = [
        NodeKind::FunctionDef,
        NodeKind::ShapeDef,
        NodeKind::OptionsDef,
        NodeKind::Import,
        NodeKind::ConstDef,
        NodeKind::ReExport,
        NodeKind::ExpressionStatement,
        NodeKind::LetBinding,
        NodeKind::Assignment,
        NodeKind::If,
        NodeKind::Match,
        NodeKind::While,
        NodeKind::For,
        NodeKind::Return,
        NodeKind::FieldAssignment,
        NodeKind::IndexAssignment,
        NodeKind::Identifier,
        NodeKind::StringLiteral,
        NodeKind::Call,
        NodeKind::ParseError,
        NodeKind::IntLiteral,
        NodeKind::NumberLiteral,
        NodeKind::BoolLiteral,
        NodeKind::BinaryOp,
        NodeKind::UnaryOp,
        NodeKind::MethodCall,
        NodeKind::FieldAccess,
        NodeKind::ShapeLiteral,
        NodeKind::PostfixOp,
        NodeKind::SelfValue,
        NodeKind::NoneLiteral,
        NodeKind::IndexAccess,
        NodeKind::ArrayLiteral,
        NodeKind::MapLiteral,
        NodeKind::Is,
        NodeKind::InterpolatedString,
        NodeKind::Wait,
        NodeKind::Background,
    ];
}

#[derive(Clone, Copy)]
pub struct ExprRef<'a>(pub(super) &'a Expr);

impl<'a> ExprRef<'a> {
    pub fn node(self) -> LintNode<'a> {
        LintNode::from_expr(self.0)
    }

    pub fn span(self) -> &'a SourceSpan {
        self.0.span()
    }

    pub fn contains_call(self) -> bool {
        super::references::contains_call(self.0)
    }
}

#[derive(Clone, Copy)]
pub struct TypeRef<'a>(pub(super) &'a Type);

impl TypeRef<'_> {
    pub fn is_float(self) -> bool {
        matches!(self.0, Type::Float)
    }
}

#[derive(Clone, Copy)]
pub struct BlockRef<'a>(pub(super) &'a Block);

impl<'a> BlockRef<'a> {
    pub fn statements(self) -> impl Iterator<Item = LintNode<'a>> {
        self.0.stmts.iter().map(LintNode::from_stmt)
    }

    pub fn statement_count(self) -> usize {
        self.0.stmts.len()
    }

    pub fn span(self) -> &'a SourceSpan {
        &self.0.span
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterOwnership {
    Share,
    Lend,
    Give,
}

pub struct ParameterNode<'a> {
    pub name: &'a str,
    pub name_span: &'a SourceSpan,
    pub type_span: &'a SourceSpan,
    pub ownership: Option<ParameterOwnership>,
    pub span: &'a SourceSpan,
}

pub struct FunctionDefNode<'a> {
    pub(super) declaration: &'a FunctionDecl,
    pub name: &'a str,
    pub name_span: &'a SourceSpan,
    pub parameters: Vec<ParameterNode<'a>>,
    pub can_fail: bool,
    pub is_exported: bool,
    pub body: BlockRef<'a>,
    pub span: &'a SourceSpan,
}

impl FunctionDefNode<'_> {
    pub fn promoted_array_lets(&self) -> Vec<PromotedArrayLet> {
        promoted_array_lets_of_function(self.declaration)
    }

    pub fn promoted_string_appends(&self) -> Vec<PromotedStringAppend> {
        promoted_string_appends_of_function(self.declaration)
    }

    pub fn dead_code_runs(&self, covering_matches: &CoveringMatches) -> Vec<DeadRun> {
        analyze_return_paths(&self.declaration.body, covering_matches).dead_code
    }

    pub fn promoted_static_key_maps(&self) -> Vec<PromotedStaticKeyMap> {
        promoted_static_key_maps_of_function(self.declaration)
    }
}

pub struct FieldNode<'a> {
    pub name: &'a str,
    pub name_span: &'a SourceSpan,
    pub type_span: &'a SourceSpan,
}

pub struct ShapeDefNode<'a> {
    pub name: &'a str,
    pub name_span: &'a SourceSpan,
    pub is_base: bool,
    pub is_exported: bool,
    pub fields: Vec<FieldNode<'a>>,
    pub follows: Vec<(&'a str, &'a SourceSpan)>,
    pub span: &'a SourceSpan,
}

pub struct OptionsDefNode<'a> {
    pub name: &'a str,
    pub name_span: &'a SourceSpan,
    pub is_exported: bool,
    pub variant_names: Vec<&'a str>,
    pub span: &'a SourceSpan,
}

pub struct ImportedName<'a> {
    pub exported_name: &'a str,
    pub local_name: &'a str,
    pub local_name_span: &'a SourceSpan,
}

pub struct ImportNode<'a> {
    pub source: &'a str,
    pub names: Vec<ImportedName<'a>>,
    pub namespace_name: Option<&'a str>,
    pub namespace_name_span: Option<&'a SourceSpan>,
    pub span: &'a SourceSpan,
}

pub struct ConstDefNode<'a> {
    pub name: &'a str,
    pub name_span: &'a SourceSpan,
    pub is_exported: bool,
    pub value: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct ReExportNode<'a> {
    pub source: &'a str,
    pub names: Vec<&'a str>,
    pub span: &'a SourceSpan,
}

pub struct ExpressionStatementNode<'a> {
    pub expression: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct LetBindingNode<'a> {
    pub name: &'a str,
    pub name_span: &'a SourceSpan,
    pub is_const: bool,
    pub has_type_annotation: bool,
    pub type_annotation: Option<TypeRef<'a>>,
    pub value: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct AssignmentNode<'a> {
    pub target: &'a str,
    pub target_span: &'a SourceSpan,
    pub value: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct IfNode<'a> {
    pub condition: ExprRef<'a>,
    pub body: BlockRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct MatchArmNode<'a> {
    pub body: BlockRef<'a>,
}

pub struct MatchNode<'a> {
    pub scrutinee: ExprRef<'a>,
    pub arms: Vec<MatchArmNode<'a>>,
    pub else_body: Option<BlockRef<'a>>,
    pub span: &'a SourceSpan,
}

pub struct WhileNode<'a> {
    pub condition: ExprRef<'a>,
    pub body: BlockRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct ForNode<'a> {
    pub variable: &'a str,
    pub variable_span: &'a SourceSpan,
    pub iterable: ExprRef<'a>,
    pub body: BlockRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct ReturnNode<'a> {
    pub value: Option<ExprRef<'a>>,
    pub span: &'a SourceSpan,
}

pub struct FieldAssignmentNode<'a> {
    pub target: ExprRef<'a>,
    pub value: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct IndexAssignmentNode<'a> {
    pub receiver: ExprRef<'a>,
    pub index: ExprRef<'a>,
    pub value: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct IdentifierNode<'a> {
    pub name: &'a str,
    pub span: &'a SourceSpan,
}

pub struct StringLiteralNode<'a> {
    pub bytes: &'a [u8],
    pub span: &'a SourceSpan,
}

pub struct CallNode<'a> {
    pub callee: ExprRef<'a>,
    pub callee_name: Option<&'a str>,
    pub arguments: Vec<ExprRef<'a>>,
    pub span: &'a SourceSpan,
}

pub struct SpanOnlyNode<'a> {
    pub span: &'a SourceSpan,
}

pub struct IntLiteralNode<'a> {
    pub value: i64,
    pub span: &'a SourceSpan,
}

pub struct NumberLiteralNode<'a> {
    pub text: &'a str,
    pub span: &'a SourceSpan,
}

pub struct BoolLiteralNode<'a> {
    pub value: bool,
    pub span: &'a SourceSpan,
}

pub struct BinaryOpNode<'a> {
    pub left: ExprRef<'a>,
    pub right: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct UnaryOpNode<'a> {
    pub operand: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct MethodCallNode<'a> {
    pub receiver: ExprRef<'a>,
    pub method: &'a str,
    pub method_span: &'a SourceSpan,
    pub arguments: Vec<ExprRef<'a>>,
    pub span: &'a SourceSpan,
}

pub struct FieldAccessNode<'a> {
    pub receiver: ExprRef<'a>,
    pub field: &'a str,
    pub field_span: &'a SourceSpan,
    pub span: &'a SourceSpan,
}

pub struct ShapeLiteralNode<'a> {
    pub field_names: Vec<&'a str>,
    pub field_values: Vec<ExprRef<'a>>,
    pub span: &'a SourceSpan,
}

pub struct PostfixOpNode<'a> {
    pub receiver: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct IndexAccessNode<'a> {
    pub receiver: ExprRef<'a>,
    pub index: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub struct ArrayLiteralNode<'a> {
    pub elements: Vec<ExprRef<'a>>,
    pub span: &'a SourceSpan,
}

pub struct MapLiteralNode<'a> {
    pub entries: Vec<(ExprRef<'a>, ExprRef<'a>)>,
    pub span: &'a SourceSpan,
}

pub struct IsNode<'a> {
    pub expression: ExprRef<'a>,
    pub type_names: Vec<&'a str>,
    pub span: &'a SourceSpan,
}

pub struct InterpolatedStringNode<'a> {
    pub interpolated: Vec<ExprRef<'a>>,
    pub span: &'a SourceSpan,
}

pub struct WrappedCallNode<'a> {
    pub operand: ExprRef<'a>,
    pub span: &'a SourceSpan,
}

pub enum LintNode<'a> {
    FunctionDef(FunctionDefNode<'a>),
    ShapeDef(ShapeDefNode<'a>),
    OptionsDef(OptionsDefNode<'a>),
    Import(ImportNode<'a>),
    ConstDef(ConstDefNode<'a>),
    ReExport(ReExportNode<'a>),
    ExpressionStatement(ExpressionStatementNode<'a>),
    LetBinding(LetBindingNode<'a>),
    Assignment(AssignmentNode<'a>),
    If(IfNode<'a>),
    Match(MatchNode<'a>),
    While(WhileNode<'a>),
    For(ForNode<'a>),
    Return(ReturnNode<'a>),
    FieldAssignment(FieldAssignmentNode<'a>),
    IndexAssignment(IndexAssignmentNode<'a>),
    Identifier(IdentifierNode<'a>),
    StringLiteral(StringLiteralNode<'a>),
    Call(CallNode<'a>),
    ParseError(SpanOnlyNode<'a>),
    IntLiteral(IntLiteralNode<'a>),
    NumberLiteral(NumberLiteralNode<'a>),
    BoolLiteral(BoolLiteralNode<'a>),
    BinaryOp(BinaryOpNode<'a>),
    UnaryOp(UnaryOpNode<'a>),
    MethodCall(MethodCallNode<'a>),
    FieldAccess(FieldAccessNode<'a>),
    ShapeLiteral(ShapeLiteralNode<'a>),
    PostfixOp(PostfixOpNode<'a>),
    SelfValue(SpanOnlyNode<'a>),
    NoneLiteral(SpanOnlyNode<'a>),
    IndexAccess(IndexAccessNode<'a>),
    ArrayLiteral(ArrayLiteralNode<'a>),
    MapLiteral(MapLiteralNode<'a>),
    Is(IsNode<'a>),
    InterpolatedString(InterpolatedStringNode<'a>),
    Wait(WrappedCallNode<'a>),
    Background(WrappedCallNode<'a>),
}

impl<'a> LintNode<'a> {
    pub fn from_stmt(stmt: &'a Stmt) -> LintNode<'a> {
        super::translate::from_stmt(stmt)
    }

    pub fn from_expr(expr: &'a Expr) -> LintNode<'a> {
        super::translate::from_expr(expr)
    }

    pub fn kind(&self) -> NodeKind {
        match self {
            LintNode::FunctionDef(_) => NodeKind::FunctionDef,
            LintNode::ShapeDef(_) => NodeKind::ShapeDef,
            LintNode::OptionsDef(_) => NodeKind::OptionsDef,
            LintNode::Import(_) => NodeKind::Import,
            LintNode::ConstDef(_) => NodeKind::ConstDef,
            LintNode::ReExport(_) => NodeKind::ReExport,
            LintNode::ExpressionStatement(_) => NodeKind::ExpressionStatement,
            LintNode::LetBinding(_) => NodeKind::LetBinding,
            LintNode::Assignment(_) => NodeKind::Assignment,
            LintNode::If(_) => NodeKind::If,
            LintNode::Match(_) => NodeKind::Match,
            LintNode::While(_) => NodeKind::While,
            LintNode::For(_) => NodeKind::For,
            LintNode::Return(_) => NodeKind::Return,
            LintNode::FieldAssignment(_) => NodeKind::FieldAssignment,
            LintNode::IndexAssignment(_) => NodeKind::IndexAssignment,
            LintNode::Identifier(_) => NodeKind::Identifier,
            LintNode::StringLiteral(_) => NodeKind::StringLiteral,
            LintNode::Call(_) => NodeKind::Call,
            LintNode::ParseError(_) => NodeKind::ParseError,
            LintNode::IntLiteral(_) => NodeKind::IntLiteral,
            LintNode::NumberLiteral(_) => NodeKind::NumberLiteral,
            LintNode::BoolLiteral(_) => NodeKind::BoolLiteral,
            LintNode::BinaryOp(_) => NodeKind::BinaryOp,
            LintNode::UnaryOp(_) => NodeKind::UnaryOp,
            LintNode::MethodCall(_) => NodeKind::MethodCall,
            LintNode::FieldAccess(_) => NodeKind::FieldAccess,
            LintNode::ShapeLiteral(_) => NodeKind::ShapeLiteral,
            LintNode::PostfixOp(_) => NodeKind::PostfixOp,
            LintNode::SelfValue(_) => NodeKind::SelfValue,
            LintNode::NoneLiteral(_) => NodeKind::NoneLiteral,
            LintNode::IndexAccess(_) => NodeKind::IndexAccess,
            LintNode::ArrayLiteral(_) => NodeKind::ArrayLiteral,
            LintNode::MapLiteral(_) => NodeKind::MapLiteral,
            LintNode::Is(_) => NodeKind::Is,
            LintNode::InterpolatedString(_) => NodeKind::InterpolatedString,
            LintNode::Wait(_) => NodeKind::Wait,
            LintNode::Background(_) => NodeKind::Background,
        }
    }
}
