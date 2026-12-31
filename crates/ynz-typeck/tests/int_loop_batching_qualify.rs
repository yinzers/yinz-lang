use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::int_range_query;

const ELEMENT_COUNT: usize = 70;

fn program(extra_functions: &str, function_header: &str, loop_text: &str) -> String {
    let elements: Vec<String> = (0..ELEMENT_COUNT)
        .map(|position| format!("    {{ x: {position}, y: 1, dx: 0 }}"))
        .collect();
    format!(
        "shape Player {{
  x: Int
  y: Int
  dx: Int
}}

{extra_functions}
{function_header} {{
  let players: Array<Player> = [
{}
  ]
  let acc: Int = 0
  let other: Int = 0
  {loop_text}
  print(acc.toString())
}}
",
        elements.join(",\n")
    )
}

fn batched_loop_starts(source_text: &str) -> Vec<usize> {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), source_text.to_string());
    db.register_source(source);
    int_range_query(&db, source)
        .batched_loops_in_source_order()
        .iter()
        .map(|batched| batched.header_start)
        .collect()
}

fn batched_loop_count(source_text: String) -> usize {
    batched_loop_starts(&source_text).len()
}

fn in_entrypoint(loop_text: &str) -> String {
    program("", "function entrypoint() -> Nothing", loop_text)
}

#[test]
fn high_tier_a_sum_of_the_loop_variables_fields_qualifies() {
    assert_eq!(
        batched_loop_count(in_entrypoint(
            "for (p in players) {\n    acc = acc + p.x + p.y\n  }"
        )),
        1
    );
}

#[test]
fn high_tier_literals_locals_and_two_accumulators_qualify() {
    assert_eq!(
        batched_loop_count(in_entrypoint(
            "for (p in players) {\n    acc = acc + p.x - 3\n    other = other + p.y + 7\n  }"
        )),
        1
    );
}

#[test]
fn high_tier_a_term_that_multiplies_declines() {
    assert_eq!(
        batched_loop_count(in_entrypoint(
            "for (p in players) {\n    acc = acc + p.x * p.y\n  }"
        )),
        0
    );
}

#[test]
fn high_tier_a_term_that_adds_inside_parentheses_declines() {
    assert_eq!(
        batched_loop_count(in_entrypoint(
            "for (p in players) {\n    acc = acc + (p.x + p.y)\n  }"
        )),
        0
    );
}

#[test]
fn high_tier_a_term_that_reads_the_accumulator_declines() {
    assert_eq!(
        batched_loop_count(in_entrypoint(
            "for (p in players) {\n    acc = acc + p.x\n    other = other + acc\n  }"
        )),
        0
    );
}

#[test]
fn high_tier_an_if_in_the_body_declines() {
    assert_eq!(
        batched_loop_count(in_entrypoint(
            "for (p in players) {\n    if (p.x > 3) {\n      acc = acc + p.x\n    }\n  }"
        )),
        0
    );
}

#[test]
fn high_tier_a_call_in_a_term_declines() {
    assert_eq!(
        batched_loop_count(program(
            "function twice(n: Int) -> Int {\n  return n\n}\n",
            "function entrypoint() -> Nothing",
            "for (p in players) {\n    acc = acc + twice(p.x)\n  }"
        )),
        0
    );
}

#[test]
fn high_tier_a_nested_loop_in_the_body_declines_and_only_the_inner_loop_qualifies() {
    let nested = in_entrypoint(
        "for (p in players) {\n    for (q in players) {\n      acc = acc + q.x\n    }\n  }",
    );
    let inner_loop_start = nested.find("for (q in").expect("inner loop text");
    assert_eq!(batched_loop_starts(&nested), vec![inner_loop_start]);
}

#[test]
fn high_tier_a_while_loop_declines() {
    assert_eq!(
        batched_loop_count(in_entrypoint(
            "let n: Int = 0\n  while (n < 70) {\n    acc = acc + n\n    n = n + 1\n  }"
        )),
        0
    );
}

#[test]
fn high_tier_an_array_laid_out_side_by_side_declines() {
    let three_fields_read =
        in_entrypoint("for (p in players) {\n    acc = acc + p.x + p.y + p.dx\n  }");
    assert_eq!(batched_loop_count(three_fields_read), 0);
}

#[test]
fn high_tier_an_array_below_the_struct_of_arrays_size_declines() {
    let small = "shape Player {
  x: Int
  y: Int
}

function entrypoint() -> Nothing {
  let players: Array<Player> = [{ x: 1, y: 2 }, { x: 3, y: 4 }]
  let acc: Int = 0
  for (p in players) {
    acc = acc + p.x + p.y
  }
  print(acc.toString())
}
";
    assert_eq!(batched_loop_count(small.to_string()), 0);
}

#[test]
fn high_tier_a_function_that_waits_declines() {
    assert_eq!(
        batched_loop_count(program(
            "",
            "function entrypoint() -> Nothing",
            "wait sleep(1)\n  for (p in players) {\n    acc = acc + p.x + p.y\n  }"
        )),
        0
    );
}
