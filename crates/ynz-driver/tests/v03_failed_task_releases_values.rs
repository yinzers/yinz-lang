mod support;

use support::{check_source_cases_balanced_and_leak_free as check_every_case, source_case as case};

const RECEIVE_FAILED_ENTRYPOINT: &str = "
function entrypoint() -> Nothing {
  let failing = background failingTask(0)
  let outcome = failing.receive()
  if (outcome.failed()) {
    print(`failed`)
  }
}
";

fn failed_task_received_program(failing_task: &str) -> String {
    format!("{failing_task}{RECEIVE_FAILED_ENTRYPOINT}")
}

#[test]
fn high_n4_failed_task_leaks_string_array_and_shape_locals_held_when_it_fails() {
    check_every_case(vec![
        case(
            "failed cpu task division",
            "
shape Tag {
  name: String
}

function failingTask(seed: Int) -> Nothing {
  let name: String = `ab`.toUpperCase()
  let list: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let tag: Tag = { name: `t`.toUpperCase() }
  let broken = 5 / seed
  print(name)
}

function entrypoint() -> Nothing {
  print(`start`)
  background failingTask(0)
  wait sleep(100)
  print(`still running`)
}
",
            "start\nstill running\n",
        ),
        case(
            "failed state machine task",
            failed_task_received_program(
                "
shape Tag {
  name: String
}
function failingTask(seed: Int) -> Int errors {
  let name: String = `ab`.toUpperCase()
  let list: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let tag: Tag = { name: `t`.toUpperCase() }
  wait sleep(10)
  let total = 4950
  let broken = total / seed
  print(name)
  return broken
}
",
            ),
            "failed\n",
        ),
        case(
            "failed state machine task, locals made after a wait",
            failed_task_received_program(
                "
function failingTask(seed: Int) -> Int errors {
  wait sleep(10)
  let name: String = `ab`.toUpperCase()
  let list: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let broken = 5 / seed
  print(name)
  return broken
}
",
            ),
            "failed\n",
        ),
    ]);
}

#[test]
fn high_547_failed_cpu_group_leaks_values_and_sibling_handles_held_when_a_member_fails() {
    check_every_case(vec![
        case(
            "failed cpu group member in a state machine host",
            "
shape Tag {
  name: String
}
function crunch(seed: Int) -> Int {
  let name: String = `ab`.toUpperCase()
  let list: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let tag: Tag = { name: `t`.toUpperCase() }
  let total = 0
  let i = 0
  while (i < 100) {
    total = total + i
    i = i + 1
  }
  let broken = total / seed
  print(name)
  return broken
}

function host(seed: Int) -> Nothing {
  let held: String = `h`.toUpperCase()
  wait sleep(10)
  let low = crunch(seed)
  let high = crunch(4)
  print(held)
  print(low + high)
}

function entrypoint() -> Nothing {
  print(`start`)
  background host(0)
  wait sleep(300)
  print(`still running`)
}
",
            "start\nstill running\n",
        ),
        case(
            "failed cpu group root host",
            "
function crunch(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 100) {
    total = total + i
    i = i + 1
  }
  let broken = total / seed
  return broken
}

function combine(seed: Int) -> Int {
  let name: String = `ab`.toUpperCase()
  let list: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let low = crunch(seed)
  let high = crunch(4)
  print(name)
  return low + high
}

function entrypoint() -> Nothing {
  print(`start`)
  background combine(0)
  wait sleep(300)
  print(`still running`)
}
",
            "start\nstill running\n",
        ),
    ]);
}

#[test]
fn high_n4_failed_bare_number_group_member_leaks_its_staged_cell() {
    check_every_case(vec![case(
        "failed number group member",
        "
function heavyGrow(n: Number) -> Number {
  let total = 0
  let i = 0
  while (i < 50) {
    total = total + i
    i = i + 1
  }
  let flat = total - total
  let broken = total / flat
  print(broken)
  return n
}

function heavyShrink(m: Number) -> Number {
  let total = 0
  let i = 0
  while (i < 40) {
    total = total + i
    i = i + 1
  }
  return m
}

function host(seed: Int) -> Nothing {
  let x: Number = 2.5
  let y: Number = 4.5
  let a = heavyGrow(x)
  let b = heavyShrink(y)
  print(a.toString())
  print(b.toString())
}

function entrypoint() -> Nothing {
  print(`start`)
  background host(0)
  wait sleep(300)
  print(`still running`)
}
",
        "start\nstill running\n",
    )]);
}

fn background_failing_task_entrypoint(held_setup: &str, call: &str) -> String {
    format!(
        "
function entrypoint() -> Nothing {{
{held_setup}  background {call}
  wait sleep(100)
  print(`still running`)
}}
"
    )
}

#[derive(Clone, Copy)]
enum GivenVariant {
    ParamCpu,
    ParamStateMachine,
    PassedToCalleeCpu,
    PassedToCalleeStateMachine,
}

