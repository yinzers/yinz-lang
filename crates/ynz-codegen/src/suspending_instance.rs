use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{self as ast, Block, Expr, FunctionDecl, Item, Stmt, StringPart};
use ynz_diagnostics::SourceSpan;
use ynz_typeck::cpu_admission::{ExprTypes, SuspendSet};
use ynz_typeck::generics::{
    mentions_type_param, MonoSignature, MonomorphizationTable, Substitution,
};
use ynz_typeck::{FixedLength, Type, TypedModule};

use crate::emit::{is_suspending_member, mangle_mono_name, recorded_generic_instance_name};

pub(crate) struct SuspendingInstance {
    pub symbol: String,
    pub generic_name: String,
    pub declaration: FunctionDecl,
    pub type_subst: Substitution,
    pub typed_view: TypedModule,
}

pub(crate) fn suspending_instances(
    typed: &TypedModule,
    suspend_set: &SuspendSet,
    mono_table: &MonomorphizationTable,
) -> Result<Vec<SuspendingInstance>, String> {
    let mut instances = Vec::new();
    for key in mono_table.entries.keys() {
        if !suspend_set.contains(&key.fn_name) || key.type_args.iter().any(mentions_type_param) {
            continue;
        }
        let Some(generic) = typed.module.items.iter().find_map(|item| match item {
            Item::Function(function)
                if function.name == key.fn_name && !function.generics.is_empty() =>
            {
                Some(function)
            }
            _ => None,
        }) else {
            continue;
        };
        let symbol = mangle_mono_name(&key.fn_name, &key.type_args);
        let type_subst: Substitution = generic
            .generics
            .iter()
            .zip(key.type_args.iter())
            .map(|(parameter, type_arg)| (parameter.name.clone(), type_arg.clone()))
            .collect();
        let mut declaration = generic.clone();
        declaration.name = symbol.clone();
        declaration.generics = Vec::new();
        for parameter in &mut declaration.params {
            parameter.ty = concrete_signature_type(&parameter.ty, &type_subst)
                .map_err(|reason| format!("`{symbol}` parameter `{}`: {reason}", parameter.name))?;
        }
        declaration.return_type = concrete_signature_type(&declaration.return_type, &type_subst)
            .map_err(|reason| format!("`{symbol}` return type: {reason}"))?;
        instances.push(SuspendingInstance {
            symbol,
            generic_name: key.fn_name.clone(),
            declaration,
            typed_view: typed.with_instance_types(&type_subst),
            type_subst,
        });
    }
    Ok(instances)
}

fn concrete_signature_type(ty: &ast::Type, type_subst: &Substitution) -> Result<ast::Type, String> {
    let concrete_all = |types: &[ast::Type]| -> Result<Vec<ast::Type>, String> {
        types
            .iter()
            .map(|inner| concrete_signature_type(inner, type_subst))
            .collect()
    };
    Ok(match ty {
        ast::Type::TypeParam { name, span } => {
            let argument = type_subst
                .get(name)
                .ok_or_else(|| format!("type parameter `{name}` has no type argument"))?;
            ast_type_of(argument, span)?
        }
        ast::Type::Named(name, span) if type_subst.contains_key(name) => {
            ast_type_of(&type_subst[name], span)?
        }
        ast::Type::Generic {
            name,
            name_span,
            args,
            span,
        } => ast::Type::Generic {
            name: name.clone(),
            name_span: name_span.clone(),
            args: concrete_all(args)?,
            span: span.clone(),
        },
        ast::Type::Maybe { inner, span } => ast::Type::Maybe {
            inner: Box::new(concrete_signature_type(inner, type_subst)?),
            span: span.clone(),
        },
        ast::Type::Union { variants, span } => ast::Type::Union {
            variants: concrete_all(variants)?,
            span: span.clone(),
        },
        ast::Type::ErrorCapable { inner, span } => ast::Type::ErrorCapable {
            inner: Box::new(concrete_signature_type(inner, type_subst)?),
            span: span.clone(),
        },
        ast::Type::Sensitive(inner) => {
            ast::Type::Sensitive(Box::new(concrete_signature_type(inner, type_subst)?))
        }
        other => other.clone(),
    })
}

