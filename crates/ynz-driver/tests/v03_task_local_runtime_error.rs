mod support;

use support::{
    at_both_optimization_levels, build_asan, build_source, check_named_cases as check_every_case,
    named_case as case, run_asan_binary_detecting_leaks, run_built, NamedCase as Case, RunOutput,
};

struct RuntimeError {
    name: &'static str,
    raising_expression: &'static str,
    seed: &'static str,
    message_start: &'static str,
    helper_functions: &'static str,
}

fn finish_program(program: &str, error: &RuntimeError) -> String {
    let program = program
        .replace("RAISING_EXPRESSION", error.raising_expression)
        .replace("SEED", error.seed);
    format!("{program}{}", error.helper_functions)
}

const DIVISION_BY_ZERO: RuntimeError = RuntimeError {
    name: "division by zero",
    raising_expression: "total / seed",
    seed: "0",
    message_start: "division by zero (Int) at ",
    helper_functions: "",
};

const OVERFLOW: RuntimeError = RuntimeError {
    name: "overflow",
    raising_expression: "total + seed",
    seed: "9223372036854775807",
    message_start: "Int overflow in '+' at ",
    helper_functions: "",
};

const ARRAY_WRITE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "array write out of range",
    raising_expression: "overwriteAt(seed)",
    seed: "9",
    message_start: "array write out of range (index 9, count 5) at ",
    helper_functions: "
function overwriteAt(position: Int) -> Int {
  let scores: Array<Int> = [1, 2, 3, 4, 5]
  scores[position] = 7
  return position
}
",
};

const ARRAY_REMOVE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "array remove out of range",
    raising_expression: "removeAt(seed)",
    seed: "9",
    message_start: "array remove out of range (index 9, count 5) at ",
    helper_functions: "
function removeAt(position: Int) -> Int {
  let names: Array<String> = [`a`, `b`, `c`, `d`, `e`]
  let taken = names.remove(position)
  return position + taken.byteCount()
}
",
};

const STRING_ARRAY_WRITE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "string array write out of range",
    raising_expression: "overwriteAt(seed)",
    seed: "9",
    message_start: "array write out of range (index 9, count 2) at ",
    helper_functions: "
function overwriteAt(position: Int) -> Int {
  let names: Array<String> = [`a`, `b`]
  let label = `row ${position}`
  names[position] = label
  return position
}
",
};

const SHAPE_ARRAY_WRITE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "shape array write out of range",
    raising_expression: "overwriteAt(seed)",
    seed: "9",
    message_start: "array write out of range (index 9, count 2) at ",
    helper_functions: "
shape Player {
  name: String
  health: Int
}

function overwriteAt(position: Int) -> Int {
  let roster: Array<Player> = [{ name: `a`, health: 1 }, { name: `b`, health: 2 }]
  roster.set(position, { name: `row ${position}`, health: 3 })
  return position
}
",
};

const FIXED_INT_OVERWRITE: &str = "
function overwriteAt(position: Int) -> Int {
  let scores: Fixed<Int> = [1, 2, 3, 4, 5]
  scores[position] = 7
  return position
}
";

const FIXED_WRITE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "fixed write out of range",
    raising_expression: "overwriteAt(seed)",
    seed: "9",
    message_start: "array write out of range (index 9, count 5) at ",
    helper_functions: FIXED_INT_OVERWRITE,
};

const FIXED_NEGATIVE_WRITE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "fixed write at a negative position",
    raising_expression: "overwriteAt(seed)",
    seed: "0 - 1",
    message_start: "array write out of range (index -1, count 5) at ",
    helper_functions: FIXED_INT_OVERWRITE,
};

const FIXED_STRING_WRITE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "fixed string write out of range",
    raising_expression: "overwriteAt(seed)",
    seed: "9",
    message_start: "array write out of range (index 9, count 5) at ",
    helper_functions: "
function overwriteAt(position: Int) -> Int {
  let names: Fixed<String> = [`a`, `b`, `c`, `d`, `e`]
  let label = `row ${position}`
  names[position] = label
  return position
}
",
};

const FIXED_SHAPE_SET_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "fixed shape set out of range",
    raising_expression: "overwriteAt(seed)",
    seed: "9",
    message_start: "array write out of range (index 9, count 5) at ",
    helper_functions: "
