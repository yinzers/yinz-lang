mod support;

use support::{
    assert_built_balanced_and_asan_clean,
    assert_fixture_balanced_and_asan_clean as assert_balanced, assert_refused_with, build_source,
};

macro_rules! balanced_cases {
    ($($case_name:ident => $fixture:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_balanced($fixture, $expected);
        }
    )+ };
}

balanced_cases! {
    a_returned_copy_of_a_row_is_the_callers_and_balanced => "v0_3_m9_c1m_maybe_array_returned.ynz", "true\n";
    a_returned_copy_of_an_inner_map_is_the_callers_and_balanced => "v0_3_m9_c1m_maybe_map_returned.ynz", "true\n3\n";
    a_copy_of_a_maybe_array_as_let_return_and_temporary_is_freed_once => "v0_3_m9_c1m_maybe_container_copy_forms.ynz", "true\nfalse\ntrue\ntrue\n2\n";
    a_piece_of_a_parameter_is_copied_at_the_return_and_the_array_form_is_unchanged => "v0_3_m9_c1m_maybe_container_param_returned.ynz", "3\n3\n1\n0\n3\n1\n2\n1\n";
    a_returned_maybe_array_is_freed_once_in_every_use => "v0_3_m9_c1m_maybe_container_returned_uses.ynz", "true\n3\n3\n3\n1\n1\n";
    a_row_taken_out_of_a_local_list_by_get_first_and_last_is_not_copied_and_balanced => "v0_3_m9_c1m_maybe_array_moved_out.ynz", "3\n3\n1\nfalse\n2\ntrue\n";
    a_row_taken_out_through_a_let_is_not_copied_and_balanced => "v0_3_m9_c1m_maybe_array_let_moved_out.ynz", "3\n3\n1\n";
    a_row_taken_out_of_a_give_parameter_is_balanced_and_a_share_parameter_still_copies => "v0_3_m9_c1m_maybe_array_give_moved_out.ynz", "3\n3\n3\n";
    a_row_taken_out_of_a_temporary_list_is_balanced => "v0_3_m9_c1m_maybe_array_temporary_moved_out.ynz", "3\n1\nfalse\n";
    a_value_taken_out_of_a_map_by_int_string_and_number_keys_is_balanced => "v0_3_m9_c1m_maybe_map_moved_out.ynz", "3\n3\n3\nfalse\ntrue\n";
    an_inner_map_taken_out_through_a_let_is_balanced => "v0_3_m9_c1m_maybe_map_let_moved_out.ynz", "true\n3\n";
    an_or_default_of_a_taken_out_element_copies_only_the_default => "v0_3_m9_c1m_maybe_or_default_taken_out.ynz", "3\n3\n1\n2\n3\n3\n3\n1\n1\n";
    an_index_read_returned_from_a_dying_owner_is_taken_out_and_balanced => "v0_3_m9_c1m_maybe_index_read_moved_out.ynz", "3\n3\nfalse\n";
    a_generic_function_returning_an_element_of_its_own_list_is_balanced => "v0_3_m9_c1m_maybe_generic_returned.ynz", "true\nabc\n7\nx\ntrue\n";
}

macro_rules! refusal_cases {
    ($($case_name:ident => $fixture:literal, $phrases:expr;)+) => { $(
        #[test]
        fn $case_name() {
            assert_refused_with($fixture, $phrases);
        }
    )+ };
}

refusal_cases! {
    an_element_of_a_const_is_refused_with_copy_advice => "v0_3_m9_c1m_maybe_array_return_const_piece_refused.ynz", &["`rows.get(0)` is returned from `fromConst`", "Return a copy instead: `rows.get(0).copy()`", "the compiler takes the element out of it"];
    an_owner_read_after_the_let_is_refused_with_copy_advice => "v0_3_m9_c1m_maybe_array_return_owner_used_after_refused.ynz", &["`picked` is returned from `firstRow`", "Return a copy instead: `picked.copy()`", "frees when it returns"];
    an_element_of_a_loop_cell_is_refused_with_copy_advice => "v0_3_m9_c1m_maybe_array_return_loop_cell_piece_refused.ynz", &["`group.get(0)` is returned from `inLoop`", "Return a copy instead: `group.get(0).copy()`"];
}

#[test]
fn the_refusal_never_says_partial_move() {
    let compiled = support::compile("v0_3_m9_c1m_maybe_array_return_const_piece_refused.ynz");
    assert!(!compiled.diagnostics.contains("partial move"));
}

#[test]
fn the_advised_copy_of_each_refused_return_compiles_and_runs_balanced() {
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
fn a_taken_out_row_costs_the_allocations_of_a_move_and_the_copy_form_costs_three_more() {
    support::at_both_optimization_levels(|no_optimize| {
        assert_eq!(counted_allocations_of("rows.get(0)", no_optimize), (4, 4));
        assert_eq!(
            counted_allocations_of("rows.get(0).copy()", no_optimize),
            (7, 7)
        );
    });
}