fn ast_type_of(ty: &Type, span: &SourceSpan) -> Result<ast::Type, String> {
    let named = |name: &str| ast::Type::Named(name.to_string(), span.clone());
    let generic = |name: &str, args: Vec<ast::Type>| ast::Type::Generic {
        name: name.to_string(),
        name_span: span.clone(),
        args,
        span: span.clone(),
    };
    let one = |inner: &Type| ast_type_of(inner, span);
    Ok(match ty {
        Type::Nothing => ast::Type::Nothing,
        Type::Int => ast::Type::Int,
        Type::Float => ast::Type::Float,
        Type::Bool => ast::Type::Bool,
        Type::Number { precision } => ast::Type::Number {
            precision: *precision,
        },
        Type::String => named("String"),
        Type::Shape { name } | Type::Options { name } => named(name),
        Type::Dynamic { contract } => ast::Type::Dynamic {
            contract: contract.clone(),
            span: span.clone(),
        },
        Type::BuiltinArray { elem } => generic("Array", vec![one(elem)?]),
        Type::BuiltinChannel { elem } => generic("Channel", vec![one(elem)?]),
        Type::BuiltinMap { key, val } => generic("Map", vec![one(key)?, one(val)?]),
        Type::MapEntry { key, val } => generic("MapEntry", vec![one(key)?, one(val)?]),
        Type::BuiltinFixed {
            elem,
            size: FixedLength::Known(count),
        } => generic(
            "Fixed",
            vec![
                one(elem)?,
                ast::Type::Length {
                    value: *count as u64,
                    span: span.clone(),
                },
            ],
        ),
        Type::Maybe { inner } => ast::Type::Maybe {
            inner: Box::new(one(inner)?),
            span: span.clone(),
        },
        Type::Union { variants } => ast::Type::Union {
            variants: variants.iter().map(one).collect::<Result<_, _>>()?,
            span: span.clone(),
        },
        Type::Generic { name, args } => generic(
            name,
            args.iter().map(one).collect::<Result<Vec<_>, _>>()?,
        ),
        unsupported => {
            return Err(format!(
                "a suspending generic function cannot be instantiated with {unsupported:?}"
            ))
        }
    })
}

pub(crate) struct CalleeResolver<'a> {
    typed: &'a TypedModule,
    type_subst: &'a Substitution,
    generic_names: HashSet<&'a str>,
    instance_symbols: &'a HashSet<String>,
}

impl<'a> CalleeResolver<'a> {
    pub(crate) fn new(
        typed: &'a TypedModule,
        type_subst: &'a Substitution,
        instance_symbols: &'a HashSet<String>,
    ) -> Self {
        let generic_names = typed
            .module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Function(function) if !function.generics.is_empty() => {
                    Some(function.name.as_str())
                }
                _ => None,
            })
            .collect();
        CalleeResolver {
            typed,
            type_subst,
            generic_names,
            instance_symbols,
        }
    }

    pub(crate) fn symbol(&self, name: &str, call_span: &SourceSpan) -> Result<String, String> {
        if !self.generic_names.contains(name) {
            return Ok(name.to_string());
        }
        recorded_generic_instance_name(
            &self.typed.generic_call_instances,
            self.type_subst,
            name,
            call_span,
            |symbol| self.instance_symbols.contains(symbol),
        )
    }
}

pub(crate) fn collect_suspending_callees(
    block: &Block,
    suspend_set: &SuspendSet,
    expr_types: &ExprTypes,
    resolver: &CalleeResolver<'_>,
) -> Result<Vec<String>, String> {
    let mut collector = CalleeCollector {
        suspend_set,
        expr_types,
        resolver,
        callees: Vec::new(),
        seen: HashSet::new(),
    };
    collector.block(block)?;
    Ok(collector.callees)
}

struct CalleeCollector<'a> {
    suspend_set: &'a SuspendSet,
    expr_types: &'a ExprTypes,
    resolver: &'a CalleeResolver<'a>,
    callees: Vec<String>,
    seen: HashSet<String>,
}

