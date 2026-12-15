mod support;

use std::time::{Duration, Instant};

use support::{
    assert_asan_and_leaks_clean, assert_built_balanced_and_asan_clean, at_both_optimization_levels,
    build_source, build_source_no_auto_parallel, run_built,
};

const BARE_SLEEP_IN_A_PLAIN_FUNCTION: &str = "
function entrypoint() -> Nothing {
  sleep(1)
  print(`done`.toUpperCase())
}
";

const BARE_SLEEP_IN_A_CALLEE: &str = "
function pause() -> Nothing {
  sleep(1)
}

function entrypoint() -> Nothing {
  pause()
  print(`done`.toUpperCase())
}
";

const BARE_SLEEP_OF_THREE_HUNDRED_MILLISECONDS: &str = "
function pause() -> Nothing {
  sleep(300)
}

function entrypoint() -> Nothing {
  pause()
  print(`done`.toUpperCase())
}
";

fn assert_leak_free_and_balanced(label: &str, source: &str) {
    at_both_optimization_levels(|no_optimize| {
        assert_asan_and_leaks_clean(label, source, "DONE\n", no_optimize);
        let default_build = build_source(source, label, no_optimize);
        assert_built_balanced_and_asan_clean(label, &default_build, "DONE\n", no_optimize);
        let sequential_build = build_source_no_auto_parallel(source, label, no_optimize);
        assert_built_balanced_and_asan_clean(label, &sequential_build, "DONE\n", no_optimize);
    });
}

#[test]
fn high_bare_sleep_in_a_plain_function_leaks_the_discarded_sleep_handle() {
    assert_leak_free_and_balanced(
        "high_bare_sleep_in_a_plain_function_leaks_the_discarded_sleep_handle",
        BARE_SLEEP_IN_A_PLAIN_FUNCTION,
    );
}

#[test]
fn high_bare_sleep_in_a_callee_leaks_the_discarded_sleep_handle() {
    assert_leak_free_and_balanced(
        "high_bare_sleep_in_a_callee_leaks_the_discarded_sleep_handle",
        BARE_SLEEP_IN_A_CALLEE,
    );
}

#[test]
fn high_bare_sleep_returns_at_once_instead_of_pausing_for_its_milliseconds() {
    let label = "high_bare_sleep_returns_at_once_instead_of_pausing_for_its_milliseconds";
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(BARE_SLEEP_OF_THREE_HUNDRED_MILLISECONDS, label, no_optimize);
        let started = Instant::now();
        let run = run_built(&built);
        let elapsed = started.elapsed();
        assert_eq!(run.stdout, "DONE\n", "{label} (no_optimize={no_optimize})");
        assert!(
            elapsed >= Duration::from_millis(250),
            "{label} (no_optimize={no_optimize}): `sleep(300)` returned after {elapsed:?}"
        );
    });
}
