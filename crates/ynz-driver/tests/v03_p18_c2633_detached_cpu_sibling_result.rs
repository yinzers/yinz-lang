mod support;

use support::{
    assert_built_asan_and_leaks_clean, assert_built_balanced_and_asan_clean,
    at_both_optimization_levels, build_source,
};

const GROUP_MEMBERS: &str = "
function divideAtOnce(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  let broken = total / seed
  return broken
}

function slowName(seed: Int) -> String {
  let name: String = `ab`.toUpperCase()
  let total = 0
  let i = 0
  while (i < 60000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  if (total < 0) {
    return `never`
  }
  return name
}

function slowNames(seed: Int) -> Array<String> {
  let names: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let total = 0
  let i = 0
  while (i < 60000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  if (total < 0) {
    return [`never`]
  }
  return names
}

function pauseShort(count: Int) -> Int {
  wait sleep(10)
  return count + 1
}
";

fn assert_failed_group_releases_a_still_running_cpu_sibling(
    label: &str,
    host_body: &str,
    group_marker: &str,
) {
    let source = format!(
        "{GROUP_MEMBERS}
function host() -> Nothing {{
{host_body}
}}

function entrypoint() -> Nothing {{
  print(`start`)
  background host()
  wait sleep(2500)
  print(`still running`)
}}
"
    );
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(&source, label, no_optimize);
        let formed_the_group = std::fs::read_to_string(&built.ir)
            .expect("read emitted IR")
            .contains(group_marker);
        assert!(
            formed_the_group,
            "{label}: the program must form the group this test is about, or it proves nothing"
        );
        assert_built_balanced_and_asan_clean(label, &built, "start\nstill running\n", no_optimize);
        assert_built_asan_and_leaks_clean(label, &built, "start\nstill running\n", no_optimize);
    });
}

#[test]
fn high_plain_cpu_group_member_failing_leaks_a_running_siblings_string_result() {
    assert_failed_group_releases_a_still_running_cpu_sibling(
        "high_plain_cpu_member_fails_cpu_string_sibling_running",
        "
  let first = slowName(3)
  let second = divideAtOnce(0)
  print(first)
  print(second)
",
        "__ynz_spike_trampoline_",
    );
}

#[test]
fn high_plain_cpu_group_member_failing_leaks_a_running_siblings_array_result() {
    assert_failed_group_releases_a_still_running_cpu_sibling(
        "high_plain_cpu_member_fails_cpu_array_sibling_running",
        "
  let first = slowNames(3)
  let second = divideAtOnce(0)
  print(first)
  print(second)
",
        "__ynz_spike_trampoline_",
    );
}

#[test]
fn high_fused_group_member_failing_leaks_a_running_cpu_siblings_string_result() {
    assert_failed_group_releases_a_still_running_cpu_sibling(
        "high_fused_member_fails_cpu_string_sibling_running",
        "
  let first = slowName(3)
  let second = divideAtOnce(0)
  let third = pauseShort(5)
  print(first)
  print(second)
  print(third)
",
        "fused_cf_init_",
    );
}

#[test]
fn high_fused_group_member_failing_leaks_a_running_cpu_siblings_array_result() {
    assert_failed_group_releases_a_still_running_cpu_sibling(
        "high_fused_member_fails_cpu_array_sibling_running",
        "
  let first = slowNames(3)
  let second = divideAtOnce(0)
  let third = pauseShort(5)
  print(first)
  print(second)
  print(third)
",
        "fused_cf_init_",
    );
}
