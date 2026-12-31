use inkwell::{
    context::Context,
    module::Module,
    types::{BasicMetadataTypeEnum, BasicType, StructType},
    values::{
        AsValueRef, BasicMetadataValueEnum, BasicValueEnum, FunctionValue, GlobalValue,
        PointerValue,
    },
    AddressSpace,
};
use ynz_ast::nodes::{Expr, Item, OwnershipModifier};
use ynz_typeck::dynamic_use::{contract_allows_dynamic, DynamicWidening};
use ynz_typeck::resolve_import::module_symbol_name;
use ynz_typeck::shapes::{ContractSigDef, ShapeDef};
use ynz_typeck::Type;

use super::{
    abi_return_type, lower_call_argument, lower_expr_node, mangle_mono_name, own_given_maybe,
    release_call_copies, remember_box_cell_view, remember_fresh_payload_maybe,
    remember_movable_string, remember_moved_cells, CallCopies, Cg,
};

const TABLE_RELEASE_FIELD: u32 = 0;
const TABLE_SIZE_FIELD: u32 = 1;
const TABLE_METHODS_FIELD: u32 = 2;
const PAIR_DATA_FIELD: u32 = 0;
const PAIR_TABLE_FIELD: u32 = 1;

#[derive(Clone)]
pub(super) struct DynamicSource<'ctx> {
    raw_shape: PointerValue<'ctx>,
    shape: String,
    table: PointerValue<'ctx>,
}

fn table_prefix_type(ctx: &Context) -> StructType<'_> {
    ctx.struct_type(
        &[
            ctx.ptr_type(AddressSpace::default()).into(),
            ctx.i64_type().into(),
        ],
        false,
    )
}

fn table_type(ctx: &Context, method_count: usize) -> StructType<'_> {
    let pointer = ctx.ptr_type(AddressSpace::default());
    ctx.struct_type(
        &[
            pointer.into(),
            ctx.i64_type().into(),
            pointer.array_type(method_count as u32).into(),
        ],
        false,
    )
}

fn table_symbol(shape: &ShapeDef, contract: &str) -> String {
    let name = mangle_mono_name(
        "ynz_dynamic_table",
        &[
            Type::Shape {
                name: shape.name.clone(),
            },
            Type::Dynamic {
                contract: contract.to_string(),
            },
        ],
    );
    format!("{name}@{}", module_symbol_name(&shape.defined_at.file))
}

fn table_global<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    shape: &ShapeDef,
    contract: &str,
    method_count: usize,
) -> GlobalValue<'ctx> {
    let symbol = table_symbol(shape, contract);
    module
        .get_global(&symbol)
        .unwrap_or_else(|| module.add_global(table_type(ctx, method_count), None, &symbol))
}

fn contract_definition<'a>(cg: &'a Cg<'_, '_>, contract: &str) -> Result<&'a ShapeDef, String> {
    cg.shape_table
        .get(contract)
        .ok_or_else(|| format!("codegen: contract `{contract}` is not in the shape table"))
}

fn method_function<'ctx>(
    cg: &Cg<'ctx, '_>,
    shape: &str,
    signature: &ContractSigDef,
) -> Result<FunctionValue<'ctx>, String> {
    let imported_name = cg
        .imported_fns
        .get(&signature.name)
        .and_then(|imported| imported.original_name.as_deref());
    cg.module
        .get_function(&signature.name)
        .or_else(|| imported_name.and_then(|name| cg.module.get_function(name)))
        .ok_or_else(|| {
            format!(
                "codegen: `{shape}` follows a contract that lists `{}`, but no function of that \
                 name is declared in the module that declares `{shape}`",
                signature.name
            )
        })
}

fn release_nothing<'ctx>(cg: &Cg<'ctx, '_>) -> Result<PointerValue<'ctx>, String> {
    let function_type = cg.ctx.void_type().fn_type(&[cg.ptr().into()], false);
    let function = cg.get_or_define_internal_fn("ynz_release_nothing", function_type, |_| {
        cg.builder
            .build_return(None)
            .map_err(|err| format!("release nothing return: {err}"))?;
        Ok(())
    })?;
    Ok(function.as_global_value().as_pointer_value())
}

