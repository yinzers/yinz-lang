use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{check_query, int_range_query};

const SOA_ELEMENT_COUNT: usize = 70;

fn players_program(extra_functions: &str, element_count: usize, loop_text: &str) -> String {
    let elements: Vec<String> = (0..element_count)
        .map(|position| format!("    {{ x: {position}, y: 1, name: `p` }}"))
        .collect();
    format!(
        "shape Player {{
  x: Int
  y: Int
  name: String
}}

{extra_functions}
function entrypoint() -> Nothing {{
  let players: Array<Player> = [
{}
  ]
  let values: Array<Int> = [1, 2, 3]
  let acc: Int = 0
  let limit: Int = 0
  {loop_text}
  print(acc.toString())
}}
",
        elements.join(",\n")
    )
}

fn unrolled_loop_starts(source_text: &str) -> Vec<usize> {
    let mut db = CompilerDb::default();
    let source = SourceFile::new(&db, "program.ynz".to_string(), source_text.to_string());
    db.register_source(source);
    let checked = check_query(&db, source);
    assert!(
        !checked.diagnostics.has_errors(),
        "the program must compile clean; got: {:#?}\n{source_text}",
        checked.diagnostics
    );
    int_range_query(&db, source)
        .unrolled_loops_in_source_order()
        .iter()
        .map(|unrolled| unrolled.header_start)
        .collect()
}

fn hinted_loop_count(source_text: &str) -> usize {
    unrolled_loop_starts(source_text).len()
}

fn in_entrypoint(loop_text: &str) -> String {
    players_program("", 8, loop_text)
}

macro_rules! loop_is_hinted {
    ($name:ident, $loop_text:expr) => {
        #[test]
        fn $name() {
            assert_eq!(hinted_loop_count(&in_entrypoint($loop_text)), 1);
        }
    };
}

macro_rules! loop_is_left_alone {
    ($name:ident, $program:expr) => {
        #[test]
        fn $name() {
            assert_eq!(hinted_loop_count(&$program), 0);
        }
    };
}

loop_is_hinted!(
    medium_tier_a_for_loop_over_a_list_of_shapes_that_sums_fields_is_hinted,
    "for (p in players) {\n    acc = acc + p.x + p.y\n  }"
);
loop_is_hinted!(
    medium_tier_a_while_loop_with_a_list_read_and_a_count_is_hinted,
    "let i: Int = 0\n  while (i < 1000) {\n    acc = acc + values[i % 3] * (i % 7 + 1) + values.count()\n    i = i + 1\n  }"
);
loop_is_hinted!(
    medium_tier_a_range_loop_of_thirty_three_turns_is_hinted,
    "for (i in range(0, 33)) {\n    acc = acc + values[i % 3]\n  }"
);
loop_is_hinted!(
    medium_tier_a_loop_with_an_if_and_a_let_is_hinted,
    "for (p in players) {\n    let doubled: Int = p.x * 2\n    if (doubled > 4) {\n      acc = acc + doubled\n    }\n  }"
);
loop_is_hinted!(
    medium_tier_a_loop_over_a_list_of_shapes_that_leaves_the_text_field_unread_is_hinted,
    "for (p in players) {\n    acc = acc + p.x\n  }"
);

