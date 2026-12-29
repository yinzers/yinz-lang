mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build, ir_call_count,
};

const STACK_SAVE: &str = "llvm.stacksave.p0";
const STACK_RESTORE: &str = "llvm.stackrestore.p0";

fn assert_stack_save_calls(fixture: &str, expected_stdout: &str, loops_keep_pair: bool) {
    at_both_optimization_levels(|no_optimize| {
        let built = build(fixture, no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
        let saves = ir_call_count(&ir, STACK_SAVE);
        let restores = ir_call_count(&ir, STACK_RESTORE);
        if loops_keep_pair {
            assert!(
                saves > 0 && restores > 0,
                "{fixture} (no_optimize={no_optimize}): a loop that allocates per turn must keep its stack save/restore, found {saves} saves and {restores} restores"
            );
        } else {
            assert_eq!(
                (saves, restores),
                (0, 0),
                "{fixture} (no_optimize={no_optimize}): loops with only entry-block allocas must emit no stack save/restore"
            );
        }
        assert_built_balanced_and_asan_clean(fixture, &built, expected_stdout, no_optimize);
    });
}

#[test]
fn high_stack_growth_or_wrong_sum_loops_with_only_entry_allocas_emit_no_stack_save() {
    assert_stack_save_calls(
        "v0_3_p4213_hoisted_loops.ynz",
        "26982000\n248999928\n",
        false,
    );
}

#[test]
fn high_stack_overflow_loop_allocating_per_turn_keeps_its_stack_save_over_millions_of_turns() {
    assert_stack_save_calls("v0_3_p4213_allocating_loops.ynz", "86400000\n", true);
}
