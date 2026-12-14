mod support;

use support::{
    assert_fixture_balanced_and_asan_clean, at_both_optimization_levels,
    build_without_auto_parallel, run_built_with_env, run_plain,
};

fn assert_prints_what_the_no_auto_parallel_build_prints(fixture: &str, expected: &str) {
    at_both_optimization_levels(|no_optimize| {
        let shared = run_plain(fixture, no_optimize);
        let reference = run_built_with_env(&build_without_auto_parallel(fixture, no_optimize), &[]);
        assert_eq!(reference.exit_code, 0, "{fixture}: reference must exit 0");
        assert_eq!(
            shared.stdout, reference.stdout,
            "{fixture} (no_optimize={no_optimize}): output differs from --no-auto-parallel"
        );
        assert_eq!(shared.stdout, expected, "{fixture}");
    });
}

macro_rules! shared_container_high_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        mod $case_name {
            use super::*;

            #[test]
            fn high_shared_block_leaks_tears_or_double_frees_and_is_not_asan_clean() {
                assert_fixture_balanced_and_asan_clean($fixture, $expected_stdout);
            }

            #[test]
            fn high_shared_build_prints_something_other_than_the_no_auto_parallel_build() {
                assert_prints_what_the_no_auto_parallel_build_prints($fixture, $expected_stdout);
            }
        }
    )+ };
}

shared_container_high_case! {
    array_of_arrays_in_a_loop, "w8_arc_rows_loop.ynz", "tasks total 105\ncaller keeps 3 rows\n";
    array_of_ints_group, "w8_arc_array_group.ynz", "tasks total 20\ncaller keeps 4 values\n";
    array_of_strings_group, "w8_arc_string_array_group.ynz", "Mazeroski;Clemente;Stargell;\nMazeroski;Clemente;Stargell;\ncaller keeps 3 names\n";
    string_key_map_group, "w8_arc_map_group.ynz", "tasks total 546\ncaller keeps 3 scores\n";
    int_key_map_of_arrays_group, "w8_arc_int_key_map_group.ynz", "tasks total 8\ncaller keeps 3 entries\n";
    shape_with_array_map_nested_shape_and_number_fields, "w8_arc_shape_with_containers.ynz", "caller keeps Three Rivers Pittsburgh 3 1.5\ntasks total 712\n";
    array_of_shapes_in_a_loop, "w8_arc_array_of_shapes.ynz", "tasks total 32\ncaller keeps 2 players\n";
    callee_returns_a_row_of_the_shared_rows, "w8_arc_escape_return_element.ynz", "3 3 2\n";
    callee_mutates_each_row_of_the_shared_rows, "w8_arc_escape_mutate_element.ynz", "14 3\n";
    callee_mutates_a_row_it_read_out_of_the_shared_rows, "w8_arc_escape_mutate_let_element.ynz", "8 3\n";
    callee_spawns_a_task_on_each_row_of_the_shared_rows, "w8_arc_escape_nested_background.ynz", "10 2\n";
}

fn call_count(ir: &str, symbol: &str) -> usize {
    let needle = format!("@{symbol}(");
    ir.lines()
        .filter(|line| line.contains("call ") && line.contains(&needle))
        .count()
}

fn unoptimized_ir(fixture: &str) -> String {
    let built = support::build(fixture, true);
    std::fs::read_to_string(&built.ir).expect("the emitted .ll is readable")
}

macro_rules! one_block_case {
    ($($case_name:ident, $fixture:literal, $clones:expr;)+) => { $(
        // bug: a group of spawns of one read-only container does not share one block, so each spawn copies it | tier: Medium
        #[test]
        fn $case_name() {
            let ir = unoptimized_ir($fixture);
            assert_eq!(
                (call_count(&ir, "ynz_arc_new"), call_count(&ir, "ynz_arc_clone")),
                (1, $clones),
                "{}",
                $fixture
            );
        }
    )+ };
}

one_block_case! {
    array_of_arrays_loop_mints_one_block, "w8_arc_rows_loop.ynz", 1;
    array_group_mints_one_block, "w8_arc_array_group.ynz", 2;
    string_array_group_mints_one_block, "w8_arc_string_array_group.ynz", 2;
    string_key_map_group_mints_one_block, "w8_arc_map_group.ynz", 3;
    int_key_map_group_mints_one_block, "w8_arc_int_key_map_group.ynz", 2;
    shape_with_containers_mints_one_block, "w8_arc_shape_with_containers.ynz", 2;
    array_of_shapes_loop_mints_one_block, "w8_arc_array_of_shapes.ynz", 1;
}
