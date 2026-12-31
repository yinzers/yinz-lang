mod support;

use std::collections::{HashMap, HashSet};

use support::{
    assert_same_run, at_both_optimization_levels, build_source,
    build_source_keeping_all_overflow_checks, run_built, Built,
};

const UNROLL_COUNT_KEY: &str = "llvm.loop.unroll.count";
const SOA_PHYSICS_LARGE: &str = include_str!("../benches/sweep/yinz/soa_physics_large.ynz");

struct IrBlock {
    lines: Vec<String>,
}

fn blocks_of_entrypoint_module(ir_text: &str) -> HashMap<String, IrBlock> {
    let mut blocks: HashMap<String, IrBlock> = HashMap::new();
    let mut current: Option<String> = None;
    for line in ir_text.lines() {
        if line.starts_with("define ") {
            current = None;
        }
        let is_label = !line.starts_with(' ')
            && !line.starts_with(';')
            && line.contains(':')
            && !line.starts_with('!')
            && !line.starts_with("define")
            && !line.starts_with("declare");
        if is_label {
            let label = line.split(':').next().unwrap_or_default().to_string();
            blocks.insert(label.clone(), IrBlock { lines: Vec::new() });
            current = Some(label);
        } else if let Some(label) = &current {
            if let Some(block) = blocks.get_mut(label) {
                block.lines.push(line.trim().to_string());
            }
        }
    }
    blocks
}

fn labels_named_by(line: &str) -> Vec<String> {
    line.split("label %")
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|character| {
                    character.is_alphanumeric() || matches!(character, '_' | '.' | '-')
                })
                .collect()
        })
        .collect()
}

fn unroll_metadata_ids(ir_text: &str) -> HashSet<String> {
    let count_nodes: HashSet<String> = ir_text
        .lines()
        .filter(|line| line.contains(UNROLL_COUNT_KEY))
        .filter_map(|line| line.split(" = ").next().map(str::to_string))
        .collect();
    ir_text
        .lines()
        .filter(|line| line.contains("distinct !{"))
        .filter(|line| {
            count_nodes.iter().any(|node| {
                line.contains(&format!("{node}}}")) || line.contains(&format!("{node},"))
            })
        })
        .filter_map(|line| line.split(" = ").next().map(str::to_string))
        .collect()
}

struct MarkedLoop {
    header: String,
    back_edge_block: String,
}

fn marked_loops(ir_text: &str, blocks: &HashMap<String, IrBlock>) -> Vec<MarkedLoop> {
    let marked_ids = unroll_metadata_ids(ir_text);
    let mut found = Vec::new();
    for (label, block) in blocks {
        for line in &block.lines {
            let is_marked_back_edge = line.starts_with("br label")
                && marked_ids
                    .iter()
                    .any(|id| line.ends_with(&format!(", !llvm.loop {id}")));
            if is_marked_back_edge {
                found.push(MarkedLoop {
                    header: labels_named_by(line).remove(0),
                    back_edge_block: label.clone(),
                });
            }
        }
    }
    found
}

fn blocks_of_loop(marked: &MarkedLoop, blocks: &HashMap<String, IrBlock>) -> HashSet<String> {
    let mut predecessors: HashMap<&str, Vec<&str>> = HashMap::new();
    for (label, block) in blocks {
        let Some(terminator) = block.lines.last() else {
            continue;
        };
        for successor in labels_named_by(terminator) {
            if let Some((known, _)) = blocks.get_key_value(&successor) {
                predecessors.entry(known.as_str()).or_default().push(label);
            }
        }
    }
    let mut in_loop: HashSet<String> = HashSet::from([marked.header.clone()]);
    let mut pending = vec![marked.back_edge_block.clone()];
    while let Some(label) = pending.pop() {
        if !in_loop.insert(label.clone()) {
            continue;
        }
        for predecessor in predecessors.get(label.as_str()).into_iter().flatten() {
            pending.push((*predecessor).to_string());
        }
    }
    in_loop
}

