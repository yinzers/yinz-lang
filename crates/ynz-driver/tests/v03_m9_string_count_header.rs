mod support;

use support::{
    build_source, check_source_cases_balanced_and_leak_free as check_every_case,
    source_case as case,
};

const TEXTS: [(&str, &str); 7] = [
    ("empty", ""),
    ("ascii", "banana split"),
    ("two byte code points", "caf\u{e9}"),
    ("three byte code points", "\u{65e5}\u{672c}\u{8a9e}"),
    ("four byte code points", "\u{1f600}a\u{1f600}"),
    ("combining mark", "e\u{301}a"),
    ("tight text", "abc"),
];

fn count_program(text: &str) -> String {
    let first_letter = if text.is_empty() {
        "``"
    } else {
        "literal.get(0)"
    };
    format!(
        "
function sumCounts(label: String, reps: Int) -> Int {{
  let total = 0
  let i = 0
  while (i < reps) {{
    total = total + label.count()
    i = i + 1
  }}
  return total
}}

function entrypoint() -> Nothing {{
  let literal = `{text}`
  let interpolated = `${{literal}}!`
  let joined = `${{literal}}${{literal}}`
  let sliced = literal.substring(0, 2)
  let upper = literal.toUpperCase()
  let padded = `  ${{literal}}  `
  let trimmed = padded.trim()
  let replaced = literal.replace(`a`, `bb`)
  let first = {first_letter}
  let number = 120345
  let numberText = number.toString()
  let iterated = 0
  for (letter in literal) {{
    iterated = iterated + 1
  }}
  print(literal.count())
  print(interpolated.count())
  print(joined.count())
  print(sliced.count())
  print(upper.count())
  print(padded.count())
  print(trimmed.count())
  print(replaced.count())
  print(first.count())
  print(numberText.count())
  print(iterated)
  print(sumCounts(literal, 3))
}}
"
    )
}

const FAILED_TASK_MESSAGE_PROGRAM: &str = "
function failingTask(seed: Int) -> Int errors {
  wait sleep(10)
  let total = 4950
  let broken = total / seed
  return broken
}

function entrypoint() -> Nothing {
  let failing = background failingTask(0)
  let outcome = failing.receive()
  if (outcome.failed()) {
    let message = outcome.message
    let kept = message
    let interpolated = `${message}!`
    if (message.count() > 100) {
      print(`long`)
    }
    print(message.byteCount() - message.count())
    print(interpolated.count() - message.count())
    print(kept.count() - message.count())
  }
}
";

fn expected_counts(text: &str) -> String {
    let count = text.chars().count();
    let upper_count = text
        .chars()
        .flat_map(|letter| letter.to_uppercase())
        .count();
    let counts = [
        count,
        count + 1,
        2 * count,
        count.min(2),
        upper_count,
        count + 4,
        text.trim().chars().count(),
        text.replace('a', "bb").chars().count(),
        count.min(1),
        6,
        count,
        3 * count,
    ];
    counts.iter().map(|value| format!("{value}\n")).collect()
}

#[test]
fn high_count_of_every_kind_of_string_matches_its_code_points() {
    let mut cases: Vec<_> = TEXTS
        .iter()
        .map(|(name, text)| case(name, count_program(text), &expected_counts(text)))
        .collect();
    cases.push(case(
        "task failure message",
        FAILED_TASK_MESSAGE_PROGRAM,
        "long\n0\n1\n0\n",
    ));
    check_every_case(cases);
}

#[test]
fn count_in_a_loop_reads_the_header_instead_of_calling_the_runtime() {
    let built = build_source(&count_program("alpha"), "count in a loop", false);
    let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
    assert!(
        !ir.contains("call i64 @ynz_string_count"),
        "`.count()` must be a load of the string's count word, not a call into the runtime"
    );
}
