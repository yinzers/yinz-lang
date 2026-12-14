mod support;

use support::{
    assert_built_balanced_and_asan_clean, at_both_optimization_levels, build_source,
    build_source_no_auto_parallel,
};

fn assert_discarded_result_released(label: &str, source: &str) {
    at_both_optimization_levels(|no_optimize| {
        let default_build = build_source(source, label, no_optimize);
        assert_built_balanced_and_asan_clean(label, &default_build, "done\n", no_optimize);
        let sequential_build = build_source_no_auto_parallel(source, label, no_optimize);
        assert_built_balanced_and_asan_clean(label, &sequential_build, "done\n", no_optimize);
    });
}

macro_rules! discarded_suspending_result_high_case {
    ($($case_name:ident, $source:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_discarded_result_released(stringify!($case_name), $source);
        }
    )+ };
}

discarded_suspending_result_high_case! {
    high_discarded_suspending_string_result_leaks_a_string_when_called_as_a_bare_statement, "
function makeSecond() -> String {
  wait sleep(1)
  return `x`.toUpperCase()
}

function entrypoint() -> Nothing {
  makeSecond()
  print(`done`)
}
";
    high_discarded_suspending_string_result_leaks_a_string_when_called_as_a_bare_wait_statement, "
function makeSecond() -> String {
  wait sleep(1)
  return `x`.toUpperCase()
}

function entrypoint() -> Nothing {
  wait makeSecond()
  print(`done`)
}
";
    high_discarded_suspending_string_array_result_leaks_the_array_and_its_strings_when_called_as_a_bare_statement, "
function makeSecond() -> Array<String> {
  wait sleep(1)
  return [`a`.toUpperCase(), `b`.toUpperCase()]
}

function entrypoint() -> Nothing {
  makeSecond()
  print(`done`)
}
";
    high_discarded_suspending_result_leaks_the_string_argument_temporary_and_the_result_when_both_are_fresh, "
function echoFirst(text: String) -> String {
  wait sleep(1)
  return text.toUpperCase()
}

function entrypoint() -> Nothing {
  echoFirst(`x`.toUpperCase())
  print(`done`)
}
";
}