fn callee_of(line: &str) -> Option<String> {
    let call_start = line.find("call ")?;
    let after_call = &line[call_start..];
    let at = after_call.find('@')?;
    Some(
        after_call[at + 1..]
            .chars()
            .take_while(|character| *character != '(')
            .collect(),
    )
}

fn calls_that_stay_in_loop(marked: &MarkedLoop, blocks: &HashMap<String, IrBlock>) -> Vec<String> {
    let mut calls = Vec::new();
    for label in blocks_of_loop(marked, blocks) {
        for line in &blocks[&label].lines {
            if let Some(callee) = callee_of(line) {
                let is_allowed = callee.starts_with("llvm.") || callee.starts_with("ynz_panic_");
                if !is_allowed {
                    calls.push(callee);
                }
            }
        }
    }
    calls
}

fn mark_count_and_calls_in_marked_loops(built: &Built) -> (usize, Vec<String>) {
    let ir_text = std::fs::read_to_string(&built.ir).expect("read emitted IR");
    let blocks = blocks_of_entrypoint_module(&ir_text);
    let loops = marked_loops(&ir_text, &blocks);
    let calls = loops
        .iter()
        .flat_map(|marked| calls_that_stay_in_loop(marked, &blocks))
        .collect();
    (loops.len(), calls)
}

fn players_program(loop_text: &str) -> String {
    format!(
        "shape Player {{
  x: Int
  y: Int
  name: String
}}

function entrypoint() -> Nothing {{
  let players: Array<Player> = [{{ x: 1, y: 2, name: `a` }}, {{ x: 3, y: 4, name: `b` }}]
  let values: Array<Int> = [3, 1, 4]
  let acc: Int = 0
  {loop_text}
  print(acc.toString())
}}
"
    )
}

macro_rules! loop_is_marked_and_holds_no_call {
    ($name:ident, $loop_text:expr) => {
        #[test]
        fn $name() {
            let built = build_source(&players_program($loop_text), stringify!($name), true);
            let (marks, calls) = mark_count_and_calls_in_marked_loops(&built);
            assert_eq!(marks, 1, "the loop must carry the two-turns mark");
            assert!(
                calls.is_empty(),
                "the marked loop still holds calls {calls:?}: the typeck rule approved a loop that codegen lowers to a call; fix the rule's list of loop shapes, do not loosen this check"
            );
        }
    };
}

macro_rules! loop_carries_no_mark {
    ($name:ident, $program:expr) => {
        #[test]
        fn $name() {
            let built = build_source($program, stringify!($name), true);
            let (marks, _) = mark_count_and_calls_in_marked_loops(&built);
            assert_eq!(marks, 0, "a loop the rule declines must carry no mark");
        }
    };
}

loop_is_marked_and_holds_no_call!(
    medium_tier_a_for_loop_over_shapes_is_marked_and_holds_no_call,
    "for (p in players) {\n    acc = acc + p.x + p.y\n  }"
);
loop_is_marked_and_holds_no_call!(
    medium_tier_a_for_loop_over_shapes_with_a_condition_is_marked_and_holds_no_call,
    "for (p in players) {\n    if (p.x > 1) {\n      acc = acc + p.y\n    }\n  }"
);
loop_is_marked_and_holds_no_call!(
    medium_tier_a_while_loop_reading_the_length_of_a_text_is_marked_and_holds_no_call,
    "let word: String = `abc`\n  let i: Int = 0\n  while (i < 1000) {\n    acc = acc + word.count() + values[i % 3]\n    i = i + 1\n  }"
);
loop_is_marked_and_holds_no_call!(
    medium_tier_a_while_loop_with_a_list_read_is_marked_and_holds_no_call,
    "let i: Int = 0\n  while (i < 1000) {\n    acc = acc + values[i % 3] * (i % 7 + 1) + values.count()\n    i = i + 1\n  }"
);
loop_is_marked_and_holds_no_call!(
    medium_tier_a_range_loop_is_marked_and_holds_no_call,
    "for (i in range(0, 1000)) {\n    acc = acc + values[i % 3]\n  }"
);
loop_is_marked_and_holds_no_call!(
    medium_tier_a_float_loop_is_marked_and_holds_no_call,
    "let total: Float = 0.5\n  for (p in players) {\n    total = total + total\n  }\n  acc = 1"
);

