//! v0.3-M9 C7 slice 1: the plain-function scope-exit release (`Cg::emit_release_edge`).
//!
//! Counters assert what the emitter RELEASES (every allocation freed); AddressSanitizer asserts
//! what it must NOT release (a value some other holder still owns). Both optimization levels run
//! at once per test (`at_both_optimization_levels`), each in its own process.
//!
//! The 2,000-iteration leak fixtures and the C2 exit-class fixtures live in
//! `v03_m9_release_safety`; this file pins the owner kinds, the three exit edges and the cases
//! slice 1 must leave unreleased until slice 2's move sites null a slot.

mod support;

use support::{
    assert_asan_clean, assert_heap_balanced, assert_strings_balanced, at_both_optimization_levels,
    run_balanced,
};

const BLOCK_ENDS: &str = "
function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 100) {
    let per: Array<Int> = []
    per.add(i)
    if (i > 50) {
      let extra: Array<Int> = []
      extra.add(i)
      extra.add(i)
      total = total + extra.count()
    }
    total = total + per.count()
    i = i + 1
  }
  print(total)
}
";

const FOR_LOOPS: &str = "
function entrypoint() -> Nothing {
  let rows: Array<Int> = []
  rows.add(1)
  rows.add(2)
  rows.add(3)
  let total: Int = 0
  for (row in rows) {
    let doubled: Array<Int> = []
    doubled.add(row)
    doubled.add(row)
    total = total + doubled.count()
  }
  for (index in range(3)) {
    let pair: Array<Int> = []
    pair.add(index)
    pair.add(index)
    total = total + pair.count()
  }
  let names: Array<String> = [`a`, `b`]
  for (name in names) {
    let shout: String = name.toUpperCase()
    total = total + shout.count()
  }
  print(total)
}
";

const MATCH_ARMS: &str = "
function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 30) {
    let pick: Int = i % 3
    when (pick) {
      0 => {
        let zero: Array<Int> = []
        zero.add(i)
        total = total + zero.count()
      }
      1 => {
        let one: Array<Int> = []
        one.add(i)
        one.add(i)
        total = total + one.count()
      }
      else => {
        let other: Array<Int> = []
        other.add(i)
        other.add(i)
        other.add(i)
        total = total + other.count()
      }
    }
    i = i + 1
  }
  print(total)
}
";

const MAP_LOCAL: &str = "
function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 50) {
    let scores: Map<String, Int> = { `alice`: i, `bob`: 2 }
    total = total + scores[`alice`].or(0) + scores.count()
    i = i + 1
  }
  print(total)
}
";

const SHAPE_LOCAL: &str = "
shape Tag {
  name: String
  size: Int
}

function entrypoint() -> Nothing {
  let stem: String = `tag`
  let i: Int = 0
  let total: Int = 0
  while (i < 50) {
    let tag: Tag = { name: stem.toUpperCase(), size: i }
    total = total + tag.name.count() + tag.size
    i = i + 1
  }
  print(total)
}
";

const EARLY_RETURN: &str = "
function pick(stopAt: Int) -> Int {
  let anchor: Array<Int> = []
  anchor.add(1)
  anchor.add(2)
  anchor.add(3)
  let i: Int = 0
  while (i < 3) {
    let per: Array<Int> = []
    per.add(i)
    per.add(i)
    if (i == stopAt) {
      let marker: Array<Int> = []
      marker.add(7)
      return per.count() + anchor.count() + marker.count() - 1
    }
    i = i + 1
  }
  return anchor.count()
}

function entrypoint() -> Nothing {
  let round: Int = 0
  let total: Int = 0
  while (round < 40) {
    total = total + pick(round % 5)
    round = round + 1
  }
  print(total)
}
";

const MAIN_RETURN: &str = "
function entrypoint() -> Nothing {
  let outer: Array<Int> = []
  outer.add(1)
  outer.add(2)
  let words: String = `done`.toUpperCase()
  if (outer.count() == 2) {
    let inner: Array<Int> = []
    inner.add(3)
    print(words)
    print(inner.count())
    return
  }
  print(`unreachable`)
}
";

const GENERIC_BODY: &str = "
function describe<T>(value: T) -> Int {
  let scratch: Array<Int> = [1, 2, 3]
  return scratch.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + describe(i)
    i = i + 1
  }
  print(total)
}
";

