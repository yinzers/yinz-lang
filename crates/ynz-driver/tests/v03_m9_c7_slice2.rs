//! v0.3-M9 C7 slice 2: move sites null the founder's slot, `give` parameters are released by the
//! callee, a reassignment frees the old value, `MustCopy` bindings are owners, and a temporary no
//! binding holds is freed at the end of its statement (`IMP-ownership.md` "Scope-exit release on
//! the plain path").
//!
//! Each case runs at both optimization levels and checks two things at once. The counters say
//! every allocation was freed (the LEAK side: a missing release), and AddressSanitizer with
//! `free_fill_byte=0` says nothing was freed early or twice and the output is the right one (the
//! SAFETY side: a release under a live holder). All are High tier: a wrong release is a
//! use-after-free, a double free or a leak, silent at exit 0.
//!
//! Why this file has more than 8 cases: the exit test of the slice asks for one red-first fixture
//! for each of its ten items, and each item is a different emitter path (a store, a give, a
//! reassignment, a temporary); no case covers another's bug. The table form is one named test per
//! case so the runner parallelizes them and names the failing one.

mod support;

use support::{
    assert_asan_clean, assert_heap_balanced, assert_strings_balanced, at_both_optimization_levels,
    build, run_balanced, run_counted,
};

/// What a case checks the counters of.
#[derive(Clone, Copy)]
enum Balance {
    Heap,
    HeapAndStrings,
    Strings,
}

fn check(label: &str, program: &str, expected: &str, balance: Balance) {
    at_both_optimization_levels(|no_optimize| {
        let counters = run_balanced(label, program, expected, no_optimize);
        match balance {
            Balance::Heap => assert_heap_balanced(label, &counters, no_optimize),
            Balance::HeapAndStrings => {
                assert_heap_balanced(label, &counters, no_optimize);
                assert_strings_balanced(label, &counters, no_optimize);
            }
            Balance::Strings => assert_strings_balanced(label, &counters, no_optimize),
        }
        assert_asan_clean(label, program, expected, no_optimize);
    });
}

/// `case!(name, PROGRAM, "stdout", Balance::X, "the bug it catches (High)")`.
macro_rules! case {
    ($case:ident, $program:expr, $expected:literal, $balance:expr, $bug:literal) => {
        // bug: a move site, give, reassignment, piece read or temporary release in a program frees early, frees twice or leaks, silently at exit 0 | tier: High
        #[doc = $bug]
        #[test]
        fn $case() {
            check(stringify!($case), $program, $expected, $balance);
        }
    };
}

// ── Item 1: a move site nulls the founder's slot at the take ────────────────────────────────

const STORE_ADD: &str = "
function keep(flag: Boolean) -> Array<Array<Int>> {
  let rows: Array<Array<Int>> = []
  let item: Array<Int> = [1, 2]
  if (flag) {
    rows.add(item)
  }
  return rows
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let kept: Array<Array<Int>> = keep(true)
    let dropped: Array<Array<Int>> = keep(false)
    total = total + kept.count() + dropped.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_value_added_on_one_path_is_released_on_the_other,
    STORE_ADD,
    "20\n",
    Balance::Heap,
    "`rows.add(item)` on one path: `item` is released on the path that kept it (leak) or on both (double free) (High)"
);

const STORE_SET: &str = "
function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let table: Map<String, Array<Int>> = {}
    let item: Array<Int> = [i, i]
    if (i % 2 == 0) {
      table.set(`k`, item)
    }
    total = total + table.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_value_set_into_a_map_on_one_path_is_released_on_the_other,
    STORE_SET,
    "10\n",
    Balance::HeapAndStrings,
    "`table.set(k, item)` on one path: the take does not null `item`'s slot, so the scope frees what the map owns (High)"
);

const STORE_FIELD: &str = "
shape Bucket {
  rows: Array<Int>
  tag: Int
}

function fill(flag: Boolean) -> Int {
  let bucket: Bucket = { rows: [0], tag: 1 }
  let item: Array<Int> = [1, 2]
  if (flag) {
    bucket.rows = item
  }
  return bucket.rows.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + fill(true) + fill(false)
    i = i + 1
  }
  print(total)
}
";

case!(
    a_value_stored_in_a_field_on_one_path_is_released_on_the_other,
    STORE_FIELD,
    "60\n",
    Balance::Heap,
    "`bucket.rows = item` on one path: a field assignment is a take that must null `item` (High)"
);

