mod support;

use support::typed_member_cases::{program_of, TypedMemberCase, CASES};
use support::{
    assert_built_balanced_and_asan_clean, assert_host_declines_and_prints_like_no_auto_parallel,
    assert_host_spawns_and_prints_like_no_auto_parallel, at_both_optimization_levels, build_source,
    build_source_no_auto_parallel, check_named_cases, ir_call_count, named_case, run_built,
};

const MEMBER_ITERATIONS: &str = "3000000";
const SPAWN_SYMBOL: &str = "ynz_rt_spawn_blocking_joinable";
const WORKER_TRAMPOLINE_PREFIX: &str = "__ynz_spike_trampoline_";

fn run_case_at_both_levels(case: &'static TypedMemberCase, check: fn(&TypedMemberCase, bool)) {
    at_both_optimization_levels(|no_optimize| check(case, no_optimize));
}

fn spawns_each_member_and_prints_what_no_auto_parallel_prints(
    case: &TypedMemberCase,
    no_optimize: bool,
) {
    let program = program_of(case, case.calls.len(), MEMBER_ITERATIONS);
    let parallel = build_source(&program, case.name, no_optimize);
    let sequential = build_source_no_auto_parallel(&program, case.name, no_optimize);
    let parallel_ir = std::fs::read_to_string(&parallel.ir).expect("read the parallel IR");
    let sequential_ir = std::fs::read_to_string(&sequential.ir).expect("read the sequential IR");
    assert_eq!(
        ir_call_count(&parallel_ir, SPAWN_SYMBOL),
        case.calls.len(),
        "{} (no_optimize={no_optimize}): each member must be spawned on the blocking pool",
        case.name
    );
    assert!(
        parallel_ir.contains(WORKER_TRAMPOLINE_PREFIX),
        "{}: the trampoline must be emitted",
        case.name
    );
    assert_eq!(
        ir_call_count(&sequential_ir, SPAWN_SYMBOL),
        0,
        "{}: the --no-auto-parallel build must spawn nothing",
        case.name
    );
    let parallel_run = run_built(&parallel);
    let sequential_run = run_built(&sequential);
    assert_eq!(
        sequential_run.exit_code, 0,
        "{} (no_optimize={no_optimize}): {}",
        case.name, sequential_run.stderr
    );
    assert_eq!(
        parallel_run.exit_code, 0,
        "{} (no_optimize={no_optimize}): {}",
        case.name, parallel_run.stderr
    );
    assert_eq!(
        parallel_run.stdout, sequential_run.stdout,
        "{} (no_optimize={no_optimize}): the parallel build prints something else than --no-auto-parallel",
        case.name
    );
    if !case.expected.is_empty() {
        assert_eq!(
            parallel_run.stdout, case.expected,
            "{} (no_optimize={no_optimize})",
            case.name
        );
    }
}

fn is_balanced_and_asan_clean(case: &TypedMemberCase, no_optimize: bool) {
    let program = program_of(case, case.calls.len(), MEMBER_ITERATIONS);
    let built = build_source(&program, case.name, no_optimize);
    let sequential = build_source_no_auto_parallel(&program, case.name, no_optimize);
    let reference = run_built(&sequential);
    assert_built_balanced_and_asan_clean(case.name, &built, &reference.stdout, no_optimize);
}

#[test]
fn high_every_member_kind_spawns_and_prints_what_no_auto_parallel_prints_at_both_levels() {
    check_named_cases(
        CASES
            .iter()
            .map(|case| {
                let case: &'static TypedMemberCase = case;
                named_case(case.name, move || {
                    run_case_at_both_levels(
                        case,
                        spawns_each_member_and_prints_what_no_auto_parallel_prints,
                    )
                })
            })
            .collect(),
    );
}

#[test]
fn high_every_member_kind_is_balanced_and_asan_clean_at_both_levels() {
    check_named_cases(
        CASES
            .iter()
            .map(|case| {
                let case: &'static TypedMemberCase = case;
                named_case(case.name, move || {
                    run_case_at_both_levels(case, is_balanced_and_asan_clean)
                })
            })
            .collect(),
    );
}

