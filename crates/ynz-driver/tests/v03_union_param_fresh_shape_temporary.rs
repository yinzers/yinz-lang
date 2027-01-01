mod support;

use support::{
    assert_heap_balanced, assert_strings_balanced, at_both_optimization_levels, build_source,
    run_counted,
};

const FIGURES: &str = "shape Circle {
  label: String
}
shape Square {
  side: Int
}
shape Figure = Circle or Square
function make() -> Circle {
  let c: Circle = { label: `round` }
  return c
}
";

const BIG_FIGURES: &str = "shape Big {
  n: Int
  f: Float
  label: String
  rows: Array<String>
  table: Map<String, Int>
}
shape Square {
  side: Int
}
shape Figure = Big or Square
function make() -> Big {
  let b: Big = { n: 1, f: 2.5, label: `round`, rows: [`a`, `b`], table: { `k`: 1 } }
  return b
}
function describe(share f: Figure) -> Int {
  when (f) {
    is Big => {
      return f.label.count() + f.rows.count() + f.table.count()
    }
    is Square => {
      return f.side
    }
  }
  return 0
}
";

fn assert_program_prints_and_balances(label: &str, program: &str, expected_stdout: &str) {
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, label, no_optimize);
        let (run, counters) = run_counted(&built);
        assert_eq!(
            run.exit_code, 0,
            "{label} (no_optimize={no_optimize}): {}",
            run.stderr
        );
        assert_eq!(
            run.stdout, expected_stdout,
            "{label} (no_optimize={no_optimize})"
        );
        assert_heap_balanced_when_it_allocates(label, &counters, no_optimize);
        assert_strings_balanced(label, &counters, no_optimize);
    });
}

fn assert_heap_balanced_when_it_allocates(
    label: &str,
    counters: &support::Counters,
    no_optimize: bool,
) {
    if counters.alloc > 0 {
        assert_heap_balanced(label, counters, no_optimize);
    }
}

macro_rules! fresh_shape_union_parameter_case {
    ($($case_name:ident, $figures:expr, $body:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            let program = format!("{}{}", $figures, $body);
            assert_program_prints_and_balances(stringify!($case_name), &program, $expected_stdout);
        }
    )+ };
}

fresh_shape_union_parameter_case! {
    high_tier_leak_per_call_when_a_call_result_is_passed_to_a_share_union_parameter, FIGURES, "function noop(share f: Figure) -> Nothing {
  print(`x`)
}
function entrypoint() -> Nothing {
  noop(make())
}
", "x\n";
    high_tier_leak_per_call_when_a_call_result_is_passed_to_a_by_value_union_parameter, FIGURES, "function noop(f: Figure) -> Nothing {
  print(`x`)
}
function entrypoint() -> Nothing {
  noop(make())
}
", "x\n";
    high_tier_leak_of_every_field_when_a_call_result_with_int_float_string_array_and_map_fields_is_passed_to_a_union_parameter, BIG_FIGURES, "function describeBare(f: Figure) -> Int {
  return describe(f)
}
function entrypoint() -> Nothing {
  print(describe(make()).toString())
  print(describeBare(make()).toString())
}
", "8\n8\n";
    high_tier_let_bound_call_result_passed_to_a_union_parameter_stays_balanced, FIGURES, "function noop(share f: Figure) -> Nothing {
  print(`x`)
}
function entrypoint() -> Nothing {
  let u: Figure = make()
  noop(u)
}
", "x\n";
    high_tier_call_result_passed_to_a_plain_shape_parameter_stays_balanced, FIGURES, "function noop(share f: Circle) -> Nothing {
  print(`x`)
}
function entrypoint() -> Nothing {
  noop(make())
}
", "x\n";
}
