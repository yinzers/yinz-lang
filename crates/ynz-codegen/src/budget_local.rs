use std::collections::HashMap;

use inkwell::basic_block::BasicBlock;
use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::IntType;
use inkwell::values::{
    AsValueRef, BasicValueEnum, FunctionValue, GlobalValue, InstructionOpcode, InstructionValue,
    PointerValue,
};

const BUDGET_GLOBAL_NAME: &str = "ynz_preempt_budget";
const INTRINSIC_PREFIX: &str = "llvm.";

struct BudgetCopy<'ctx, 'module> {
    builder: &'module Builder<'ctx>,
    budget_global: PointerValue<'ctx>,
    budget_copy: PointerValue<'ctx>,
    count_type: IntType<'ctx>,
}

impl<'ctx> BudgetCopy<'ctx, '_> {
    fn publish_before(&self, anchor: &InstructionValue<'ctx>) -> Result<(), String> {
        self.builder.position_before(anchor);
        let current = self
            .builder
            .build_load(self.count_type, self.budget_copy, "preempt_budget_publish")
            .map_err(|e| format!("budget publish load: {e}"))?;
        self.builder
            .build_store(self.budget_global, current)
            .map_err(|e| format!("budget publish store: {e}"))?;
        Ok(())
    }

    fn reload_before(&self, anchor: &InstructionValue<'ctx>) -> Result<(), String> {
        self.builder.position_before(anchor);
        let shared = self
            .builder
            .build_load(self.count_type, self.budget_global, "preempt_budget_reload")
            .map_err(|e| format!("budget reload load: {e}"))?;
        self.builder
            .build_store(self.budget_copy, shared)
            .map_err(|e| format!("budget reload store: {e}"))?;
        Ok(())
    }
}

pub fn localize_preempt_budget<'ctx>(
    context: &'ctx Context,
    module: &Module<'ctx>,
) -> Result<(), String> {
    let Some(budget_global) = module.get_global(BUDGET_GLOBAL_NAME) else {
        return Ok(());
    };
    let builder = context.create_builder();
    for function in module.get_functions() {
        if function.count_basic_blocks() == 0 {
            continue;
        }
        localize_function(context, &builder, budget_global, function)?;
    }
    Ok(())
}

fn localize_function<'ctx>(
    context: &'ctx Context,
    builder: &Builder<'ctx>,
    budget_global: GlobalValue<'ctx>,
    function: FunctionValue<'ctx>,
) -> Result<(), String> {
    let function_name = function.get_name().to_string_lossy().into_owned();
    let budget_pointer = budget_global.as_pointer_value();
    let instructions = function_instructions(function);

    let budget_accesses = budget_accesses(&instructions, budget_pointer, &function_name)?;
    if budget_accesses.is_empty() {
        return Ok(());
    }

    let entry_block = function
        .get_first_basic_block()
        .ok_or_else(|| format!("budget localizing: `{function_name}` has no entry block"))?;
    let first_entry_instruction = entry_block.get_first_instruction().ok_or_else(|| {
        format!("budget localizing: the entry block of `{function_name}` is empty")
    })?;
    builder.position_before(&first_entry_instruction);
    let budget_copy = builder
        .build_alloca(context.i64_type(), "preempt_budget_local")
        .map_err(|e| format!("budget copy alloca in `{function_name}`: {e}"))?;

    let copy = BudgetCopy {
        builder,
        budget_global: budget_pointer,
        budget_copy,
        count_type: context.i64_type(),
    };

    let entry_anchor = first_instruction_after_allocas(entry_block).ok_or_else(|| {
        format!("budget localizing: the entry block of `{function_name}` only holds allocas")
    })?;
    copy.reload_before(&entry_anchor)?;

    for access in &budget_accesses {
        let replaced = access
            .instruction
            .set_operand(access.pointer_operand, budget_copy);
        if !replaced {
            return Err(format!(
                "budget localizing: could not redirect a budget access in `{function_name}`"
            ));
        }
    }

    let predecessor_counts = predecessor_counts(function);
    let mut reloaded_pads: Vec<BasicBlock<'ctx>> = Vec::new();
    for instruction in &instructions {
        match instruction.get_opcode() {
            InstructionOpcode::Return | InstructionOpcode::Resume => {
                copy.publish_before(instruction)?;
            }
            InstructionOpcode::Call if !calls_an_intrinsic(*instruction) => {
                copy.publish_before(instruction)?;
                let after_call = instruction.get_next_instruction().ok_or_else(|| {
                    format!("budget localizing: a call ends a block in `{function_name}`")
                })?;
                if after_call.get_opcode() != InstructionOpcode::Unreachable {
                    copy.reload_before(&after_call)?;
                }
            }
            InstructionOpcode::Invoke if !calls_an_intrinsic(*instruction) => {
                copy.publish_before(instruction)?;
                reload_after_invoke(
                    &copy,
                    *instruction,
                    &predecessor_counts,
                    &mut reloaded_pads,
                    &function_name,
                )?;
            }
            _ => {}
        }
    }
    Ok(())
}

struct BudgetAccess<'ctx> {
    instruction: InstructionValue<'ctx>,
    pointer_operand: u32,
}

