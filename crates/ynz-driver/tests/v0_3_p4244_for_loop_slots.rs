mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build,
    ir_allocas_outside_entry, ir_call_count,
};

const FIXTURE: &str = "v0_3_p4244_for_loop_slots.ynz";
const EXPECTED_STDOUT: &str = "31\n60\n45\n5\n140\n155\n";

fn emitted_ir(built: &support::Built) -> String {
    std::fs::read_to_string(&built.ir).expect("read the emitted IR")
}

#[test]
fn high_per_turn_stack_save_on_for_loops_over_every_iterable_kind() {
    at_both_optimization_levels(|no_optimize| {
        let built = build(FIXTURE, no_optimize);
        let ir = emitted_ir(&built);
        let saves = ir_call_count(&ir, "llvm.stacksave.p0");
        let restores = ir_call_count(&ir, "llvm.stackrestore.p0");
        assert_eq!(
            (saves, restores),
            (0, 0),
            "no_optimize={no_optimize}: for loops whose body allocates nothing must emit no stack save/restore, found {saves} saves and {restores} restores"
        );
        assert_built_balanced_and_asan_clean(FIXTURE, &built, EXPECTED_STDOUT, no_optimize);
    });
}

#[test]
fn high_for_loop_index_and_variable_slots_outside_the_entry_block_cannot_become_registers() {
    let built = build(FIXTURE, true);
    let ir = emitted_ir(&built);
    let stray = ir_allocas_outside_entry(&ir);
    assert!(
        stray.is_empty(),
        "every for-loop index and loop-variable slot must be allocated in the entry block, found outside it: {stray:?}"
    );
}