loop_carries_no_mark!(
    medium_tier_a_loop_that_only_does_arithmetic_carries_no_mark,
    &players_program("for (i in range(0, 1000)) {\n    acc = acc + i % 7\n  }")
);
loop_carries_no_mark!(
    medium_tier_a_range_loop_of_eight_turns_carries_no_mark,
    &players_program("for (i in range(0, 8)) {\n    acc = acc + values[i % 3]\n  }")
);
loop_carries_no_mark!(
    medium_tier_a_loop_with_a_call_carries_no_mark,
    &players_program("for (p in players) {\n    acc = acc + p.name.toUpperCase().count()\n  }")
);
loop_carries_no_mark!(
    medium_tier_a_loop_checked_once_after_the_loop_carries_no_mark,
    SOA_PHYSICS_LARGE
);
loop_carries_no_mark!(
    medium_tier_a_loop_in_a_function_that_waits_carries_no_mark,
    &players_program("wait sleep(1)\n  for (p in players) {\n    acc = acc + p.x + p.y\n  }")
);

fn numbers_program(elements: &[&str], starting_accumulator: &str) -> String {
    format!(
        "function entrypoint() -> Nothing {{
  let values: Array<Int> = [{}]
  values.add(0)
  let acc: Int = {starting_accumulator}
  for (v in values) {{
    acc = acc + v
  }}
  print(acc.toString())
}}
",
        elements.join(", ")
    )
}

fn assert_same_output_with_and_without_the_mark(label: &str, program: &str) {
    at_both_optimization_levels(|no_optimize| {
        let marked = build_source(program, label, no_optimize);
        let unmarked = build_source_keeping_all_overflow_checks(program, label, no_optimize);
        if no_optimize {
            assert_eq!(
                mark_count_and_calls_in_marked_loops(&marked).0,
                1,
                "{label}: the marked build must carry the mark"
            );
            assert_eq!(
                mark_count_and_calls_in_marked_loops(&unmarked).0,
                0,
                "{label}: --keep-all-overflow-checks must carry no mark"
            );
        }
        assert_same_run(label, &run_built(&marked), &run_built(&unmarked));
    });
}

#[test]
fn high_tier_an_empty_list_prints_the_same_with_the_mark() {
    assert_same_output_with_and_without_the_mark("empty list", &numbers_program(&[], "7"));
}

#[test]
fn high_tier_a_list_of_one_prints_the_same_with_the_mark() {
    assert_same_output_with_and_without_the_mark("one element", &numbers_program(&["5"], "7"));
}

#[test]
fn high_tier_a_list_of_three_prints_the_same_with_the_mark() {
    assert_same_output_with_and_without_the_mark(
        "three elements",
        &numbers_program(&["5", "6", "7"], "7"),
    );
}

#[test]
fn high_tier_an_overflow_on_an_odd_turn_fails_with_the_same_message_and_place() {
    assert_same_output_with_and_without_the_mark(
        "overflow on an odd turn",
        &numbers_program(&["0", "9223372036854775807", "1", "2", "3"], "0"),
    );
}

#[test]
fn high_tier_an_overflow_on_an_even_turn_fails_with_the_same_message_and_place() {
    assert_same_output_with_and_without_the_mark(
        "overflow on an even turn",
        &numbers_program(&["9223372036854775807", "1", "2", "3"], "0"),
    );
}

#[test]
fn medium_tier_the_optimizer_runs_the_marked_loop_two_turns_at_a_time() {
    let program = numbers_program(&["1", "2", "3", "4", "5"], "0");
    let marked = build_source(&program, "unrolled", false);
    let unmarked = build_source_keeping_all_overflow_checks(&program, "not unrolled", false);
    let additions = |built: &Built| {
        std::fs::read_to_string(&built.ir)
            .expect("read emitted IR")
            .matches("call { i64, i1 } @llvm.sadd.with.overflow")
            .count()
    };
    assert!(
        additions(&marked) > additions(&unmarked),
        "the marked loop must hold more copies of its checked addition than the unmarked one; the optimizer ignored the mark"
    );
}