pub(super) fn define_tables<'ctx>(cg: &Cg<'ctx, '_>) -> Result<(), String> {
    for item in &cg.typed.module.items {
        let Item::ShapeDecl(declaration) = item else {
            continue;
        };
        if !declaration.generics.is_empty() || declaration.alias_ty.is_some() {
            continue;
        }
        let Some(shape) = cg.shape_table.get(&declaration.name) else {
            continue;
        };
        for contract_name in &shape.follows {
            if !contract_allows_dynamic(cg.shape_table, contract_name) {
                continue;
            }
            define_table(cg, shape, contract_name)?;
        }
    }
    Ok(())
}

fn define_table<'ctx>(
    cg: &Cg<'ctx, '_>,
    shape: &ShapeDef,
    contract_name: &str,
) -> Result<(), String> {
    let contract = contract_definition(cg, contract_name)?;
    let release = match cg.release_fn(
        &Type::Shape {
            name: shape.name.clone(),
        },
        false,
    )? {
        Some(glue) => glue.as_global_value().as_pointer_value(),
        None => release_nothing(cg)?,
    };
    let size = cg.shape_abi_size_const(&shape.name, "dynamic table")?;
    let mut methods = Vec::new();
    for signature in &contract.contract_sigs {
        let function = method_function(cg, &shape.name, signature)?;
        methods.push(function.as_global_value().as_pointer_value());
    }
    let initializer = cg.ctx.const_struct(
        &[
            release.into(),
            size.into(),
            cg.ptr().const_array(&methods).into(),
        ],
        false,
    );
    let global = table_global(
        cg.ctx,
        cg.module,
        shape,
        contract_name,
        contract.contract_sigs.len(),
    );
    global.set_initializer(&initializer);
    global.set_constant(true);
    Ok(())
}

fn table_pointer<'ctx>(
    cg: &Cg<'ctx, '_>,
    widening: &DynamicWidening,
) -> Result<PointerValue<'ctx>, String> {
    let shape = cg.shape_table.get(&widening.shape).ok_or_else(|| {
        format!(
            "codegen: shape `{}` is not in the shape table",
            widening.shape
        )
    })?;
    let contract = contract_definition(cg, &widening.contract)?;
    Ok(table_global(
        cg.ctx,
        cg.module,
        shape,
        &widening.contract,
        contract.contract_sigs.len(),
    )
    .as_pointer_value())
}

fn build_pair<'ctx>(
    cg: &Cg<'ctx, '_>,
    data: PointerValue<'ctx>,
    table: PointerValue<'ctx>,
    site: &str,
) -> Result<PointerValue<'ctx>, String> {
    let pair = cg.alloca_in_entry_llvm(cg.shape_types.fat_ptr, &format!("{site}_pair"))?;
    for (field, value) in [(PAIR_DATA_FIELD, data), (PAIR_TABLE_FIELD, table)] {
        let address = cg
            .builder
            .build_struct_gep(
                cg.shape_types.fat_ptr,
                pair,
                field,
                &format!("{site}_field"),
            )
            .map_err(|err| format!("dynamic pair field {site}: {err}"))?;
        cg.builder
            .build_store(address, value)
            .map_err(|err| format!("dynamic pair store {site}: {err}"))?;
    }
    Ok(pair)
}

pub(super) fn lower_widened<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    expr: &Expr,
    widening: &DynamicWidening,
) -> Result<BasicValueEnum<'ctx>, String> {
    let span = expr.span();
    let key = (span.start, span.end);
    let outer = cg.coercion_inner.replace(key);
    let lowered = lower_shape_value(cg, expr);
    cg.coercion_inner = outer;
    let raw_shape = lowered?.into_pointer_value();
    let table = table_pointer(cg, widening)?;
    let pair = build_pair(cg, raw_shape, table, "dynamic_widen")?;
    cg.dynamic_sources.insert(
        pair.as_value_ref() as usize,
        DynamicSource {
            raw_shape,
            shape: widening.shape.clone(),
            table,
        },
    );
    Ok(pair.into())
}

