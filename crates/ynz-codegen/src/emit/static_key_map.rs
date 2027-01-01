use std::collections::HashMap;

use inkwell::values::{BasicValueEnum, PointerValue};
use ynz_ast::nodes::{Expr, FunctionDecl, Stmt};
use ynz_diagnostics::SourceSpan;
use ynz_typeck::{
    static_key_map::{promoted_static_key_maps_of_function, StaticKeyValue},
    types::Type,
};

use super::{lower_expr, Cg};

type SpanKey = (usize, usize);

#[derive(Default)]
pub(super) struct StaticKeyMapSites {
    maps: Vec<PromotedMapSites>,
    let_sites: HashMap<SpanKey, usize>,
    read_sites: HashMap<SpanKey, (usize, usize)>,
    write_sites: HashMap<SpanKey, (usize, usize)>,
}

struct PromotedMapSites {
    name: String,
    value: Type,
}

fn span_key(span: &SourceSpan) -> SpanKey {
    (span.start, span.end)
}

fn value_type_of(value: StaticKeyValue) -> Type {
    match value {
        StaticKeyValue::Int => Type::Int,
        StaticKeyValue::Float => Type::Float,
        StaticKeyValue::Boolean => Type::Bool,
    }
}

impl StaticKeyMapSites {
    pub(super) fn of_function(function: &FunctionDecl) -> Self {
        let mut sites = Self::default();
        for promoted in promoted_static_key_maps_of_function(function) {
            let map_index = sites.maps.len();
            sites
                .let_sites
                .insert(span_key(&promoted.let_span), map_index);
            for read in &promoted.reads {
                sites
                    .read_sites
                    .insert(span_key(&read.span), (map_index, read.key_index));
            }
            for write in &promoted.writes {
                sites
                    .write_sites
                    .insert(span_key(&write.span), (map_index, write.key_index));
            }
            sites.maps.push(PromotedMapSites {
                name: promoted.name,
                value: value_type_of(promoted.value),
            });
        }
        sites
    }

    pub(super) fn is_let_site(&self, span: &SourceSpan) -> bool {
        self.let_sites.contains_key(&span_key(span))
    }

    pub(super) fn is_read_site(&self, span: &SourceSpan) -> bool {
        self.read_sites.contains_key(&span_key(span))
    }

    pub(super) fn is_write_site(&self, span: &SourceSpan) -> bool {
        self.write_sites.contains_key(&span_key(span))
    }
}

fn built<T>(result: Result<T, inkwell::builder::BuilderError>, step: &str) -> Result<T, String> {
    result.map_err(|error| format!("static key map {step}: {error}"))
}

pub(super) fn lower_let<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    value: &Expr,
    let_span: &SourceSpan,
) -> Result<(), String> {
    let Some(&map_index) = cg.static_key_sites.let_sites.get(&span_key(let_span)) else {
        return Err("internal: a promoted map `let` has no recorded site".to_string());
    };
    let Expr::MapLit { entries, .. } = value else {
        return Err("internal: a promoted map is not built from a literal".to_string());
    };
    let (name, value_type) = {
        let promoted = &cg.static_key_sites.maps[map_index];
        (promoted.name.clone(), promoted.value.clone())
    };
    let mut slots = Vec::with_capacity(entries.len());
    for (index, (_, entry_value)) in entries.iter().enumerate() {
        let lowered = lower_expr(cg, entry_value)?;
        let slot = cg.alloca_in_entry(&value_type, &format!("{name}_slot{index}"))?;
        built(cg.builder.build_store(slot, lowered), "store entry")?;
        slots.push(slot);
    }
    cg.static_key_slots.insert(name, slots);
    Ok(())
}

fn slot_of<'ctx>(
    cg: &Cg<'ctx, '_>,
    map_index: usize,
    key_index: usize,
) -> Result<(PointerValue<'ctx>, Type), String> {
    let promoted = &cg.static_key_sites.maps[map_index];
    let slot = cg
        .static_key_slots
        .get(&promoted.name)
        .and_then(|slots| slots.get(key_index))
        .copied()
        .ok_or_else(|| {
            format!(
                "internal: `{}` is promoted to fixed slots, but is used before its `let`",
                promoted.name
            )
        })?;
    Ok((slot, promoted.value.clone()))
}

pub(super) fn lower_read<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    read_span: &SourceSpan,
) -> Result<BasicValueEnum<'ctx>, String> {
    let (map_index, key_index) = cg.static_key_sites.read_sites[&span_key(read_span)];
    let (slot, value_type) = slot_of(cg, map_index, key_index)?;
    let llvm_type = cg
        .llvm_type_for(&value_type)
        .ok_or("internal: a promoted map holds a value with no machine type")?;
    built(
        cg.builder.build_load(llvm_type, slot, "static_key_read"),
        "load",
    )
}

pub(super) fn lower_write<'ctx>(cg: &mut Cg<'ctx, '_>, stmt: &Stmt) -> Result<(), String> {
    let (write_span, written) = match stmt {
        Stmt::IndexAssign { value, span, .. } => (span, value),
        Stmt::Expr(Expr::MethodCall { span, args, .. }) => (
            span,
            args.get(1)
                .ok_or("internal: a promoted map `set` has no value")?,
        ),
        _ => return Err("internal: a promoted map write is not a write statement".to_string()),
    };
    let (map_index, key_index) = cg.static_key_sites.write_sites[&span_key(write_span)];
    let (slot, _) = slot_of(cg, map_index, key_index)?;
    let lowered = lower_expr(cg, written)?;
    built(cg.builder.build_store(slot, lowered), "store").map(|_| ())
}

pub(super) fn is_promoted_name(cg: &Cg<'_, '_>, name: &str) -> bool {
    cg.static_key_slots.contains_key(name)
}
