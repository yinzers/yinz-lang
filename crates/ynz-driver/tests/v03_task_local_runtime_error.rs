//! A runtime error (division by zero, overflow) inside a `background` task or a CPU group member
//! ends only that task: the other task finishes, the waiter sees the failure, and stdout is
//! flushed. Outside any task the program still stops with the `RUNTIME ERROR` text, after
//! flushing what it printed.

mod support;

use support::{at_both_optimization_levels, build_asan, build_source, run_asan_binary, run_built};

/// The two runtime errors, each as the expression that raises it from `total` (4950 at that
/// point) and `seed` (the argument the program passes in).
struct RuntimeError {
    name: &'static str,
    raising_expression: &'static str,
    seed: &'static str,
    message_start: &'static str,
}

const DIVISION_BY_ZERO: RuntimeError = RuntimeError {
    name: "division by zero",
    raising_expression: "total / seed",
    seed: "0",
    message_start: "division by zero (Int) at ",
};

const OVERFLOW: RuntimeError = RuntimeError {
    name: "overflow",
    raising_expression: "total + seed",
    seed: "9223372036854775807",
    message_start: "Int overflow in '+' at ",
};

const CRUNCH: &str = "
function crunch(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 100) {
    total = total + i
    i = i + 1
  }
  let broken = RAISING_EXPRESSION
  return broken
}

function combine(seed: Int) -> Int {
  let low = crunch(seed)
  let high = crunch(4)
  return low + high
}
";

const SIBLING_AND_WAITER: &str = "
function sibling(lend gate: Channel<Int>) -> Int errors {
  let opened = gate.receive()
  print(`sibling finished`)
  return opened.or(0)
}

function entrypoint() -> Nothing {
  print(`start`)
  let gate: Channel<Int> = Channel<Int>(1)
  let other = background sibling(gate)
  let failing = background failingTask(SEED)
  let outcome = failing.receive()
  if (outcome.failed()) {
    print(`failed: true`)
    print(`message: ${outcome.message}`)
  }
  other.send(1)
  let done = other.receive()
  print(`sibling result: ${done.or(-1).toString()}`)
}
";

fn background_task_program(error: &RuntimeError) -> String {
    let failing_task = "
function failingTask(seed: Int) -> Int errors {
  wait sleep(10)
  let total = 4950
  let broken = RAISING_EXPRESSION
  return broken
}
";
    format!("{failing_task}{SIBLING_AND_WAITER}")
        .replace("RAISING_EXPRESSION", error.raising_expression)
        .replace("SEED", error.seed)
}

fn cpu_group_member_program(error: &RuntimeError) -> String {
    let failing_task = "
function failingTask(seed: Int) -> Int errors {
  wait sleep(10)
  let result = combine(seed)
  return result
}
";
    format!("{CRUNCH}{failing_task}{SIBLING_AND_WAITER}")
        .replace("RAISING_EXPRESSION", error.raising_expression)
        .replace("SEED", error.seed)
}

fn main_chain_program(error: &RuntimeError) -> String {
    let program = "
function breakIt(seed: Int) -> Int {
  let total = 4950
  let broken = RAISING_EXPRESSION
  return broken
}

function entrypoint() -> Nothing {
  print(`before`)
  let result = breakIt(SEED)
  print(result)
}
";
    program
        .replace("RAISING_EXPRESSION", error.raising_expression)
        .replace("SEED", error.seed)
}

fn main_cpu_group_program(error: &RuntimeError) -> String {
    let entry = "
function entrypoint() -> Nothing {
  print(`before`)
  let result = combine(SEED)
  print(result)
}
";
    format!("{CRUNCH}{entry}")
        .replace("RAISING_EXPRESSION", error.raising_expression)
        .replace("SEED", error.seed)
}

