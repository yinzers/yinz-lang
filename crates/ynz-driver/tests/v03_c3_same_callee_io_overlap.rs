mod support;

use std::time::{Duration, Instant};

use support::{
    assert_source_balanced_and_asan_clean, at_both_optimization_levels, build_source,
    build_source_no_auto_parallel, run_built,
};

const OVERLAP_SLEEP_MILLIS: u32 = 400;
const MAX_PAIR_TO_SINGLE_WALL_TIME_RATIO: f64 = 1.3;

fn fetch_program(calls: &[&str]) -> String {
    let mut program = format!(
        "function fetch(n: Int) -> Int {{\n    wait sleep({OVERLAP_SLEEP_MILLIS})\n    return n * 10\n}}\n\nfunction entrypoint() -> Nothing {{\n"
    );
    for (position, argument) in calls.iter().enumerate() {
        program.push_str(&format!("    let r{position} = fetch({argument})\n"));
    }
    for position in 0..calls.len() {
        program.push_str(&format!("    print(r{position})\n"));
    }
    program.push_str("}\n");
    program
}

fn wall_time_of_run(label: &str, program: &str, expected_stdout: &str) -> Duration {
    let built = build_source(program, label, false);
    let started = Instant::now();
    let run = run_built(&built);
    let wall_time = started.elapsed();
    assert_eq!(run.exit_code, 0, "{label}: {}", run.stderr);
    assert_eq!(run.stdout, expected_stdout, "{label}");
    wall_time
}

#[test]
fn high_tier_two_same_callee_io_calls_take_about_one_calls_wall_time() {
    let one_call = wall_time_of_run("one fetch", &fetch_program(&["1"]), "10\n");
    let two_calls = wall_time_of_run("two fetches", &fetch_program(&["1", "2"]), "10\n20\n");
    let ratio = two_calls.as_secs_f64() / one_call.as_secs_f64();
    assert!(
        ratio < MAX_PAIR_TO_SINGLE_WALL_TIME_RATIO,
        "two same-callee calls took {two_calls:?}, one call {one_call:?} (ratio {ratio:.2})"
    );
}

macro_rules! same_callee_pair_case {
    ($($case_name:ident, $callee_source:literal, $call_a:literal, $call_b:literal, $print_a:literal, $print_b:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            let program = format!(
                "{}\nfunction entrypoint() -> Nothing {{\n    let a = {}\n    let b = {}\n    {}\n    {}\n}}\n",
                $callee_source, $call_a, $call_b, $print_a, $print_b
            );
            assert_pair_overlaps_and_prints_like_no_auto_parallel(
                stringify!($case_name),
                &program,
                $expected_stdout,
            );
        }
    )+ };
}

fn assert_pair_overlaps_and_prints_like_no_auto_parallel(
    label: &str,
    program: &str,
    expected_stdout: &str,
) {
    at_both_optimization_levels(|no_optimize| {
        let overlapped = build_source(program, label, no_optimize);
        let sequential = build_source_no_auto_parallel(program, label, no_optimize);
        let overlapped_ir = std::fs::read_to_string(&overlapped.ir).expect("read overlapped IR");
        let sequential_ir = std::fs::read_to_string(&sequential.ir).expect("read sequential IR");
        assert!(
            overlapped_ir.contains("par_cf_") && !sequential_ir.contains("par_cf_"),
            "{label} (no_optimize={no_optimize}): the pair must form an overlap group, or this proves nothing"
        );
        let overlapped_run = run_built(&overlapped);
        let sequential_run = run_built(&sequential);
        assert_eq!(
            overlapped_run.exit_code, 0,
            "{label}: {}",
            overlapped_run.stderr
        );
        assert_eq!(
            overlapped_run.stdout, sequential_run.stdout,
            "{label} (no_optimize={no_optimize}): overlapped output differs from --no-auto-parallel"
        );
        assert_eq!(overlapped_run.stdout, expected_stdout, "{label}");
    });
}

same_callee_pair_case! {
    high_tier_two_same_callee_int_calls_return_their_own_results, "function fetch(n: Int) -> Int {\n    wait sleep(5)\n    return n * 10\n}\n", "fetch(1)", "fetch(2)", "print(a)", "print(b)", "10\n20\n";
    high_tier_two_same_callee_string_calls_return_their_own_results, "function fetch(n: Int) -> String {\n    wait sleep(5)\n    return `row${n}`\n}\n", "fetch(1)", "fetch(2)", "print(a)", "print(b)", "row1\nrow2\n";
    high_tier_two_same_callee_number_errors_calls_return_their_own_results, "function fetch(which: Int) -> Number errors {\n    wait sleep(5)\n    if (which == 0) {\n        return 24.50\n    }\n    return 31.75\n}\n", "fetch(0)", "fetch(1)", "print(a.or(0.0).toString())", "print(b.or(0.0).toString())", "24.50\n31.75\n";
    high_tier_two_same_callee_int_errors_calls_return_their_own_results, "function fetch(n: Int) -> Int errors {\n    wait sleep(5)\n    return n + 100\n}\n", "fetch(1)", "fetch(2)", "print(a.or(0))", "print(b.or(0))", "101\n102\n";
}

#[test]
fn high_tier_same_callee_groups_in_nested_blocks_and_a_reused_slot_print_like_no_auto_parallel_and_stay_asan_clean(
) {
    let program = "function fetch(n: Int) -> Int {
    wait sleep(5)
    return n * 10
}

function entrypoint() -> Nothing {
    let a = fetch(1)
    let b = fetch(2)
    let c = fetch(3)
    print(a + b + c)
    if (a > 0) {
        let d = fetch(4)
        let e = fetch(5)
        print(d + e)
    }
    for (i in range(0, 2)) {
        let f = fetch(i)
        let g = fetch(i + 10)
        print(f + g)
    }
    let h = fetch(7)
    print(h)
}
";
    let expected = "60\n90\n100\n120\n70\n";
    assert_pair_overlaps_and_prints_like_no_auto_parallel(
        "same_callee_nested_groups",
        program,
        expected,
    );
    assert_source_balanced_and_asan_clean("same_callee_nested_groups", program, expected);
}

#[test]
fn high_tier_two_recursive_calls_of_the_enclosing_function_stay_sequential() {
    let program = "function down(n: Int) -> Int {
    wait sleep(1)
    if (n <= 0) {
        return 0
    }
    let a = down(n - 1)
    let b = down(n - 2)
    return a + b + 1
}

function entrypoint() -> Nothing {
    let r = down(3)
    print(r)
}
";
    assert_source_balanced_and_asan_clean("recursive_pair", program, "4\n");
}
