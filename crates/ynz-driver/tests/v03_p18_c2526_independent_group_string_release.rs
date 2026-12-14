mod support;

use support::{assert_built_balanced_and_asan_clean, at_both_optimization_levels, build_source};

const PAUSING_FUNCTIONS: &str = "
function pauseFirst(item: String) -> Nothing {
  sleep(10)
  print(item)
}

function pauseSecond(item: String) -> Nothing {
  sleep(10)
  print(item)
}

function pauseInt() -> Int {
  sleep(10)
  return 7
}

function echoFirst(item: String) -> String {
  sleep(10)
  return item
}

function makeSecond() -> String {
  sleep(10)
  return `made`.toUpperCase()
}
";

fn assert_independent_group_balanced(label: &str, entrypoint_body: &str, expected: &str) {
    let source = format!(
        "{PAUSING_FUNCTIONS}\nfunction entrypoint() -> Nothing {{\n{entrypoint_body}\n}}\n"
    );
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(&source, label, no_optimize);
        assert!(
            std::fs::read_to_string(&built.ir)
                .expect("read emitted IR")
                .contains("par_cf_"),
            "{label}: the program must form an independent group, or the test proves nothing"
        );
        assert_built_balanced_and_asan_clean(label, &built, expected, no_optimize);
    });
}

macro_rules! independent_group_string_high_case {
    ($($case_name:ident, $body:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_independent_group_balanced(stringify!($case_name), $body, $expected_stdout);
        }
    )+ };
}

independent_group_string_high_case! {
    high_independent_group_leaks_string_argument_temporary_two_string_members_and_an_int_member, "
  pauseFirst(`a`.toUpperCase())
  pauseSecond(`b`.toUpperCase())
  let count = pauseInt()
  print(count)
", "A\nB\n7\n";
    high_independent_group_leaks_string_argument_temporary_beside_a_bound_string_argument, "
  let held = `a`.toUpperCase()
  pauseFirst(held)
  pauseSecond(`b`.toUpperCase())
  let count = pauseInt()
  print(count)
  print(held)
", "A\nB\n7\nA\n";
    high_independent_group_leaks_string_argument_temporary_when_the_member_also_returns_a_string, "
  let echoed = echoFirst(`x`.toUpperCase())
  let made = makeSecond()
  let count = pauseInt()
  print(echoed)
  print(made)
  print(count)
", "X\nMADE\n7\n";
    high_independent_group_leaks_string_argument_temporary_across_a_later_wait, "
  let echoed = echoFirst(`x`.toUpperCase())
  let made = makeSecond()
  let count = pauseInt()
  wait sleep(5)
  print(echoed)
  print(made)
  print(count)
", "X\nMADE\n7\n";
}
