mod support;

use support::{assert_source_asan_and_leaks_clean, assert_source_balanced_and_asan_clean};

macro_rules! failed_task_high_case {
    ($($case_name:ident, $label:literal, $source:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_source_balanced_and_asan_clean($label, $source, $expected_stdout);
            assert_source_asan_and_leaks_clean($label, $source, $expected_stdout);
        }
    )+ };
}

failed_task_high_case! {
    high_n4_failed_cpu_task_division_leaks_string_array_and_shape, "failed_cpu_task_holding_values", "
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
", "start\nstill running\n";
    high_n4_failed_state_machine_task_leaks_string_array_and_shape, "failed_sm_task_holding_values", "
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
function entrypoint() -> Nothing {
  let failing = background failingTask(0)
  let outcome = failing.receive()
  if (outcome.failed()) {
    print(`failed`)
  }
}
", "failed\n";
    high_n4_failed_state_machine_task_leaks_local_made_after_a_wait, "failed_sm_task_local_after_wait", "
function failingTask(seed: Int) -> Int errors {
  wait sleep(10)
  let name: String = `ab`.toUpperCase()
  let list: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let broken = 5 / seed
  print(name)
  return broken
}
function entrypoint() -> Nothing {
  let failing = background failingTask(0)
  let outcome = failing.receive()
  if (outcome.failed()) {
    print(`failed`)
  }
}
", "failed\n";
    high_547_failed_cpu_group_member_in_a_state_machine_host_leaks_its_values, "failed_cpu_group_member_in_state_machine_host", "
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
", "start\nstill running\n";
    high_547_failed_cpu_group_root_host_leaks_values_and_sibling_handles, "failed_cpu_group_root_host", "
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
", "start\nstill running\n";
    high_n4_failed_bare_number_group_member_leaks_its_staged_cell, "failed_number_group_member", "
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
", "start\nstill running\n";
}

fn given_value_program(kind_type: &str, make: &str, variant: &str) -> String {
    let prelude = "
shape Tag {
  name: String
}
";
    let body = match variant {
        "param_cpu" => format!(
            "
function failingTask(give held: {kind_type}, seed: Int) -> Nothing {{
  let broken = 5 / seed
  print(`unreachable ${{broken.toString()}}`)
}}
function entrypoint() -> Nothing {{
  let held: {kind_type} = {make}
  background failingTask(held, 0)
  wait sleep(100)
  print(`still running`)
}}
"
        ),
        "param_sm" => format!(
            "
function failingTask(give held: {kind_type}, seed: Int) -> Nothing {{
  wait sleep(10)
  let broken = 5 / seed
  print(`unreachable ${{broken.toString()}}`)
}}
function entrypoint() -> Nothing {{
  let held: {kind_type} = {make}
  background failingTask(held, 0)
  wait sleep(100)
  print(`still running`)
}}
"
        ),
        "given_cpu" => format!(
            "
function consume(give held: {kind_type}, seed: Int) -> Int {{
  let broken = 5 / seed
  return broken
}}
function failingTask(seed: Int) -> Nothing {{
  let held: {kind_type} = {make}
  let used = consume(held, seed)
  print(`unreachable ${{used.toString()}}`)
}}
function entrypoint() -> Nothing {{
  background failingTask(0)
  wait sleep(100)
  print(`still running`)
}}
"
        ),
        _ => format!(
            "
function consume(give held: {kind_type}, seed: Int) -> Int {{
  let broken = 5 / seed
  return broken
}}
function failingTask(seed: Int) -> Nothing {{
  let held: {kind_type} = {make}
  wait sleep(10)
  let used = consume(held, seed)
  print(`unreachable ${{used.toString()}}`)
}}
function entrypoint() -> Nothing {{
  background failingTask(0)
  wait sleep(100)
  print(`still running`)
}}
"
        ),
    };
    format!("{prelude}{body}")
}

const STRING_KIND: (&str, &str) = ("String", "`ab`.toUpperCase()");
const ARRAY_KIND: (&str, &str) = ("Array<String>", "[`a`.toUpperCase(), `b`.toUpperCase()]");
const SHAPE_KIND: (&str, &str) = ("Tag", "{ name: `t`.toUpperCase() }");
const CHANNEL_KIND: (&str, &str) = ("Channel<Int>", "Channel<Int>(2)");

