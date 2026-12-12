//! A runtime error (division by zero, overflow) inside a `background` task or a CPU group member
//! ends only that task: the other task finishes, the waiter sees the failure, and stdout is
//! flushed. Outside any task the program still stops with the `RUNTIME ERROR` text, after
//! flushing what it printed.

mod support;

use support::{
    at_both_optimization_levels, build_asan, build_source, run_asan_binary_detecting_leaks,
    run_built,
};

const CARD_630: &str =
    "card #630: a pure-CPU group inside a failed task never frees its other members' join handles";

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

/// The exit code AddressSanitizer forces when LeakSanitizer reports a leak at exit.
const LEAK_REPORT_EXIT_CODE: i32 = 1;

/// The frames every allocation passes through before it reaches the code that asked for it.
const ALLOCATOR_FRAMES: [&str; 3] = ["in malloc", "alloc::alloc::alloc", "alloc_impl_runtime"];

/// The report blocks of a LeakSanitizer report that are direct leaks: the leaked roots.
/// Indirect leaks are memory only a direct leak still points to, so they are judged through it.
fn direct_leak_blocks(stderr: &str) -> Vec<&str> {
    stderr
        .split("\n\n")
        .filter(|block| block.trim_start().starts_with("Direct leak of "))
        .collect()
}

/// Whether a direct leak is exactly card #630's: one or more 16-byte `CpuJoinHandle` boxes made
/// by the failing task's own state machine. The Tokio task state of those members hangs off
/// them as indirect leaks.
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

/// The leaks of `run` that card #630 does not account for, one report block each.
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

/// The waiter sees the failure, the sibling task still finishes, and the program exits 0. Under
/// LeakSanitizer the run is clean, except that a case with a `known_leak` (the producer card of a
/// leak that is still open) tolerates exactly that card's leak and no other. It never requires
/// the leak: the leak depends on which thread frees the handle first, so it occurs on some runs
/// only. When the card fixes it, the card makes its cases strict by removing `known_leak`.
fn assert_task_fails_alone(
    label: &str,
    program: &str,
    error: &RuntimeError,
    known_leak: Option<&str>,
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
            assert!(
                run.stderr.starts_with(&format!(
                    "RUNTIME ERROR: {}",
                    error.message_start.trim_end_matches(" at ")
                )),
                "{context}: the failing site prints the RUNTIME ERROR text; stderr:\n{}",
                run.stderr
            );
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
        }
    });
}

/// A task nobody holds a handle for fails alone: its `RUNTIME ERROR` text is on stderr, the
/// entrypoint carries on past it, the program exits 0 with its stdout written out, and nothing
/// leaks. No case waits on the clock: the state-machine program's entrypoint receives from a
/// channel the failing task sends on just before it fails, so the failing poll has begun and
/// shutdown joins it; the pure-CPU task runs on the blocking pool, which shutdown drains. If the
/// failing task has not run, the stderr check fails the case.
fn assert_fire_and_forget_task_fails_alone(label: &str, program: &str, error: &RuntimeError) {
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
            assert_eq!(
                run.stdout, "start\nstill running\n",
                "{context}: the entrypoint carries on and its stdout is written out"
            );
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
            None,
        );
    }
    // case: an overflow in a background task stops the program or hides from the waiter
    background_task_overflow_fails_only_that_task => {
        assert_task_fails_alone(
            OVERFLOW.name,
            &background_task_program(&OVERFLOW),
            &OVERFLOW,
            None,
        );
    }
    // case: a division by zero in a CPU group member stops the program or hides from the waiter
    cpu_group_member_division_by_zero_fails_only_that_task => {
        assert_task_fails_alone(
            DIVISION_BY_ZERO.name,
            &cpu_group_member_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
            Some(CARD_630),
        );
    }
    // case: an overflow in a CPU group member stops the program or hides from the waiter
    cpu_group_member_overflow_fails_only_that_task => {
        assert_task_fails_alone(
            OVERFLOW.name,
            &cpu_group_member_program(&OVERFLOW),
            &OVERFLOW,
            Some(CARD_630),
        );
    }
    // case: a division by zero in a handle-less state-machine background task stops the program
    fire_and_forget_state_machine_task_division_by_zero_fails_only_that_task => {
        assert_fire_and_forget_task_fails_alone(
            DIVISION_BY_ZERO.name,
            &fire_and_forget_state_machine_program(&DIVISION_BY_ZERO),
            &DIVISION_BY_ZERO,
        );
    }
    // case: an overflow in a handle-less pure-CPU background task stops the program
    fire_and_forget_cpu_task_overflow_fails_only_that_task => {
        assert_fire_and_forget_task_fails_alone(
            OVERFLOW.name,
            &fire_and_forget_cpu_program(&OVERFLOW),
            &OVERFLOW,
        );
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
