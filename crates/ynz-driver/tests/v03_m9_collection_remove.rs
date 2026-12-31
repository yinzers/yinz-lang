mod support;

use support::{check_source_cases_balanced_and_leak_free, source_case, SourceCase};

fn array_cases() -> Vec<SourceCase> {
    vec![
        source_case(
            "high_array_remove_returns_the_item_and_closes_the_gap_or_shifts_the_wrong_items",
            "
function entrypoint() -> Nothing {
  let roster: Array<Int> = [10, 20, 30, 40]
  let second = roster.remove(1)
  print(second)
  print(roster.count())
  print(roster.get(0).or(-1))
  print(roster.get(1).or(-1))
  print(roster.get(2).or(-1))
  let last = roster.remove(2)
  print(last)
  let first = roster.remove(0)
  print(first)
  print(roster.count())
}
",
            "20\n3\n10\n30\n40\n40\n10\n1\n",
        ),
        source_case(
            "high_array_remove_of_a_string_is_freed_twice_or_leaked_when_bound_used_or_dropped",
            "
function entrypoint() -> Nothing {
  let names: Array<String> = [`Alice`, `Bob`, `Carol`, `Dave`]
  let taken = names.remove(1)
  print(taken)
  names.remove(0)
  print(names.count())
  print(names.get(0).or(`none`))
  print(names.get(1).or(`none`))
}
",
            "Bob\n2\nCarol\nDave\n",
        ),
        source_case(
            "high_array_remove_of_a_shape_with_a_string_is_freed_twice_or_leaked",
            "
shape Player {
  name: String
  health: Int
}
function entrypoint() -> Nothing {
  let roster: Array<Player> = [{ name: `Alice`, health: 100 }, { name: `Bob`, health: 80 }, { name: `Carol`, health: 60 }]
  let removed = roster.remove(1)
  print(removed.name)
  roster.remove(0)
  print(roster.count())
  print(roster.get(0).or({ name: `none`, health: 0 }).name)
}
",
            "Bob\n1\nCarol\n",
        ),
        source_case(
            "high_array_remove_of_an_inner_array_is_freed_twice_or_leaked",
            "
function entrypoint() -> Nothing {
  let rows: Array<Array<Int>> = [[1, 2], [3, 4, 5], [6]]
  let middle = rows.remove(1)
  print(middle.count())
  rows.remove(0)
  print(rows.count())
}
",
            "3\n1\n",
        ),
        source_case(
            "high_array_remove_result_moved_into_another_array_or_returned_is_freed_twice_or_leaked",
            "
shape Player {
  name: String
  health: Int
}
function takeFirst(lend roster: Array<Player>) -> Player {
  return roster.remove(0)
}
function takeName(lend names: Array<String>) -> String {
  return names.remove(0)
}
function entrypoint() -> Nothing {
  let roster: Array<Player> = [{ name: `Alice`, health: 100 }, { name: `Bob`, health: 80 }]
  let bench: Array<Player> = []
  bench.add(roster.remove(1))
  let first = takeFirst(roster)
  print(first.name)
  print(bench.get(0).or(first).name)
  print(roster.count())
  let names: Array<String> = [`x`, `y`]
  let others: Array<String> = []
  others.add(names.remove(0))
  print(takeName(names))
  print(others.get(0).or(`none`))
  print(`${names.count()}`)
}
",
            "Alice\nBob\n0\ny\nx\n0\n",
        ),
        source_case(
            "high_helper_adding_to_the_walked_list_walks_past_the_original_count_or_never_ends",
            "
function grow<T>(lend items: Array<T>, give extra: T) -> Nothing {
  items.add(extra)
}
function growWhileWaiting() -> Nothing {
  let names: Array<String> = [`d`, `e`, `f`]
  for (name in names) {
    wait sleep(1)
    grow<String>(names, name.copy())
    print(name)
  }
  print(names.count())
}
function entrypoint() -> Nothing {
  let names: Array<String> = [`a`, `b`, `c`]
  for (name in names) {
    print(name)
    grow<String>(names, name.copy())
  }
  print(names.count())
  let numbers: Array<Int> = [1, 2, 3]
  for (number in numbers) {
    grow<Int>(numbers, number.copy())
  }
  print(numbers.count())
  growWhileWaiting()
}
",
            "a\nb\nc\n6\n6\nd\ne\nf\n6\n",
        ),
    ]
}