macro_rules! given_kind_high_case {
    ($($case_name:ident, $kind:expr, $variant:literal;)+) => { $(
        #[test]
        fn $case_name() {
            let (kind_type, make) = $kind;
            let label = stringify!($case_name);
            let source = given_value_program(kind_type, make, $variant);
            assert_source_balanced_and_asan_clean(label, &source, "still running\n");
            assert_source_asan_and_leaks_clean(label, &source, "still running\n");
        }
    )+ };
}

given_kind_high_case! {
    high_n4_failed_cpu_task_releases_given_string_param_once, STRING_KIND, "param_cpu";
    high_n4_failed_state_machine_task_releases_given_string_param_once, STRING_KIND, "param_sm";
    high_n4_failed_cpu_task_releases_string_passed_to_callee_once, STRING_KIND, "given_cpu";
    high_n4_failed_state_machine_task_releases_string_passed_to_callee_once, STRING_KIND, "given_sm";
    high_n4_failed_cpu_task_releases_given_array_param_once, ARRAY_KIND, "param_cpu";
    high_n4_failed_state_machine_task_releases_given_array_param_once, ARRAY_KIND, "param_sm";
    high_n4_failed_cpu_task_releases_array_passed_to_callee_once, ARRAY_KIND, "given_cpu";
    high_n4_failed_state_machine_task_releases_array_passed_to_callee_once, ARRAY_KIND, "given_sm";
    high_n4_failed_cpu_task_releases_given_shape_param_once, SHAPE_KIND, "param_cpu";
    high_n4_failed_state_machine_task_releases_given_shape_param_once, SHAPE_KIND, "param_sm";
    high_n4_failed_cpu_task_releases_shape_passed_to_callee_once, SHAPE_KIND, "given_cpu";
    high_n4_failed_state_machine_task_releases_shape_passed_to_callee_once, SHAPE_KIND, "given_sm";
    high_n4_failed_cpu_task_releases_given_channel_param_once, CHANNEL_KIND, "param_cpu";
    high_n4_failed_state_machine_task_releases_given_channel_param_once, CHANNEL_KIND, "param_sm";
    high_n4_failed_cpu_task_releases_channel_passed_to_callee_once, CHANNEL_KIND, "given_cpu";
    high_n4_failed_state_machine_task_releases_channel_passed_to_callee_once, CHANNEL_KIND, "given_sm";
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
    format!(
        "
shape Pair {{
  a: String
  b: Int
}}
function task(seed: Int) -> Nothing {{{pause}{built}
  print(built)
}}
function entrypoint() -> Nothing {{
  background task({seed})
  wait sleep(100)
  print(`still running`)
}}
"
    )
}

macro_rules! half_built_high_case {
    ($($case_name:ident, $form:literal, $suspends:literal, $seed:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            let label = stringify!($case_name);
            let source = half_built_program($form, $suspends, $seed);
            assert_source_balanced_and_asan_clean(label, &source, $expected_stdout);
            assert_source_asan_and_leaks_clean(label, &source, $expected_stdout);
        }
    )+ };
}

half_built_high_case! {
    high_2538_failed_cpu_task_leaks_string_moved_into_half_built_shape_literal, "literal", false, 0, "still running\n";
    high_2538_failed_state_machine_task_leaks_string_moved_into_half_built_shape_literal, "literal", true, 0, "still running\n";
    high_2538_failed_cpu_task_leaks_partial_string_interpolation_buffer, "interpolation", false, 0, "still running\n";
    high_2538_failed_state_machine_task_leaks_partial_string_interpolation_buffer, "interpolation", true, 0, "still running\n";
    high_2538_finished_cpu_task_releases_shape_literal_field_once, "literal", false, 1, "AB5\nstill running\n";
    high_2538_finished_state_machine_task_releases_shape_literal_field_once, "literal", true, 1, "AB5\nstill running\n";
    high_2538_finished_cpu_task_releases_string_interpolation_buffer_once, "interpolation", false, 1, "AB X 5\nstill running\n";
    high_2538_finished_state_machine_task_releases_string_interpolation_buffer_once, "interpolation", true, 1, "AB X 5\nstill running\n";
}