const STORE_INDEX: &str = "
function fill(flag: Boolean) -> Int {
  let grid: Array<Array<Int>> = [[0]]
  let item: Array<Int> = [1, 2]
  if (flag) {
    grid[0] = item
  }
  return grid[0].or([]).count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + fill(true) + fill(false)
    i = i + 1
  }
  print(total)
}
";

case!(
    a_value_stored_by_index_on_one_path_is_released_on_the_other,
    STORE_INDEX,
    "60\n",
    Balance::Heap,
    "`grid[0] = item` on one path: an index assignment is a take that must null `item` (High)"
);

const GIVE_AND_RETURN: &str = "
function eat(give rows: Array<Int>) -> Int {
  return rows.count()
}

function pass(flag: Boolean) -> Int {
  let rows: Array<Int> = [1, 2, 3]
  if (flag) {
    return eat(rows)
  }
  return rows.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + pass(true) + pass(false)
    i = i + 1
  }
  print(total)
}
";

case!(
    a_value_given_on_one_path_is_released_by_its_callee_or_its_caller_never_both,
    GIVE_AND_RETURN,
    "120\n",
    Balance::Heap,
    "`eat(rows)` on one path: the callee does not release a `give` parameter (leak) or the caller releases it too (double free) (High)"
);

const STRING_STORED_ON_ONE_PATH: &str = "
function collect(flag: Boolean) -> Array<String> {
  let rows: Array<String> = []
  let word: String = `row`.toUpperCase()
  if (flag) {
    rows.add(word)
  }
  return rows
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let kept: Array<String> = collect(true)
    let dropped: Array<String> = collect(false)
    total = total + kept.count() + dropped.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_string_stored_on_one_path_is_released_on_the_other,
    STRING_STORED_ON_ONE_PATH,
    "20\n",
    Balance::HeapAndStrings,
    "a last-use string the store seam takes on one path is not nulled (double free) or never released where it stayed (leak) (High)"
);

const STRING_BORROWED_AT_LAST_USE: &str = "
function size(share text: String) -> Int {
  return text.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let word: String = `row`.toUpperCase()
    total = total + size(word)
    i = i + 1
  }
  print(total)
}
";

case!(
    a_last_use_string_passed_to_a_borrowing_call_is_released,
    STRING_BORROWED_AT_LAST_USE,
    "60\n",
    Balance::Strings,
    "a string at its last use passed to a call that only borrows it is treated as taken and leaks (High)"
);

// ── Item 3: `give` parameters are released by the callee, the spawn ladder stops freeing them ──

const SPAWN_GIVE: &str = "
function worker(give text: String, give rows: Array<Array<Int>>, tag: Int) -> Nothing {
  print(text.count() + rows.count())
}

function entrypoint() -> Nothing {
  let i: Int = 0
  while (i < 5) {
    let text: String = `row`.toUpperCase()
    let rows: Array<Array<Int>> = [[1, 2], [3]]
    background worker(text, rows, i)
    i = i + 1
  }
}
";

case!(
    a_spawned_callee_releases_the_give_parameters_the_ladder_no_longer_frees,
    SPAWN_GIVE,
    "5\n5\n5\n5\n5\n",
    Balance::HeapAndStrings,
    "C6's deferral: the spawn ladder flat-frees (or does not free) arguments at `give` positions, leaking items and strings on every spawn, or frees what the callee also releases (High)"
);

// ── Item 4: a reassignment frees the old value ───────────────────────────────────────────────

const REASSIGN_OLD: &str = "
function entrypoint() -> Nothing {
  let rows: Array<Int> = [0]
  let label: String = `a`.toUpperCase()
  let i: Int = 0
  while (i < 20) {
    rows = [i, i]
    label = label.toLowerCase()
    i = i + 1
  }
  print(rows.count() + label.count())
}
";

case!(
    a_reassignment_frees_the_old_array_and_string,
    REASSIGN_OLD,
    "3\n",
    Balance::HeapAndStrings,
    "`rows = [..]` and `label = ..` leave the old value unreleased (`Omitted(Reassigned)`): one leak per assignment (High)"
);

const REASSIGN_MOVED_FROM: &str = "
function entrypoint() -> Nothing {
  let first: Array<Int> = [1, 2]
  let second: Array<Int> = first
  first = [3]
  print(first.count() + second.count())
}
";

case!(
    a_reassignment_after_a_move_does_not_free_the_moved_value,
    REASSIGN_MOVED_FROM,
    "3\n",
    Balance::Heap,
    "`let second = first; first = [3]`: the assignment frees the value `second` now owns (double free) (High)"
);

