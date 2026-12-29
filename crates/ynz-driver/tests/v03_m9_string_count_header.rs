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
  let first = literal.get(0).or(``)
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

// bug: `.count()` of a string built by one producer (a literal, interpolation, concatenation, slice, case change, trim, replace, `.get`, `toString`) or read by `for (c in s)` differs from its code points, or its string leaks or is freed twice | tier: High
#[test]
fn high_count_of_every_kind_of_string_matches_its_code_points() {
    check_every_case(
        TEXTS
            .iter()
            .map(|(name, text)| case(name, count_program(text), &expected_counts(text)))
            .collect(),
    );
}

// bug: `.count()` in a loop compiles to a runtime call that rescans the string on every pass (9.8 ns per pass on a 5-byte string, spike #4206), not a read of the count the string already holds | tier: Medium
#[test]
fn count_in_a_loop_reads_the_header_instead_of_calling_the_runtime() {
    let built = build_source(&count_program("alpha"), "count in a loop", false);
    let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
    assert!(
        !ir.contains("call i64 @ynz_string_count"),
        "`.count()` must be a load of the string's count word, not a call into the runtime"
    );
}
