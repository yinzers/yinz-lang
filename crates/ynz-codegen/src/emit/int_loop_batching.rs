use inkwell::{
    builder::BuilderError,
    values::{BasicValueEnum, IntValue, PointerValue},
    IntPredicate,
};
use ynz_ast::nodes::{Block, Expr, Stmt};
use ynz_typeck::{int_loop_batching::BatchedLoop, int_ranges::accumulator_spine, types::Type};

use super::{lower_array_for, lower_expr, Cg, LoopOptions};

fn plain_loop_options(hands_rows_over: bool) -> LoopOptions {
    LoopOptions {
        hands_rows_over,
        unroll_by_two: false,
    }
}

const LARGEST_START_MAGNITUDE: u64 = 1 << 62;
const SAFE_BITS_FOR_SUM: u64 = 62;

pub(super) struct BatchedBody<'ctx> {
    bound: IntValue<'ctx>,
    seen_slot: PointerValue<'ctx>,
}

fn built<T>(result: Result<T, BuilderError>, step: &str) -> Result<T, String> {
    result.map_err(|error| format!("batched loop {step}: {error}"))
}

struct Proof<'ctx> {
    cannot_prove_before_loop: IntValue<'ctx>,
    shift_clamped: IntValue<'ctx>,
    bound: IntValue<'ctx>,
}

fn proof_before_loop<'ctx>(
    cg: &Cg<'ctx, '_>,
    count: IntValue<'ctx>,
    terms_per_iteration: u64,
    start_values: &[IntValue<'ctx>],
) -> Result<Proof<'ctx>, String> {
    let i64_type = cg.i64();
    let total_terms = built(
        cg.builder.build_int_mul(
            count,
            i64_type.const_int(terms_per_iteration, false),
            "batch_total_terms",
        ),
        "total terms",
    )?;
    let count_leading_zeros = cg.module.get_function("llvm.ctlz.i64").unwrap_or_else(|| {
        cg.module.add_function(
            "llvm.ctlz.i64",
            i64_type.fn_type(&[i64_type.into(), cg.ctx.bool_type().into()], false),
            None,
        )
    });
    let leading_zeros = built(
        cg.builder.build_call(
            count_leading_zeros,
            &[total_terms.into(), cg.ctx.bool_type().const_zero().into()],
            "batch_leading_zeros",
        ),
        "leading zeros",
    )?
    .try_as_basic_value()
    .basic()
    .ok_or("batched loop: ctlz returned no value")?
    .into_int_value();
    let bits = built(
        cg.builder
            .build_int_sub(i64_type.const_int(64, false), leading_zeros, "batch_bits"),
        "bits",
    )?;
    let shift = built(
        cg.builder.build_int_sub(
            i64_type.const_int(SAFE_BITS_FOR_SUM, false),
            bits,
            "batch_shift",
        ),
        "shift",
    )?;
    let shift_is_negative = built(
        cg.builder.build_int_compare(
            IntPredicate::SLT,
            shift,
            i64_type.const_zero(),
            "batch_shift_negative",
        ),
        "shift sign",
    )?;
    let shift_clamped = built(
        cg.builder.build_select(
            shift_is_negative,
            i64_type.const_zero(),
            shift,
            "batch_shift_clamped",
        ),
        "shift clamp",
    )?
    .into_int_value();
    let bound = built(
        cg.builder
            .build_left_shift(i64_type.const_int(1, false), shift_clamped, "batch_bound"),
        "bound",
    )?;

    let zero = i64_type.const_zero();
    let mut largest_start = zero;
    for start in start_values {
        let negated = built(
            cg.builder.build_int_sub(zero, *start, "batch_start_neg"),
            "negate",
        )?;
        let is_negative = built(
            cg.builder
                .build_int_compare(IntPredicate::SLT, *start, zero, "batch_start_isneg"),
            "start sign",
        )?;
        let magnitude = built(
            cg.builder
                .build_select(is_negative, negated, *start, "batch_start_abs"),
            "start magnitude",
        )?
        .into_int_value();
        let larger = built(
            cg.builder.build_int_compare(
                IntPredicate::UGT,
                magnitude,
                largest_start,
                "batch_start_larger",
            ),
            "start compare",
        )?;
        largest_start = built(
            cg.builder
                .build_select(larger, magnitude, largest_start, "batch_start_max"),
            "start max",
        )?
        .into_int_value();
    }
    let start_too_large = built(
        cg.builder.build_int_compare(
            IntPredicate::UGT,
            largest_start,
            i64_type.const_int(LARGEST_START_MAGNITUDE, false),
            "batch_start_too_large",
        ),
        "start limit",
    )?;
    let cannot_prove_before_loop = built(
        cg.builder
            .build_or(shift_is_negative, start_too_large, "batch_cannot_prove"),
        "early failure",
    )?;
    Ok(Proof {
        cannot_prove_before_loop,
        shift_clamped,
        bound,
    })
}

