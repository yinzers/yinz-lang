mod support;

use support::{
    at_both_optimization_levels, build_asan, build_source, run_asan_binary_detecting_leaks,
    run_built, RunOutput,
};

const CARD_630: &str =
    "card #630: a pure-CPU group inside a failed task never frees its other members' join handles";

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

fn fire_and_forget_state_machine_program(error: &RuntimeError) -> String {
    let program = "
function failingTask(lend started: Channel<Int>, seed: Int) -> Nothing {
  started.send(1)
  let total = 4950
  let broken = RAISING_EXPRESSION
  print(broken)
}

function entrypoint() -> Nothing {
  print(`start`)
  let started: Channel<Int> = Channel<Int>(1)
  background failingTask(started, SEED)
  let signal = started.receive()
  print(`still running`)
}
";
    program
        .replace("RAISING_EXPRESSION", error.raising_expression)
        .replace("SEED", error.seed)
}

fn fire_and_forget_cpu_program(error: &RuntimeError) -> String {
    let program = "
function failingTask(seed: Int) -> Nothing {
  let total = 4950
  let broken = RAISING_EXPRESSION
  print(broken)
}

function entrypoint() -> Nothing {
  print(`start`)
  background failingTask(SEED)
  print(`still running`)
}
";
    program
        .replace("RAISING_EXPRESSION", error.raising_expression)
        .replace("SEED", error.seed)
}

const LEAK_REPORT_EXIT_CODE: i32 = 1;

const ALLOCATOR_FRAMES: [&str; 3] = ["in malloc", "alloc::alloc::alloc", "alloc_impl_runtime"];

fn direct_leak_blocks(stderr: &str) -> Vec<&str> {
    stderr
        .split("\n\n")
        .filter(|block| block.trim_start().starts_with("Direct leak of "))
        .collect()
}

fn is_card_630_join_handle_leak(block: &str) -> bool {
    let header = block.lines().next().unwrap_or_default();
    let objects_are_join_handle_boxes = header
        .strip_prefix("Direct leak of ")
        .and_then(|rest| rest.split_once(" byte(s) in "))
        .and_then(|(bytes, rest)| {
            let objects: usize = rest.split_once(" object(s)")?.0.parse().ok()?;
            Some(bytes.parse::<usize>().ok()? == 16 * objects)
        })
        .unwrap_or(false);
    let first_code_frame = block.lines().skip(1).find(|frame| {
        !ALLOCATOR_FRAMES
            .iter()
            .any(|allocator| frame.contains(allocator))
    });
    objects_are_join_handle_boxes
        && first_code_frame.is_some_and(|frame| frame.contains("in ynz_sm_failingTask_resume "))
}

fn leaks_outside_card_630(run_stderr: &str) -> Vec<String> {
    if !run_stderr.contains("LeakSanitizer") {
        return Vec::new();
    }
    let direct_leaks = direct_leak_blocks(run_stderr);
    if direct_leaks.is_empty() {
        return vec![format!(
            "a LeakSanitizer report with no direct leak:\n{run_stderr}"
        )];
    }
    direct_leaks
        .into_iter()
        .filter(|block| !is_card_630_join_handle_leak(block))
        .map(str::to_owned)
        .collect()
}

fn for_each_plain_and_asan_run(
    label: &str,
    program: &str,
    check: impl Fn(&str, &str, RunOutput) + Sync,
) {
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, label, no_optimize);
        let runs = [
            ("plain", run_built(&built)),
            (
                "asan with leaks",
                run_asan_binary_detecting_leaks(&build_asan(&built)),
            ),
        ];
        for (how, run) in runs {
            let context = format!("{label} ({how}, no_optimize={no_optimize})");
            check(how, &context, run);
        }
    });
}

fn assert_runtime_error_text_first(context: &str, run: &RunOutput, error: &RuntimeError) {
    let expected_start = format!(
        "RUNTIME ERROR: {}",
        error.message_start.trim_end_matches(" at ")
    );
    assert!(
        run.stderr.starts_with(&expected_start),
        "{context}: the failing site prints the RUNTIME ERROR text; stderr:\n{}",
        run.stderr
    );
}