impl CalleeCollector<'_> {
    fn block(&mut self, block: &Block) -> Result<(), String> {
        for stmt in &block.stmts {
            self.stmt(stmt)?;
        }
        Ok(())
    }

    fn stmt(&mut self, stmt: &Stmt) -> Result<(), String> {
        match stmt {
            Stmt::Expr(expr)
            | Stmt::Return {
                value: Some(expr), ..
            }
            | Stmt::Let { value: expr, .. }
            | Stmt::Assign { value: expr, .. } => self.expr(expr),
            Stmt::FieldAssign { target, value, .. } => {
                self.expr(target)?;
                self.expr(value)
            }
            Stmt::IndexAssign {
                receiver,
                index,
                value,
                ..
            } => {
                self.expr(receiver)?;
                self.expr(index)?;
                self.expr(value)
            }
            Stmt::If { cond, body, .. } | Stmt::While { cond, body, .. } => {
                self.expr(cond)?;
                self.block(body)
            }
            Stmt::For { iter, body, .. } => {
                self.expr(iter)?;
                self.block(body)
            }
            Stmt::Match {
                scrutinee,
                arms,
                else_arm,
                ..
            } => {
                self.expr(scrutinee)?;
                for arm in arms {
                    self.block(&arm.body)?;
                }
                if let Some(else_block) = else_arm {
                    self.block(else_block)?;
                }
                Ok(())
            }
            Stmt::Return { value: None, .. } => Ok(()),
        }
    }

    fn note_callee(&mut self, name: &str, call_span: &SourceSpan) -> Result<(), String> {
        let symbol = self.resolver.symbol(name, call_span)?;
        if self.seen.insert(symbol.clone()) {
            self.callees.push(symbol);
        }
        Ok(())
    }

    fn expr(&mut self, expr: &Expr) -> Result<(), String> {
        match expr {
            Expr::Call(call) => {
                if let Expr::Ident(name, _) = &call.callee {
                    if is_suspending_member(self.suspend_set, name.as_str()) {
                        self.note_callee(name, &call.span)?;
                    }
                }
                for arg in &call.args {
                    self.expr(arg)?;
                }
                Ok(())
            }
            Expr::Wait(inner, _)
            | Expr::UnaryOp { operand: inner, .. }
            | Expr::FieldAccess {
                receiver: inner, ..
            }
            | Expr::PostfixOp {
                receiver: inner, ..
            }
            | Expr::Is { expr: inner, .. } => self.expr(inner),
            Expr::Background(..) => Ok(()),
            Expr::BinOp { lhs, rhs, .. } => {
                self.expr(lhs)?;
                self.expr(rhs)
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
                span,
                ..
            } => {
                let suspends = ynz_typeck::expr_is_ufcs_suspending_call(
                    expr,
                    self.expr_types,
                    &|name| self.suspend_set.contains(name),
                );
                if suspends {
                    self.note_callee(method, span)?;
                }
                self.expr(receiver)?;
                for arg in args {
                    self.expr(arg)?;
                }
                Ok(())
            }
            Expr::IndexAccess {
                receiver, index, ..
            } => {
                self.expr(receiver)?;
                self.expr(index)
            }
            Expr::StructLit { fields, .. } => {
                for field in fields {
                    self.expr(&field.value)?;
                }
                Ok(())
            }
            Expr::ArrayLit { elements, .. } => {
                for element in elements {
                    self.expr(element)?;
                }
                Ok(())
            }
            Expr::MapLit { entries, .. } => {
                for (key, value) in entries {
                    self.expr(key)?;
                    self.expr(value)?;
                }
                Ok(())
            }
            Expr::InterpolatedString(parts, _) => {
                for part in parts {
                    if let StringPart::Expr(inner, _) = part {
                        self.expr(inner)?;
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

pub(crate) fn instance_symbol_set(instances: &[SuspendingInstance]) -> HashSet<String> {
    instances
        .iter()
        .map(|instance| instance.symbol.clone())
        .collect()
}

pub(crate) fn signature_by_symbol(
    mono_table: &MonomorphizationTable,
) -> HashMap<String, MonoSignature> {
    mono_table
        .entries
        .iter()
        .map(|(key, signature)| {
            (
                mangle_mono_name(&key.fn_name, &key.type_args),
                signature.clone(),
            )
        })
        .collect()
}
