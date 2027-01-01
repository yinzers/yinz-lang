use std::collections::HashSet;

use inkwell::values::PointerValue;
use ynz_ast::nodes::{Expr, FunctionDecl};
use ynz_diagnostics::SourceSpan;
use ynz_typeck::{
    string_append::{appended_pieces, promoted_string_appends_of_function},
    types::Type,
};

use super::{lower_expr, Cg};

#[derive(Default)]
pub(super) struct StringAppendSites {
    let_sites: HashSet<(usize, usize)>,
    append_sites: HashSet<(usize, usize)>,
}

impl StringAppendSites {
    pub(super) fn of_function(function: &FunctionDecl) -> Self {
        let promoted = promoted_string_appends_of_function(function);
        let let_sites = promoted
            .iter()
            .map(|binding| (binding.let_span.start, binding.let_span.end))
            .collect();
        let append_sites = promoted
            .iter()
            .flat_map(|binding| binding.append_spans.iter())
            .map(|span| (span.start, span.end))
            .collect();
        Self {
            let_sites,
            append_sites,
        }
    }

    pub(super) fn is_let_site(&self, span: &SourceSpan) -> bool {
        self.let_sites.contains(&(span.start, span.end))
    }

    pub(super) fn is_append_site(&self, span: &SourceSpan) -> bool {
        self.append_sites.contains(&(span.start, span.end))
    }
}

fn built<T>(result: Result<T, inkwell::builder::BuilderError>, step: &str) -> Result<T, String> {
    result.map_err(|error| format!("string append {step}: {error}"))
}

pub(super) fn start_byte_length_word<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    string_slot: PointerValue<'ctx>,
    binding_name: &str,
) -> Result<(), String> {
    let string = built(
        cg.builder.build_load(cg.ptr(), string_slot, "append_start"),
        "load",
    )?;
    let byte_length = built(
        cg.builder.build_call(
            cg.rt.ynz_string_byte_count,
            &[string.into()],
            "append_start_length",
        ),
        "measure",
    )?
    .try_as_basic_value()
    .basic()
    .ok_or("ynz_string_byte_count returned void")?;
    let length_word = cg.alloca_in_entry(&Type::Int, &format!("{binding_name}_byte_length"))?;
    built(cg.builder.build_store(length_word, byte_length), "store")?;
    cg.string_length_words.insert(string_slot, length_word);
    Ok(())
}

pub(super) fn lower_append<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    target: &str,
    value: &Expr,
    string_slot: PointerValue<'ctx>,
) -> Result<bool, String> {
    let Some(length_word) = cg.string_length_words.get(&string_slot).copied() else {
        return Ok(false);
    };
    let pieces = appended_pieces(target, value).ok_or_else(|| {
        format!(
            "internal: `{target}` was promoted to grow in place, but this write is not an append"
        )
    })?;
    let piece_text = Expr::InterpolatedString(pieces.to_vec(), value.span().clone());
    let piece = lower_expr(cg, &piece_text)?.into_pointer_value();
    let current = built(
        cg.builder
            .build_load(cg.ptr(), string_slot, "append_current"),
        "load string",
    )?;
    let current_length = built(
        cg.builder
            .build_load(cg.i64(), length_word, "append_current_length"),
        "load length",
    )?;
    let piece_length = built(
        cg.builder.build_call(
            cg.rt.ynz_string_byte_count,
            &[piece.into()],
            "append_piece_length",
        ),
        "measure piece",
    )?
    .try_as_basic_value()
    .basic()
    .ok_or("ynz_string_byte_count returned void")?
    .into_int_value();
    let grown = built(
        cg.builder.build_call(
            cg.rt.ynz_string_append,
            &[current.into(), current_length.into(), piece.into()],
            "append_grown",
        ),
        "append",
    )?
    .try_as_basic_value()
    .basic()
    .ok_or("ynz_string_append returned void")?;
    built(cg.builder.build_store(string_slot, grown), "store string")?;
    let grown_length = built(
        cg.builder.build_int_add(
            current_length.into_int_value(),
            piece_length,
            "append_grown_length",
        ),
        "add lengths",
    )?;
    built(
        cg.builder.build_store(length_word, grown_length),
        "store length",
    )?;
    built(
        cg.builder
            .build_call(cg.rt.ynz_string_release, &[piece.into()], ""),
        "release piece",
    )?;
    Ok(true)
}