const READ_ONLY_ARRAY_MEMBER: &str = "
function slowRead(values: Array<Int>, rounds: Int) -> Int {
  let total = 0
  let r = 0
  while (r < rounds) {
    for (v in values) {
      total = total + v
    }
    r = r + 1
  }
  return total
}
";

#[test]
fn high_a_failing_member_beside_a_borrowing_member_is_asan_clean_at_both_levels() {
    support::assert_background_group_host_balanced_and_asan_clean(
        READ_ONLY_ARRAY_MEMBER,
        "  let data = [1, 2, 3, 4, 5]\n  let a = crunchThenDivide(0)\n  let b = slowRead(data, 2000000)\n  print(a.toString())\n  print(b.toString())",
        "typed_member_failing_sibling",
        WORKER_TRAMPOLINE_PREFIX,
        400,
    );
}

fn dropped_parent_program(rounds: &str) -> String {
    format!(
        "{READ_ONLY_ARRAY_MEMBER}
function host() -> Nothing {{
  let data = [1, 2, 3, 4, 5]
  let a = slowRead(data, {rounds})
  let b = slowRead(data, {rounds})
  print(a.toString())
  print(b.toString())
}}

function entrypoint() -> Nothing {{
  print(`start`)
  background host()
  wait sleep(150)
  print(`still running`)
}}
"
    )
}

#[test]
fn high_a_parent_dropped_while_borrowing_members_run_frees_nothing_they_still_read() {
    at_both_optimization_levels(|no_optimize| {
        let rounds = if no_optimize { "2000000" } else { "60000000" };
        let program = dropped_parent_program(rounds);
        let built = build_source(&program, "typed_member_dropped_parent", no_optimize);
        let ir = std::fs::read_to_string(&built.ir).expect("read IR");
        assert_eq!(ir_call_count(&ir, SPAWN_SYMBOL), 2);
        let sanitized = support::run_asan_binary_until_tasks_finish(&support::build_asan(&built));
        assert!(
            !sanitized.stderr.contains("AddressSanitizer"),
            "no_optimize={no_optimize}: a member read memory its dropped parent freed:\n{}",
            sanitized.stderr
        );
        assert_eq!(sanitized.exit_code, 0, "{}", sanitized.stderr);
        assert_eq!(
            sanitized.stdout, "start\nstill running\n",
            "the host must still have been running when the program ended"
        );
    });
}

const STRING_LAST_USED_AT_THE_MEMBER_CALL: &str = "function member(label: String) -> Int {
  let total = 0
  let i = 0
  while (i < 20000000) {
    total = (total * 31 + i + label.count()) % 1000003
    i = i + 1
  }
  return total
}

function entrypoint() -> Nothing {
  let first = `alpha-${3 + 4}`
  let second = `omega-${5 + 6}`
  let a = member(first)
  let b = member(second)
  let note = `after-${1 + 1}`
  print(note)
  print(a.toString())
  print(b.toString())
}
";

#[test]
fn high_a_string_whose_last_use_is_the_member_call_stays_alive_until_the_member_ends() {
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(
            STRING_LAST_USED_AT_THE_MEMBER_CALL,
            "typed_member_string_last_use",
            no_optimize,
        );
        let sequential = build_source_no_auto_parallel(
            STRING_LAST_USED_AT_THE_MEMBER_CALL,
            "typed_member_string_last_use",
            no_optimize,
        );
        let ir = std::fs::read_to_string(&built.ir).expect("read IR");
        assert_eq!(ir_call_count(&ir, SPAWN_SYMBOL), 2);
        let reference = run_built(&sequential);
        assert_built_balanced_and_asan_clean(
            "typed_member_string_last_use",
            &built,
            &reference.stdout,
            no_optimize,
        );
    });
}

const SUMMING_MEMBERS: &str = "function reader(values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + values[i % 3].or(0)) % 1000003
    i = i + 1
  }
  return total
}

function writer(lend values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  values.add(total)
  return total
}