const REASSIGN_SHAPE: &str = "
shape Tag {
  name: String
  size: Int
}

function makeTag(label: String, size: Int) -> Tag {
  let made: Tag = { name: label.toUpperCase(), size: size }
  return made
}

function entrypoint() -> Nothing {
  let tag: Tag = makeTag(`a`, 0)
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    tag = makeTag(`tag`, i)
    total = total + tag.name.count() + tag.size
    i = i + 1
  }
  print(total)
}
";

case!(
    a_reassigned_flat_shape_frees_the_old_fields_before_its_region_is_reused,
    REASSIGN_SHAPE,
    "250\n",
    Balance::Strings,
    "a flat shape reassigned in a loop reuses one region: releasing the old fields after the copy frees the new ones (High)"
);

// ── Item 5 and 9: a `MustCopy` binding owns its copy ────────────────────────────────────────

const MUST_COPY_LET: &str = "
shape Bucket {
  rows: Array<Int>
  id: Int
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let bucket: Bucket = { rows: [10, 20, 30], id: 1 }
    let rows = bucket.rows
    bucket.rows = [9]
    total = total + rows.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_let_copy_of_a_field_that_is_overwritten_is_released_once,
    MUST_COPY_LET,
    "60\n",
    Balance::Heap,
    "a `MustCopy` binding keeps `Origin::Reaches`, so nothing releases its copy: one copy leaked per run of its scope (High)"
);

const SHAPE_FROM_PIECE_VIEW: &str = "
shape Tag {
  name: String
  size: Int
}

function makeTag(label: String) -> Tag {
  let made: Tag = { name: label.toUpperCase(), size: 1 }
  return made
}

