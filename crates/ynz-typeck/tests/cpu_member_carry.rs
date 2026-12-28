use std::collections::HashSet;

use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::parallel_group_hints;
use ynz_typeck::queries::check_query;

fn single_file(src: &str) -> (CompilerDb, SourceFile) {
    let path = format!("/tmp/ynz_cpu_member_carry_{}.ynz", src.len());
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, path, src.to_string());
    db.register_source(sf);
    (db, sf)
}

fn separate_core_lines(db: &CompilerDb, sf: SourceFile) -> HashSet<usize> {
    let text = sf.text(db);
    parallel_group_hints(db, sf)
        .into_iter()
        .filter(|hint| hint.label.contains("separate core"))
        .map(|hint| text[..hint.position.min(text.len())].matches('\n').count() + 1)
        .collect()
}

fn line_of(src: &str, needle: &str) -> usize {
    src.lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("`{needle}` not in the source"))
        + 1
}

fn spawned_member_count(src: &str) -> usize {
    let (db, sf) = single_file(src);
    let errors: Vec<_> = check_query(&db, sf)
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == ynz_diagnostics::Severity::Error)
        .map(|diagnostic| format!("{diagnostic:?}"))
        .collect();
    assert!(
        errors.is_empty(),
        "the case must type-check: {errors:?}\n{src}"
    );
    separate_core_lines(&db, sf).len()
}

const ARRAY_READER: &str = "function reader(values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + values[i % 3].or(0)
    i = i + 1
  }
  return total
}
";

const ARRAY_WRITER: &str = "function writer(lend values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + i
    i = i + 1
  }
  values.add(total)
  return total
}
";

const ARRAY_GIVER: &str = "function giver(give values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + values[i % 3].or(0)
    i = i + 1
  }
  return total
}
";

const SCALAR_LOOP: &str = "function crunch(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + i + seed
    i = i + 1
  }
  return total
}
";

fn program(functions: &str, entry_body: &str) -> String {
    format!("{functions}\nfunction entrypoint() -> Nothing {{\n{entry_body}}}\n")
}

fn assert_members_spawn(functions: &str, entry_body: &str, expected_members: usize) {
    let src = program(functions, entry_body);
    assert_eq!(
        spawned_member_count(&src),
        expected_members,
        "separate-core members\n{src}"
    );
}

#[test]
fn high_two_members_reading_one_array_local_are_admitted() {
    assert_members_spawn(
        ARRAY_READER,
        "  let data = [1, 2, 3]\n  let a = reader(data)\n  let b = reader(data)\n  print(a)\n  print(b)\n",
        2,
    );
}

#[test]
fn high_two_members_reading_one_array_local_that_the_host_reads_again_are_admitted() {
    assert_members_spawn(
        ARRAY_READER,
        "  let data = [1, 2, 3]\n  let a = reader(data)\n  let b = reader(data)\n  print(a)\n  print(b)\n  print(data.count())\n",
        2,
    );
}

