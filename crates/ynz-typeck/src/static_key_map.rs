use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{
    Block, Expr, FunctionDecl, MatchPatternKind, Stmt, StringPart, Type as AstType,
};
use ynz_diagnostics::SourceSpan;

use crate::string_ownership::children;

const FIELD_NAMES_THE_COLLECTION_METHODS_TAKE: [&str; 12] = [
    "count", "get", "set", "has", "keys", "values", "or", "value", "first", "last", "copy",
    "freeze",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticKeyValue {
    Int,
    Float,
    Boolean,
}

impl StaticKeyValue {
    pub fn type_name(self) -> &'static str {
        match self {
            Self::Int => "Int",
            Self::Float => "Float",
            Self::Boolean => "Boolean",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StaticKey {
    pub name: String,
    pub key_span: SourceSpan,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StaticKeyUseKind {
    OrRead,
    IndexWrite {
        receiver_span: SourceSpan,
        index_span: SourceSpan,
    },
    SetWrite {
        value_span: SourceSpan,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct StaticKeyUse {
    pub key_index: usize,
    pub span: SourceSpan,
    pub kind: StaticKeyUseKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PromotedStaticKeyMap {
    pub name: String,
    pub let_span: SourceSpan,
    pub name_span: SourceSpan,
    pub map_keyword_span: SourceSpan,
    pub annotation_span: SourceSpan,
    pub value: StaticKeyValue,
    pub keys: Vec<StaticKey>,
    pub reads: Vec<StaticKeyUse>,
    pub writes: Vec<StaticKeyUse>,
    pub function_start: usize,
}

#[derive(Debug)]
struct MapBinding {
    promoted: PromotedStaticKeyMap,
    disqualified: bool,
}

#[derive(Default)]
struct UseWalk {
    scopes: Vec<HashMap<String, Option<usize>>>,
    bindings: Vec<MapBinding>,
    concurrent_depth: usize,
}

pub fn promoted_static_key_maps_of_function(function: &FunctionDecl) -> Vec<PromotedStaticKeyMap> {
    if !function.generics.is_empty() {
        return Vec::new();
    }
    let mut walk = UseWalk::default();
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
        .filter(|binding| !binding.disqualified)
        .map(|binding| PromotedStaticKeyMap {
            function_start: function.span.start,
            ..binding.promoted
        })
        .collect()
}

impl UseWalk {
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

    fn disqualify(&mut self, name: &str) {
        if let Some(binding) = self.resolve(name) {
            self.bindings[binding].disqualified = true;
        }
    }

    fn walk_stmt(&mut self, stmt: &Stmt) {
        match stmt {
            Stmt::Let {
                is_const,
                name,
                name_span,
                ty,
                value,
                span,
            } => self.walk_let(*is_const, name, name_span, ty.as_ref(), value, span),
            Stmt::Assign { target, value, .. } => {
                self.disqualify(target);
                self.walk_expr(value);
            }
            Stmt::If { cond, body, .. } => {
                self.walk_expr(cond);
                self.walk_block(body);
            }
            Stmt::Match {
                scrutinee,
                arms,
                else_arm,
                ..
            } => {
                self.walk_expr(scrutinee);
                for arm in arms {
                    if let MatchPatternKind::Value(pattern_value) = &arm.pattern.kind {
                        self.walk_expr(pattern_value);
                    }
                    self.walk_block(&arm.body);
                }
                if let Some(else_block) = else_arm {
                    self.walk_block(else_block);
                }
            }
            Stmt::While { cond, body, .. } => {
                self.walk_expr(cond);
                self.walk_block(body);
            }
            Stmt::For {
                var,
                iter,
                body,
                destructure_pattern,
                map_destructure_pattern,
                ..
            } => {
                self.walk_expr(iter);
                self.scopes.push(HashMap::new());
                self.declare(var, None);
                for binding in destructure_pattern.iter().flatten() {
                    self.declare(binding.alias.as_deref().unwrap_or(&binding.field), None);
                }
                if let Some((key_name, value_name)) = map_destructure_pattern {
                    self.declare(key_name, None);
                    self.declare(value_name, None);
                }
                self.walk_block(body);
                self.scopes.pop();
            }
            Stmt::Return { value, .. } => {
                if let Some(returned) = value {
                    self.walk_expr(returned);
                }
            }
            Stmt::FieldAssign { target, value, .. } => {
                self.walk_expr(target);
                self.walk_expr(value);
            }
            Stmt::IndexAssign {
                receiver,
                index,
                value,
                span,
            } => self.walk_index_assign(receiver, index, value, span),
            Stmt::Expr(expr) => self.walk_expression_statement(expr),
        }
    }

    fn walk_let(
        &mut self,
        is_const: bool,
        name: &str,
        name_span: &SourceSpan,
        annotation: Option<&AstType>,
        value: &Expr,
        let_span: &SourceSpan,
    ) {
        let candidate = if is_const {
            None
        } else {
            candidate_of(annotation, value)
        };
        match (candidate, value) {
            (Some(candidate), Expr::MapLit { entries, .. }) => {
                for (_, entry_value) in entries {
                    self.walk_expr(entry_value);
                }
                self.bindings.push(MapBinding {
                    promoted: PromotedStaticKeyMap {
                        name: name.to_string(),
                        let_span: let_span.clone(),
                        name_span: name_span.clone(),
                        map_keyword_span: candidate.map_keyword_span,
                        annotation_span: candidate.annotation_span,
                        value: candidate.value,
                        keys: candidate.keys,
                        reads: Vec::new(),
                        writes: Vec::new(),
                        function_start: 0,
                    },
                    disqualified: false,
                });
                let binding = self.bindings.len() - 1;
                self.declare(name, Some(binding));
            }
            _ => {
                self.walk_expr(value);
                self.declare(name, None);
            }
        }
    }

    fn walk_index_assign(
        &mut self,
        receiver: &Expr,
        index: &Expr,
        value: &Expr,
        span: &SourceSpan,
    ) {
        if let (Expr::Ident(name, _), Some((key_bytes, _))) = (receiver, static_text_of(index)) {
            if let Some(key_index) = self.known_key(name, key_bytes) {
                if let Some(binding) = self.resolve(name) {
                    if self.concurrent_depth == 0 {
                        self.bindings[binding].promoted.writes.push(StaticKeyUse {
                            key_index,
                            span: span.clone(),
                            kind: StaticKeyUseKind::IndexWrite {
                                receiver_span: receiver.span().clone(),
                                index_span: index.span().clone(),
                            },
                        });
                    } else {
                        self.bindings[binding].disqualified = true;
                    }
                }
                self.walk_expr(value);
                return;
            }
        }
        self.walk_expr(receiver);
        self.walk_expr(index);
        self.walk_expr(value);
    }

    fn walk_expression_statement(&mut self, expr: &Expr) {
        if let Expr::MethodCall {
            receiver,
            method,
            args,
            span,
            ..
        } = expr
        {
            if let (Expr::Ident(name, _), "set", [_, written], Some((key_bytes, _))) = (
                receiver.as_ref(),
                method.as_str(),
                args.as_slice(),
                args.first().and_then(static_text_of),
            ) {
                if let (Some(key_index), Some(binding)) =
                    (self.known_key(name, key_bytes), self.resolve(name))
                {
                    if self.concurrent_depth == 0 {
                        self.bindings[binding].promoted.writes.push(StaticKeyUse {
                            key_index,
                            span: span.clone(),
                            kind: StaticKeyUseKind::SetWrite {
                                value_span: written.span().clone(),
                            },
                        });
                    } else {
                        self.bindings[binding].disqualified = true;
                    }
                    self.walk_expr(written);
                    return;
                }
            }
        }
        self.walk_expr(expr);
    }

    fn known_key(&self, name: &str, key_bytes: &[u8]) -> Option<usize> {
        let binding = self.resolve(name)?;
        let key_text = std::str::from_utf8(key_bytes).ok()?;
        self.bindings[binding]
            .promoted
            .keys
            .iter()
            .position(|key| key.name == key_text)
    }

    fn walk_expr(&mut self, expr: &Expr) {
        if self.record_or_read(expr) {
            return;
        }
        match expr {
            Expr::Ident(name, _) => self.disqualify(name),
            Expr::Wait(inner, _) | Expr::Background(inner, _) => {
                self.concurrent_depth += 1;
                self.walk_expr(inner);
                self.concurrent_depth -= 1;
            }
            _ => {
                for child in children(expr) {
                    self.walk_expr(child);
                }
            }
        }
    }

    fn record_or_read(&mut self, expr: &Expr) -> bool {
        let Expr::MethodCall {
            receiver,
            method,
            args,
            span,
            ..
        } = expr
        else {
            return false;
        };
        if method != "or" {
            return false;
        }
        let Some((name, key_bytes)) = static_key_read_of(receiver) else {
            return false;
        };
        let (Some(binding), [fallback]) = (self.resolve(name), args.as_slice()) else {
            return false;
        };
        let key_index = self.known_key(name, key_bytes);
        let fallback_fits = fallback_is_literal_of(fallback, self.bindings[binding].promoted.value);
        match key_index {
            Some(key_index) if fallback_fits && self.concurrent_depth == 0 => {
                self.bindings[binding].promoted.reads.push(StaticKeyUse {
                    key_index,
                    span: span.clone(),
                    kind: StaticKeyUseKind::OrRead,
                });
            }
            _ => self.bindings[binding].disqualified = true,
        }
        true
    }
}

pub fn static_text_of(expr: &Expr) -> Option<(&[u8], &SourceSpan)> {
    match expr {
        Expr::StringLit(bytes, span) => Some((bytes.as_slice(), span)),
        Expr::InterpolatedString(parts, _) => match parts.as_slice() {
            [StringPart::Lit(bytes, content_span)] if !bytes.is_empty() => {
                Some((bytes.as_slice(), content_span))
            }
            _ => None,
        },
        _ => None,
    }
}

fn static_key_read_of(receiver: &Expr) -> Option<(&str, &[u8])> {
    match receiver {
        Expr::IndexAccess {
            receiver, index, ..
        } => match (receiver.as_ref(), static_text_of(index)) {
            (Expr::Ident(name, _), Some((key_bytes, _))) => Some((name.as_str(), key_bytes)),
            _ => None,
        },
        Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } if method == "get" => match (receiver.as_ref(), args.as_slice()) {
            (Expr::Ident(name, _), [key_expr]) => {
                static_text_of(key_expr).map(|(key_bytes, _)| (name.as_str(), key_bytes))
            }
            _ => None,
        },
        _ => None,
    }
}

fn fallback_is_literal_of(fallback: &Expr, value: StaticKeyValue) -> bool {
    matches!(
        (fallback, value),
        (Expr::IntLit(..), StaticKeyValue::Int)
            | (Expr::NumberLit(..), StaticKeyValue::Float)
            | (Expr::BoolLit(..), StaticKeyValue::Boolean)
    )
}

struct Candidate {
    map_keyword_span: SourceSpan,
    annotation_span: SourceSpan,
    value: StaticKeyValue,
    keys: Vec<StaticKey>,
}

fn candidate_of(annotation: Option<&AstType>, value: &Expr) -> Option<Candidate> {
    let AstType::Generic {
        name,
        name_span,
        args,
        span,
    } = annotation?
    else {
        return None;
    };
    if name != "Map" {
        return None;
    }
    let value_kind = match args.as_slice() {
        [AstType::Named(key_type, _), AstType::Int] if key_type == "String" => StaticKeyValue::Int,
        [AstType::Named(key_type, _), AstType::Float] if key_type == "String" => {
            StaticKeyValue::Float
        }
        [AstType::Named(key_type, _), AstType::Bool] if key_type == "String" => {
            StaticKeyValue::Boolean
        }
        _ => return None,
    };
    let Expr::MapLit { entries, .. } = value else {
        return None;
    };
    if entries.is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut keys = Vec::with_capacity(entries.len());
    for (key, _) in entries {
        let (key_bytes, key_span) = static_text_of(key)?;
        let key_text = std::str::from_utf8(key_bytes).ok()?;
        if !is_legal_field_name(key_text) || !seen.insert(key_text.to_string()) {
            return None;
        }
        keys.push(StaticKey {
            name: key_text.to_string(),
            key_span: key_span.clone(),
        });
    }
    Some(Candidate {
        map_keyword_span: name_span.clone(),
        annotation_span: span.clone(),
        value: value_kind,
        keys,
    })
}

fn is_legal_field_name(text: &str) -> bool {
    let mut characters = text.chars();
    let starts_lowercase = characters
        .next()
        .is_some_and(|first| first.is_ascii_lowercase());
    starts_lowercase
        && characters.all(|character| character.is_ascii_alphanumeric())
        && ynz_registry::keyword_lookup(text).is_none()
        && !FIELD_NAMES_THE_COLLECTION_METHODS_TAKE.contains(&text)
}