fn assert_task_fails_alone(
    label: &str,
    program: &str,
    error: &RuntimeError,
    known_leak: Option<&str>,
) {
    for_each_plain_and_asan_run(label, program, |how, context, run| {
        let tolerated_leak = known_leak.is_some() && how == "asan with leaks";
        let unaccounted_leaks = if tolerated_leak {
            leaks_outside_card_630(&run.stderr)
        } else if run.stderr.contains("LeakSanitizer") {
            vec![run.stderr.clone()]
        } else {
            Vec::new()
        };
        assert!(
            unaccounted_leaks.is_empty(),
            "{context}: leak not accounted for by {}:\n{}",
            known_leak.unwrap_or("any card"),
            unaccounted_leaks.join("\n\n")
        );
        let reported_known_leak = run.stderr.contains("LeakSanitizer");
        let expected_exit_code = if reported_known_leak {
            LEAK_REPORT_EXIT_CODE
        } else {
            0
        };
        assert_eq!(
            run.exit_code, expected_exit_code,
            "{context}: stderr:\n{}",
            run.stderr
        );
        assert_runtime_error_text_first(context, &run, error);
        assert!(
            !run.stderr.contains("ERROR: AddressSanitizer"),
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
    });
}

fn assert_fire_and_forget_task_fails_alone(label: &str, program: &str, error: &RuntimeError) {
    for_each_plain_and_asan_run(label, program, |_, context, run| {
        assert_eq!(run.exit_code, 0, "{context}: stderr:\n{}", run.stderr);
        assert_runtime_error_text_first(context, &run, error);
        assert!(
            !run.stderr.contains("Sanitizer"),
            "{context}: sanitizer report:\n{}",
            run.stderr
        );
        assert_eq!(
            run.stdout, "start\nstill running\n",
            "{context}: the entrypoint carries on and its stdout is written out"
        );
    });
}

fn assert_program_stops(label: &str, program: &str, error: &RuntimeError) {
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, label, no_optimize);
        let run = run_built(&built);
        let context = format!("{label} (no_optimize={no_optimize})");
        assert_ne!(run.exit_code, 0, "{context}: must stop the program");
        assert_runtime_error_text_first(&context, &run, error);
        assert_eq!(
            run.stdout, "before\n",
            "{context}: stdout is flushed before the program stops"
        );
    });
}

macro_rules! runtime_error_table_high_case {
    ($($case_name:ident => $case_body:block)+) => { $(
        #[test]
        fn $case_name() $case_body
    )+ };
}

runtime_error_table_high_case! {
    high_background_task_division_by_zero_fails_only_that_task => {
        assert_task_fails_alone(
            DIVISION_BY_ZERO.name,
            &background_task_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
            None,
        );
    }
    high_background_task_overflow_fails_only_that_task => {
        assert_task_fails_alone(
            OVERFLOW.name,
            &background_task_program(&OVERFLOW),
            &OVERFLOW,
            None,
        );
    }
    high_cpu_group_member_division_by_zero_fails_only_that_task => {
        assert_task_fails_alone(
            DIVISION_BY_ZERO.name,
            &cpu_group_member_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
            Some(CARD_630),
        );
    }
    high_cpu_group_member_overflow_fails_only_that_task => {
        assert_task_fails_alone(
            OVERFLOW.name,
            &cpu_group_member_program(&OVERFLOW),
            &OVERFLOW,
            Some(CARD_630),
        );
    }
    high_fire_and_forget_state_machine_task_division_by_zero_fails_only_that_task => {
        assert_fire_and_forget_task_fails_alone(
            DIVISION_BY_ZERO.name,
            &fire_and_forget_state_machine_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    high_fire_and_forget_cpu_task_overflow_fails_only_that_task => {
        assert_fire_and_forget_task_fails_alone(
            OVERFLOW.name,
            &fire_and_forget_cpu_program(&OVERFLOW),
            &OVERFLOW,
        );
    }
    high_main_chain_division_by_zero_stops_program_after_flush => {
        assert_program_stops(
            DIVISION_BY_ZERO.name,
            &main_chain_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    high_main_chain_overflow_stops_program_after_flush => {
        assert_program_stops(OVERFLOW.name, &main_chain_program(&OVERFLOW), &OVERFLOW);
    }
    high_main_cpu_group_division_by_zero_stops_program_after_flush => {
        assert_program_stops(
            DIVISION_BY_ZERO.name,
            &main_cpu_group_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    high_main_cpu_group_overflow_stops_program_after_flush => {
        assert_program_stops(OVERFLOW.name, &main_cpu_group_program(&OVERFLOW), &OVERFLOW);
    }
}
