use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{
    Block, Expr, FunctionDecl, GenericParam, Item, MatchPatternKind, Module, Stmt, Type,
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
}

impl ReferenceIndex {
    pub fn build(module: &Module) -> Self {
        let mut collector = Collector::default();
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
    used: bool,
}

#[derive(Default)]
struct Collector {
    index: ReferenceIndex,
    scopes: Vec<Vec<Declaration>>,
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

pub(super) fn names_in_signature_of(item: &Item) -> Vec<String> {
    let mut mentions = TypeMentions::default();
    match item {
        Item::Function(function) => {
            for parameter in &function.params {
                mentions_in_type(&parameter.ty, &mut mentions);
            }
            mentions_in_type(&function.return_type, &mut mentions);
        }
        Item::ShapeDecl(shape) => {
            if let Some((parent, _)) = &shape.extends {
                mentions.names.push(parent);
            }
            for field in &shape.fields {
                mentions_in_type(&field.ty, &mut mentions);
            }
            for signature in &shape.contract_sigs {
                for parameter in &signature.params {
                    mentions_in_type(&parameter.ty, &mut mentions);
                }
                mentions_in_type(&signature.return_type, &mut mentions);
            }
            if let Some(alias) = &shape.alias_ty {
                mentions_in_type(alias, &mut mentions);
            }
        }
        Item::OptionsDecl(_) | Item::ConstDecl(_) | Item::ImportDecl(_) | Item::ReExport(_) => {}
    }
    mentions.names.into_iter().map(str::to_string).collect()
}

fn contains_call(expr: &Expr) -> bool {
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
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(Declaration {
                name: name.to_string(),
                name_start,
                kind,
                used: false,
            });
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
                self.declare(
                    name,
                    name_span.start,
                    DeclarationKind::Variable { initializer_calls },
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
                self.declare(var, var_span.start, DeclarationKind::NeverReported);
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
            Stmt::Expr(_)
            | Stmt::Assign { .. }
            | Stmt::If { .. }
            | Stmt::While { .. }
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
            Expr::Is { ty, .. } => {
                self.index.type_names.insert(ty.name.clone());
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
