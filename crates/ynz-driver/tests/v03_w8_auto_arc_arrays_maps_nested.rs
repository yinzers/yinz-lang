#[macro_use]
mod support;

use support::{
    assert_fixture_balanced_and_asan_clean, assert_prints_what_the_no_auto_parallel_build_prints,
    at_both_optimization_levels, counted_allocations_of_trip_program, ir_call_count, trip_program,
    unoptimized_ir,
};

shared_block_high_cases! {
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
    rows_read_between_and_after_the_spawns, "w8_move_in_read_between_and_after.ynz", "between 3\nafter 21\ntotal 63\n";
    rows_declared_in_a_nested_block, "w8_move_in_nested_block.ynz", "inner 21\ntotal 42\n";
    rows_declared_in_a_loop_body, "w8_move_in_loop_local.ynz", "inner 3\ninner 3\ninner 3\ntotal 126\n";
    row_alias_taken_in_the_window_and_read_after_the_spawns, "w8_move_in_heap_alias_read_after_the_group.ynz", "total 42\nfirst 3\n";
    rows_written_after_the_spawns, "w8_copy_in_write_after.ynz", "after 121\ntotal 42\n";
    map_written_after_the_spawns, "w8_copy_in_map_write_after.ynz", "3\n4\n";
    rows_moved_in_across_a_wait_between_the_spawns, "w8_across_wait_rows_moves_in.ynz", "after 21\ntotal 42\n";
    rows_copied_in_across_a_wait_between_the_spawns, "w8_across_wait_rows_copy_in.ynz", "after 121\ntotal 42\n";
    map_across_a_wait_between_the_spawns, "w8_across_wait_map.ynz", "tasks total 364\ncaller keeps 3 scores\n";
    shape_with_containers_across_a_wait_between_the_spawns, "w8_across_wait_shape_with_containers.ynz", "caller keeps Three Rivers Pittsburgh 3 1.5\ntasks total 618\n";
}

#[test]
fn high_read_of_a_shape_field_after_the_spawns_is_refused_as_given_away_though_only_read() {
    let fixture = "w8_move_in_scalar_read_after_the_group.ynz";
    assert_fixture_balanced_and_asan_clean(fixture, "18\n1\n");
    assert_prints_what_the_no_auto_parallel_build_prints(fixture, "18\n1\n");
}

macro_rules! one_block_case {
    ($($case_name:ident, $fixture:literal, $clones:expr;)+) => { $(
        mod $case_name {
            use super::*;

            #[test]
            fn high_shared_value_mints_more_than_one_block_or_clones_the_wrong_number_of_times() {
                let ir = unoptimized_ir($fixture);
                assert_eq!(
                    (ir_call_count(&ir, "ynz_arc_new"), ir_call_count(&ir, "ynz_arc_clone")),
                    (1, $clones),
                    "{}",
                    $fixture
                );
            }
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
    rows_across_a_wait_mint_one_block, "w8_across_wait_rows_moves_in.ynz", 2;
    map_across_a_wait_mints_one_block, "w8_across_wait_map.ynz", 2;
    shape_with_containers_across_a_wait_mints_one_block, "w8_across_wait_shape_with_containers.ynz", 2;
}

fn container_copy_calls(ir: &str) -> usize {
    ir_call_count(ir, "ynz_array_clone_primitive")
        + ir_call_count(ir, "ynz_map_clone")
        + ir.matches("arc_mint_deep").count()
}

fn assert_one_block_and_container_copies(fixture: &str, copies: bool) {
    let ir = unoptimized_ir(fixture);
    assert_eq!(
        (
            container_copy_calls(&ir) > 0,
            ir_call_count(&ir, "ynz_arc_new")
        ),
        (copies, 1),
        "{fixture}"
    );
}

macro_rules! move_in_ir_case {
    (moves_in: $($case_name:ident, $fixture:literal;)+) => { $(
        mod $case_name {
            use super::*;

            #[test]
            fn high_move_in_deep_copies_a_value_whose_last_reader_is_the_group() {
                assert_one_block_and_container_copies($fixture, false);
            }
        }
    )+ };
    (keeps_the_copy: $($case_name:ident, $fixture:literal;)+) => { $(
        mod $case_name {
            use super::*;

            #[test]
            fn high_move_in_takes_a_value_the_caller_writes_after_the_group_without_a_copy() {
                assert_one_block_and_container_copies($fixture, true);
            }
        }
    )+ };
}

move_in_ir_case! {
    moves_in:
    read_between_and_after, "w8_move_in_read_between_and_after.ynz";
    nested_block, "w8_move_in_nested_block.ynz";
    loop_body_binding, "w8_move_in_loop_local.ynz";
    loop_of_rows, "w8_arc_rows_loop.ynz";
    array_group, "w8_arc_array_group.ynz";
    string_key_map, "w8_arc_map_group.ynz";
    rows_across_a_wait, "w8_across_wait_rows_moves_in.ynz";
}

move_in_ir_case! {
    keeps_the_copy:
    array_write_after, "w8_copy_in_write_after.ynz";
    map_write_after, "w8_copy_in_map_write_after.ynz";
    rows_write_after_across_a_wait, "w8_across_wait_rows_copy_in.ynz";
}

const ALLOCATIONS_IN_ONE_COPY_OF_THE_ROWS: u64 = 8;

fn rows_loop_program(trips: u32, spawned_argument: &str) -> String {
    trip_program(
        "function eat(rows: Array<Array<Int>>, results: Channel<Int>) -> Nothing {
  let total = 0
  for (row in rows) {
    for (cell in row) {
      total = total + cell
    }
  }
  results.send(total)
}
",
        "let rows: Array<Array<Int>> = [[1, 2, 3], [4, 5], [6]]",
        "eat",
        spawned_argument,
        trips,
    )
}

fn counted_rows_allocations(trips: u32, spawned_argument: &str, no_optimize: bool) -> u64 {
    counted_allocations_of_trip_program(
        &rows_loop_program(trips, spawned_argument),
        "w8_rows_trips",
        trips,
        21,
        no_optimize,
    )
}

#[test]
fn allocations_per_extra_trip_exclude_the_deep_copy_of_the_rows_at_both_levels() {
    at_both_optimization_levels(|no_optimize| {
        let shared = counted_rows_allocations(30, "rows", no_optimize)
            - counted_rows_allocations(3, "rows", no_optimize);
        let copied = counted_rows_allocations(30, "rows.copy()", no_optimize)
            - counted_rows_allocations(3, "rows.copy()", no_optimize);
        assert_eq!(
            copied - shared,
            27 * ALLOCATIONS_IN_ONE_COPY_OF_THE_ROWS,
            "no_optimize={no_optimize}: 27 extra trips allocated {shared} shared and {copied} copied"
        );
    });
}
