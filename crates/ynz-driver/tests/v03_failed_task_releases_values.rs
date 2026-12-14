mod support;

use support::{assert_source_asan_and_leaks_clean, assert_source_balanced_and_asan_clean};

macro_rules! failed_task_high_case {
    ($($case_name:ident, $label:literal, $source:literal, $expected_stdout:literal;)+) => { $(
        // bug: a task that fails with a runtime error leaks the heap values it holds (strings, arrays, shapes, group frames), silently at exit 0 | tier: High (data integrity)
        #[test]
        fn $case_name() {
            assert_source_balanced_and_asan_clean($label, $source, $expected_stdout);
            assert_source_asan_and_leaks_clean($label, $source, $expected_stdout);
        }
    )+ };
}

failed_task_high_case! {
    // case: a CPU task function that divides by zero holding a String, an Array<String> and a shape
    a_cpu_task_failing_by_division_releases_its_string_array_and_shape, "failed_cpu_task_holding_values", "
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
