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
}
