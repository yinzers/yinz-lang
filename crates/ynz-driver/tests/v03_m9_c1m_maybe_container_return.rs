mod support;

use support::{
    assert_built_balanced_and_asan_clean,
    assert_fixture_balanced_and_asan_clean as assert_balanced, assert_refused_with, build_source,
};

macro_rules! balanced_return_cases {
    ($($case_name:ident => $fixture:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_balanced($fixture, $expected);
        }
    )+ };
}

balanced_return_cases! {
    high_returned_copy_of_a_row_is_freed_twice_or_leaked => "v0_3_m9_c1m_maybe_array_returned.ynz", "true\n";
    high_returned_copy_of_an_inner_map_is_freed_twice_or_leaked => "v0_3_m9_c1m_maybe_map_returned.ynz", "true\n3\n";
    high_copy_of_a_maybe_array_as_let_return_or_temporary_is_freed_twice_or_leaked => "v0_3_m9_c1m_maybe_container_copy_forms.ynz", "true\nfalse\ntrue\ntrue\n2\n";
    high_piece_of_a_parameter_is_not_copied_at_the_return_or_the_array_form_changes => "v0_3_m9_c1m_maybe_container_param_returned.ynz", "3\n3\n1\n0\n3\n1\n2\n1\n";
    high_returned_maybe_array_is_freed_twice_or_leaked_in_some_use => "v0_3_m9_c1m_maybe_container_returned_uses.ynz", "true\n3\n3\n3\n1\n1\n";
    high_row_taken_out_of_a_local_list_by_get_first_or_last_is_copied_or_double_freed => "v0_3_m9_c1m_maybe_array_moved_out.ynz", "3\n3\n1\nfalse\n2\ntrue\n";
    high_row_taken_out_through_a_let_is_copied_or_double_freed => "v0_3_m9_c1m_maybe_array_let_moved_out.ynz", "3\n3\n1\n";
    high_row_taken_out_of_a_give_parameter_is_double_freed_or_a_share_parameter_stops_copying => "v0_3_m9_c1m_maybe_array_give_moved_out.ynz", "3\n3\n3\n";
    high_row_taken_out_of_a_temporary_list_is_double_freed_or_leaked => "v0_3_m9_c1m_maybe_array_temporary_moved_out.ynz", "3\n1\nfalse\n";
    high_value_taken_out_of_a_map_by_int_string_or_number_key_is_double_freed_or_leaked => "v0_3_m9_c1m_maybe_map_moved_out.ynz", "3\n3\n3\nfalse\ntrue\n";
    high_inner_map_taken_out_through_a_let_is_double_freed_or_leaked => "v0_3_m9_c1m_maybe_map_let_moved_out.ynz", "true\n3\n";
    high_or_default_of_a_taken_out_element_copies_the_element_or_skips_the_default_copy => "v0_3_m9_c1m_maybe_or_default_taken_out.ynz", "3\n3\n1\n2\n3\n3\n3\n1\n1\n";
    high_index_read_returned_from_a_dying_owner_is_double_freed_or_leaked => "v0_3_m9_c1m_maybe_index_read_moved_out.ynz", "3\n3\nfalse\n";
    high_generic_function_returning_an_element_of_its_own_list_is_double_freed_or_leaked => "v0_3_m9_c1m_maybe_generic_returned.ynz", "true\nabc\n7\nx\ntrue\n";
}

macro_rules! refused_return_cases {
    ($($case_name:ident => $fixture:literal, $phrases:expr;)+) => { $(
        #[test]
        fn $case_name() {
            assert_refused_with($fixture, $phrases);
        }
    )+ };
}

refused_return_cases! {
    high_return_of_a_const_element_is_accepted_or_refused_without_copy_advice => "v0_3_m9_c1m_maybe_array_return_const_piece_refused.ynz", &["`rows.get(0)` is returned from `fromConst`", "Return a copy instead: `rows.get(0).copy()`", "the compiler takes the element out of it"];
    high_return_of_a_let_whose_owner_is_read_later_is_accepted_or_refused_without_copy_advice => "v0_3_m9_c1m_maybe_array_return_owner_used_after_refused.ynz", &["`picked` is returned from `firstRow`", "Return a copy instead: `picked.copy()`", "frees when it returns"];
    high_return_of_a_loop_cell_element_is_accepted_or_refused_without_copy_advice => "v0_3_m9_c1m_maybe_array_return_loop_cell_piece_refused.ynz", &["`group.get(0)` is returned from `inLoop`", "Return a copy instead: `group.get(0).copy()`"];
}

#[test]
fn high_refusal_of_a_returned_const_element_names_a_partial_move_the_user_never_wrote() {
    let compiled = support::compile("v0_3_m9_c1m_maybe_array_return_const_piece_refused.ynz");
    assert!(!compiled.diagnostics.contains("partial move"));
}

#[test]
fn high_advised_copy_of_a_refused_return_does_not_compile_or_runs_unbalanced() {
    let advised = "function firstRow() -> Maybe<Array<Int>> {
  let row: Array<Int> = [1, 2, 3]
  let rows: Array<Array<Int>> = [row]
  let picked = rows.get(0)
  return picked.copy()
}
function bare() -> Maybe<Array<Int>> {
  let rows: Array<Array<Int>> = [[4]]
  return rows.get(0).copy()
}
function inner() -> Maybe<Map<Int, Int>> {
  let table: Map<Int, Map<Int, Int>> = {}
  table.set(1, { 2: 3 })
  let picked = table.get(1)
  return picked.copy()
}
function makeRows() -> Array<Array<Int>> {
  return [[1, 2, 3], [4]]
}
function firstOfTemporary() -> Maybe<Array<Int>> {
  return makeRows().get(0).copy()
}
function pickGiven(give rows: Array<Array<Int>>) -> Maybe<Array<Int>> {
  return rows.get(0).copy()
}
function entrypoint() -> Nothing {
  let literalRows: Array<Array<Int>> = [[1, 2], [3]]
  let wrapped = [literalRows.first().copy()]
  print(wrapped.count())
  print(firstRow().exists())
  print(bare().exists())
  print(inner().exists())
  print(firstOfTemporary().exists())
  let rows: Array<Array<Int>> = [[1, 2, 3]]
  print(pickGiven(rows).exists())
}
";
    support::at_both_optimization_levels(|no_optimize| {
        let built = build_source(advised, "the advised copies", no_optimize);
        assert_built_balanced_and_asan_clean(
            "the advised copies",
            &built,
            "1\ntrue\ntrue\ntrue\ntrue\ntrue\n",
            no_optimize,
        );
    });
}

fn counted_allocations_of(returned: &str, no_optimize: bool) -> (u64, u64) {
    let source = format!(
        "function firstRow() -> Maybe<Array<Int>> {{
  let row: Array<Int> = [1, 2, 3]
  let rows: Array<Array<Int>> = [row]
  return {returned}
}}
function entrypoint() -> Nothing {{
  print(firstRow().exists())
}}
"
    );
    let built = build_source(&source, "the counted return", no_optimize);
    let (output, counters) = support::run_counted(&built);
    assert_eq!(output.stdout, "true\n", "{returned}: wrong output");
    (counters.alloc, counters.free)
}

#[test]
fn high_taken_out_row_allocates_more_than_a_move_or_the_copy_form_stops_costing_three_more() {
    support::at_both_optimization_levels(|no_optimize| {
        assert_eq!(counted_allocations_of("rows.get(0)", no_optimize), (4, 4));
        assert_eq!(
            counted_allocations_of("rows.get(0).copy()", no_optimize),
            (7, 7)
        );
    });
}
