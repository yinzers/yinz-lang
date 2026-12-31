mod support;

use support::{
    assert_built_balanced_and_asan_clean, assert_strings_balanced, build_source, run_counted,
    Counters,
};

fn grow_program(passes: usize) -> String {
    format!(
        "function entrypoint() -> Nothing {{
  let text = ``
  for (index in range(0, {passes})) {{
    text = `${{text}}abcd`
  }}
  print(text.count())
}}
"
    )
}

fn reversed_program(passes: usize) -> String {
    format!(
        "function entrypoint() -> Nothing {{
  let text = ``
  for (index in range(0, {passes})) {{
    text = `abcd${{text}}`
  }}
  print(text.count())
}}
"
    )
}

fn counters_of(program: &str, label: &str, passes: usize) -> Counters {
    let built = build_source(program, label, false);
    let (run, counters) = run_counted(&built);
    assert_eq!(run.exit_code, 0, "stderr: {}", run.stderr);
    assert_eq!(run.stdout, format!("{}\n", 4 * passes));
    counters
}

#[test]
fn high_a_grown_string_allocates_bytes_in_step_with_its_length_not_its_square() {
    let small = counters_of(&grow_program(1_000), "append_small", 1_000);
    let large = counters_of(&grow_program(4_000), "append_large", 4_000);
    let growth = large.string_alloc_bytes as f64 / small.string_alloc_bytes as f64;
    assert!(
        growth < 6.0,
        "4x the passes must allocate about 4x the bytes when the string grows in place, got {growth}x: {small:?} then {large:?}"
    );
}

#[test]
fn high_a_string_whose_new_text_goes_in_front_keeps_the_copy() {
    let small = counters_of(&reversed_program(1_000), "prepend_small", 1_000);
    let large = counters_of(&reversed_program(4_000), "prepend_large", 4_000);
    let growth = large.string_alloc_bytes as f64 / small.string_alloc_bytes as f64;
    assert!(
        growth > 12.0,
        "a string rebuilt each pass allocates about 16x the bytes at 4x the passes, got {growth}x"
    );
}

#[test]
fn high_a_grown_string_frees_every_string_at_both_optimization_levels() {
    for no_optimize in [false, true] {
        let built = build_source(&grow_program(300), "append_balanced", no_optimize);
        let (run, counters) = run_counted(&built);
        assert_eq!(run.stdout, "1200\n");
        assert_strings_balanced("append_balanced", &counters, no_optimize);
    }
}

const MIXED_PROGRAM: &str = "function describe(text: String) -> Int {
  return text.count()
}

function build(limit: Int) -> String {
  let result = `start:`
  for (index in range(0, limit)) {
    result = `${result}${index}-`
    if (index == 3) {
      return result
    }
  }
  return result
}

function entrypoint() -> Nothing {
  let words: Array<String> = [`a`]
  let text = `café`
  let log = ``
  for (index in range(0, 6)) {
    text = `${text}é${index}`
    log = `${log}<${describe(text)}>`
    words.add(text)
  }
  let copy = text
  text = `${text}!`
  print(copy)
  print(text)
  print(log)
  print(words.count())
  print(words[2])
  print(build(10))
  print(build(2))
  let round = 0
  while (round < 3) {
    let inner = `x`
    for (step in range(0, 3)) {
      inner = `${inner}${step}`
    }
    print(inner)
    round = round + 1
  }
}
";

const MIXED_OUTPUT: &str = "caféé0é1é2é3é4é5
caféé0é1é2é3é4é5!
<6><8><10><12><14><16>
7
caféé0é1
start:0-1-2-3-
start:0-1-
x012
x012
x012
";

#[test]
fn high_grown_strings_read_copied_and_stored_stay_correct_and_clean_under_asan() {
    for no_optimize in [false, true] {
        let built = build_source(MIXED_PROGRAM, "append_mixed", no_optimize);
        assert_built_balanced_and_asan_clean("append_mixed", &built, MIXED_OUTPUT, no_optimize);
    }
}
