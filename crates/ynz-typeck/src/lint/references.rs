use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{
    Block, Expr, FunctionDecl, GenericParam, Item, MatchPatternKind, Module, Stmt, Type,
    UnaryOpKind,
};

use crate::string_ownership::children;

#[derive(Default)]
pub struct ReferenceIndex {
    value_names: HashSet<String>,
    type_names: HashSet<String>,
    dynamic_contract_names: HashSet<String>,
    names_in_exported_signatures: HashSet<String>,
    unused_variables: HashMap<usize, bool>,
    unused_parameters: HashSet<usize>,
    redeclared_names: HashMap<usize, OuterDeclaration>,
    constant_conditions: HashMap<usize, ConstantCondition>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OuterDeclaration {
    Parameter,
    Variable,
    LoopVariable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedConstant {
    pub name: String,
    pub value: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConstantCondition {
    pub always: bool,
    pub named_constant: Option<NamedConstant>,
}

impl ReferenceIndex {
    pub fn build(module: &Module) -> Self {
        let mut collector = Collector {
            module_bool_constants: bool_constants_of(module),
            ..Collector::default()
        };
        for item in &module.items {
            collector.item(item);
        }
        collector.index
    }

    pub fn is_name_used(&self, name: &str) -> bool {
        self.value_names.contains(name) || self.type_names.contains(name)
    }

    pub fn is_value_used(&self, name: &str) -> bool {
        self.value_names.contains(name)
    }

    pub fn is_contract_taken_dynamically(&self, contract: &str) -> bool {
        self.dynamic_contract_names.contains(contract)
    }

    pub fn is_named_in_exported_signature(&self, name: &str) -> bool {
        self.names_in_exported_signatures.contains(name)
    }

    pub fn unused_variable_initializer_calls(&self, name_start: usize) -> Option<bool> {
        self.unused_variables.get(&name_start).copied()
    }

    pub fn is_parameter_unused(&self, name_start: usize) -> bool {
        self.unused_parameters.contains(&name_start)
    }

    pub fn outer_declaration_of_redeclared_name(
        &self,
        name_start: usize,
    ) -> Option<OuterDeclaration> {
        self.redeclared_names.get(&name_start).copied()
    }

    pub fn constant_condition(&self, condition_start: usize) -> Option<&ConstantCondition> {
        self.constant_conditions.get(&condition_start)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeclarationKind {
    Variable { initializer_calls: bool },
    Parameter,
    NeverReported,
}

struct Declaration {
    name: String,
    name_start: usize,
    kind: DeclarationKind,
    known_bool: Option<bool>,
    used: bool,
}

#[derive(Default)]
struct Collector {
    index: ReferenceIndex,
    scopes: Vec<Vec<Declaration>>,
    module_bool_constants: HashMap<String, bool>,
}

fn bool_constants_of(module: &Module) -> HashMap<String, bool> {
    module
        .items
        .iter()
        .filter_map(|item| match item {
            Item::ConstDecl(constant) => match constant.value {
                Expr::BoolLit(value, _) => Some((constant.name.clone(), value)),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[derive(Default)]
struct TypeMentions<'a> {
    names: Vec<&'a str>,
    dynamic_contracts: Vec<&'a str>,
}

fn mentions_in_type<'a>(ty: &'a Type, mentions: &mut TypeMentions<'a>) {
    match ty {
        Type::Named(name, _) => mentions.names.push(name),
        Type::Dynamic { contract, .. } => {
            mentions.names.push(contract);
            mentions.dynamic_contracts.push(contract);
        }
        Type::Generic { name, args, .. } => {
            mentions.names.push(name);
            for argument in args {
                mentions_in_type(argument, mentions);
            }
        }
        Type::Maybe { inner, .. } | Type::ErrorCapable { inner, .. } => {
            mentions_in_type(inner, mentions)
        }
        Type::Sensitive(inner) => mentions_in_type(inner, mentions),
        Type::Range { element, .. } => mentions_in_type(element, mentions),
        Type::Union { variants, .. } => {
            for variant in variants {
                mentions_in_type(variant, mentions);
            }
        }
        Type::AnonShape { fields, .. } => {
            for field in fields {
                mentions_in_type(&field.ty, mentions);
            }
        }
        Type::Nothing
        | Type::Error
        | Type::Int
        | Type::Float
        | Type::Number { .. }
        | Type::Bool
        | Type::SelfType { .. }
        | Type::TypeParam { .. }
        | Type::Length { .. } => {}
    }
}

pub(super) fn contains_call(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Call(_) | Expr::MethodCall { .. } | Expr::Wait(..) | Expr::Background(..)
    ) || children(expr).into_iter().any(contains_call)
}

impl Collector {
    fn record_type(&mut self, ty: &Type, exported: bool) {
        let mut mentions = TypeMentions::default();
        mentions_in_type(ty, &mut mentions);
        for name in mentions.names {
            self.index.type_names.insert(name.to_string());
            if exported {
                self.index
                    .names_in_exported_signatures
                    .insert(name.to_string());
            }
        }
        for contract in mentions.dynamic_contracts {
            self.index
                .dynamic_contract_names
                .insert(contract.to_string());
        }
    }

    fn record_generics(&mut self, generics: &[GenericParam]) {
        for generic in generics {
            for (contract, _) in &generic.constraints {
                self.index.type_names.insert(contract.clone());
                self.index.dynamic_contract_names.insert(contract.clone());
            }
        }
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Function(function) => self.function(function),
            Item::ConstDecl(constant) => {
                if let Some(ty) = &constant.ty {
                    self.record_type(ty, constant.is_exported);
                }
                self.expr(&constant.value);
            }
            Item::ShapeDecl(shape) => {
                self.record_generics(&shape.generics);
                if let Some((parent, _)) = &shape.extends {
                    self.index.type_names.insert(parent.clone());
                    if shape.is_exported {
                        self.index
                            .names_in_exported_signatures
                            .insert(parent.clone());
                    }
                }
                for (contract, _) in &shape.follows {
                    self.index.type_names.insert(contract.clone());
                }
                for field in &shape.fields {
                    self.record_type(&field.ty, shape.is_exported);
                    if let Some(default) = &field.default {
                        self.expr(default);
                    }
                }
                for signature in &shape.contract_sigs {
                    for parameter in &signature.params {
                        self.record_type(&parameter.ty, shape.is_exported);
                    }
                    self.record_type(&signature.return_type, shape.is_exported);
                }
                if let Some(alias) = &shape.alias_ty {
                    self.record_type(alias, shape.is_exported);
                }
            }
            Item::OptionsDecl(_) | Item::ImportDecl(_) | Item::ReExport(_) => {}
        }
    }

    fn function(&mut self, function: &FunctionDecl) {
        self.record_generics(&function.generics);
        self.record_type(&function.return_type, function.is_exported);
        let mut parameter_scope = Vec::with_capacity(function.params.len());
        for parameter in &function.params {
            self.record_type(&parameter.ty, function.is_exported);
            parameter_scope.push(Declaration {
                name: parameter.name.clone(),
                name_start: parameter.name_span.start,
                kind: DeclarationKind::Parameter,
                known_bool: None,
                used: false,
            });
        }
        self.scopes.push(parameter_scope);
        self.block(&function.body);
        self.pop_scope();
    }

    fn pop_scope(&mut self) {
        let Some(scope) = self.scopes.pop() else {
            return;
        };
        for declaration in scope.into_iter().filter(|declaration| !declaration.used) {
            match declaration.kind {
                DeclarationKind::Variable { initializer_calls } => {
                    self.index
                        .unused_variables
                        .insert(declaration.name_start, initializer_calls);
                }
                DeclarationKind::Parameter => {
                    self.index.unused_parameters.insert(declaration.name_start);
                }
                DeclarationKind::NeverReported => {}
            }
        }
    }

    fn declare(&mut self, name: &str, name_start: usize, kind: DeclarationKind) {
        self.push_declaration(name, name_start, kind, None);
    }

    fn declare_checked_for_redeclaration(
        &mut self,
        name: &str,
        name_start: usize,
        kind: DeclarationKind,
        known_bool: Option<bool>,
    ) {
        if let Some(outer) = self.outer_declaration_of(name) {
            self.index.redeclared_names.insert(name_start, outer);
        }
        self.push_declaration(name, name_start, kind, known_bool);
    }

    fn push_declaration(
        &mut self,
        name: &str,
        name_start: usize,
        kind: DeclarationKind,
        known_bool: Option<bool>,
    ) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(Declaration {
                name: name.to_string(),
                name_start,
                kind,
                known_bool,
                used: false,
            });
        }
    }

    fn outer_declaration_of(&self, name: &str) -> Option<OuterDeclaration> {
        let (_, enclosing_scopes) = self.scopes.split_last()?;
        let declaration = enclosing_scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .find(|declaration| declaration.name == name)?;
        Some(match declaration.kind {
            DeclarationKind::Parameter => OuterDeclaration::Parameter,
            DeclarationKind::Variable { .. } => OuterDeclaration::Variable,
            DeclarationKind::NeverReported => OuterDeclaration::LoopVariable,
        })
    }

    fn known_bool_of_name(&self, name: &str) -> Option<bool> {
        let innermost_match = self
            .scopes
            .iter()
            .rev()
            .flat_map(|scope| scope.iter().rev())
            .find(|declaration| declaration.name == name);
        match innermost_match {
            Some(declaration) => declaration.known_bool,
            None => self.module_bool_constants.get(name).copied(),
        }
    }

    fn constant_condition_of(&self, condition: &Expr) -> Option<ConstantCondition> {
        match condition {
            Expr::BoolLit(value, _) => Some(ConstantCondition {
                always: *value,
                named_constant: None,
            }),
            Expr::Ident(name, _) => {
                let value = self.known_bool_of_name(name)?;
                Some(ConstantCondition {
                    always: value,
                    named_constant: Some(NamedConstant {
                        name: name.clone(),
                        value,
                    }),
                })
            }
            Expr::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            } => {
                let inner = self.constant_condition_of(operand)?;
                Some(ConstantCondition {
                    always: !inner.always,
                    named_constant: inner.named_constant,
                })
            }
            _ => None,
        }
    }

    fn record_condition(&mut self, condition: &Expr) {
        if let Some(constant) = self.constant_condition_of(condition) {
            self.index
                .constant_conditions
                .insert(condition.span().start, constant);
        }
    }

    fn read(&mut self, name: &str) {
        let innermost_match = self
            .scopes
            .iter_mut()
            .rev()
            .flat_map(|scope| scope.iter_mut().rev())
            .find(|declaration| declaration.name == name);
        if let Some(declaration) = innermost_match {
            declaration.used = true;
        }
    }

    fn block(&mut self, block: &Block) {
        self.scopes.push(Vec::new());
        self.statements(block);
        self.pop_scope();
    }

    fn statements(&mut self, block: &Block) {
        for stmt in &block.stmts {
            self.stmt(stmt);
        }
    }

    fn stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let {
                is_const,
                name,
                name_span,
                ty,
                value,
                ..
            } => {
                if let Some(ty) = ty {
                    self.record_type(ty, false);
                }
                self.expr(value);
                let initializer_calls = contains_call(value);
                let known_bool = match (is_const, value) {
                    (true, Expr::BoolLit(literal, _)) => Some(*literal),
                    _ => None,
                };
                self.declare_checked_for_redeclaration(
                    name,
                    name_span.start,
                    DeclarationKind::Variable { initializer_calls },
                    known_bool,
                );
            }
            Stmt::For {
                var,
                var_span,
                iter,
                body,
                destructure_pattern,
                map_destructure_pattern,
                ..
            } => {
                self.expr(iter);
                self.scopes.push(Vec::new());
                self.declare_checked_for_redeclaration(
                    var,
                    var_span.start,
                    DeclarationKind::NeverReported,
                    None,
                );
                for binding in destructure_pattern.iter().flatten() {
                    let local = binding.alias.as_ref().unwrap_or(&binding.field);
                    self.declare(local, var_span.start, DeclarationKind::NeverReported);
                }
                if let Some((key, value)) = map_destructure_pattern {
                    self.declare(key, var_span.start, DeclarationKind::NeverReported);
                    self.declare(value, var_span.start, DeclarationKind::NeverReported);
                }
                self.statements(body);
                self.pop_scope();
            }
            Stmt::Match { arms, .. } => {
                for arm in arms {
                    if let MatchPatternKind::Is(path) = &arm.pattern.kind {
                        self.index.type_names.insert(path.name.clone());
                    }
                }
                self.child_nodes(stmt);
            }
            Stmt::If { cond, .. } => {
                self.record_condition(cond);
                self.child_nodes(stmt);
            }
            Stmt::While { cond, .. } => {
                self.record_condition(cond);
                self.child_nodes(stmt);
            }
            Stmt::Expr(_)
            | Stmt::Assign { .. }
            | Stmt::Return { .. }
            | Stmt::FieldAssign { .. }
            | Stmt::IndexAssign { .. } => self.child_nodes(stmt),
        }
    }

    fn child_nodes(&mut self, stmt: &Stmt) {
        for expression in stmt.child_exprs() {
            self.expr(expression);
        }
        for block in stmt.child_blocks() {
            self.block(block);
        }
    }

    fn expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Ident(name, _) => {
                self.index.value_names.insert(name.clone());
                self.read(name);
            }
            Expr::SelfValue { .. } => self.read("self"),
            Expr::MethodCall { method, .. } => {
                self.index.value_names.insert(method.clone());
            }
            Expr::Is { types, .. } => {
                for listed in types {
                    self.index.type_names.insert(listed.name.clone());
                }
            }
            Expr::Call(call) => {
                for ty in call.type_args.iter().flatten() {
                    self.record_type(ty, false);
                }
            }
            _ => {}
        }
        for child in children(expr) {
            self.expr(child);
        }
    }
}

pub(super) fn names_in_type(ty: &Type) -> Vec<String> {
    let mut mentions = TypeMentions::default();
    mentions_in_type(ty, &mut mentions);
    mentions.names.into_iter().map(str::to_string).collect()
}