fn map_cases() -> Vec<SourceCase> {
    vec![
        source_case(
            "high_map_remove_returns_the_value_and_keeps_the_other_entries_or_iterates_a_removed_key",
            "
function entrypoint() -> Nothing {
  let scores: Map<String, Int> = { `alice`: 1, `bob`: 2, `carol`: 3 }
  let removed = scores.remove(`bob`)
  print(removed.or(-1))
  print(scores.count())
  print(scores.has(`bob`))
  print(scores.get(`alice`).or(-1))
  print(scores.get(`carol`).or(-1))
  for (entry in scores) {
    print(entry.key)
  }
  scores.set(`bob`, 9)
  print(scores.get(`bob`).or(-1))
  for (entry in scores) {
    print(entry.key)
  }
}
",
            "2\n2\nfalse\n1\n3\nalice\ncarol\n9\nalice\ncarol\nbob\n",
        ),
        source_case(
            "high_map_remove_of_an_absent_key_fails_or_changes_the_map",
            "
function entrypoint() -> Nothing {
  let scores: Map<String, Int> = { `alice`: 1 }
  let missing = scores.remove(`zed`)
  print(missing.exists())
  print(scores.count())
  let once = scores.remove(`alice`)
  let twice = scores.remove(`alice`)
  print(once.exists())
  print(twice.exists())
  print(scores.count())
  let ints: Map<Int, Int> = { 1: 10, 2: 20 }
  print(ints.remove(1).or(0))
  print(ints.remove(1).exists())
  print(ints.has(2))
}
",
            "false\n1\ntrue\nfalse\n0\n10\nfalse\ntrue\n",
        ),
        source_case(
            "high_map_remove_of_a_string_value_and_its_string_key_is_freed_twice_or_leaked",
            "
function entrypoint() -> Nothing {
  let colors: Map<String, String> = { `a`: `red`, `b`: `green`, `c`: `blue` }
  let taken = colors.remove(`b`)
  print(taken.or(`none`))
  colors.remove(`a`)
  print(colors.remove(`zzz`).or(`none`))
  print(colors.count())
  print(colors.get(`c`).or(`none`))
}
",
            "green\nnone\n1\nblue\n",
        ),
        source_case(
            "high_map_remove_of_a_container_value_is_freed_twice_or_leaked",
            "
function entrypoint() -> Nothing {
  let groups: Map<Int, Array<Int>> = { 1: [1, 2], 2: [3, 4, 5] }
  let taken = groups.remove(2)
  print(taken.or([]).count())
  groups.remove(1)
  print(groups.count())
}
",
            "3\n0\n",
        ),
        source_case(
            "high_map_remove_of_a_shape_value_is_freed_twice_or_leaked",
            "
shape Player {
  name: String
  health: Int
}
function entrypoint() -> Nothing {
  let roster: Map<String, Player> = { `a`: { name: `Alice`, health: 1 }, `b`: { name: `Bob`, health: 2 }, `c`: { name: `Carol`, health: 3 } }
  let taken = roster.remove(`b`)
  print(taken.or({ name: `none`, health: 0 }).name)
  roster.remove(`a`)
  print(roster.count())
}
",
            "Bob\n1\n",
        ),
        source_case(
            "high_map_remove_with_a_freshly_built_string_key_leaks_the_key",
            "
function entrypoint() -> Nothing {
  let queue: Map<String, Int> = {}
  let slot = 0
  while (slot < 10) {
    queue.set(`slot${slot}`, slot)
    slot = slot + 1
  }
  let removedTotal = 0
  slot = 0
  while (slot < 10) {
    removedTotal = removedTotal + queue.remove(`slot${slot}`).or(0)
    slot = slot + 1
  }
  print(removedTotal)
  print(queue.count())
}
",
            "45\n0\n",
        ),
        source_case(
            "high_map_remove_with_a_number_key_misses_the_key_or_frees_the_wrong_thing",
            "
function entrypoint() -> Nothing {
  let prices: Map<Number, String> = {}
  prices.set(2.50, `two fifty`)
  prices.set(3.75, `three seventy five`)
  let removed = prices.remove(2.50)
  print(removed.or(`none`))
  print(prices.remove(2.50).exists())
  print(prices.count())
}
",
            "two fifty\nfalse\n1\n",
        ),
        source_case(
            "high_map_remove_and_set_churn_leaves_no_empty_slot_or_loses_an_entry",
            "
function entrypoint() -> Nothing {
  let counts: Map<Int, Int> = {}
  let round = 0
  while (round < 200) {
    counts.set(round, round)
    if (round > 2) {
      counts.remove(round - 3)
    }
    round = round + 1
  }
  print(counts.count())
  print(counts.get(199).or(-1))
  print(counts.get(197).or(-1))
  print(counts.has(196))
}
",
            "3\n199\n197\nfalse\n",
        ),
        source_case(
            "high_helper_adding_to_the_walked_map_walks_past_the_original_count_or_never_ends",
            "
function addKey(lend marks: Map<String, Int>, key: String) -> Nothing {
  marks.set(key, 0)
}
function addKeysWhileWaiting() -> Nothing {
  let marks: Map<String, Int> = { `s`: 1, `t`: 2, `u`: 3 }
  for (entry in marks) {
    let key = entry.key
    wait sleep(1)
    addKey(marks, `${key}x`)
    print(key)
  }
  print(marks.count())
}
function entrypoint() -> Nothing {
  let marks: Map<String, Int> = { `p`: 1, `q`: 2, `r`: 3 }
  for (entry in marks) {
    print(entry.key)
    addKey(marks, `${entry.key}x`)
  }
  print(marks.count())
  addKeysWhileWaiting()
}
",
            "p\nq\nr\n6\ns\nt\nu\n6\n",
        ),
    ]
}

#[test]
fn array_remove() {
    check_source_cases_balanced_and_leak_free(array_cases());
}

#[test]
fn map_remove() {
    check_source_cases_balanced_and_leak_free(map_cases());
}
