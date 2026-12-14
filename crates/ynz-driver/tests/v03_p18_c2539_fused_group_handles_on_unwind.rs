mod support;

use support::{
    assert_built_asan_and_leaks_clean, assert_built_balanced_and_asan_clean,
    at_both_optimization_levels, build_source,
};

const MIXED_FUNCTIONS: &str = "
function crunch(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = total + i
    i = i + 1
  }
  return total + seed
}

function crunchThenDivide(seed: Int) -> Int {
  let name: String = `ab`.toUpperCase()
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = total + i
    i = i + 1
  }
  let broken = total / seed
  print(name)
  return broken
}

function pauseThenCount(count: Int) -> Int {
  wait sleep(10)
  return count + 1
}

function pauseOnlyForLargeCount(count: Int) -> Int {
  if (count > 100) {
    wait sleep(10)
  }
  return count + 1
}

function failAtOnceUnlessLargeCount(count: Int) -> Int {
  if (count > 100) {
    wait sleep(10)
  }
  let broken = 100 / count
  return broken
}

function nameOf(seed: Int) -> String {
  let name: String = `ab`.toUpperCase()
  return name
}
";

fn assert_failed_host_releases_everything(label: &str, host_body: &str) {
    let source = format!(
        "{MIXED_FUNCTIONS}
function host() -> Nothing {{
{host_body}
}}

function entrypoint() -> Nothing {{
  print(`start`)
  background host()
  wait sleep(300)
  print(`still running`)
}}
"
    );
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(&source, label, no_optimize);
        let formed_fused_group = std::fs::read_to_string(&built.ir)
            .expect("read emitted IR")
            .contains("fused_cf_init_");
        assert!(
            formed_fused_group,
            "{label}: the program must form the group this test is about, or it proves nothing"
        );
        assert_built_balanced_and_asan_clean(label, &built, "start\nstill running\n", no_optimize);
        assert_built_asan_and_leaks_clean(label, &built, "start\nstill running\n", no_optimize);
    });
}

#[test]
fn high_fused_group_cpu_member_failing_double_frees_its_join_handle() {
    assert_failed_host_releases_everything(
        "high_fused_cpu_member_fails",
        "
  let first = crunchThenDivide(0)
  let second = crunch(4)
  let third = pauseOnlyForLargeCount(5)
  print(first)
  print(second)
  print(third)
",
    );
}

#[test]
fn high_fused_group_io_member_failing_releases_cpu_join_handles_once() {
    assert_failed_host_releases_everything(
        "high_fused_io_member_fails",
        "
  let first = crunch(3)
  let second = crunch(4)
  let third = failAtOnceUnlessLargeCount(0)
  print(first)
  print(second)
  print(third)
",
    );
}

#[test]
fn high_fused_group_host_failing_after_the_spawn_releases_bound_member_results_once() {
    assert_failed_host_releases_everything(
        "high_fused_host_fails_after_spawn",
        "
  let first = nameOf(3)
  let second = nameOf(4)
  let third = pauseThenCount(5)
  let zero = 0
  let broken = 100 / zero
  print(first)
  print(second)
  print(third + broken)
",
    );
}
