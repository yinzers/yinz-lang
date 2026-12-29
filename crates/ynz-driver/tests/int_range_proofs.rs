mod support;

use support::{
    at_both_optimization_levels, build_source, build_source_keeping_all_overflow_checks,
    check_named_cases, named_case, run_built, Built, RunOutput,
};

const COUNTED_LOOP_ACCUMULATOR: &str = "
function entrypoint() -> Nothing {
  let reps: Int = 1000
  let i: Int = 0
  let acc: Int = 0
  while (i < reps) {
    acc = acc + (i % 7) + 1
    i = i + 1
  }
  print(acc.toString())
}
";

const RUNTIME_TRIP_COUNT: &str = "
function total(reps: Int) -> Int {
  let i: Int = 0
  let acc: Int = 0
  while (i < reps) {
    acc = acc + (i % 7) + 1
    i = i + 1
  }
  return acc
}

function entrypoint() -> Nothing {
  print(total(1000).toString())
}
";

const CALL_RESULT_PLUS_ONE: &str = "
function biggest() -> Int {
  return 9223372036854775807
}

function entrypoint() -> Nothing {
  let value = biggest()
  print((value + 1).toString())
}
";

const OVERFLOW_ON_THE_FINAL_CONDITION_CHECK: &str = "
function entrypoint() -> Nothing {
  let i: Int = 0
  let acc: Int = 0
  while (acc + 2 > 0 && i < 2) {
    acc = acc + 4611686018427387903
    i = i + 1
  }
  print(acc.toString())
}
";

fn overflow_check_calls(built: &Built) -> usize {
    std::fs::read_to_string(&built.ir)
        .expect("read emitted IR")
        .lines()
        .filter(|line| line.contains("call") && line.contains("with.overflow"))
        .count()
}

fn without_temporary_directory(stderr: &str) -> String {
    stderr
        .split_inclusive(char::is_whitespace)
        .map(|word| match word.find("program.ynz") {
            Some(position) => word[position..].to_string(),
            None => word.to_string(),
        })
        .collect()
}

fn assert_same_run(label: &str, pruned: &RunOutput, kept: &RunOutput) {
    assert_eq!(pruned.stdout, kept.stdout, "{label}: stdout differs");
    assert_eq!(
        without_temporary_directory(&pruned.stderr),
        without_temporary_directory(&kept.stderr),
        "{label}: stderr differs"
    );
    assert_eq!(
        pruned.exit_code, kept.exit_code,
        "{label}: exit code differs"
    );
}

fn check_program(label: &str, program: &str, expected_stdout: &str, removed_checks: usize) {
    at_both_optimization_levels(|no_optimize| {
        let pruned_build = build_source(program, label, no_optimize);
        let kept_build = build_source_keeping_all_overflow_checks(program, label, no_optimize);
        let pruned = run_built(&pruned_build);
        let kept = run_built(&kept_build);
        assert_same_run(label, &pruned, &kept);
        assert_eq!(
            pruned.stdout, expected_stdout,
            "{label} (no_optimize={no_optimize}): stderr:\n{}",
            pruned.stderr
        );
        if no_optimize {
            let pruned_calls = overflow_check_calls(&pruned_build);
            let kept_calls = overflow_check_calls(&kept_build);
            assert_eq!(
                kept_calls - pruned_calls,
                removed_checks,
                "{label}: checks removed (kept build has {kept_calls}, pruned has {pruned_calls})"
            );
        }
    });
}

fn check_program_fails_loudly(label: &str, program: &str, remaining_checks: usize) {
    at_both_optimization_levels(|no_optimize| {
        let pruned_build = build_source(program, label, no_optimize);
        let kept_build = build_source_keeping_all_overflow_checks(program, label, no_optimize);
        let pruned = run_built(&pruned_build);
        let kept = run_built(&kept_build);
        assert_same_run(label, &pruned, &kept);
        assert_ne!(
            pruned.exit_code, 0,
            "{label}: must fail, printed {}",
            pruned.stdout
        );
        assert!(
            pruned.stderr.contains("Int overflow in '+'"),
            "{label}: stderr was {}",
            pruned.stderr
        );
        if no_optimize {
            assert!(
                overflow_check_calls(&pruned_build) >= remaining_checks,
                "{label}: the add that can overflow must keep its check"
            );
        }
    });
}

#[test]
fn high_tier_a_counted_loop_accumulator_loses_both_adds_and_prints_the_same_as_the_checked_build() {
    check_program(
        "counted loop accumulator",
        COUNTED_LOOP_ACCUMULATOR,
        "3997\n",
        3,
    );
}

#[test]
fn high_tier_a_runtime_trip_count_keeps_the_accumulator_checks_and_loses_only_the_counter_check() {
    check_program("runtime trip count", RUNTIME_TRIP_COUNT, "3997\n", 1);
}

#[test]
fn high_tier_an_add_on_a_call_result_that_can_reach_int_max_still_fails_loudly() {
    check_program_fails_loudly("call result plus one", CALL_RESULT_PLUS_ONE, 1);
}

#[test]
fn high_tier_an_add_in_a_while_condition_that_overflows_on_the_final_check_still_fails_loudly() {
    check_program_fails_loudly(
        "overflow on the final condition check",
        OVERFLOW_ON_THE_FINAL_CONDITION_CHECK,
        1,
    );
}

#[test]
fn high_tier_proof_boundaries_at_int_max_hold_exactly_where_the_sum_fits() {
    let accumulate = |label: &str, repetitions: u32| {
        format!(
            "
function entrypoint() -> Nothing {{
  let acc: Int = 0
  for (step in range(0, {repetitions})) {{
    acc = acc + 3074457345618258602
  }}
  print(acc.toString())
}}
"
        )
        .replace("LABEL", label)
    };
    let exactly_fits = accumulate("fits", 3);
    let one_past = accumulate("one past", 4);
    let counter_at_the_edge = "
function entrypoint() -> Nothing {
  let counter: Int = 9223372036854775806
  while (counter < 9223372036854775807) {
    counter = counter + 1
  }
  print(counter.toString())
}
";
    let counting_down = "
function entrypoint() -> Nothing {
  let acc: Int = 0
  for (step in range(0, 5)) {
    acc = acc - 10
  }
  print(acc.toString())
}
";
    let guarded_parameter = "
function squarePlusOne(n: Int) -> Int {
  if (n > 0) {
    if (n < 1000) {
      return n * n + 1
    }
  }
  return 0
}

function entrypoint() -> Nothing {
  print(squarePlusOne(30).toString())
}
";
    check_named_cases(vec![
        named_case("the sum exactly at Int.max is proven", {
            let program = exactly_fits.clone();
            move || check_program("sum at max", &program, "9223372036854775806\n", 1)
        }),
        named_case("one repetition past Int.max keeps its check and panics", {
            let program = one_past.clone();
            move || check_program_fails_loudly("one past max", &program, 1)
        }),
        named_case("a counter stopping one below Int.max is proven", {
            let program = counter_at_the_edge.to_string();
            move || check_program("counter at the edge", &program, "9223372036854775807\n", 1)
        }),
        named_case("a counted subtraction is proven", {
            let program = counting_down.to_string();
            move || check_program("counting down", &program, "-50\n", 1)
        }),
        named_case(
            "a guarded parameter proves the arithmetic under the guard",
            {
                let program = guarded_parameter.to_string();
                move || check_program("guarded parameter", &program, "901\n", 2)
            },
        ),
    ]);
}