#[test]
fn high_a_member_that_writes_its_array_declines_the_group() {
    assert_members_spawn(
        &format!("{ARRAY_READER}\n{ARRAY_WRITER}"),
        "  let data = [1, 2, 3]\n  let a = reader(data)\n  let b = writer(data)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_a_lend_position_declines_even_with_no_other_member_touching_the_array() {
    assert_members_spawn(
        &format!("{ARRAY_READER}\n{ARRAY_WRITER}"),
        "  let first = [1, 2, 3]\n  let second = [4, 5, 6]\n  let a = reader(first)\n  let b = writer(second)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_a_value_borrowed_by_one_member_and_given_to_a_later_one_declines() {
    assert_members_spawn(
        &format!("{ARRAY_READER}\n{ARRAY_GIVER}"),
        "  let data = [1, 2, 3]\n  let a = reader(data)\n  let b = giver(data)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_a_value_given_to_one_member_cannot_be_borrowed_by_a_later_one_at_all() {
    let src = program(
        &format!("{ARRAY_READER}\n{ARRAY_GIVER}"),
        "  let data = [1, 2, 3]\n  let a = giver(data)\n  let b = reader(data)\n  print(a)\n  print(b)\n",
    );
    let (db, sf) = single_file(&src);
    let rejected = check_query(&db, sf)
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == ynz_diagnostics::Severity::Error);
    assert!(rejected, "the checker must reject a use after give\n{src}");
}

#[test]
fn high_a_given_position_declines_on_its_own() {
    assert_members_spawn(
        ARRAY_GIVER,
        "  let first = [1, 2, 3]\n  let second = [4, 5, 6]\n  let a = giver(first)\n  let b = giver(second)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_an_expression_argument_declines() {
    assert_members_spawn(
        SCALAR_LOOP,
        "  let seed = 3\n  let a = crunch(seed + 1)\n  let b = crunch(seed + 2)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_a_call_result_argument_declines() {
    assert_members_spawn(
        &format!("{SCALAR_LOOP}\n{ARRAY_READER}"),
        "  let a = reader([1, 2, 3])\n  let b = reader([4, 5, 6])\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_a_nested_array_argument_declines() {
    let functions = "function nested(values: Array<Array<Int>>) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + i
    i = i + 1
  }
  return total
}
";
    assert_members_spawn(
        functions,
        "  let rows: Array<Array<Int>> = [[1], [2]]\n  let a = nested(rows)\n  let b = nested(rows)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_a_zero_argument_member_declines() {
    let functions = "function constant() -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + i
    i = i + 1
  }
  return total
}
";
    assert_members_spawn(
        functions,
        "  let a = constant()\n  let b = constant()\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_an_array_parameter_of_the_host_passed_on_declines() {
    let host = "function host(values: Array<Int>) -> Nothing {
  let a = reader(values)
  let b = reader(values)
  print(a)
  print(b)
}
";
    let src = format!(
        "{ARRAY_READER}\n{host}\nfunction entrypoint() -> Nothing {{\n  host([1, 2, 3])\n}}\n"
    );
    assert_eq!(spawned_member_count(&src), 0, "{src}");
}

#[test]
fn high_an_array_local_assigned_after_its_let_declines() {
    assert_members_spawn(
        ARRAY_READER,
        "  let data = [1, 2, 3]\n  data = [4, 5, 6]\n  let a = reader(data)\n  let b = reader(data)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_an_array_local_that_aliases_another_local_declines() {
    assert_members_spawn(
        ARRAY_READER,
        "  let data = [1, 2, 3]\n  let alias = data\n  let a = reader(alias)\n  let b = reader(alias)\n  print(a)\n  print(b)\n",
        0,
    );
}

#[test]
fn high_a_string_float_array_member_with_three_arguments_is_admitted() {
    let functions = "function mixed(label: String, scale: Float, values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + values[i % 3].or(0)
    if (label.contains(`b`)) {
      total = total + 1
    }
    if (scale > 1.0.toFloat()) {
      total = total + 1
    }
    i = i + 1
  }
  return total
}
";
    assert_members_spawn(
        functions,
        "  let label = `abc`\n  let scale: Float = 2.5.toFloat()\n  let data = [1, 2, 3]\n  let a = mixed(label, scale, data)\n  let b = mixed(label, scale, data)\n  print(a)\n  print(b)\n",
        2,
    );
}

#[test]
fn high_the_admitted_members_are_the_two_call_lines() {
    let src = program(
        ARRAY_READER,
        "  let data = [1, 2, 3]\n  let a = reader(data)\n  let b = reader(data)\n  print(a)\n  print(b)\n",
    );
    let (db, sf) = single_file(&src);
    assert_eq!(
        separate_core_lines(&db, sf),
        HashSet::from([
            line_of(&src, "let a = reader"),
            line_of(&src, "let b = reader")
        ])
    );
}