pub(super) fn lower_batched_for<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    var: &str,
    iter: &Expr,
    body: &Block,
    hands_rows_over: bool,
    iter_ty: &Type,
    batched: &BatchedLoop,
) -> Result<(), String> {
    if cg.soa_expr_info(iter).is_none() {
        return Err(format!(
            "codegen: the loop over `{var}` is marked as one checked once after the loop, but its \
             array is not laid out as struct-of-arrays"
        ));
    }
    let i64_type = cg.i64();
    let array = lower_expr(cg, iter)?.into_pointer_value();
    let count = cg.inline_array_count(array, "batch_cnt")?;

    let mut accumulator_slots = Vec::with_capacity(batched.accumulators.len());
    let mut start_values = Vec::with_capacity(batched.accumulators.len());
    for accumulator in &batched.accumulators {
        let slot = cg
            .reload_slot(accumulator)
            .ok_or_else(|| format!("codegen: undefined accumulator `{accumulator}`"))?;
        let start = built(
            cg.builder.build_load(i64_type, slot, "batch_start"),
            "start load",
        )?
        .into_int_value();
        accumulator_slots.push(slot);
        start_values.push(start);
    }
    let budget_slot = cg.rt.ynz_preempt_budget.as_pointer_value();
    let budget_before = built(
        cg.builder
            .build_load(i64_type, budget_slot, "batch_budget_before"),
        "budget load",
    )?
    .into_int_value();

    let proof = proof_before_loop(cg, count, batched.terms_per_iteration, &start_values)?;
    let seen_slot = cg.alloca_in_entry_llvm(i64_type, "batch_seen")?;
    built(
        cg.builder.build_store(seen_slot, i64_type.const_zero()),
        "seen init",
    )?;

    let fast_bb = cg.append_block("batch_fast");
    let replay_bb = cg.append_block("batch_replay");
    let done_bb = cg.append_block("batch_done");
    built(
        cg.builder
            .build_conditional_branch(proof.cannot_prove_before_loop, replay_bb, fast_bb),
        "entry branch",
    )?;

    cg.builder.position_at_end(fast_bb);
    let fast_body = BatchedBody {
        bound: proof.bound,
        seen_slot,
    };
    lower_array_for(
        cg,
        var,
        iter,
        body,
        plain_loop_options(hands_rows_over),
        iter_ty,
        Some(&fast_body),
    )?;
    let seen = built(
        cg.builder.build_load(i64_type, seen_slot, "batch_seen_v"),
        "seen load",
    )?
    .into_int_value();
    let shift_past_bound = built(
        cg.builder.build_int_add(
            proof.shift_clamped,
            i64_type.const_int(1, false),
            "batch_shift_past",
        ),
        "shift past",
    )?;
    let high_bits = built(
        cg.builder
            .build_right_shift(seen, shift_past_bound, false, "batch_high_bits"),
        "high bits",
    )?;
    let proof_holds = built(
        cg.builder.build_int_compare(
            IntPredicate::EQ,
            high_bits,
            i64_type.const_zero(),
            "batch_proof_holds",
        ),
        "proof test",
    )?;
    built(
        cg.builder
            .build_conditional_branch(proof_holds, done_bb, replay_bb),
        "proof branch",
    )?;

    cg.builder.position_at_end(replay_bb);
    for (slot, start) in accumulator_slots.iter().zip(&start_values) {
        built(cg.builder.build_store(*slot, *start), "accumulator restore")?;
    }
    built(
        cg.builder.build_store(budget_slot, budget_before),
        "budget restore",
    )?;
    lower_array_for(
        cg,
        var,
        iter,
        body,
        plain_loop_options(hands_rows_over),
        iter_ty,
        None,
    )?;
    built(
        cg.builder.build_unconditional_branch(done_bb),
        "replay exit",
    )?;
    cg.builder.position_at_end(done_bb);
    Ok(())
}

pub(super) fn lower_batched_statements<'ctx>(
    cg: &mut Cg<'ctx, '_>,
    body: &Block,
    fast_body: &BatchedBody<'ctx>,
) -> Result<(), String> {
    let i64_type = cg.i64();
    for statement in &body.stmts {
        let Stmt::Assign { target, value, .. } = statement else {
            return Err("codegen: a loop checked once after the loop holds a statement that is not an addition".to_string());
        };
        let mut terms = Vec::new();
        if !accumulator_spine(value, target, &mut terms) {
            return Err(format!(
                "codegen: the assignment to `{target}` is not a sum of terms, but its loop is checked once after the loop"
            ));
        }
        let slot = cg
            .reload_slot(target)
            .ok_or_else(|| format!("codegen: undefined accumulator `{target}`"))?;
        let mut accumulator = built(
            cg.builder.build_load(i64_type, slot, "batch_acc"),
            "accumulator load",
        )?
        .into_int_value();
        let mut seen = built(
            cg.builder
                .build_load(i64_type, fast_body.seen_slot, "batch_seen_in"),
            "seen read",
        )?
        .into_int_value();
        for accumulator_term in &terms {
            let term: BasicValueEnum = lower_expr(cg, accumulator_term.term)?;
            let term = term.into_int_value();
            let shifted = built(
                cg.builder
                    .build_int_add(term, fast_body.bound, "batch_shifted"),
                "shift term",
            )?;
            seen = built(
                cg.builder.build_or(seen, shifted, "batch_seen_or"),
                "seen or",
            )?;
            accumulator = if accumulator_term.is_subtracted {
                built(
                    cg.builder.build_int_sub(accumulator, term, "batch_diff"),
                    "wrapping subtract",
                )?
            } else {
                built(
                    cg.builder.build_int_add(accumulator, term, "batch_sum"),
                    "wrapping add",
                )?
            };
        }
        built(
            cg.builder.build_store(slot, accumulator),
            "accumulator store",
        )?;
        built(
            cg.builder.build_store(fast_body.seen_slot, seen),
            "seen store",
        )?;
    }
    Ok(())
}
