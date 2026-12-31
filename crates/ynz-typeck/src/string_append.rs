use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{Block, Expr, FunctionDecl, Stmt, StringPart, Type as AstType};
use ynz_diagnostics::SourceSpan;

use crate::independence::collect_ident_names;

#[derive(Clone, Debug, PartialEq)]
pub struct PromotedStringAppend {
    pub name: String,
    pub let_span: SourceSpan,
    pub name_span: SourceSpan,
    pub append_spans: Vec<SourceSpan>,
    pub first_loop_append_span: SourceSpan,
}

#[derive(Debug)]
struct StringBinding {
    name: String,
    let_span: SourceSpan,
    name_span: SourceSpan,
    loop_depth_at_let: usize,
    appends: Vec<SourceSpan>,
    first_loop_append: Option<SourceSpan>,
    disqualified: bool,
}

#[derive(Default)]
struct AppendWalk {
    scopes: Vec<HashMap<String, Option<usize>>>,
    bindings: Vec<StringBinding>,
    loop_depth: usize,
}

pub fn promoted_string_appends_of_function(function: &FunctionDecl) -> Vec<PromotedStringAppend> {
    if !function.generics.is_empty() {
        return Vec::new();
    }
    let mut walk = AppendWalk::default();
    walk.scopes.push(
        function
            .params
            .iter()
            .map(|parameter| (parameter.name.clone(), None))
            .collect(),
    );
    walk.walk_block(&function.body);
    walk.bindings
        .into_iter()
        .filter_map(|binding| {
            let first_loop_append_span = binding.first_loop_append?;
            (!binding.disqualified).then_some(PromotedStringAppend {
                name: binding.name,
                let_span: binding.let_span,
                name_span: binding.name_span,
                append_spans: binding.appends,
                first_loop_append_span,
            })
        })
        .collect()
}

impl AppendWalk {
    fn walk_block(&mut self, block: &Block) {
        self.scopes.push(HashMap::new());
        for stmt in &block.stmts {
            self.walk_stmt(stmt);
        }
        self.scopes.pop();
    }

    fn declare(&mut self, name: &str, binding: Option<usize>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), binding);
        }
    }

    fn resolve(&self, name: &str) -> Option<usize> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .copied()
            .flatten()
    }

    fn walk_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let {
                name,
                name_span,
                ty,
                value,
                span,
                ..
            } => {
                if is_string_binding(ty.as_ref(), value) {
                    self.bindings.push(StringBinding {
                        name: name.clone(),
                        let_span: span.clone(),
                        name_span: name_span.clone(),
                        loop_depth_at_let: self.loop_depth,
                        appends: Vec::new(),
                        first_loop_append: None,
                        disqualified: false,
                    });
                    let binding = self.bindings.len() - 1;
                    self.declare(name, Some(binding));
                } else {
                    self.declare(name, None);
                }
            }
            Stmt::Assign {
                target,
                value,
                span,
                ..
            } => self.record_write(target, value, span),
            Stmt::If { body, .. } => self.walk_block(body),
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    self.walk_block(&arm.body);
                }
                if let Some(else_block) = else_arm {
                    self.walk_block(else_block);
                }
            }
            Stmt::While { body, .. } => {
                self.loop_depth += 1;
                self.walk_block(body);
                self.loop_depth -= 1;
            }
            Stmt::For {
                var,
                body,
                destructure_pattern,
                map_destructure_pattern,
                ..
            } => {
                self.scopes.push(HashMap::new());
                self.declare(var, None);
                for binding in destructure_pattern.iter().flatten() {
                    self.declare(binding.alias.as_deref().unwrap_or(&binding.field), None);
                }
                if let Some((key_name, value_name)) = map_destructure_pattern {
                    self.declare(key_name, None);
                    self.declare(value_name, None);
                }
                self.loop_depth += 1;
                self.walk_block(body);
                self.loop_depth -= 1;
                self.scopes.pop();
            }
            Stmt::Expr(_)
            | Stmt::Return { .. }
            | Stmt::FieldAssign { .. }
            | Stmt::IndexAssign { .. } => {}
        }
    }

    fn record_write(&mut self, target: &str, value: &Expr, statement_span: &SourceSpan) {
        let Some(binding_index) = self.resolve(target) else {
            return;
        };
        let loop_depth = self.loop_depth;
        let binding = &mut self.bindings[binding_index];
        if !is_append_of(target, value) {
            binding.disqualified = true;
            return;
        }
        binding.appends.push(statement_span.clone());
        if loop_depth > binding.loop_depth_at_let && binding.first_loop_append.is_none() {
            binding.first_loop_append = Some(statement_span.clone());
        }
    }
}

fn is_string_binding(annotation: Option<&AstType>, value: &Expr) -> bool {
    match annotation {
        Some(AstType::Named(name, _)) => name == "String",
        Some(_) => false,
        None => matches!(value, Expr::StringLit(..) | Expr::InterpolatedString(..)),
    }
}

pub fn appended_pieces<'a>(target: &str, value: &'a Expr) -> Option<&'a [StringPart]> {
    let Expr::InterpolatedString(parts, _) = value else {
        return None;
    };
    let first_kept = parts
        .iter()
        .position(|part| !matches!(part, StringPart::Lit(bytes, _) if bytes.is_empty()))?;
    let StringPart::Expr(first, _) = &parts[first_kept] else {
        return None;
    };
    if !matches!(first.as_ref(), Expr::Ident(name, _) if name == target) {
        return None;
    }
    let pieces = &parts[first_kept + 1..];
    let mut mentioned = HashSet::new();
    for piece in pieces {
        if let StringPart::Expr(expression, _) = piece {
            collect_ident_names(expression, &mut mentioned);
        }
    }
    (!mentioned.contains(target)).then_some(pieces)
}

fn is_append_of(target: &str, value: &Expr) -> bool {
    appended_pieces(target, value).is_some()
}
