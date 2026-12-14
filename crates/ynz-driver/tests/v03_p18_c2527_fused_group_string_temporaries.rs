mod support;

use support::{assert_built_balanced_and_asan_clean, at_both_optimization_levels, build_source};

const MIXED_FUNCTIONS: &str = "
function crunch(n: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + i
    i = i + 1
  }
  return total + n
}

function echoAfterPause(item: String) -> String {
  sleep(10)
  return item
}

function pauseThenCount(count: Int) -> Int {
  sleep(10)
  return count + 1
}
";

fn assert_mixed_group_balanced(label: &str, entrypoint_body: &str, expected: &str) {
    let source =
        format!("{MIXED_FUNCTIONS}\nfunction entrypoint() -> Nothing {{\n{entrypoint_body}\n}}\n");
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(&source, label, no_optimize);
        let formed_fused_group = std::fs::read_to_string(&built.ir)
            .expect("read emitted IR")
            .contains("fused_cf_init_");
        assert!(
            formed_fused_group,
            "{label}: the program must form the group this test is about, or it proves nothing"
        );
        assert_built_balanced_and_asan_clean(label, &built, expected, no_optimize);
    });
}

#[test]
fn high_fused_group_leaks_string_argument_or_result_of_an_io_member() {
    assert_mixed_group_balanced(
        "high_fused_group_bound_string_member",
        "
  let held = `a`.toUpperCase()
  let total = crunch(3)
  let echoed = echoAfterPause(held)
  let next = pauseThenCount(5)
  print(total)
  print(echoed)
  print(next)
  print(held)
",
        "438\nA\n6\nA\n",
    );
}