const ERRORS_PLAIN: &str = "
function inner() -> Int errors {
  return 4
}

function outer() -> Int errors {
  let scratch: Array<Int> = []
  scratch.add(1)
  scratch.add(2)
  let value = inner()
  return value + scratch.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + outer().or(0)
    i = i + 1
  }
  print(total)
}
";

const STRING_TAKEN_BY_STORE: &str = "
function collect() -> Array<String> {
  let rows: Array<String> = []
  let i: Int = 0
  while (i < 20) {
    let row: String = `row`.toUpperCase()
    rows.add(row)
    i = i + 1
  }
  return rows
}

function entrypoint() -> Nothing {
  let rows: Array<String> = collect()
  print(rows.count().toString())
  print(rows[3])
}
";

const STRING_TAKEN_ON_SOME_PATHS: &str = "
function keep(flag: Boolean) -> Array<String> {
  let rows: Array<String> = []
  let row: String = `kept`.toUpperCase()
  if (flag) {
    rows.add(row)
  }
  return rows
}

function entrypoint() -> Nothing {
  let a: Array<String> = keep(true)
  let b: Array<String> = keep(false)
  print(a.count().toString())
  print(b.count().toString())
  print(a[0])
}
";

const STRING_GIVEN: &str = "
function consume(give text: String) -> Int {
  return text.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let text: String = `item`.toUpperCase()
    total = total + consume(text)
    i = i + 1
  }
  print(total)
}
";

const STRING_RETURNED: &str = "
function label(index: Int) -> String {
  let text: String = `label`.toUpperCase()
  return text
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let got: String = label(i)
    total = total + got.count()
    i = i + 1
  }
  print(total)
}
";

const GENERIC_CALL_RESULT_AND_ARGUMENT_TEMPORARY: &str = "
function ident<T>(share value: T) -> T {
  return value
}
function entrypoint() -> Nothing {
  let total: Int = 0
  for (round in range(0, 10)) {
    let kept: Array<Int> = [round]
    let bound: Array<Int> = ident(kept)
    let from_literal: Array<Int> = ident([round, 1])
    total = total + bound.count() + from_literal.count()
    total = total + ident([round, 1, 2]).count()
  }
  print(total)
}
";

const A_CALL_RETURNING_A_MAYBE_NOTHING_BINDS: &str = "
shape Row {
  name: String
  vals: Array<Int>
}
function find(share rows: Map<Int, Row>, index: Int) -> Maybe<Row> {
  return rows.get(index)
}
function findName(share names: Map<Int, String>, index: Int) -> Maybe<String> {
  return names.get(index)
}
function entrypoint() -> Nothing {
  let rows: Map<Int, Row> = {0: { name: `a${1}`, vals: [1] }, 1: { name: `b${2}`, vals: [2, 3] }}
  let names: Map<Int, String> = {0: `x${1}`, 1: `y${2}`}
  let total: Int = 0
  for (index in range(0, 6)) {
    let fallback: Row = { name: `d`, vals: [] }
    if (find(rows, index).exists()) {
      total = total + 1
    }
    total = total + findName(names, index).or(`q`).count()
    let chosen: Row = find(rows, index).or(fallback)
    total = total + chosen.name.count() + find(rows, index).or(fallback).vals.count()
  }
  print(total)
}
";

const A_UNION_REASSIGNED_INSIDE_ITS_OWN_IS_ARM: &str = "
shape Circle {
  label: String
}
shape Square {
  side: Int
}
shape Figure = Circle or Square
function mk(index: Int) -> Figure {
  if (index % 2 == 0) {
    let circle: Circle = { label: `circle${index}` }
    return circle
  }
  let square: Square = { side: index }
  return square
}
function entrypoint() -> Nothing {
  let total: Int = 0
  let current: Figure = mk(0)
  for (index in range(0, 10)) {
    when (current) {
      is Circle => {
        total = total + current.label.count()
        current = mk(index + 1)
      }
      is Square => {
        total = total + current.side
        current = mk(index + 1)
      }
    }
  }
  print(total)
}
";

const NUMBER_TO_STRING_RESULTS: &str = "
function entrypoint() -> Nothing {
  let narrow: Number<20> = 1.5
  let wide: Number<40> = 2.5
  let narrow_text: String = narrow.toString()
  let wide_text: String = wide.toString()
  print(narrow_text)
  print(wide_text)
  print(narrow.toString())
  print(wide.toString())
}
";

