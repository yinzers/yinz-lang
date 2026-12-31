mod support;

use support::{
    assert_source_balanced_and_asan_clean, build_source, ir_allocas_outside_entry, ir_call_count,
};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::static_key_map::promoted_static_key_maps_of_function;
use ynz_typeck::static_key_map_rewrite::{apply_rewrites, shape_rewrite_of};

const SINGLE_MAP_PROGRAM: &str = "function entrypoint() -> Nothing {
  let scores: Map<String, Int> = { `alice`: 90, `bob`: 85, `carol`: 78 }
  let total: Int = 0
  for (rep in range(0, 10)) {
    total = total + scores[`alice`].or(0) + scores.get(`carol`).or(0) + (rep % 3)
    if (rep % 4 == 0) {
      scores[`bob`] = rep
    }
    scores.set(`alice`, scores[`alice`].or(0) + 1)
  }
  print(total)
  print(scores[`bob`].or(0))
  print(scores[`alice`].or(0))
}
";

const SINGLE_MAP_OUTPUT: &str = "1734\n8\n100\n";

const MIXED_PROGRAM: &str = "function sum(limit: Int) -> Int {
  let tally: Map<String, Int> = { `even`: 0, `odd`: 0 }
  for (index in range(0, limit)) {
    if (index % 2 == 0) {
      tally[`even`] = tally[`even`].or(0) + index
    }
    if (index % 2 == 1) {
      tally.set(`odd`, tally.get(`odd`).or(0) + index)
    }
    if (index == 7) {
      return tally[`even`].or(0) * 100 + tally[`odd`].or(0)
    }
  }
  return tally[`even`].or(0) - tally[`odd`].or(0)
}

function entrypoint() -> Nothing {
  print(sum(5))
  print(sum(20))
  let ratios: Map<String, Float> = { `half`: 0.5, `quarter`: 0.25 }
  ratios[`half`] = ratios[`half`].or(0.0) + ratios.get(`quarter`).or(0.0)
  print(ratios[`half`].or(0.0))
  let flags: Map<String, Boolean> = { `ready`: false, `done`: true }
  flags[`ready`] = true
  print(flags[`ready`].or(false))
  print(flags.get(`done`).or(false))
  let words: Array<Int> = [1]
  words.add(2)
  print(words.count())
  let turn: Int = 0
  while (turn < 3) {
    let inner: Map<String, Int> = { `value`: turn * 10 }
    inner[`value`] = inner[`value`].or(0) + 1
    print(`inner ${inner[`value`].or(0)}`)
    turn = turn + 1
  }
  let shadow: Map<String, Int> = { `a`: 1 }
  if (turn == 3) {
    let shadow: Map<String, Int> = { `a`: 2, `b`: 3 }
    print(shadow.count())
  }
  print(shadow[`a`].or(0))
}
";

const MIXED_OUTPUT: &str = "2\n1216\n0.75\ntrue\ntrue\n2\ninner 1\ninner 11\ninner 21\n2\n1\n";

fn map_constructions_in_ir(program: &str, label: &str) -> usize {
    let built = build_source(program, label, true);
    let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
    ir_call_count(&ir, "ynz_map_new")
}

#[test]
fn medium_a_map_used_only_through_its_literal_keys_is_never_built_on_the_heap() {
    let built = build_source(SINGLE_MAP_PROGRAM, "static_key_map_ir", true);
    let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
    assert_eq!(ir_call_count(&ir, "ynz_map_new"), 0, "no heap map");
    assert_eq!(
        ir_call_count(&ir, "ynz_map_val_get_maybe"),
        0,
        "no lookup by key"
    );
    assert!(
        ir_allocas_outside_entry(&ir).is_empty(),
        "the slots must not grow the stack outside the entry block: {:?}",
        ir_allocas_outside_entry(&ir)
    );
}

#[test]
fn medium_promoted_maps_print_what_the_maps_printed_and_balance_every_allocation() {
    assert_source_balanced_and_asan_clean("static_key_map_mixed", MIXED_PROGRAM, MIXED_OUTPUT);
}

fn assert_prints_single_map_output_at_both_levels(program: &str, label: &str) {
    for no_optimize in [false, true] {
        let built = build_source(program, label, no_optimize);
        let run = support::run_built_with_env(&built, &[]);
        assert_eq!(run.exit_code, 0, "stderr: {}", run.stderr);
        assert_eq!(run.stdout, SINGLE_MAP_OUTPUT, "no_optimize={no_optimize}");
    }
}

#[test]
fn medium_one_promoted_map_prints_the_hand_computed_values_at_both_levels() {
    assert_prints_single_map_output_at_both_levels(SINGLE_MAP_PROGRAM, "static_key_map_single");
}

macro_rules! map_kept_as_map_cases {
    ($($case_name:ident => $program:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert!(
                map_constructions_in_ir($program, stringify!($case_name)) > 0,
                "this map is used where a shape cannot follow, so it must stay a heap `Map`"
            );
        }
    )+ };
}

map_kept_as_map_cases! {
    medium_a_map_read_with_a_variable_key_is_not_promoted => "function entrypoint() -> Nothing {
  let scores: Map<String, Int> = { `alice`: 90 }
  let key = `alice`
  print(scores[key].or(0))
}
";
    medium_a_map_that_grows_is_not_promoted => "function entrypoint() -> Nothing {
  let scores: Map<String, Int> = { `alice`: 90 }
  scores[`bob`] = 1
  print(scores[`bob`].or(0))
}
";
    medium_a_map_that_is_counted_is_not_promoted => "function entrypoint() -> Nothing {
  let scores: Map<String, Int> = { `alice`: 90 }
  print(scores.count())
}
";
}

#[test]
fn medium_the_shape_the_lint_suggests_prints_the_same_values_without_a_map() {
    let mut db = CompilerDb::default();
    let file = SourceFile::new(
        &db,
        "static_keys.ynz".to_string(),
        SINGLE_MAP_PROGRAM.to_string(),
    );
    db.register_source(file);
    let parse = ynz_parser::parse_query(&db, file);
    let function = parse
        .module
        .items
        .iter()
        .find_map(|item| match item {
            ynz_ast::nodes::Item::Function(function) => Some(function),
            _ => None,
        })
        .expect("the program has a function");
    let promoted = promoted_static_key_maps_of_function(function);
    assert_eq!(promoted.len(), 1);
    let rewrite = shape_rewrite_of(SINGLE_MAP_PROGRAM, &promoted[0]).expect("a rewrite exists");
    let rewritten = apply_rewrites(SINGLE_MAP_PROGRAM, &rewrite.edits);
    assert!(rewritten.contains("let scores: Scores = { alice: 90, bob: 85, carol: 78 }"));
    assert_prints_single_map_output_at_both_levels(&rewritten, "static_key_map_shape");
}