fn lower_shape_value<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    expr: &Expr,
) -> Result<BasicValueEnum<'ctx>, String> {
    let value = lower_expr_node(cg, expr)?;
    remember_movable_string(cg, expr, value)?;
    remember_moved_cells(cg, expr, value);
    remember_fresh_payload_maybe(cg, expr, value);
    remember_box_cell_view(cg, expr, value);
    cg.bind_temporary(expr, value)
}

fn source_of<'ctx>(
    cg: &Cg<'ctx, '_>,
    pair: PointerValue<'ctx>,
    site: &str,
) -> Result<DynamicSource<'ctx>, String> {
    cg.dynamic_sources
        .get(&(pair.as_value_ref() as usize))
        .cloned()
        .ok_or_else(|| {
            format!(
                "codegen: a `dynamic` value reached `{site}` without being made from a shape \
                 there; typeck must refuse every other source before codegen"
            )
        })
}

fn own_pair<'ctx, 'generator>(
    cg: &Cg<'ctx, 'generator>,
    pair: PointerValue<'ctx>,
    site: &str,
    take_shape: impl Fn(
        &Cg<'ctx, 'generator>,
        PointerValue<'ctx>,
        &str,
        &str,
    ) -> Result<PointerValue<'ctx>, String>,
) -> Result<PointerValue<'ctx>, String> {
    let source = source_of(cg, pair, site)?;
    let owned = take_shape(cg, source.raw_shape, &source.shape, site)?;
    build_pair(cg, owned, source.table, site)
}

pub(super) fn own_in_frame<'ctx>(
    cg: &Cg<'ctx, '_>,
    pair: PointerValue<'ctx>,
    site: &str,
) -> Result<PointerValue<'ctx>, String> {
    own_pair(cg, pair, site, Cg::shape_bytes_to_owned)
}

pub(super) fn own_in_cell<'ctx>(
    cg: &Cg<'ctx, '_>,
    pair: PointerValue<'ctx>,
    site: &str,
) -> Result<PointerValue<'ctx>, String> {
    own_pair(cg, pair, site, Cg::shape_bytes_to_heap_cell)
}

fn load_pointer<'ctx>(
    cg: &Cg<'ctx, '_>,
    struct_type: StructType<'ctx>,
    base: PointerValue<'ctx>,
    field: u32,
    name: &str,
) -> Result<PointerValue<'ctx>, String> {
    let address = cg
        .builder
        .build_struct_gep(struct_type, base, field, name)
        .map_err(|err| format!("dynamic gep {name}: {err}"))?;
    Ok(cg
        .builder
        .build_load(cg.ptr(), address, name)
        .map_err(|err| format!("dynamic load {name}: {err}"))?
        .into_pointer_value())
}

pub(super) fn emit_release_body<'ctx>(
    cg: &Cg<'ctx, '_>,
    pair: PointerValue<'ctx>,
    owns_cell: bool,
) -> Result<(), String> {
    let fat = cg.shape_types.fat_ptr;
    let prefix = table_prefix_type(cg.ctx);
    let data = load_pointer(cg, fat, pair, PAIR_DATA_FIELD, "dynamic_release_data")?;
    let table = load_pointer(cg, fat, pair, PAIR_TABLE_FIELD, "dynamic_release_table")?;
    let release = load_pointer(
        cg,
        prefix,
        table,
        TABLE_RELEASE_FIELD,
        "dynamic_release_glue",
    )?;
    let release_type = cg.ctx.void_type().fn_type(&[cg.ptr().into()], false);
    cg.builder
        .build_indirect_call(release_type, release, &[data.into()], "")
        .map_err(|err| format!("dynamic release call: {err}"))?;
    if owns_cell {
        let size_address = cg
            .builder
            .build_struct_gep(prefix, table, TABLE_SIZE_FIELD, "dynamic_release_size_at")
            .map_err(|err| format!("dynamic release size gep: {err}"))?;
        let size = cg
            .builder
            .build_load(cg.i64(), size_address, "dynamic_release_size")
            .map_err(|err| format!("dynamic release size load: {err}"))?;
        cg.builder
            .build_call(cg.rt.ynz_free, &[data.into(), size.into()], "")
            .map_err(|err| format!("dynamic release free: {err}"))?;
    }
    Ok(())
}

