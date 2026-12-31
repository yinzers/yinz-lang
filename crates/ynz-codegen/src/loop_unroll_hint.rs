use inkwell::{
    context::Context,
    values::{AsValueRef, InstructionValue},
};

const LOOP_METADATA_KIND: &str = "llvm.loop";
const LOOP_ID_PLACEHOLDER: &str = "loop";
const UNROLL_COUNT_KEY: &str = "llvm.loop.unroll.count";
const TURNS_PER_PASS: u64 = 2;

pub(crate) fn ask_for_two_turns_per_pass(
    context: &Context,
    back_edge: InstructionValue<'_>,
) -> Result<(), String> {
    let unroll_count_key = context.metadata_string(UNROLL_COUNT_KEY);
    let turns_per_pass = context.i32_type().const_int(TURNS_PER_PASS, false);
    let unroll_count = context.metadata_node(&[unroll_count_key.into(), turns_per_pass.into()]);
    let placeholder = context.metadata_string(LOOP_ID_PLACEHOLDER);
    let loop_id = context.metadata_node(&[placeholder.into(), unroll_count.into()]);
    let loop_id_value = loop_id.as_value_ref();
    // SAFETY: loop_id_value is the live node built above; LLVM requires a loop ID to be its own first operand.
    unsafe {
        let loop_id_metadata = inkwell::llvm_sys::core::LLVMValueAsMetadata(loop_id_value);
        inkwell::llvm_sys::core::LLVMReplaceMDNodeOperandWith(loop_id_value, 0, loop_id_metadata);
    }
    back_edge
        .set_metadata(loop_id, context.get_kind_id(LOOP_METADATA_KIND))
        .map_err(|reason| {
            format!("codegen: could not mark a loop to run two turns per pass: {reason}")
        })
}