/// The waiter sees the failure, the sibling task still finishes, and the program exits 0.
fn assert_task_fails_alone(label: &str, program: &str, error: &RuntimeError) {
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, label, no_optimize);
        let runs = [
            ("plain", run_built(&built)),
            ("asan", run_asan_binary(&build_asan(&built))),
        ];
        for (how, run) in runs {
            let context = format!("{label} ({how}, no_optimize={no_optimize})");
            assert_eq!(run.exit_code, 0, "{context}: stderr:\n{}", run.stderr);
            assert!(
                run.stderr.starts_with(&format!(
                    "RUNTIME ERROR: {}",
                    error.message_start.trim_end_matches(" at ")
                )),
                "{context}: the failing site prints the RUNTIME ERROR text; stderr:\n{}",
                run.stderr
            );
            assert!(
                !run.stderr.contains("Sanitizer"),
                "{context}: sanitizer report:\n{}",
                run.stderr
            );
            let lines: Vec<&str> = run.stdout.lines().collect();
            assert_eq!(lines.len(), 5, "{context}: stdout:\n{}", run.stdout);
            assert_eq!(lines[0], "start", "{context}");
            assert_eq!(lines[1], "failed: true", "{context}");
            let expected_message = format!(
                "message: This task stopped with a runtime error and produced no value: {}",
                error.message_start
            );
            assert!(
                lines[2].starts_with(&expected_message),
                "{context}: the waiter's error carries the cause; got {:?}",
                lines[2]
            );
            assert_eq!(lines[3], "sibling finished", "{context}");
            assert_eq!(lines[4], "sibling result: 1", "{context}");
        }
    });
}

/// Outside any task: stops with the `RUNTIME ERROR` text, non-zero, with what was printed before
/// it written out.
fn assert_program_stops(label: &str, program: &str, error: &RuntimeError) {
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, label, no_optimize);
        let run = run_built(&built);
        let context = format!("{label} (no_optimize={no_optimize})");
        assert_ne!(run.exit_code, 0, "{context}: must stop the program");
        assert!(
            run.stderr.starts_with(&format!(
                "RUNTIME ERROR: {}",
                error.message_start.trim_end_matches(" at ")
            )),
            "{context}: stderr:\n{}",
            run.stderr
        );
        assert_eq!(
            run.stdout, "before\n",
            "{context}: stdout is flushed before the program stops"
        );
    });
}

macro_rules! runtime_error_table_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        // bug: a runtime error kills the whole program from inside a task, or is swallowed so the waiter sees a value, or loses buffered stdout | tier: High
        #[test]
        fn $case_name() $case_body
    )+ };
}

runtime_error_table_high_case! {
    // case: a division by zero in a background task stops the program or hides from the waiter
    background_task_division_by_zero_fails_only_that_task => {
        assert_task_fails_alone(
            DIVISION_BY_ZERO.name,
            &background_task_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    // case: an overflow in a background task stops the program or hides from the waiter
    background_task_overflow_fails_only_that_task => {
        assert_task_fails_alone(OVERFLOW.name, &background_task_program(&OVERFLOW), &OVERFLOW);
    }
    // case: a division by zero in a CPU group member stops the program or hides from the waiter
    cpu_group_member_division_by_zero_fails_only_that_task => {
        assert_task_fails_alone(
            DIVISION_BY_ZERO.name,
            &cpu_group_member_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    // case: an overflow in a CPU group member stops the program or hides from the waiter
    cpu_group_member_overflow_fails_only_that_task => {
        assert_task_fails_alone(OVERFLOW.name, &cpu_group_member_program(&OVERFLOW), &OVERFLOW);
    }
    // case: a division by zero in main's own chain loses buffered stdout or stops without the message
    main_chain_division_by_zero_stops_program_after_flush => {
        assert_program_stops(
            DIVISION_BY_ZERO.name,
            &main_chain_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    // case: an overflow in main's own chain loses buffered stdout or stops without the message
    main_chain_overflow_stops_program_after_flush => {
        assert_program_stops(OVERFLOW.name, &main_chain_program(&OVERFLOW), &OVERFLOW);
    }
    // case: a CPU group member's division by zero re-raised into main loses stdout or the message
    main_cpu_group_division_by_zero_stops_program_after_flush => {
        assert_program_stops(
            DIVISION_BY_ZERO.name,
            &main_cpu_group_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    // case: a CPU group member's overflow re-raised into main loses stdout or the message
    main_cpu_group_overflow_stops_program_after_flush => {
        assert_program_stops(OVERFLOW.name, &main_cpu_group_program(&OVERFLOW), &OVERFLOW);
    }
}