loop_is_left_alone!(
    medium_tier_a_range_loop_that_only_adds_up_its_counter_is_left_alone,
    in_entrypoint("for (i in range(0, 1000)) {\n    acc = acc + i\n  }")
);
loop_is_left_alone!(
    medium_tier_a_while_loop_that_only_does_arithmetic_is_left_alone,
    in_entrypoint(
        "let i: Int = 0\n  while (i < 1000) {\n    acc = acc + i % 7 + 1\n    i = i + 1\n  }"
    )
);
loop_is_left_alone!(
    medium_tier_a_range_loop_of_thirty_two_turns_is_left_alone,
    in_entrypoint("for (i in range(0, 32)) {\n    acc = acc + values[i % 3]\n  }")
);
loop_is_left_alone!(
    medium_tier_a_while_loop_known_to_run_eight_times_is_left_alone,
    in_entrypoint(
        "let i: Int = 0\n  while (i < 8) {\n    acc = acc + values[i % 3]\n    i = i + 1\n  }"
    )
);
loop_is_left_alone!(
    medium_tier_a_loop_with_a_call_in_its_body_is_left_alone,
    players_program(
        "function twice(n: Int) -> Int {\n  return n\n}\n",
        8,
        "for (p in players) {\n    acc = acc + twice(p.x)\n  }"
    )
);
loop_is_left_alone!(
    medium_tier_a_loop_that_makes_a_text_is_left_alone,
    in_entrypoint("for (p in players) {\n    acc = acc + p.name.toUpperCase().count()\n  }")
);
loop_is_left_alone!(
    medium_tier_a_loop_that_copies_a_text_field_is_left_alone,
    in_entrypoint(
        "for (p in players) {\n    let copied: String = p.name\n    acc = acc + p.x\n  }"
    )
);
loop_is_left_alone!(
    medium_tier_a_loop_that_writes_into_a_list_is_left_alone,
    in_entrypoint("for (p in players) {\n    values[0] = p.x\n  }")
);
loop_is_left_alone!(
    medium_tier_a_loop_that_writes_a_field_is_left_alone,
    in_entrypoint("for (p in players) {\n    p.x = acc\n  }")
);
loop_is_left_alone!(
    medium_tier_a_loop_that_returns_early_is_left_alone,
    players_program(
        "function first_big(players: Array<Player>) -> Int {\n  for (p in players) {\n    if (p.x > 3) {\n      return p.x\n    }\n  }\n  return 0\n}\n",
        8,
        "acc = first_big(players)"
    )
);
loop_is_left_alone!(
    medium_tier_a_loop_that_builds_a_shape_is_left_alone,
    in_entrypoint("for (i in range(0, limit)) {\n    let made: Player = { x: i, y: 1, name: `q` }\n    acc = acc + made.x\n  }")
);
loop_is_left_alone!(
    medium_tier_a_loop_over_a_list_of_text_is_left_alone,
    in_entrypoint(
        "let names: Array<String> = [`a`, `b`]\n  for (name in names) {\n    acc = acc + 1\n  }"
    )
);
loop_is_left_alone!(
    medium_tier_a_loop_over_a_text_is_left_alone,
    in_entrypoint("let word: String = `abc`\n  for (letter in word) {\n    acc = acc + 1\n  }")
);
loop_is_left_alone!(
    medium_tier_a_loop_over_a_fixed_size_list_is_left_alone,
    in_entrypoint(
        "let three: Fixed<Int> = [1, 2, 3]\n  for (v in three) {\n    acc = acc + v\n  }"
    )
);
loop_is_left_alone!(
    medium_tier_a_loop_over_a_list_checked_once_after_the_loop_is_left_alone,
    players_program(
        "",
        SOA_ELEMENT_COUNT,
        "for (p in players) {\n    acc = acc + p.x + p.y\n  }"
    )
);
loop_is_left_alone!(
    medium_tier_a_function_that_waits_is_left_alone,
    in_entrypoint("wait sleep(1)\n  for (p in players) {\n    acc = acc + p.x + p.y\n  }")
);

#[test]
fn medium_tier_only_the_inner_loop_of_a_nest_is_hinted() {
    let nested = in_entrypoint(
        "for (p in players) {\n    for (q in players) {\n      acc = acc + q.x\n    }\n  }",
    );
    let inner_loop_start = nested.find("for (q in").expect("inner loop text");
    assert_eq!(unrolled_loop_starts(&nested), vec![inner_loop_start]);
}

#[test]
fn medium_tier_a_while_loop_whose_limit_is_a_let_of_twenty_is_left_alone() {
    let program = in_entrypoint(
        "let n: Int = 20\n  let i: Int = 0\n  while (i < n) {\n    acc = acc + values[i % 3]\n    i = i + 1\n  }",
    );
    assert_eq!(hinted_loop_count(&program), 0);
}
