mod support;

use support::{
    assert_built_balanced_and_asan_clean,
    assert_fixture_balanced_and_asan_clean as assert_balanced, assert_refused_with, build_source,
};

macro_rules! maybe_container_return_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        // bug: a `maybe` of an array or map that a function returns leaks its container, or is freed twice, or the program that reads a freed row compiles | tier: High (data integrity: a leak or double free of the returned container)
        #[test]
        fn $case_name() $case_body
    )+ };
}

maybe_container_return_high_case! {
    // case: a copy of a row returned by `.copy()` leaked 4 of 8 allocations while `.copy()` was refused with "an `Array<Int>` cannot be copied"
    a_returned_copy_of_a_row_is_the_callers_and_balanced => { assert_balanced("v0_3_m9_c1m_maybe_array_returned.ynz", "true\n"); }
    // case: `.copy()` of a `maybe<map>` was refused like the array form
    a_returned_copy_of_an_inner_map_is_the_callers_and_balanced => { assert_balanced("v0_3_m9_c1m_maybe_map_returned.ynz", "true\n3\n"); }
    // case: `.copy()` of a `maybe` of an array as a let, a return value and a temporary, and of none
    a_copy_of_a_maybe_array_as_let_return_and_temporary_is_freed_once => { assert_balanced("v0_3_m9_c1m_maybe_container_copy_forms.ynz", "true\nfalse\ntrue\ntrue\n2\n"); }
    // case: a returned piece of a parameter (`pick(share rows)`) is copied at the return; mixed returns and the `-> Array<Int>` form are unchanged
    a_piece_of_a_parameter_is_copied_at_the_return_and_the_array_form_is_unchanged => { assert_balanced("v0_3_m9_c1m_maybe_container_param_returned.ynz", "3\n3\n1\n0\n3\n1\n2\n1\n"); }
    // case: a returned `maybe<array>` is the caller's: temporary receiver, `.or`, `give` parameter, literal, `.add` and `let` each free the payload once
    a_returned_maybe_array_is_freed_once_in_every_use => { assert_balanced("v0_3_m9_c1m_maybe_container_returned_uses.ynz", "true\n3\n3\n3\n1\n1\n"); }
}

macro_rules! maybe_container_return_refusal_case {
    ($($case_name:ident, $fixture:literal, $phrases:expr;)+) => { $(
        // bug: a function returns a piece of what it frees as it returns, so the caller holds a row nobody frees | tier: High (data integrity: a leak that compiled silently)
        #[test]
        fn $case_name() {
            assert_refused_with($fixture, $phrases);
        }
    )+ };
}

maybe_container_return_refusal_case! {
    // case: the card's fixture, `let picked = rows.get(0); return picked`
    a_bound_piece_of_a_dying_list_is_refused_with_copy_advice, "v0_3_m9_c1m_maybe_array_return_piece_refused.ynz", &["returned from `firstRow`", "Give away a copy instead: `picked.copy()`", "frees when it returns"];
    // case: the bare `return rows.get(0)`
    a_bare_piece_of_a_dying_list_is_refused_with_copy_advice, "v0_3_m9_c1m_maybe_array_return_bare_piece_refused.ynz", &["returned from `firstRow`", "Give away a copy instead: `rows.get(0).copy()`"];
    // case: the same for a `maybe` of a map
    a_bound_piece_of_a_dying_map_is_refused_with_copy_advice, "v0_3_m9_c1m_maybe_map_return_piece_refused.ynz", &["returned from `inner`", "Give away a copy instead: `picked.copy()`"];
    // case: the same for a bare piece of a map
    a_bare_piece_of_a_dying_map_is_refused_with_copy_advice, "v0_3_m9_c1m_maybe_map_return_bare_piece_refused.ynz", &["returned from `inner`", "Give away a copy instead: `table.get(1).copy()`"];
    // case: a piece of a temporary the function creates for the return leaked 8 allocations of 8
    a_piece_of_a_temporary_is_refused_with_copy_advice, "v0_3_m9_c1m_maybe_array_return_temporary_piece_refused.ynz", &["returned from `firstOfTemporary`", "Give away a copy instead: `makeRows().get(0).copy()`", "a piece of a temporary"];
    // case: a piece of a `give` parameter leaked 4 of 6 allocations
    a_piece_of_a_give_parameter_is_refused_with_copy_advice, "v0_3_m9_c1m_maybe_array_return_give_piece_refused.ynz", &["returned from `pickGiven`", "Give away a copy instead: `rows.get(0).copy()`"];
}

// bug: the `.copy()` the refusal advises does not compile, or compiles and leaks or double frees | tier: High (a refusal whose advice is a dead end)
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