fn parameter_type<'ctx>(cg: &Cg<'ctx, '_>, parameter: &Type) -> BasicMetadataTypeEnum<'ctx> {
    match parameter {
        Type::Int => cg.i64().into(),
        Type::Float => cg.f64().into(),
        Type::Bool => cg.bool().into(),
        Type::Options { .. } => cg.ctx.i8_type().into(),
        _ => cg.ptr().into(),
    }
}

pub(super) fn lower_dynamic_call<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    expr: &Expr,
    receiver: &Expr,
    pair: BasicValueEnum<'ctx>,
    contract_name: &str,
    method: &str,
    arguments: &[Expr],
) -> Result<BasicValueEnum<'ctx>, String> {
    let contract = contract_definition(cg, contract_name)?;
    let method_count = contract.contract_sigs.len();
    let (slot, signature) = contract
        .contract_sigs
        .iter()
        .enumerate()
        .find(|(_, candidate)| candidate.name == method)
        .map(|(slot, candidate)| (slot, candidate.clone()))
        .ok_or_else(|| {
            format!("codegen: contract `{contract_name}` lists no function named `{method}`")
        })?;
    let fat = cg.shape_types.fat_ptr;
    let pair = pair.into_pointer_value();
    let data = load_pointer(cg, fat, pair, PAIR_DATA_FIELD, "dynamic_call_data")?;
    let table = load_pointer(cg, fat, pair, PAIR_TABLE_FIELD, "dynamic_call_table")?;

    let mut copies: CallCopies<'ctx> = Vec::new();
    let mut call_arguments: Vec<BasicMetadataValueEnum<'ctx>> = vec![data.into()];
    for (index, argument) in arguments.iter().enumerate() {
        let gives = matches!(
            signature.param_ownerships.get(index),
            Some(Some(OwnershipModifier::Give))
        );
        let mut value = lower_call_argument(cg, argument, &mut copies, gives)?;
        if gives {
            value = own_given_maybe(cg, argument, value)?;
            cg.hold_in_flight_argument(argument, value)?;
        }
        call_arguments.push(value.into());
    }
    let mut passed: Vec<&Expr> = vec![receiver];
    passed.extend(arguments.iter());
    cg.clear_in_flight_arguments(&passed)?;

    let mut parameter_types: Vec<BasicMetadataTypeEnum<'ctx>> = vec![cg.ptr().into()];
    parameter_types.extend(
        signature
            .param_tys
            .iter()
            .map(|parameter| parameter_type(cg, parameter)),
    );
    let function_type = match abi_return_type(cg.ctx, cg.shape_types, &signature.ret_ty)? {
        None => cg.ctx.void_type().fn_type(&parameter_types, false),
        Some(returned) => returned.fn_type(&parameter_types, false),
    };
    let methods_address = cg
        .builder
        .build_struct_gep(
            table_type(cg.ctx, method_count),
            table,
            TABLE_METHODS_FIELD,
            "dynamic_call_methods",
        )
        .map_err(|err| format!("dynamic call methods gep: {err}"))?;
    let function_address = unsafe {
        cg.builder
            .build_gep(
                cg.ptr(),
                methods_address,
                &[cg.i64().const_int(slot as u64, false)],
                "dynamic_call_slot",
            )
            .map_err(|err| format!("dynamic call slot gep: {err}"))?
    };
    let function = cg
        .builder
        .build_load(cg.ptr(), function_address, "dynamic_call_function")
        .map_err(|err| format!("dynamic call function load: {err}"))?
        .into_pointer_value();
    let call = cg
        .builder
        .build_indirect_call(function_type, function, &call_arguments, "dynamic_call")
        .map_err(|err| format!("dynamic call `{method}`: {err}"))?;
    release_call_copies(cg, &copies)?;
    let raw = match call.try_as_basic_value().basic() {
        Some(value) => value,
        None => cg.i32().const_int(0, false).into(),
    };
    let returned = cg.expr_type(expr);
    cg.wrap_abi_call_result(raw, &returned, "dynamic_call")
}
