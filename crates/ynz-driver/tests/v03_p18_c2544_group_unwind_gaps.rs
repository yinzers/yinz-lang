mod support;

use support::assert_background_group_host_balanced_and_asan_clean;

const GROUP_MEMBERS: &str = "
function crunch(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  return total + seed
}

function nameOf(seed: Int) -> String {
  let name: String = `ab`.toUpperCase()
  let i = 0
  while (i < 1000) {
    i = i + 1
  }
  return name
}

function namesOf(seed: Int) -> Array<String> {
  let names: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let i = 0
  while (i < 1000) {
    i = i + 1
  }
  return names
}

function pauseLong(count: Int) -> Int {
  wait sleep(2000)
  return count + 1
}

function pauseShort(count: Int) -> Int {
  wait sleep(10)
  return count + 1
}

function nameAfterShortPause(count: Int) -> String {
  wait sleep(10)
  let name: String = `cd`.toUpperCase()
  return name
}

function failAtOnce(count: Int) -> Int {
  wait sleep(1)
  let broken = 100 / count
  return broken
}

function failAfterShortPause(count: Int) -> Int {
  wait sleep(100)
  let broken = 100 / count
  return broken
}
";

fn assert_failed_group_host_releases_everything(label: &str, host_body: &str, group_marker: &str) {
    assert_background_group_host_balanced_and_asan_clean(
        GROUP_MEMBERS,
        host_body,
        label,
        group_marker,
        600,
    );
}

#[test]
fn high_fused_group_cpu_member_failing_leaks_a_parked_io_siblings_sleep_box() {
    assert_failed_group_host_releases_everything(
        "high_fused_cpu_fails_io_sibling_parked",
        "
  let first = crunchThenDivide(0)
  let second = crunch(4)
  let third = pauseLong(5)
  print(first)
  print(second)
  print(third)
",
        "fused_cf_init_",
    );
}

#[test]
fn high_fused_group_io_member_failing_leaks_a_parked_io_siblings_sleep_box() {
    assert_failed_group_host_releases_everything(
        "high_fused_io_fails_io_sibling_parked",
        "
  let first = crunch(3)
  let second = pauseLong(5)
  let third = failAtOnce(0)
  print(first)
  print(second)
  print(third)
",
        "fused_cf_init_",
    );
}

#[test]
fn high_fused_group_member_failing_leaks_a_finished_cpu_siblings_string_results() {
    assert_failed_group_host_releases_everything(
        "high_fused_member_fails_cpu_sibling_finished",
        "
  let first = nameOf(3)
  let second = namesOf(4)
  let third = crunchThenDivide(0)
  let fourth = pauseShort(5)
  print(first)
  print(second)
  print(third)
  print(fourth)
",
        "fused_cf_init_",
    );
}

#[test]
fn high_plain_cpu_group_member_failing_leaks_a_finished_siblings_string_results() {
    assert_failed_group_host_releases_everything(
        "high_plain_cpu_member_fails_cpu_sibling_finished",
        "
  let first = nameOf(3)
  let second = namesOf(4)
  let third = crunchThenDivide(0)
  print(first)
  print(second)
  print(third)
",
        "__ynz_spike_trampoline_",
    );
}

#[test]
fn high_plain_io_group_member_failing_leaks_a_parked_siblings_sleep_box() {
    assert_failed_group_host_releases_everything(
        "high_plain_io_member_fails_io_sibling_parked",
        "
  let first = pauseLong(5)
  let second = failAtOnce(0)
  print(first)
  print(second)
",
        "par_cf_",
    );
}

#[test]
fn high_plain_io_group_member_failing_leaks_a_finished_siblings_string_result() {
    assert_failed_group_host_releases_everything(
        "high_plain_io_member_fails_io_sibling_finished",
        "
  let first = nameAfterShortPause(5)
  let second = failAfterShortPause(0)
  print(first)
  print(second)
",
        "par_cf_",
    );
}