function entrypoint() -> Nothing {
  let tags: Array<Tag> = [makeTag(`a`), makeTag(`b`)]
  let i: Int = 0
  let total: Int = 0
  while (i < 10) {
    let fallback: Tag = makeTag(`z`)
    let picked: Tag = tags[i % 2].or(fallback)
    total = total + picked.name.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_shape_bound_from_a_piece_shares_the_owners_strings_and_is_not_released,
    SHAPE_FROM_PIECE_VIEW,
    "10\n",
    Balance::Strings,
    "`let picked = tags[i].or(fallback)` shares the owner's strings; releasing `picked` too frees them twice (High)"
);

const SHAPE_FROM_PIECE_COPY: &str = "
shape Tag {
  name: String
  size: Int
}

function makeTag(label: String) -> Tag {
  let made: Tag = { name: label.toUpperCase(), size: 1 }
  return made
}

function entrypoint() -> Nothing {
  let tags: Array<Tag> = [makeTag(`a`), makeTag(`b`)]
  let i: Int = 0
  let total: Int = 0
  while (i < 10) {
    let picked: Tag = tags[0].or(makeTag(`z`))
    tags[0] = makeTag(`c`)
    total = total + picked.name.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_shape_copied_from_a_piece_that_is_overwritten_is_an_owner_and_released,
    SHAPE_FROM_PIECE_COPY,
    "10\n",
    Balance::Strings,
    "a `MustCopy` shape binding owns deep copies of the owner's strings and leaks them when it is not released (High)"
);

// ── Item 6: a temporary no binding holds is freed at the end of its statement ───────────────

const TEMP_FRESH: &str = "
function makeRows() -> Array<Int> {
  let rows: Array<Int> = [1, 2, 3]
  return rows
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + makeRows().count()
    let note: String = `n=${i.toString()}`
    total = total + note.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    an_unbound_fresh_result_and_an_interpolated_temporary_are_freed_at_statement_end,
    TEMP_FRESH,
    "130\n",
    Balance::HeapAndStrings,
    "`makeRows().count()` and `i.toString()` in an interpolation: the temporary is never freed (High)"
);

const TEMP_PIECE: &str = "
shape Bucket {
  rows: Array<Int>
  id: Int
}

function makeBucket() -> Bucket {
  let bucket: Bucket = { rows: [9, 8], id: 1 }
  return bucket
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + makeBucket().rows.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_piece_read_of_a_temporary_frees_the_whole_temporary_at_statement_end,
    TEMP_PIECE,
    "40\n",
    Balance::Heap,
    "`makeBucket().rows.count()`: the piece is read, the temporary behind it is never freed (High)"
);

const TEMP_LOOP_CELL: &str = "
function makeRows() -> Array<Array<Int>> {
  let rows: Array<Array<Int>> = [[1], [2, 3]]
  return rows
}

function entrypoint() -> Nothing {
  let total: Int = 0
  let i: Int = 0
  while (i < 10) {
    for (row in makeRows()) {
      total = total + row.count()
    }
    i = i + 1
  }
  print(total)
}
";

case!(
    a_loop_over_a_temporary_frees_it_after_the_loop,
    TEMP_LOOP_CELL,
    "30\n",
    Balance::Heap,
    "`for (row in makeRows())`: the iterated temporary is freed before the loop ends (use-after-free) or never (High)"
);

const TAKE_PIECE: &str = "
shape Bucket {
  rows: Array<Int>
  id: Int
}

function makeBucket() -> Bucket {
  let bucket: Bucket = { rows: [9, 8], id: 1 }
  return bucket
}

function entrypoint() -> Nothing {
  let rows: Array<Int> = makeBucket().rows
  print(rows.count())
}
";

// ── Item 7: an early return inside a loop releases the loop variable's copy ─────────────────

const LOOP_EARLY_RETURN: &str = "
function first(rows: Array<Array<Int>>) -> Int {
  for (row in rows) {
    rows[0] = [9]
    return row.count()
  }
  return 0
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let rows: Array<Array<Int>> = [[1], [2]]
    total = total + first(rows)
    i = i + 1
  }
  print(total)
}
";

case!(
    a_return_inside_a_loop_releases_the_loop_variables_copy,
    LOOP_EARLY_RETURN,
    "20\n",
    Balance::Heap,
    "`return` in a loop body whose copy of the loop variable is released only at the iteration end: one copy leaked per early return (High)"
);

// ── Item 8: provenance must not read a builtin as a user function ───────────────────────────

const BUILTIN_OR_SHADOWED: &str = "
function or(share first: Array<Int>, share second: Array<Int>) -> Array<Int> {
  return first.copy()
}

function entrypoint() -> Nothing {
  let rows: Array<Array<Int>> = [[1, 2]]
  let found = rows.get(0)
  let backup: Array<Int> = [7]
  let picked = found.or(backup)
  let again = or(backup, backup)
  print(picked.count())
  print(again.count())
}
";

case!(
    a_builtin_or_is_not_classified_by_a_user_function_of_the_same_name,
    BUILTIN_OR_SHADOWED,
    "2\n1\n",
    Balance::Heap,
    "`found.or(backup)` read as a call of the user's `or` is `Fresh`: `picked` becomes a second owner of `backup` and frees it twice (High)"
);

// ── Item 2: a field read that outlives its owner is a copy, released once ──────────────────

const FIELD_READ_OUTLIVES_OWNER: &str = "
shape Bucket {
  rows: Array<Int>
}

function make() -> Bucket {
  let bucket: Bucket = { rows: [9] }
  return bucket
}

function pick(condition: Boolean) -> Int {
  let cell: Array<Int> = make().rows
  if (condition) {
    let owner: Bucket = make()
    cell = owner.rows
  }
  return cell.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    total = total + pick(true) + pick(false)
    i = i + 1
  }
  print(total)
}
";

case!(
    a_field_read_that_outlives_its_owner_is_a_copy_released_once,
    FIELD_READ_OUTLIVES_OWNER,
    "40\n",
    Balance::Heap,
    "`cell = owner.rows` where `cell` outlives `owner` must copy the rows: a view freed with `owner` leaves `cell` dangling, and an unreleased copy leaks (High)"
);

const LOOP_EARLY_RETURN_MAP: &str = "
function first(table: Map<String, Array<Int>>) -> Int {
  for (entry in table) {
    table.set(`other`, [9])
    return entry.value.count()
  }
  return 0
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let table: Map<String, Array<Int>> = { `a`: [1, 2] }
    total = total + first(table)
    i = i + 1
  }
  print(total)
}
";

case!(
    a_return_inside_a_map_loop_releases_the_entrys_copy,
    LOOP_EARLY_RETURN_MAP,
    "40\n",
    Balance::HeapAndStrings,
    "`return` in a map loop whose body writes the map: the entry's key and value copies are released only at the iteration end (High)"
);

// ── Item 3: every owner of an alias class that escapes is released ──────────────────────────

const JOINED_OWNERS_ESCAPE: &str = "
function eat(give rows: Array<Array<Int>>) -> Int {
  return rows.count()
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let rows: Array<Array<Int>> = [[1, 2]]
    let backup: Array<Int> = [7]
    let picked: Array<Int> = rows[0].or(backup)
    let seen: Int = picked.count()
    total = total + eat(rows) + seen
    i = i + 1
  }
  print(total)
}
";