shape Player {
  name: String
  health: Int
}

function overwriteAt(position: Int) -> Int {
  let roster: Fixed<Player> = [
    { name: `a`, health: 1 },
    { name: `b`, health: 2 },
    { name: `c`, health: 3 },
    { name: `d`, health: 4 },
    { name: `e`, health: 5 },
  ]
  roster.set(position, { name: `row ${position}`, health: 3 })
  return position
}
",
};

const FIXED_WRITE_ERRORS: [&RuntimeError; 4] = [
    &FIXED_WRITE_OUT_OF_RANGE,
    &FIXED_NEGATIVE_WRITE_OUT_OF_RANGE,
    &FIXED_STRING_WRITE_OUT_OF_RANGE,
    &FIXED_SHAPE_SET_OUT_OF_RANGE,
];

const ARRAY_READ_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "array read out of range",
    raising_expression: "readAt(seed)",
    seed: "9",
    message_start: "array read out of range (index 9, count 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let scores: Array<Int> = [1, 2, 3, 4, 5]
  return scores[position] + position
}
",
};

const ARRAY_GET_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "array get out of range",
    raising_expression: "readAt(seed)",
    seed: "0 - 1",
    message_start: "array read out of range (index -1, count 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let scores: Array<Int> = [1, 2, 3, 4, 5]
  return scores.get(position) + position
}
",
};

const ARRAY_FIRST_OF_EMPTY: RuntimeError = RuntimeError {
    name: "array first of an empty list",
    raising_expression: "readFirst(seed)",
    seed: "9",
    message_start: "first() of an empty array at ",
    helper_functions: "
function readFirst(position: Int) -> Int {
  let scores: Array<Int> = []
  return scores.first() + position
}
",
};

const ARRAY_LAST_OF_EMPTY: RuntimeError = RuntimeError {
    name: "array last of an empty list",
    raising_expression: "readLast(seed)",
    seed: "9",
    message_start: "last() of an empty array at ",
    helper_functions: "
function readLast(position: Int) -> Int {
  let scores: Array<Int> = []
  return scores.last() + position
}
",
};

const STRING_ARRAY_READ_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "string array read out of range",
    raising_expression: "readAt(seed)",
    seed: "9",
    message_start: "array read out of range (index 9, count 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let names: Array<String> = [`a`, `b`, `c`, `d`, `e`]
  let picked = names[position]
  return position + picked.byteCount()
}
",
};

const SHAPE_ARRAY_READ_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "shape array read out of range",
    raising_expression: "readAt(seed)",
    seed: "9",
    message_start: "array read out of range (index 9, count 5) at ",
    helper_functions: "
shape Player {
  name: String
  health: Int
}

function readAt(position: Int) -> Int {
  let roster: Array<Player> = [
    { name: `a`, health: 1 },
    { name: `b`, health: 2 },
    { name: `c`, health: 3 },
    { name: `d`, health: 4 },
    { name: `e`, health: 5 }
  ]
  let picked = roster.get(position)
  return position + picked.health
}
",
};

const FIXED_READ_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "fixed read out of range",
    raising_expression: "readAt(seed)",
    seed: "9",
    message_start: "array read out of range (index 9, count 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let scores: Fixed<Int> = [1, 2, 3, 4, 5]
  return scores[position] + position
}
",
};

const FIXED_NEGATIVE_GET_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "fixed get at a negative position",
    raising_expression: "readAt(seed)",
    seed: "0 - 1",
    message_start: "array read out of range (index -1, count 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let scores: Fixed<Int> = [1, 2, 3, 4, 5]
  return scores.get(position) + position
}
",
};

const LIST_READ_ERRORS: [&RuntimeError; 8] = [
    &ARRAY_READ_OUT_OF_RANGE,
    &ARRAY_GET_OUT_OF_RANGE,
    &ARRAY_FIRST_OF_EMPTY,
    &ARRAY_LAST_OF_EMPTY,
    &STRING_ARRAY_READ_OUT_OF_RANGE,
    &SHAPE_ARRAY_READ_OUT_OF_RANGE,
    &FIXED_READ_OUT_OF_RANGE,
    &FIXED_NEGATIVE_GET_OUT_OF_RANGE,
];

