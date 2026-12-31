#[macro_use]
mod support;

use support::assert_source_balanced_and_asan_clean;

shared_block_high_cases! {
    high_leak_of_a_field_read_held_across_a_channel_receive, "channel_receive_field_read_held_across.ynz", "sent 3\nfirst 3\n";
}

const HOLDER: &str = "shape Holder {
  items: Array<Int>
}

";

#[test]
fn high_leak_of_a_field_read_held_across_a_call_that_suspends() {
    let program = format!(
        "{HOLDER}function pause() -> Nothing {{
  wait sleep(1)
}}

function entrypoint() -> Nothing {{
  let holder: Holder = {{ items: [1, 2, 3] }}
  let first = holder.items
  pause()
  print(`first ${{first.count()}}`)
}}
"
    );
    assert_source_balanced_and_asan_clean("c4660_call_that_suspends", &program, "first 3\n");
}

#[test]
fn high_leak_of_a_field_read_held_across_a_cpu_group_join() {
    let program = format!(
        "{HOLDER}function fib(n: Int) -> Int {{
  if (n < 2) {{
    return n
  }}
  return fib(n - 1) + fib(n - 2)
}}

function fib2(n: Int) -> Int {{
  if (n < 2) {{
    return n
  }}
  return fib2(n - 1) + fib2(n - 2)
}}

function entrypoint() -> Nothing {{
  let holder: Holder = {{ items: [1, 2, 3] }}
  let first = holder.items
  let a = fib(20)
  let b = fib2(21)
  print(a)
  print(b)
  print(`first ${{first.count()}}`)
}}
"
    );
    assert_source_balanced_and_asan_clean(
        "c4660_cpu_group_join",
        &program,
        "6765\n10946\nfirst 3\n",
    );
}

#[test]
fn high_leak_of_a_field_read_held_across_a_loop_back_edge_yield() {
    let program = format!(
        "{HOLDER}function spin(holder: Holder) -> Int {{
  wait sleep(0)
  let first = holder.items
  let x = 0
  while (x < 4000000) {{
    x = x + 1
  }}
  return first.count() + x
}}

function entrypoint() -> Nothing {{
  let holder: Holder = {{ items: [1, 2, 3] }}
  let total = spin(holder)
  print(`total ${{total}}`)
}}
"
    );
    assert_source_balanced_and_asan_clean("c4660_back_edge_yield", &program, "total 4000003\n");
}

#[test]
fn high_leak_of_a_field_read_held_across_a_bare_dot_call_that_suspends() {
    let program = format!(
        "{HOLDER}function pauseHolder(share holder: Holder) -> Nothing {{
  wait sleep(1)
}}

function entrypoint() -> Nothing {{
  let holder: Holder = {{ items: [1, 2, 3] }}
  let first = holder.items
  holder.pauseHolder()
  print(`first ${{first.count()}}`)
}}
"
    );
    assert_source_balanced_and_asan_clean("c4660_bare_dot_call", &program, "first 3\n");
}

#[test]
fn high_leak_of_a_field_read_held_across_a_dot_call_result_that_suspends() {
    let program = format!(
        "{HOLDER}function weigh(share holder: Holder) -> Int {{
  wait sleep(1)
  return holder.items.count()
}}

function entrypoint() -> Nothing {{
  let holder: Holder = {{ items: [1, 2, 3] }}
  let first = holder.items
  let weight = holder.weigh()
  print(`first ${{first.count()}} ${{weight}}`)
}}
"
    );
    assert_source_balanced_and_asan_clean("c4660_dot_call_result", &program, "first 3 3\n");
}