case!(
    a_joined_owner_is_released_when_its_classmate_is_given,
    JOINED_OWNERS_ESCAPE,
    "60\n",
    Balance::Heap,
    "`rows[0].or(backup)` joins `backup` to `rows`' class; giving `rows` made the class escape, so `backup` (an owner of its own allocation) leaked per pass (High)"
);

const JOINED_OWNERS_RETURNED: &str = "
function choose(share rows: Array<Array<Int>>) -> Array<Int> {
  let backup: Array<Int> = [7]
  let picked: Array<Int> = rows[0].or(backup)
  return picked
}

function entrypoint() -> Nothing {
  let i: Int = 0
  let total: Int = 0
  while (i < 20) {
    let rows: Array<Array<Int>> = [[1, 2]]
    let chosen: Array<Int> = choose(rows)
    total = total + chosen.count()
    i = i + 1
  }
  print(total)
}
";

case!(
    a_joined_owner_is_released_when_a_piece_of_its_class_is_returned,
    JOINED_OWNERS_RETURNED,
    "40\n",
    Balance::Heap,
    "`return picked` copies `picked`; `backup`, joined to it, was marked returned with its class and leaked per call (High)"
);

// ── A take from a call result that may be a piece of its arguments ──────────────────────────

const TAKE_FROM_GENERIC_RESULT: &str = "
shape Bag {
  label: String
  items: Array<Int>
}

function pickSecond<T>(share first: T, share second: T) -> T {
  return second
}

function viaGet<T>(share all: Array<T>, share fallback: T) -> T {
  return all.get(0).or(fallback)
}

function entrypoint() -> Nothing {
  let a: Bag = { label: `a${1}`, items: [1, 2] }
  let b: Bag = { label: `b${2}`, items: [3] }
  let all: Array<Bag> = [{ label: `c${3}`, items: [4, 5, 6] }]
  let name: String = pickSecond(a, b).label
  let rows: Array<Int> = pickSecond(a, b).items
  let name2: String = viaGet(all, a).label
  let rows2: Array<Int> = viaGet(all, a).items
  print(name)
  print(rows.count())
  print(name2)
  print(rows2.count())
  print(b.label)
  print(b.items.count())
  print(all[0].or(a).label)
  print(all[0].or(a).items.count())
}
";

case!(
    a_field_of_a_generic_call_result_is_copied_not_taken_from_the_callers_value,
    TAKE_FROM_GENERIC_RESULT,
    "b2\n1\nc3\n3\nb2\n1\nc3\n3\n",
    Balance::HeapAndStrings,
    "a field taken out of `pickSecond(a, b)`, a result that may be a piece of the caller's `b`, nulls or frees a value the caller still holds (High); before the verdict copied it the binding leaked one array per such `let`"
);

// ── An imported function's untraceable `maybe` result is a copy its holder owns ──────────────

/// `helpers.firstRow` returns `rows.first()`, a piece of its argument; `held` outlives `local`.
const IMPORTED_MAYBE_PROJECT: &str = "v0_3_m9_c7_imported_maybe";

// ── A function that hands back its channel argument: the holder takes a counted reference ───

/// `same` (imported) and `passOn` (local) return their channel argument; `held` outlives `local`.
const CHANNEL_HANDED_BACK_PROJECT: &str = "v0_3_m9_c7_imported_channel";