const STRING_BRACKET_READ_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "string bracket read out of range",
    raising_expression: "readAt(seed)",
    seed: "9",
    message_start: "string read out of range (index 9, length 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let word: String = `hello`
  let letter = word[position]
  return position + letter.byteCount()
}
",
};

const STRING_GET_NEGATIVE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "string get at a negative position",
    raising_expression: "readAt(seed)",
    seed: "0 - 1",
    message_start: "string read out of range (index -1, length 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let word: String = `hello`
  let letter = word.get(position)
  return position + letter.byteCount()
}
",
};

const STRING_GET_OF_AN_EMPTY_STRING: RuntimeError = RuntimeError {
    name: "string get of an empty string",
    raising_expression: "readAt(seed)",
    seed: "0",
    message_start: "string read out of range (index 0, length 0) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let word: String = ``
  let letter = word.get(0)
  return position + letter.byteCount()
}
",
};

const STRING_GRAPHEME_AT_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "string graphemeAt out of range",
    raising_expression: "readAt(seed)",
    seed: "9",
    message_start: "string read out of range (index 9, length 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let word: String = `cafés`
  let letter = word.graphemeAt(position)
  return position + letter.byteCount()
}
",
};

const STRING_BYTE_AT_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "string byteAt out of range",
    raising_expression: "readAt(seed)",
    seed: "9",
    message_start: "string read out of range (index 9, length 5) at ",
    helper_functions: "
function readAt(position: Int) -> Int {
  let word: String = `café`
  return position + word.byteAt(position)
}
",
};

const STRING_READ_ERRORS: [&RuntimeError; 5] = [
    &STRING_BRACKET_READ_OUT_OF_RANGE,
    &STRING_GET_NEGATIVE_OUT_OF_RANGE,
    &STRING_GET_OF_AN_EMPTY_STRING,
    &STRING_GRAPHEME_AT_OUT_OF_RANGE,
    &STRING_BYTE_AT_OUT_OF_RANGE,
];

const SOA_ARRAY_WRITE_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "split-layout array write out of range",
    raising_expression: "",
    seed: "",
    message_start: "array write out of range (index 75, count 72) at ",
    helper_functions: "",
};

fn split_layout_array_program() -> String {
    let points: String = (1..=72)
        .map(|n| format!("    {{ x: {n}, y: {} }},\n", n * 2))
        .collect();
    format!(
        "shape Point {{\n  x: Int\n  y: Int\n}}\n\n\
         function entrypoint() -> Nothing {{\n  let pts: Array<Point> = [\n{points}  ]\n  \
         let total = 0\n  for (p in pts) {{\n    total = total + p.x + p.y\n  }}\n  \
         print(`before`)\n  let spot = 70 + total - total + 5\n  \
         pts[spot] = {{ x: 1, y: 1 }}\n  print(total)\n}}\n"
    )
}

const SOA_ARRAY_READ_OUT_OF_RANGE: RuntimeError = RuntimeError {
    name: "split-layout array read out of range",
    raising_expression: "",
    seed: "",
    message_start: "array read out of range (index 75, count 72) at ",
    helper_functions: "",
};

fn split_layout_array_read_program() -> String {
    split_layout_array_program()
        .replace("pts[spot] = { x: 1, y: 1 }", "let stray = pts[spot]")
        .replace("print(total)\n}", "print(stray.x)\n}")
}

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
    finish_program(&format!("{failing_task}{SIBLING_AND_WAITER}"), error)
}

fn cpu_group_member_program(error: &RuntimeError) -> String {
    let failing_task = "
function failingTask(seed: Int) -> Int errors {
  wait sleep(10)
  let result = combine(seed)
  return result
}
";
    finish_program(
        &format!("{CRUNCH}{failing_task}{SIBLING_AND_WAITER}"),
        error,
    )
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
    finish_program(program, error)
}

