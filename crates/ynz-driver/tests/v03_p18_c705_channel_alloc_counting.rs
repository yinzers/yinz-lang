mod support;

use support::{
    assert_built_asan_clean, assert_heap_balanced, at_both_optimization_levels, build_source,
    run_counted,
};

fn assert_balanced(label: &str, source: &str, expected: &str, expected_heap_allocations: u64) {
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(source, label, no_optimize);
        let (run, counters) = run_counted(&built);
        assert_eq!(
            run.exit_code, 0,
            "{label} (no_optimize={no_optimize}): stderr:\n{}",
            run.stderr
        );
        assert_eq!(run.stdout, expected, "{label} (no_optimize={no_optimize})");
        assert_heap_balanced(label, &counters, no_optimize);
        assert_eq!(
            counters.alloc, expected_heap_allocations,
            "{label} (no_optimize={no_optimize}): the channel's own count is part of the total: {counters:?}"
        );
        assert_eq!(
            counters.string_free, counters.string_alloc,
            "{label} (no_optimize={no_optimize}): every string must be freed: {counters:?}"
        );
        assert_built_asan_clean(label, &built, no_optimize);
    });
}

macro_rules! channel_alloc_counting_high_case {
    ($($case_name:ident, $source:literal, $expected_stdout:literal, $expected_heap_allocations:literal;)+) => { $(
        #[test]
        fn $case_name() {
            assert_balanced(
                stringify!($case_name),
                $source,
                $expected_stdout,
                $expected_heap_allocations,
            );
        }
    )+ };
}

channel_alloc_counting_high_case! {
    high_channel_missing_from_counters_or_released_twice_construct_send_receive_drop_balances_alloc_free, "
function entrypoint() -> Nothing {
  let wire: Channel<Int> = Channel<Int>(2)
  wire.send(1)
  wire.send(2)
  let first = wire.receive()
  print(first.or(0))
}
", "1\n", 2;
    high_channel_missing_from_counters_or_released_twice_a_channel_dropped_with_buffered_string_arrays_frees_every_array_and_string, "
function entrypoint() -> Nothing {
  let wire: Channel<Array<String>> = Channel<Array<String>>(2)
  let first: Array<String> = [`a`.toUpperCase(), `b`.toUpperCase()]
  let second: Array<String> = [`c`.toUpperCase()]
  wire.send(first)
  wire.send(second)
  print(`buffered`)
}
", "buffered\n", 6;
}