/// One named test per owner kind or exit edge of the `plain-function scope-exit release` run unit; each case runs at both optimization levels.
macro_rules! plain_release_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        // bug: plain-function scope-exit release leaks an owner, frees one twice, or frees a value another holder owns, silently at exit 0 | tier: High
        #[test]
        fn $case_name() $case_body
    )+ };
}

plain_release_high_case! {
    // case: A `while` body's and an `if` body's arrays leak at the block end, or the `if` end frees the enclosing loop's array
    block_ends_release_the_array_of_each_block_once => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_block_ends", BLOCK_ENDS, "198\n", no_optimize);
            assert_heap_balanced("c7_block_ends", &counters, no_optimize);
        });
    }
    // case: A `for` body's locals (array, range and string iteration alike) leak per iteration, or are released at the loop's end instead of each iteration's
    for_loop_bodies_release_their_locals_per_iteration => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_for_loops", FOR_LOOPS, "14\n", no_optimize);
            assert_heap_balanced("c7_for_loops", &counters, no_optimize);
        });
    }
    // case: A `match` arm's and an `else` arm's local leaks at the arm end
    match_arms_release_their_locals => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_match_arms", MATCH_ARMS, "60\n", no_optimize);
            assert_heap_balanced("c7_match_arms", &counters, no_optimize);
        });
    }
    // case: A `map` local (buffers, and the keys the map owns) leaks per iteration
    a_map_local_is_released_with_its_keys => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_map_local", MAP_LOCAL, "1325\n", no_optimize);
            assert_heap_balanced("c7_map_local", &counters, no_optimize);
            assert_strings_balanced("c7_map_local", &counters, no_optimize);
        });
    }
    // case: A flat shape local's string field leaks per iteration, or the release frees the shape's entry-block region as if it were a heap cell
    a_flat_shape_local_releases_its_fields_not_its_region => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_shape_local", SHAPE_LOCAL, "1375\n", no_optimize);
            assert_strings_balanced("c7_shape_local", &counters, no_optimize);
        });
    }
    // case: An early `return` releases only the innermost frame, releases an outer frame twice (once at the return and once at its own end), or releases before the return value is built
    an_early_return_releases_every_open_frame_exactly_once => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_early_return", EARLY_RETURN, "168\n", no_optimize);
            assert_heap_balanced("c7_early_return", &counters, no_optimize);
            assert_asan_clean("c7_early_return", EARLY_RETURN, "168\n", no_optimize);
        });
    }
    // case: `main`'s `return` leaks what is open, or releases it after the runtime has shut down
    main_releases_every_open_binding_at_its_return => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_main_return", MAIN_RETURN, "DONE\n1\n", no_optimize);
            assert_heap_balanced("c7_main_return", &counters, no_optimize);
            assert_strings_balanced("c7_main_return", &counters, no_optimize);
        });
    }
    // case: A generic function's instance leaks its concrete-typed local (the plan is made once, for the body with its type parameter unresolved)
    a_generic_instance_releases_its_concrete_locals => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_generic", GENERIC_BODY, "60\n", no_optimize);
            assert_heap_balanced("c7_generic", &counters, no_optimize);
        });
    }
    // case: An errors-capable plain function leaks its locals at the success `return` or at the propagation edge, or the edge breaks the function's IR
    an_errors_capable_plain_function_releases_its_locals => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("c7_errors", ERRORS_PLAIN, "120\n", no_optimize);
            assert_heap_balanced("c7_errors", &counters, no_optimize);
        });
    }
    // case: A string a store took (`rows.add(row)`, the last use of `row`) is freed at the scope end while the array still holds it: a double free or use-after-free
    a_string_a_store_took_is_not_released_by_its_old_binding => {
        at_both_optimization_levels(|no_optimize| {
            assert_asan_clean(
                "c7_string_taken_by_store",
                STRING_TAKEN_BY_STORE,
                "20\nROW\n",
                no_optimize,
            );
        });
    }
    // case: A string stored on one path only is released on the path that stored it (double free), the slot null check cannot tell without a move site's nulling
    a_string_taken_on_some_paths_is_never_released_under_its_new_holder => {
        at_both_optimization_levels(|no_optimize| {
            assert_asan_clean(
                "c7_string_some_paths",
                STRING_TAKEN_ON_SOME_PATHS,
                "1\n0\nKEPT\n",
                no_optimize,
            );
        });
    }
    // case: A string given to a `give` parameter is freed by the caller's scope end and by the callee's
    a_given_string_is_released_by_at_most_one_side => {
        at_both_optimization_levels(|no_optimize| {
            assert_asan_clean("c7_string_given", STRING_GIVEN, "80\n", no_optimize);
        });
    }
    // case: A returned local string is released by the return edge under the caller
    a_returned_local_string_is_not_released_at_the_return => {
        at_both_optimization_levels(|no_optimize| {
            assert_asan_clean("c7_string_returned", STRING_RETURNED, "100\n", no_optimize);
            let counters = run_balanced("c7_string_returned", STRING_RETURNED, "100\n", no_optimize);
            assert_strings_balanced("c7_string_returned", &counters, no_optimize);
        });
    }
    // case: A call of a generic function whose result is a heap type: its `return` copies, so the call is an owned value (bound by move, or a temporary released at the statement end), and an array literal passed to its `share` parameter is a temporary the caller releases. Typeck judged the result by the unresolved `T` (a `MayAlias`: the `let` copied it again and nothing released the result), and a generic callee was absent from the signature table, so its argument was assumed taken. Both leaked 1 to 3 arrays per call (High: leak).
    a_generic_call_result_and_its_argument_temporary_are_released => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced(
                "c7_generic_call",
                GENERIC_CALL_RESULT_AND_ARGUMENT_TEMPORARY,
                "60\n",
                no_optimize,
            );
            assert_heap_balanced("c7_generic_call", &counters, no_optimize);
            assert_asan_clean(
                "c7_generic_call",
                GENERIC_CALL_RESULT_AND_ARGUMENT_TEMPORARY,
                "60\n",
                no_optimize,
            );
        });
    }
    // case: A user function returns a `maybe` of a string or shape with the payload its `return` allocated. A call whose `maybe` nothing binds (`.exists()`, `.or(..)`) leaked that payload, and `let chosen = find(..).or(fallback)` copied the read yet the plan listed `chosen` as a non-owner (the call-receiver `.or` was not judged a read through a temporary), leaking the copy (High: leak).
    a_returned_maybe_nothing_binds_is_released_at_the_statement_end => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced(
                "c7_returned_maybe",
                A_CALL_RETURNING_A_MAYBE_NOTHING_BINDS,
                "21\n",
                no_optimize,
            );
            assert_heap_balanced("c7_returned_maybe", &counters, no_optimize);
            assert_strings_balanced("c7_returned_maybe", &counters, no_optimize);
            assert_asan_clean(
                "c7_returned_maybe",
                A_CALL_RETURNING_A_MAYBE_NOTHING_BINDS,
                "21\n",
                no_optimize,
            );
        });
    }
    a_number_to_string_result_is_released_exactly_once => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced(
                "c7_number_to_string",
                NUMBER_TO_STRING_RESULTS,
                "1.5\n2.5\n1.5\n2.5\n",
                no_optimize,
            );
            assert_strings_balanced("c7_number_to_string", &counters, no_optimize);
            assert_asan_clean(
                "c7_number_to_string",
                NUMBER_TO_STRING_RESULTS,
                "1.5\n2.5\n1.5\n2.5\n",
                no_optimize,
            );
        });
    }
    // case: An assignment inside an `is` arm of the binding it narrows wrote the arm's variant-payload slot (stale value after the arm) and the assignment release read that payload pointer as a union view (stack-buffer-overflow under ASan; the replaced union never freed)
    a_union_reassigned_inside_its_own_is_arm_replaces_and_releases_the_whole_union => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced(
                "c7_union_arm_assign",
                A_UNION_REASSIGNED_INSIDE_ITS_OWN_IS_ARM,
                "60\n",
                no_optimize,
            );
            assert_strings_balanced("c7_union_arm_assign", &counters, no_optimize);
            assert_asan_clean(
                "c7_union_arm_assign",
                A_UNION_REASSIGNED_INSIDE_ITS_OWN_IS_ARM,
                "60\n",
                no_optimize,
            );
        });
    }
}
