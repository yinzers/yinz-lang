mod support;

use support::{assert_source_asan_and_leaks_clean, assert_source_balanced_and_asan_clean};

const PRELUDE: &str = "
shape Tag {
  name: String
}
shape Either = Tag | Ring
shape Ring {
  size: Int
}
function maybeLabel(labels: Array<String>, divisor: Int) -> Maybe<String> {
  return labels.get(5 / divisor - 5)
}
function eitherTag(divisor: Int) -> Either {
  let tag: Tag = { name: (5 / divisor).toString() }
  return tag
}
";

fn program(form: &str, suspends: bool, seed: i64) -> String {
    let pause = if suspends { "\n  wait sleep(10)" } else { "" };
    let built = match form {
        "fixed_maybe_string" => {
            "let labels: Array<String> = [`m`.toUpperCase()]\n  let xs: Fixed<Maybe<String> > = [labels.get(0), maybeLabel(labels, seed)]\n  print(xs.count().toString())"
        }
        "fixed_local_maybe_string" => {
            "let labels: Array<String> = [`m`.toUpperCase()]\n  let first: Maybe<String> = labels.get(0)\n  let xs: Fixed<Maybe<String> > = [first, maybeLabel(labels, seed)]\n  print(xs.count().toString())"
        }
        "fixed_call_union" => {
            "let xs: Fixed<Either> = [eitherTag(1), eitherTag(seed)]\n  print(xs.count().toString())"
        }
        "fixed_local_union" => {
            "let tag: Tag = { name: `u`.toUpperCase() }\n  let first: Either = tag.copy()\n  let xs: Fixed<Either> = [first, eitherTag(seed)]\n  print(xs.count().toString())"
        }
        _ => unreachable!(),
    };
    format!(
        "{PRELUDE}
function task(seed: Int) -> Nothing {{{pause}
  {built}
}}
function entrypoint() -> Nothing {{
  background task({seed})
  wait sleep(100)
  print(`still running`)
}}
"
    )
}

fn check(label: &str, source: &str, expected: &str) {
    assert_source_balanced_and_asan_clean(label, source, expected);
    assert_source_asan_and_leaks_clean(label, source, expected);
}

macro_rules! cases {
    ($($case_name:ident, $form:literal, $suspends:literal, $seed:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            check(stringify!($case_name), &program($form, $suspends, $seed), $expected);
        }
    )+ };
}

cases! {
    high_2635_failed_cpu_task_leaks_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_maybe_string", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_maybe_string", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_maybe_string", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_maybe_string", true, 1, "2\nstill running\n";
    high_2635_failed_cpu_task_leaks_local_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_local_maybe_string", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_local_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_local_maybe_string", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_local_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_local_maybe_string", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_local_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_local_maybe_string", true, 1, "2\nstill running\n";
    high_2635_failed_cpu_task_leaks_call_union_element_before_raising_element_of_fixed_literal, "fixed_call_union", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_call_union_element_before_raising_element_of_fixed_literal, "fixed_call_union", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_call_union_element_before_raising_element_of_fixed_literal_once, "fixed_call_union", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_call_union_element_before_raising_element_of_fixed_literal_once, "fixed_call_union", true, 1, "2\nstill running\n";
    high_2635_failed_cpu_task_leaks_local_union_element_before_raising_element_of_fixed_literal, "fixed_local_union", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_local_union_element_before_raising_element_of_fixed_literal, "fixed_local_union", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_local_union_element_before_raising_element_of_fixed_literal_once, "fixed_local_union", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_local_union_element_before_raising_element_of_fixed_literal_once, "fixed_local_union", true, 1, "2\nstill running\n";
}