fn budget_accesses<'ctx>(
    instructions: &[InstructionValue<'ctx>],
    budget_pointer: PointerValue<'ctx>,
    function_name: &str,
) -> Result<Vec<BudgetAccess<'ctx>>, String> {
    let mut accesses = Vec::new();
    for instruction in instructions {
        for operand_index in 0..instruction.get_num_operands() {
            let Some(operand) = instruction.get_operand(operand_index) else {
                continue;
            };
            let Some(value) = operand.value() else {
                continue;
            };
            if value.as_value_ref() != budget_pointer.as_value_ref() {
                continue;
            }
            let pointer_operand = match instruction.get_opcode() {
                InstructionOpcode::Load => 0,
                InstructionOpcode::Store => 1,
                other => {
                    return Err(format!(
                        "budget localizing: `{function_name}` uses `@{BUDGET_GLOBAL_NAME}` in a {other:?}, which is neither a load nor a store of the count"
                    ))
                }
            };
            if operand_index != pointer_operand {
                return Err(format!(
                    "budget localizing: `{function_name}` stores the address of `@{BUDGET_GLOBAL_NAME}`, so the count escapes"
                ));
            }
            accesses.push(BudgetAccess {
                instruction: *instruction,
                pointer_operand,
            });
        }
    }
    Ok(accesses)
}

fn reload_after_invoke<'ctx>(
    copy: &BudgetCopy<'ctx, '_>,
    invoke: InstructionValue<'ctx>,
    predecessor_counts: &HashMap<usize, usize>,
    reloaded_pads: &mut Vec<BasicBlock<'ctx>>,
    function_name: &str,
) -> Result<(), String> {
    let operand_count = invoke.get_num_operands();
    let destination = |from_end: u32| {
        operand_count
            .checked_sub(from_end)
            .and_then(|index| invoke.get_operand(index))
            .and_then(|operand| operand.block())
    };
    let normal_destination = destination(3).ok_or_else(|| {
        format!("budget localizing: an invoke in `{function_name}` has no normal destination")
    })?;
    let unwind_destination = destination(2).ok_or_else(|| {
        format!("budget localizing: an invoke in `{function_name}` has no unwind destination")
    })?;

    let normal_predecessors = predecessor_counts
        .get(&block_key(normal_destination))
        .copied()
        .unwrap_or(0);
    if normal_predecessors != 1 {
        return Err(format!(
            "budget localizing: the normal destination `{}` of an invoke in `{function_name}` has {normal_predecessors} predecessors; the invoke must be its only one so the reload cannot overwrite a newer count. Give the invoke a fresh continuation block.",
            normal_destination.get_name().to_string_lossy()
        ));
    }
    let after_phis = first_instruction_after_phis(normal_destination).ok_or_else(|| {
        format!(
            "budget localizing: the normal destination of an invoke in `{function_name}` is empty"
        )
    })?;
    copy.reload_before(&after_phis)?;

    if reloaded_pads.contains(&unwind_destination) {
        return Ok(());
    }
    reloaded_pads.push(unwind_destination);
    let landing_pad = unwind_destination
        .get_instructions()
        .find(|candidate| candidate.get_opcode() == InstructionOpcode::LandingPad)
        .ok_or_else(|| {
            format!(
                "budget localizing: the unwind destination `{}` in `{function_name}` has no landingpad",
                unwind_destination.get_name().to_string_lossy()
            )
        })?;
    let after_landing_pad = landing_pad.get_next_instruction().ok_or_else(|| {
        format!("budget localizing: a landingpad ends a block in `{function_name}`")
    })?;
    copy.reload_before(&after_landing_pad)
}

fn function_instructions<'ctx>(function: FunctionValue<'ctx>) -> Vec<InstructionValue<'ctx>> {
    function
        .get_basic_blocks()
        .into_iter()
        .flat_map(|block| block.get_instructions())
        .collect()
}

fn first_instruction_after_allocas<'ctx>(
    block: BasicBlock<'ctx>,
) -> Option<InstructionValue<'ctx>> {
    block
        .get_instructions()
        .find(|instruction| instruction.get_opcode() != InstructionOpcode::Alloca)
}

fn first_instruction_after_phis<'ctx>(block: BasicBlock<'ctx>) -> Option<InstructionValue<'ctx>> {
    block
        .get_instructions()
        .find(|instruction| instruction.get_opcode() != InstructionOpcode::Phi)
}

fn calls_an_intrinsic(call: InstructionValue<'_>) -> bool {
    let Some(callee_index) = call.get_num_operands().checked_sub(1) else {
        return false;
    };
    let Some(callee) = call
        .get_operand(callee_index)
        .and_then(|operand| operand.value())
    else {
        return false;
    };
    match callee {
        BasicValueEnum::PointerValue(pointer) => pointer
            .get_name()
            .to_string_lossy()
            .starts_with(INTRINSIC_PREFIX),
        _ => false,
    }
}

fn block_key(block: BasicBlock<'_>) -> usize {
    block.as_mut_ptr() as usize
}

fn predecessor_counts(function: FunctionValue<'_>) -> HashMap<usize, usize> {
    let mut counts = HashMap::new();
    for block in function.get_basic_blocks() {
        let Some(terminator) = block.get_terminator() else {
            continue;
        };
        for operand_index in 0..terminator.get_num_operands() {
            if let Some(successor) = terminator
                .get_operand(operand_index)
                .and_then(|operand| operand.block())
            {
                *counts.entry(block_key(successor)).or_insert(0) += 1;
            }
        }
    }
    counts
}