/// Bug (High): `held = same(local)` stored the argument's own pointer, so `held` and `local` were
/// one reference released twice (an early free of the channel, or, left unreleased, a leak). Now a
/// function hands back a counted reference of its own: its `return` shares what it does not move
/// (`ynz_channel_share`, the count channels already have, C7 slice 3b), the caller moves the result,
/// and the channel is freed once, after both holders are gone.
///
/// The runtime is not instrumented, so ASan cannot see a second release of a channel's count, so the
/// run counts channels (alloc == free, and free > alloc on a double release); the share is also pinned in the IR (one per function that returns a channel it does not move: `same` and
/// `passOn`, at both optimization levels), and the run is ASan-clean with leak detection on (a channel nobody
/// releases is a leak: the control program with only plain channel locals is clean the same way).
// bug: a function that hands back its channel argument stores the argument pointer instead of a counted reference, so one reference is released twice or never (only the IR pin sees it: the runtime is not ASan-instrumented) | tier: High
#[test]
fn a_channel_handed_back_by_a_function_is_held_by_a_counted_reference() {
    at_both_optimization_levels(|no_optimize| {
        let built = support::build(CHANNEL_HANDED_BACK_PROJECT, no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read emitted IR");
        let shares = ir.matches("call ptr @ynz_channel_share(").count();
        // One per function that hands back a channel it does not move; the optimizer may inline a function into
        // its callers and so repeat a call.
        let expected_ok = if no_optimize {
            shares == 2
        } else {
            shares >= 2
        };
        assert!(
            expected_ok,
            "no_optimize={no_optimize}: one `ynz_channel_share` for each of the two functions that \
             hand back a channel they do not move, got {shares}"
        );
        let (run, counters) = run_counted(&built);
        assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
        assert_eq!(run.stdout, "1\n");
        assert_heap_balanced(CHANNEL_HANDED_BACK_PROJECT, &counters, no_optimize);
        let sanitized = support::build_asan(&built);
        let checked = std::process::Command::new(&sanitized)
            .env("ASAN_OPTIONS", "detect_leaks=1:free_fill_byte=0")
            .output()
            .expect("run the sanitized binary");
        let stderr = String::from_utf8_lossy(&checked.stderr);
        assert!(
            checked.status.success() && !stderr.contains("Sanitizer"),
            "no_optimize={no_optimize}: ASan or LeakSanitizer reported:\n{stderr}"
        );
    });
}

/// One named test per fixture program of the `slice 2 release` run unit (the table above runs inline sources; these build a fixture directory or a counted piece take).
macro_rules! slice2_program_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        // bug: a move site, give, reassignment, piece read or temporary release in a built program frees early, frees twice or leaks, silently at exit 0 | tier: High
        #[test]
        fn $case_name() $case_body
    )+ };
}

slice2_program_high_case! {
    // case: `freshRows(i).count()` holds an untraceable (`NoOwner`) result that nothing frees
    an_imported_calls_unbound_result_is_freed_at_statement_end => {
        at_both_optimization_levels(|no_optimize| {
            let fixture = "v0_3_m9_c7_imported_temp";
            let built = build(fixture, no_optimize);
            let (run, counters) = run_counted(&built);
            assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
            assert_eq!(run.stdout, "40\n");
            assert_heap_balanced(fixture, &counters, no_optimize);
            support::assert_asan_clean_and_prints(fixture, no_optimize, "40\n");
        });
    }
    // case: `let rows = makeBucket().rows` takes the field out of the temporary; a wrong take is a double free (the cost half is `binding_a_piece_of_a_fresh_temporary_takes_it_without_a_copy`)
    binding_a_piece_of_a_fresh_temporary_is_taken_and_freed_once => {
        at_both_optimization_levels(|no_optimize| {
            let counters = run_balanced("take_piece", TAKE_PIECE, "2\n", no_optimize);
            assert_heap_balanced("take_piece", &counters, no_optimize);
            assert_asan_clean("take_piece", TAKE_PIECE, "2\n", no_optimize);
        });
    }
    // case: the holder of an untraceable result joined the argument's class and outlived it, so the class had no static founder and `local` was never released (alloc 200, free 80); a view of it would dangle once `local` is released. Now `held` owns a copy and `local` is released. The copy `held` owns (2 counted allocations per pass of `pick(true)`, 20 passes) is released at its scope exit since C7 slice 3 released `maybe` locals: alloc 200, free 200 (was 160).
    an_imported_maybe_result_is_a_copy_the_argument_owners_release_does_not_dangle => {
        at_both_optimization_levels(|no_optimize| {
            let built = build(IMPORTED_MAYBE_PROJECT, no_optimize);
            let (run, counters) = run_counted(&built);
            assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
            assert_eq!(run.stdout, "60\n");
            assert_heap_balanced(IMPORTED_MAYBE_PROJECT, &counters, no_optimize);
            support::assert_asan_clean_and_prints(IMPORTED_MAYBE_PROJECT, no_optimize, "60\n");
        });
    }
}

// bug: `let rows = makeBucket().rows` copies the field instead of taking it out of the temporary (2 allocations expected, more means a copy) | tier: Medium
#[test]
fn binding_a_piece_of_a_fresh_temporary_takes_it_without_a_copy() {
    at_both_optimization_levels(|no_optimize| {
        let counters = run_balanced("take_piece", TAKE_PIECE, "2\n", no_optimize);
        assert_eq!(
            (counters.alloc, counters.free),
            (2, 2),
            "no_optimize={no_optimize}: {counters:?}"
        );
    });
}
