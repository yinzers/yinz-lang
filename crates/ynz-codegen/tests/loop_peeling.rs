use inkwell::context::Context;
use inkwell::memory_buffer::MemoryBuffer;
use ynz_codegen::state_machine::{default_target_machine, run_mid_end_pipeline, PipelineConfig};

const LOOP_WITH_INVARIANT_COUNT_AFTER_OVERFLOW_EXIT: &str = "\
declare void @panic_overflow() noreturn
declare { i64, i1 } @llvm.sadd.with.overflow.i64(i64, i64)

define i64 @sum_with_string_count(ptr noalias readonly %text, i64 %turns) {
entry:
  br label %header

header:
  %turn = phi i64 [ 0, %entry ], [ %next_turn, %latch ]
  %total = phi i64 [ 0, %entry ], [ %next_total, %latch ]
  %more = icmp slt i64 %turn, %turns
  br i1 %more, label %body, label %exit

body:
  %first = call { i64, i1 } @llvm.sadd.with.overflow.i64(i64 %total, i64 %turn)
  %first_overflowed = extractvalue { i64, i1 } %first, 1
  br i1 %first_overflowed, label %panic, label %counted

counted:
  %first_total = extractvalue { i64, i1 } %first, 0
  %count_address = getelementptr inbounds i8, ptr %text, i64 -8
  %count = load i64, ptr %count_address, align 8
  %second = call { i64, i1 } @llvm.sadd.with.overflow.i64(i64 %first_total, i64 %count)
  %second_overflowed = extractvalue { i64, i1 } %second, 1
  br i1 %second_overflowed, label %panic, label %latch

latch:
  %next_total = extractvalue { i64, i1 } %second, 0
  %next_turn = add nuw nsw i64 %turn, 1
  br label %header

panic:
  call void @panic_overflow()
  unreachable

exit:
  ret i64 %total
}
\0";

fn optimized_ir_of(source: &str) -> String {
    let context = Context::create();
    let buffer = MemoryBuffer::create_from_memory_range_copy(source.as_bytes(), "loop_peeling");
    let module = context
        .create_module_from_ir(buffer)
        .unwrap_or_else(|error| panic!("test IR must parse: {error}\n{source}"));
    let config = PipelineConfig::optimized();
    let machine = default_target_machine(None, config).expect("host target machine");
    run_mid_end_pipeline(&module, &machine, config).expect("mid-end pipeline");
    module.print_to_string().to_string()
}

#[test]
fn low_a_loop_with_an_invariant_load_behind_an_overflow_exit_is_not_peeled_for_the_load() {
    let optimized = optimized_ir_of(LOOP_WITH_INVARIANT_COUNT_AFTER_OVERFLOW_EXIT);
    assert!(
        !optimized.contains(".peel"),
        "the mid-end pipeline peeled the first turn of the loop, which costs a second induction variable and two adds per turn (#4292); the pipeline must run with loop peeling off; do not edit this IR or the assertion to get past it:\n{optimized}"
    );
}