function giver(give values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + values[i % 3].or(0)) % 1000003
    i = i + 1
  }
  return total
}

function crunch(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i + seed) % 1000003
    i = i + 1
  }
  return total
}

function constant() -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  return total
}

function nested(rows: Array<Array<Int>>) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  return total + rows.count()
}

function keyed(table: Map<String, Int>) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i) % 1000003
    i = i + 1
  }
  return total + table.count()
}

function named(label: String) -> Int {
  let total = 0
  let i = 0
  while (i < 3000000) {
    total = (total * 31 + i + label.count()) % 1000003
    i = i + 1
  }
  return total
}
";

fn with_members(entry_and_hosts: &str) -> String {
    format!("{SUMMING_MEMBERS}\n{entry_and_hosts}")
}

fn declined_cases() -> Vec<(String, String, &'static str)> {
    vec![
        (
            "lend_position_writes_its_array".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let first = [1, 2, 3]\n  let second = [4, 5, 6]\n  let a = writer(first)\n  let b = writer(second)\n  print(a.toString())\n  print(b.toString())\n  print(first.count().toString())\n}\n"),
            "488037\n488037\n4\n",
        ),
        (
            "array_borrowed_by_one_member_then_given_to_another".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let data = [1, 2, 3]\n  let a = reader(data)\n  let b = giver(data)\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
        (
            "expression_argument".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let seed = 3\n  let a = crunch(seed + 1)\n  let b = crunch(seed + 2)\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
        (
            "string_literal_argument".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let a = named(`alpha`)\n  let b = named(`omega`)\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
        (
            "nested_array_argument".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let rows: Array<Array<Int>> = [[1], [2]]\n  let a = nested(rows)\n  let b = nested(rows)\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
        (
            "map_argument".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let table: Map<String, Int> = {`a`: 1}\n  let a = keyed(table)\n  let b = keyed(table)\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
        (
            "zero_argument_member".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let a = constant()\n  let b = constant()\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
        (
            "array_parameter_of_the_host_passed_on".to_string(),
            with_members("function host(values: Array<Int>) -> Nothing {\n  let a = reader(values)\n  let b = reader(values)\n  print(a.toString())\n  print(b.toString())\n}\n\nfunction entrypoint() -> Nothing {\n  host([1, 2, 3])\n}\n"),
            "",
        ),
        (
            "array_local_assigned_after_its_let".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let data = [1, 2, 3]\n  data = [4, 5, 6]\n  let a = reader(data)\n  let b = reader(data)\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
        (
            "array_local_that_aliases_another_local".to_string(),
            with_members("function entrypoint() -> Nothing {\n  let data = [1, 2, 3]\n  let alias = data\n  let a = reader(alias)\n  let b = reader(alias)\n  print(a.toString())\n  print(b.toString())\n}\n"),
            "",
        ),
    ]
}

#[test]
fn high_members_the_carrier_cannot_carry_decline_and_print_what_no_auto_parallel_prints() {
    let cases = declined_cases();
    check_named_cases(
        cases
            .into_iter()
            .map(|(name, program, expected)| {
                let label = name.clone();
                named_case(&name, move || {
                    let expected = if expected.is_empty() {
                        let reference = build_source_no_auto_parallel(&program, &label, true);
                        run_built(&reference).stdout
                    } else {
                        expected.to_string()
                    };
                    assert_host_declines_and_prints_like_no_auto_parallel(
                        &label, &program, &expected,
                    );
                })
            })
            .collect(),
    );
}

#[test]
fn high_two_members_reading_one_array_spawn_and_print_what_no_auto_parallel_prints() {
    let program = with_members("function entrypoint() -> Nothing {\n  let data = [1, 2, 3]\n  let a = reader(data)\n  let b = reader(data)\n  print(a.toString())\n  print(b.toString())\n  print(data.count().toString())\n}\n");
    let reference = run_built(&build_source_no_auto_parallel(
        &program,
        "shared_read",
        true,
    ));
    assert_host_spawns_and_prints_like_no_auto_parallel("shared_read", &program, &reference.stdout);
}
