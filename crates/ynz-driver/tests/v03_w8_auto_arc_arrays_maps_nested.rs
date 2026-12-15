#[macro_use]
mod support;

use support::{at_both_optimization_levels, counted_allocations_of_trip_program, trip_program};

shared_block_high_cases! {
    array_of_arrays_in_a_loop, "w8_arc_rows_loop.ynz", "tasks total 105\ncaller keeps 3 rows\n", arc: (Some(1), Some(false));
    array_of_ints_group, "w8_arc_array_group.ynz", "tasks total 20\ncaller keeps 4 values\n", arc: (Some(2), Some(false));
    array_of_strings_group, "w8_arc_string_array_group.ynz", "Mazeroski;Clemente;Stargell;\nMazeroski;Clemente;Stargell;\ncaller keeps 3 names\n", arc: (Some(2), None);
    string_key_map_group, "w8_arc_map_group.ynz", "tasks total 546\ncaller keeps 3 scores\n", arc: (Some(3), Some(false));
    int_key_map_of_arrays_group, "w8_arc_int_key_map_group.ynz", "tasks total 8\ncaller keeps 3 entries\n", arc: (Some(2), None);
    shape_with_array_map_nested_shape_and_number_fields, "w8_arc_shape_with_containers.ynz", "caller keeps Three Rivers Pittsburgh 3 1.5\ntasks total 712\n", arc: (Some(2), None);
    array_of_shapes_in_a_loop, "w8_arc_array_of_shapes.ynz", "tasks total 32\ncaller keeps 2 players\n", arc: (Some(1), None);
    callee_returns_a_row_of_the_shared_rows, "w8_arc_escape_return_element.ynz", "3 3 2\n";
    callee_mutates_each_row_of_the_shared_rows, "w8_arc_escape_mutate_element.ynz", "14 3\n";
    callee_mutates_a_row_it_read_out_of_the_shared_rows, "w8_arc_escape_mutate_let_element.ynz", "8 3\n";
    callee_spawns_a_task_on_each_row_of_the_shared_rows, "w8_arc_escape_nested_background.ynz", "10 2\n";
    rows_read_between_and_after_the_spawns, "w8_move_in_read_between_and_after.ynz", "between 3\nafter 21\ntotal 63\n", arc: (None, Some(false));
    rows_declared_in_a_nested_block, "w8_move_in_nested_block.ynz", "inner 21\ntotal 42\n", arc: (None, Some(false));
    rows_declared_in_a_loop_body, "w8_move_in_loop_local.ynz", "inner 3\ninner 3\ninner 3\ntotal 126\n", arc: (None, Some(false));
    row_alias_taken_in_the_window_and_read_after_the_spawns, "w8_move_in_heap_alias_read_after_the_group.ynz", "total 42\nfirst 3\n";
    shape_field_read_after_the_spawns_is_refused_as_given_away_though_only_read, "w8_move_in_scalar_read_after_the_group.ynz", "18\n1\n";
    rows_written_after_the_spawns, "w8_copy_in_write_after.ynz", "after 121\ntotal 42\n", arc: (None, Some(true));
    map_written_after_the_spawns, "w8_copy_in_map_write_after.ynz", "3\n4\n", arc: (None, Some(true));
    rows_moved_in_across_a_wait_between_the_spawns, "w8_across_wait_rows_moves_in.ynz", "after 21\ntotal 42\n", arc: (Some(2), Some(false));
    rows_copied_in_across_a_wait_between_the_spawns, "w8_across_wait_rows_copy_in.ynz", "after 121\ntotal 42\n", arc: (None, Some(true));
    map_across_a_wait_between_the_spawns, "w8_across_wait_map.ynz", "tasks total 364\ncaller keeps 3 scores\n", arc: (Some(2), None);
    shape_with_containers_across_a_wait_between_the_spawns, "w8_across_wait_shape_with_containers.ynz", "caller keeps Three Rivers Pittsburgh 3 1.5\ntasks total 618\n", arc: (Some(2), None);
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
fn high_each_loop_trip_deep_copies_the_shared_rows_instead_of_sharing_the_block_at_either_level() {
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
