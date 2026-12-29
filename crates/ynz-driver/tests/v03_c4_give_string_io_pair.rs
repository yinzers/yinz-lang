mod support;

use support::{
    assert_heap_balanced, assert_strings_balanced, at_both_optimization_levels, build_source,
    build_source_no_auto_parallel, run_counted,
};

const GIVE_STRING_CALLEE: &str = "function fetchGive(give label: String) -> Int {
  wait sleep(10)
  return label.count()
}
";
const SHARE_STRING_CALLEE: &str = "function fetchShare(label: String) -> Int {
  wait sleep(10)
  return label.count() + 1
}
";
const SHARE_NUMBER_CALLEE: &str = "function fetchNumber(n: Int) -> Int {
  wait sleep(10)
  return n + 1
}
";
const GIVE_ARRAY_CALLEE: &str = "function fetchGiveRows(give rows: Array<String>) -> Int {
  wait sleep(10)
  return rows.count()
}
";

fn io_pair_program(
    callees: &[&str],
    bindings: &str,
    first_call: &str,
    second_call: &str,
) -> String {
    format!(
        "{}\nfunction entrypoint() -> Nothing {{\n{bindings}  let a = {first_call}\n  let b = {second_call}\n  print(a.toString())\n  print(b.toString())\n}}\n",
        callees.concat()
    )
}

fn assert_pair_prints_like_no_auto_parallel_and_balances(
    label: &str,
    program: &str,
    expected_stdout: &str,
) {
    at_both_optimization_levels(|no_optimize| {
        let overlapped = build_source(program, label, no_optimize);
        let sequential = build_source_no_auto_parallel(program, label, no_optimize);
        let (overlapped_run, overlapped_counters) = run_counted(&overlapped);
        let (sequential_run, _) = run_counted(&sequential);
        assert_eq!(
            overlapped_run.exit_code, 0,
            "{label} (no_optimize={no_optimize}): {}",
            overlapped_run.stderr
        );
        assert_eq!(
            overlapped_run.stdout, sequential_run.stdout,
            "{label} (no_optimize={no_optimize}): overlapped output differs from --no-auto-parallel"
        );
        assert_eq!(overlapped_run.stdout, expected_stdout, "{label}");
        assert_heap_balanced(label, &overlapped_counters, no_optimize);
        assert_strings_balanced(label, &overlapped_counters, no_optimize);
    });
}

macro_rules! give_string_io_pair_case {
    ($($case_name:ident, [$($callee:expr),+], $bindings:literal, $first_call:literal, $second_call:literal, $expected_stdout:literal;)+) => { $(
        #[test]
        fn $case_name() {
            let program = io_pair_program(&[$($callee),+], $bindings, $first_call, $second_call);
            assert_pair_prints_like_no_auto_parallel_and_balances(
                stringify!($case_name),
                &program,
                $expected_stdout,
            );
        }
    )+ };
}

give_string_io_pair_case! {
    high_tier_ice_no_frame_slot_when_first_io_member_gives_a_string_and_second_takes_one, [GIVE_STRING_CALLEE, SHARE_STRING_CALLEE], "  let one = `alpha`\n  let two = `omega!`\n", "fetchGive(one)", "fetchShare(two)", "5\n7\n";
    high_tier_ice_no_frame_slot_when_both_io_members_give_a_string, [GIVE_STRING_CALLEE], "  let one = `alpha`\n  let two = `omega!`\n", "fetchGive(one)", "fetchGive(two)", "5\n6\n";
    high_tier_first_io_member_gives_a_string_and_second_takes_no_string, [GIVE_STRING_CALLEE, SHARE_NUMBER_CALLEE], "  let one = `alpha`\n", "fetchGive(one)", "fetchNumber(6)", "5\n7\n";
    high_tier_only_second_io_member_gives_a_string, [GIVE_STRING_CALLEE, SHARE_STRING_CALLEE], "  let one = `alpha`\n  let two = `omega!`\n", "fetchShare(one)", "fetchGive(two)", "6\n6\n";
    high_tier_neither_io_member_gives_a_string, [SHARE_STRING_CALLEE], "  let one = `alpha`\n  let two = `omega!`\n", "fetchShare(one)", "fetchShare(two)", "6\n7\n";
    high_tier_first_io_member_gives_an_array_and_second_takes_a_string, [GIVE_ARRAY_CALLEE, SHARE_STRING_CALLEE], "  let rows = [`a`, `bb`]\n  let two = `omega!`\n", "fetchGiveRows(rows)", "fetchShare(two)", "2\n7\n";
}
