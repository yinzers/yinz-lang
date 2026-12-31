mod support;

use support::{check_source_cases_balanced_and_leak_free, source_case, SourceCase};

fn map_cases() -> Vec<SourceCase> {
    vec![
        source_case(
            "medium_map_keys_and_values_crash_the_compiler_or_come_back_out_of_insertion_order",
            "
function entrypoint() -> Nothing {
  let scores: Map<String, Int> = { `alice`: 90, `bob`: 70, `carol`: 80 }
  let names = scores.keys()
  let points = scores.values()
  print(names.count())
  for (name in names) {
    print(name)
  }
  for (point in points) {
    print(point)
  }
  let stock: Map<Int, String> = { 7: `bolt`, 3: `nut` }
  let ids = stock.keys()
  let labels = stock.values()
  print(ids.get(0).or(-1))
  print(ids.get(1).or(-1))
  print(labels.get(0).or(`none`))
  print(labels.get(1).or(`none`))
}
",
            "3\nalice\nbob\ncarol\n90\n70\n80\n7\n3\nbolt\nnut\n",
        ),
        source_case(
            "high_map_keys_and_values_share_a_string_with_the_map_so_a_later_change_or_free_hits_both",
            "
function entrypoint() -> Nothing {
  let colors: Map<String, String> = { `a`: `red`, `b`: `green`, `c`: `blue` }
  let names = colors.keys()
  let shades = colors.values()
  colors.remove(`a`)
  colors.set(`b`, `teal`)
  print(names.count())
  print(names.get(0).or(`none`))
  print(names.get(1).or(`none`))
  print(shades.get(0).or(`none`))
  print(shades.get(1).or(`none`))
  print(shades.get(2).or(`none`))
  print(colors.count())
}
",
            "3\na\nb\nred\ngreen\nblue\n2\n",
        ),
        source_case(
            "high_map_values_of_containers_and_shapes_are_freed_twice_or_leaked",
            "
shape Player {
  name: String
  health: Int
}
function entrypoint() -> Nothing {
  let groups: Map<Int, Array<Int>> = { 1: [1, 2], 2: [3, 4, 5] }
  let lists = groups.values()
  groups.remove(2)
  print(lists.count())
  print(lists.get(1).or([]).count())
  let roster: Map<String, Player> = { `a`: { name: `Alice`, health: 1 }, `b`: { name: `Bob`, health: 2 } }
  let players = roster.values()
  roster.remove(`a`)
  print(players.count())
  print(players.get(0).or({ name: `none`, health: 0 }).name)
  print(players.get(1).or({ name: `none`, health: 0 }).name)
  let tables: Map<String, Map<String, Int>> = { `x`: { `k`: 5 } }
  let inner = tables.values()
  tables.remove(`x`)
  print(inner.get(0).or({}).get(`k`).or(-1))
}
",
            "2\n3\n2\nAlice\nBob\n5\n",
        ),
        source_case(
            "high_map_keys_of_a_number_keyed_map_read_the_wrong_bytes_or_leak",
            "
function entrypoint() -> Nothing {
  let prices: Map<Number, String> = {}
  prices.set(2.50, `two fifty`)
  prices.set(3.75, `three seventy five`)
  let amounts = prices.keys()
  let words = prices.values()
  print(amounts.count())
  print(amounts.get(0).or(0.0))
  print(amounts.get(1).or(0.0))
  print(words.get(1).or(`none`))
  let precise: Map<String, Number> = { `a`: 1.25, `b`: 2.5 }
  let totals = precise.values()
  print(totals.get(1).or(0.0))
}
",
            "2\n2.50\n3.75\nthree seventy five\n2.5\n",
        ),
        source_case(
            "medium_map_keys_and_values_of_an_empty_map_or_an_unbound_call_leak_or_read_past_the_end",
            "
function firstName(names: Array<String>) -> String {
  return names.get(0).or(`none`)
}
function entrypoint() -> Nothing {
  let empty: Map<String, Int> = {}
  print(empty.keys().count())
  print(empty.values().count())
  let scores: Map<String, Int> = { `alice`: 90 }
  scores.keys()
  scores.values()
  print(firstName(scores.keys()))
  for (name in scores.keys()) {
    print(name)
  }
  let total = 0
  for (point in scores.values()) {
    total = total + point
  }
  print(total)
}
",
            "0\n0\nalice\nalice\n90\n",
        ),
    ]
}

#[test]
fn map_keys_and_values() {
    check_source_cases_balanced_and_leak_free(map_cases());
}
