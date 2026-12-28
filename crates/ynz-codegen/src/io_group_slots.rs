use std::collections::HashMap;

use ynz_ast::nodes::{Block, Stmt};
use ynz_diagnostics::SourceSpan;
use ynz_typeck::cpu_admission::SuspendSet;
use ynz_typeck::independence::{partition_independent_groups, IndependentGroup};
use ynz_typeck::signatures::FunctionSig;
use ynz_typeck::SignatureTable;

use crate::emit::extract_call_and_args;

pub(crate) fn same_callee_ordinals(callee_symbols: &[String]) -> Vec<usize> {
    let mut members_seen: HashMap<&str, usize> = HashMap::new();
    callee_symbols
        .iter()
        .map(|symbol| {
            let seen = members_seen.entry(symbol.as_str()).or_insert(0);
            let ordinal = *seen;
            *seen += 1;
            ordinal
        })
        .collect()
}

pub(crate) fn group_member_callee_symbols(
    members: &[&Stmt],
    resolve_symbol: &dyn Fn(&str, &SourceSpan) -> Result<String, String>,
) -> Result<Vec<String>, String> {
    members
        .iter()
        .map(|member| {
            let (written_callee, _, call_span) = extract_call_and_args(member)
                .ok_or_else(|| "an overlap group member is not a direct ident call".to_string())?;
            resolve_symbol(&written_callee, call_span)
        })
        .collect()
}

pub(crate) struct OverlapContext<'a> {
    pub suspend_set: &'a SuspendSet,
    pub sig_table: &'a SignatureTable,
    pub imported_fns: &'a HashMap<String, FunctionSig>,
    pub enclosing_fn: &'a str,
}

pub(crate) fn overlap_slot_demand(
    body: &Block,
    context: &OverlapContext<'_>,
    resolve_symbol: &dyn Fn(&str, &SourceSpan) -> Result<String, String>,
) -> Result<HashMap<String, usize>, String> {
    let mut slots_needed: HashMap<String, usize> = HashMap::new();
    collect_block_demand(&body.stmts, context, resolve_symbol, &mut slots_needed)?;
    Ok(slots_needed)
}

fn collect_block_demand(
    stmts: &[Stmt],
    context: &OverlapContext<'_>,
    resolve_symbol: &dyn Fn(&str, &SourceSpan) -> Result<String, String>,
    slots_needed: &mut HashMap<String, usize>,
) -> Result<(), String> {
    let groups = partition_independent_groups(
        stmts,
        context.suspend_set,
        context.sig_table,
        context.imported_fns,
        context.enclosing_fn,
    );
    for group in &groups {
        let IndependentGroup::Parallel(members) = group else {
            continue;
        };
        let symbols = group_member_callee_symbols(members, resolve_symbol)?;
        for (symbol, ordinal) in symbols.iter().zip(same_callee_ordinals(&symbols)) {
            let slot_count = slots_needed.entry(symbol.clone()).or_insert(1);
            *slot_count = (*slot_count).max(ordinal + 1);
        }
    }
    for stmt in stmts {
        for nested in ynz_typeck::release_plan::nested_blocks(stmt) {
            collect_block_demand(&nested.stmts, context, resolve_symbol, slots_needed)?;
        }
    }
    Ok(())
}

pub(crate) fn repeat_callees_per_slot(
    callees: Vec<String>,
    slots_needed: &HashMap<String, usize>,
) -> Vec<String> {
    callees
        .into_iter()
        .flat_map(|callee| {
            let slot_count = slots_needed.get(&callee).copied().unwrap_or(1);
            std::iter::repeat(callee).take(slot_count)
        })
        .collect()
}