fn main_cpu_group_program(error: &RuntimeError) -> String {
    let entry = "
function entrypoint() -> Nothing {
  print(`before`)
  let result = combine(SEED)
  print(result)
}
";
    finish_program(&format!("{CRUNCH}{entry}"), error)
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
    finish_program(program, error)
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
    finish_program(program, error)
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

fn assert_task_fails_alone(label: &str, program: &str, error: &RuntimeError) {
    for_each_plain_and_asan_run(label, program, |_, context, run| {
        assert!(
            !run.stderr.contains("Sanitizer"),
            "{context}: sanitizer report:\n{}",
            run.stderr
        );
        assert_eq!(run.exit_code, 0, "{context}: stderr:\n{}", run.stderr);
        assert_runtime_error_text_first(context, &run, error);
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

fn every_runtime_error() -> impl Iterator<Item = &'static RuntimeError> {
    [
        &DIVISION_BY_ZERO,
        &OVERFLOW,
        &ARRAY_WRITE_OUT_OF_RANGE,
        &ARRAY_REMOVE_OUT_OF_RANGE,
    ]
    .into_iter()
    .chain(FIXED_WRITE_ERRORS)
    .chain(LIST_READ_ERRORS)
    .chain(STRING_READ_ERRORS)
}

fn task_fails_alone_cases(
    program_for: fn(&RuntimeError) -> String,
    path: &'static str,
) -> Vec<Case> {
    every_runtime_error()
        .map(|error| {
            case(&format!("{path}, {}", error.name), move || {
                assert_task_fails_alone(error.name, &program_for(error), error);
            })
        })
        .collect()
}

fn program_stops_cases(program_for: fn(&RuntimeError) -> String, path: &'static str) -> Vec<Case> {
    every_runtime_error()
        .map(|error| {
            case(&format!("{path}, {}", error.name), move || {
                assert_program_stops(error.name, &program_for(error), error);
            })
        })
        .collect()
}

#[test]
fn high_runtime_error_in_background_task_kills_whole_program_instead_of_only_that_task() {
    let mut cases = task_fails_alone_cases(background_task_program, "background task");
    cases.extend(task_fails_alone_cases(
        cpu_group_member_program,
        "cpu group member",
    ));
    check_every_case(cases);
}

#[test]
fn high_runtime_error_in_fire_and_forget_task_kills_whole_program_instead_of_only_that_task() {
    check_every_case(vec![
        case("state machine task, division by zero", || {
            assert_fire_and_forget_task_fails_alone(
                DIVISION_BY_ZERO.name,
                &fire_and_forget_state_machine_program(&DIVISION_BY_ZERO),
                &DIVISION_BY_ZERO,
            );
        }),
        case("state machine task, array write out of range", || {
            assert_fire_and_forget_task_fails_alone(
                ARRAY_WRITE_OUT_OF_RANGE.name,
                &fire_and_forget_state_machine_program(&ARRAY_WRITE_OUT_OF_RANGE),
                &ARRAY_WRITE_OUT_OF_RANGE,
            );
        }),
        case("cpu task, array write out of range", || {
            assert_fire_and_forget_task_fails_alone(
                ARRAY_WRITE_OUT_OF_RANGE.name,
                &fire_and_forget_cpu_program(&ARRAY_WRITE_OUT_OF_RANGE),
                &ARRAY_WRITE_OUT_OF_RANGE,
            );
        }),
        case(
            "state machine task, string array write out of range",
            || {
                assert_fire_and_forget_task_fails_alone(
                    STRING_ARRAY_WRITE_OUT_OF_RANGE.name,
                    &fire_and_forget_state_machine_program(&STRING_ARRAY_WRITE_OUT_OF_RANGE),
                    &STRING_ARRAY_WRITE_OUT_OF_RANGE,
                );
            },
        ),
        case("cpu task, shape array write out of range", || {
            assert_fire_and_forget_task_fails_alone(
                SHAPE_ARRAY_WRITE_OUT_OF_RANGE.name,
                &fire_and_forget_cpu_program(&SHAPE_ARRAY_WRITE_OUT_OF_RANGE),
                &SHAPE_ARRAY_WRITE_OUT_OF_RANGE,
            );
        }),
        case("cpu task, array remove out of range", || {
            assert_fire_and_forget_task_fails_alone(
                ARRAY_REMOVE_OUT_OF_RANGE.name,
                &fire_and_forget_cpu_program(&ARRAY_REMOVE_OUT_OF_RANGE),
                &ARRAY_REMOVE_OUT_OF_RANGE,
            );
        }),
        case("cpu task, array read out of range", || {
            assert_fire_and_forget_task_fails_alone(
                ARRAY_READ_OUT_OF_RANGE.name,
                &fire_and_forget_cpu_program(&ARRAY_READ_OUT_OF_RANGE),
                &ARRAY_READ_OUT_OF_RANGE,
            );
        }),
        case("state machine task, array first of an empty list", || {
            assert_fire_and_forget_task_fails_alone(
                ARRAY_FIRST_OF_EMPTY.name,
                &fire_and_forget_state_machine_program(&ARRAY_FIRST_OF_EMPTY),
                &ARRAY_FIRST_OF_EMPTY,
            );
        }),
        case("cpu task, overflow", || {
            assert_fire_and_forget_task_fails_alone(
                OVERFLOW.name,
                &fire_and_forget_cpu_program(&OVERFLOW),
                &OVERFLOW,
            );
        }),
    ]);
}

#[test]
fn high_runtime_error_on_main_path_drops_buffered_stdout_or_keeps_program_running() {
    let mut cases = program_stops_cases(main_chain_program, "main chain");
    cases.extend(program_stops_cases(
        main_cpu_group_program,
        "main cpu group",
    ));
    check_every_case(cases);
}

#[test]
fn high_runtime_error_on_write_past_end_of_split_layout_array_aborts_without_message() {
    assert_program_stops(
        SOA_ARRAY_WRITE_OUT_OF_RANGE.name,
        &split_layout_array_program(),
        &SOA_ARRAY_WRITE_OUT_OF_RANGE,
    );
}

#[test]
fn high_read_past_the_end_of_split_layout_array_stops_with_the_read_message() {
    assert_program_stops(
        SOA_ARRAY_READ_OUT_OF_RANGE.name,
        &split_layout_array_read_program(),
        &SOA_ARRAY_READ_OUT_OF_RANGE,
    );
}

#[test]
fn high_fixed_read_at_a_constant_position_inside_the_list_needs_no_check() {
    let program = "
function entrypoint() -> Nothing {
  let scores: Fixed<Int> = [1, 2, 3]
  print(scores[0])
  print(scores.get(1))
  print(scores.first())
  print(scores.last())
}
";
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, "fixed read in range", no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read emitted IR");
        assert!(
            ir.matches("@ynz_panic_list_read_out_of_range").count() <= 1,
            "no_optimize={no_optimize}: a constant position inside the list needs no check"
        );
        let run = run_asan_binary_detecting_leaks(&build_asan(&built));
        assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
        assert_eq!(run.stdout, "1\n2\n1\n3\n", "no_optimize={no_optimize}");
    });
}

#[test]
fn high_counting_loop_over_a_list_reads_with_no_check_once_optimized() {
    let program = "
function total(items: Array<Int>) -> Int {
  let sum = 0
  let position = 0
  while (position < items.count()) {
    sum = sum + items[position]
    position = position + 1
  }
  return sum
}

function entrypoint() -> Nothing {
  let items: Array<Int> = [1, 2, 3]
  print(total(items))
}
";
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, "counting loop read", no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read emitted IR");
        let checks = ir.matches("@ynz_panic_list_read_out_of_range").count();
        if no_optimize {
            assert!(checks > 1, "unoptimized code keeps the check");
        } else {
            assert_eq!(checks, 0, "the loop bound proves the position; IR:\n{ir}");
        }
        let run = run_built(&built);
        assert_eq!(run.stdout, "6\n", "no_optimize={no_optimize}");
    });
}

#[test]
fn high_fixed_write_in_range_runs_without_a_bounds_check_and_stays_asan_clean() {
    let program = "
function entrypoint() -> Nothing {
  let scores: Fixed<Int> = [1, 2, 3]
  scores[0] = 10
  scores.set(2, 30)
  print(scores[0])
  print(scores[1])
  print(scores[2])
}
";
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(program, "fixed write in range", no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read emitted IR");
        assert!(
            !ir.contains("fixed_ia_out_of_range") && !ir.contains("fs_out_of_range"),
            "no_optimize={no_optimize}: a constant position inside the list needs no check"
        );
        let run = run_asan_binary_detecting_leaks(&build_asan(&built));
        assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
        assert_eq!(run.stdout, "10\n2\n30\n", "no_optimize={no_optimize}");
    });
}