const GIVEN_VARIANTS: [(&str, GivenVariant); 4] = [
    ("failed cpu task, given param", GivenVariant::ParamCpu),
    (
        "failed state machine task, given param",
        GivenVariant::ParamStateMachine,
    ),
    (
        "failed cpu task, value passed to callee",
        GivenVariant::PassedToCalleeCpu,
    ),
    (
        "failed state machine task, value passed to callee",
        GivenVariant::PassedToCalleeStateMachine,
    ),
];

fn given_value_program(kind_type: &str, make: &str, variant: GivenVariant) -> String {
    let prelude = "
shape Tag {
  name: String
}
";
    let suspension = match variant {
        GivenVariant::ParamStateMachine | GivenVariant::PassedToCalleeStateMachine => {
            "  wait sleep(10)\n"
        }
        GivenVariant::ParamCpu | GivenVariant::PassedToCalleeCpu => "",
    };
    let held_setup = format!("  let held: {kind_type} = {make}\n");
    let body = match variant {
        GivenVariant::ParamCpu | GivenVariant::ParamStateMachine => {
            let entrypoint =
                background_failing_task_entrypoint(&held_setup, "failingTask(held, 0)");
            format!(
                "
function failingTask(give held: {kind_type}, seed: Int) -> Nothing {{
{suspension}  let broken = 5 / seed
  print(`unreachable ${{broken.toString()}}`)
}}{entrypoint}"
            )
        }
        GivenVariant::PassedToCalleeCpu | GivenVariant::PassedToCalleeStateMachine => {
            let entrypoint = background_failing_task_entrypoint("", "failingTask(0)");
            format!(
                "
function consume(give held: {kind_type}, seed: Int) -> Int {{
  let broken = 5 / seed
  return broken
}}
function failingTask(seed: Int) -> Nothing {{
{held_setup}{suspension}  let used = consume(held, seed)
  print(`unreachable ${{used.toString()}}`)
}}{entrypoint}"
            )
        }
    };
    format!("{prelude}{body}")
}

fn check_given_kind(kind_type: &str, make: &str) {
    let cases = GIVEN_VARIANTS
        .iter()
        .map(|(name, variant)| {
            case(
                name,
                given_value_program(kind_type, make, *variant),
                "still running\n",
            )
        })
        .collect();
    check_every_case(cases);
}

#[test]
fn high_n4_failed_task_leaks_given_string_param_or_string_passed_to_callee() {
    check_given_kind("String", "`ab`.toUpperCase()");
}

#[test]
fn high_n4_failed_task_leaks_given_array_param_or_array_passed_to_callee() {
    check_given_kind("Array<String>", "[`a`.toUpperCase(), `b`.toUpperCase()]");
}

#[test]
fn high_n4_failed_task_leaks_given_shape_param_or_shape_passed_to_callee() {
    check_given_kind("Tag", "{ name: `t`.toUpperCase() }");
}

#[test]
fn high_n4_failed_task_leaks_given_channel_param_or_channel_passed_to_callee() {
    check_given_kind("Channel<Int>", "Channel<Int>(2)");
}

fn half_built_program(form: &str, suspends: bool, seed: i64) -> String {
    let built = match form {
        "literal" => "
  let name: String = `ab`.toUpperCase()
  let pair: Pair = { a: name, b: 5 / seed }
  let built = `${pair.a}${pair.b.toString()}`"
            .to_string(),
        _ => "
  let name: String = `ab`.toUpperCase()
  let built = `${name} ${`x`.toUpperCase()} ${(5 / seed).toString()}`"
            .to_string(),
    };
    let pause = if suspends { "\n  wait sleep(10)" } else { "" };
    let entrypoint = background_failing_task_entrypoint("", &format!("task({seed})"));
    format!(
        "
shape Pair {{
  a: String
  b: Int
}}
function task(seed: Int) -> Nothing {{{pause}{built}
  print(built)
}}{entrypoint}"
    )
}

fn check_half_built_form(form: &str, finished_stdout: &str) {
    let mut cases = Vec::new();
    for (path, suspends) in [("cpu", false), ("state machine", true)] {
        cases.push(case(
            &format!("failed {path} task"),
            half_built_program(form, suspends, 0),
            "still running\n",
        ));
        cases.push(case(
            &format!("finished {path} task"),
            half_built_program(form, suspends, 1),
            &format!("{finished_stdout}still running\n"),
        ));
    }
    check_every_case(cases);
}

#[test]
fn high_2538_failed_task_leaks_string_moved_into_half_built_shape_literal() {
    check_half_built_form("literal", "AB5\n");
}

#[test]
fn high_2538_failed_task_leaks_partial_string_interpolation_buffer() {
    check_half_built_form("interpolation", "AB X 5\n");
}
