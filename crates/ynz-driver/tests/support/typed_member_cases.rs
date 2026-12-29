const SPAWN_CHECK_MEMBER_ITERATIONS: &str = "3000000";
const FLOAT_SPAWN_CHECK_MEMBER_ITERATIONS: &str = "300000";
const STEADY_TIMED_MEMBER_ITERATIONS: &str = "40000000";
const SLOW_TIMED_MEMBER_ITERATIONS: &str = "4000000";
const SLOWEST_TIMED_MEMBER_ITERATIONS: &str = "1000000";

pub struct TypedMemberCase {
    pub name: &'static str,
    pub functions: &'static str,
    pub setup: &'static str,
    pub calls: &'static [&'static str],
    pub shows: &'static [&'static str],
    pub expected: &'static str,
    pub timed_iterations: &'static str,
    pub spawn_check_iterations: &'static str,
}

const SEED_CHURN: &str = "let total = 0
  let i = 0
  while (i < __ITER__) {
    total = (total * 31 + i + seed) % 1000003
    i = i + 1
  }";

pub fn program_of(case: &TypedMemberCase, member_count: usize, iterations: &str) -> String {
    let mut program = case
        .functions
        .replace("__SEED_CHURN__", SEED_CHURN)
        .replace("__ITER__", iterations);
    program.push_str("\nfunction entrypoint() -> Nothing {\n");
    program.push_str(case.setup);
    for (position, call) in case.calls.iter().take(member_count).enumerate() {
        program.push_str(&format!("  let r{position} = {call}\n"));
    }
    for (position, show) in case.shows.iter().take(member_count).enumerate() {
        program.push_str(&show.replace("{r}", &format!("r{position}")));
    }
    program.push_str("}\n");
    program
}

const FLOAT_ARG: TypedMemberCase = TypedMemberCase {
    name: "float_argument",
    functions: "function member(seed: Float) -> Int {
  let x = seed
  let i = 0
  let hits = 0
  while (i < __ITER__) {
    x = x * 0.5.toFloat() + 1.0.toFloat()
    if (x > 1.9.toFloat()) {
      hits = hits + 1
    }
    i = i + 1
  }
  return hits
}
",
    setup: "  let first: Float = 0.0.toFloat()\n  let second: Float = 1.0.toFloat()\n",
    calls: &["member(first)", "member(second)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "299996\n299997\n",
    timed_iterations: SLOWEST_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: FLOAT_SPAWN_CHECK_MEMBER_ITERATIONS,
};

const STRING_ARG: TypedMemberCase = TypedMemberCase {
    name: "string_argument",
    functions: "function member(label: String) -> Int {
  let total = 0
  let i = 0
  while (i < __ITER__) {
    total = (total * 31 + i + label.count()) % 1000003
    i = i + 1
  }
  return total
}
",
    setup: "  let first = `alpha`\n  let second = `omega!`\n",
    calls: &["member(first)", "member(second)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "693323\n334379\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const BOOLEAN_ARG: TypedMemberCase = TypedMemberCase {
    name: "boolean_argument",
    functions: "function member(flag: Boolean) -> Int {
  let total = 0
  let i = 0
  while (i < __ITER__) {
    if (flag) {
      total = (total * 31 + i) % 1000003
    }
    if (flag == false) {
      total = (total * 17 + i) % 1000003
    }
    i = i + 1
  }
  return total
}
",
    setup: "  let yes = true\n  let no = false\n",
    calls: &["member(yes)", "member(no)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "488037\n840133\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const ARRAY_ARG: TypedMemberCase = TypedMemberCase {
    name: "array_argument_shared_by_both_members",
    functions: "function member(values: Array<Int>) -> Int {
  let total = 0
  let i = 0
  while (i < __ITER__) {
    total = (total * 31 + values[i % 5].or(0)) % 1000003
    i = i + 1
  }
  return total
}
",
    setup: "  let first = [1, 2, 3, 4, 5]\n  let second = [5, 4, 3, 2, 1]\n",
    calls: &["member(first)", "member(second)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "143661\n702684\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const TWO_ARGS: TypedMemberCase = TypedMemberCase {
    name: "array_and_int_arguments",
    functions: "function member(values: Array<Int>, step: Int) -> Int {
  let total = 0
  let i = 0
  while (i < __ITER__) {
    total = (total * 31 + values[i % 5].or(0) + step) % 1000003
    i = i + 1
  }
  return total
}
",
    setup: "  let data = [1, 2, 3, 4, 5]\n",
    calls: &["member(data, 3)", "member(data, 9)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "66832\n913177\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const THREE_ARGS: TypedMemberCase = TypedMemberCase {
    name: "string_float_and_array_arguments_returning_float",
    functions: "function member(label: String, scale: Float, values: Array<Int>) -> Float {
  let x = 0.0.toFloat()
  let i = 0
  while (i < __ITER__) {
    x = x * 0.5.toFloat() + scale
    i = i + 1
  }
  return x + label.count().toFloat() + values.count().toFloat()
}
",
    setup: "  let data = [1, 2, 3, 4, 5]\n  let first = `alpha`\n  let second = `omega!`\n  let lighter: Float = 4.0.toFloat()\n  let heavier: Float = 8.0.toFloat()\n",
    calls: &["member(first, lighter, data)", "member(second, heavier, data)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "18\n27\n",
    timed_iterations: SLOW_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: FLOAT_SPAWN_CHECK_MEMBER_ITERATIONS,
};

const FLOAT_RESULT: TypedMemberCase = TypedMemberCase {
    name: "float_result",
    functions: "function member(seed: Int) -> Float {
  let x = 0.0.toFloat()
  let i = 0
  while (i < __ITER__) {
    x = x * 0.5.toFloat() + seed.toFloat()
    i = i + 1
  }
  return x
}
",
    setup: "",
    calls: &["member(3)", "member(5)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "6\n10\n",
    timed_iterations: SLOW_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: FLOAT_SPAWN_CHECK_MEMBER_ITERATIONS,
};

const STRING_RESULT: TypedMemberCase = TypedMemberCase {
    name: "string_result",
    functions: "function member(seed: Int) -> String {
  __SEED_CHURN__
  return total.toString()
}
",
    setup: "",
    calls: &["member(3)", "member(5)"],
    shows: &["  print({r})\n", "  print({r})\n"],
    expected: "411208\n693323\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const BOOLEAN_RESULT: TypedMemberCase = TypedMemberCase {
    name: "boolean_result",
    functions: "function member(seed: Int) -> Boolean {
  __SEED_CHURN__
  return total % 2 == 0
}
",
    setup: "",
    calls: &["member(3)", "member(5)"],
    shows: &["  print({r}.toString())\n", "  print({r}.toString())\n"],
    expected: "true\nfalse\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const ARRAY_RESULT: TypedMemberCase = TypedMemberCase {
    name: "array_result",
    functions: "function member(seed: Int) -> Array<Int> {
  __SEED_CHURN__
  return [total, seed, total + seed]
}
",
    setup: "",
    calls: &["member(3)", "member(5)"],
    shows: &[
        "  print({r}[0].or(0).toString())\n  print({r}[2].or(0).toString())\n",
        "  print({r}[0].or(0).toString())\n  print({r}[1].or(0).toString())\n",
    ],
    expected: "411208\n411211\n693323\n5\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const SHAPE_RESULT: TypedMemberCase = TypedMemberCase {
    name: "shape_result",
    functions: "shape Tally {
  total: Int
  seed: Int
}

function member(seed: Int) -> Tally {
  __SEED_CHURN__
  let tally: Tally = { total: total, seed: seed }
  return tally
}
",
    setup: "",
    calls: &["member(3)", "member(5)"],
    shows: &[
        "  print({r}.total.toString())\n",
        "  print({r}.total.toString())\n  print({r}.seed.toString())\n",
    ],
    expected: "411208\n693323\n5\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const SHAPE_WITH_STRING_RESULT: TypedMemberCase = TypedMemberCase {
    name: "shape_result_owning_a_string",
    functions: "shape Report {
  label: String
  total: Int
  scale: Float
}

function member(seed: Int) -> Report {
  __SEED_CHURN__
  let report: Report = { label: `member-${seed}`, total: total, scale: 2.5.toFloat() }
  return report
}
",
    setup: "",
    calls: &["member(3)", "member(5)"],
    shows: &[
        "  print({r}.label)\n  print({r}.total.toString())\n",
        "  print({r}.label)\n  print({r}.total.toString())\n",
    ],
    expected: "member-3\n411208\nmember-5\n693323\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const SHAPE_ERRORS_RESULT: TypedMemberCase = TypedMemberCase {
    name: "shape_errors_result_issue_553",
    functions: "shape Tally {
  total: Int
  seed: Int
}

function member(seed: Int) -> Tally errors {
  __SEED_CHURN__
  let tally: Tally = { total: total, seed: seed }
  return tally
}
",
    setup: "  let fallback: Tally = { total: 0, seed: 0 }\n",
    calls: &["member(3)", "member(5)"],
    shows: &[
        "  print({r}.or(fallback).total.toString())\n",
        "  print({r}.or(fallback).total.toString())\n  print({r}.or(fallback).seed.toString())\n",
    ],
    expected: "411208\n693323\n5\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const SHAPE_WITH_STRING_ERRORS_RESULT: TypedMemberCase = TypedMemberCase {
    name: "shape_errors_result_owning_a_string_issue_553",
    functions: "shape Report {
  label: String
  total: Int
}

function member(seed: Int) -> Report errors {
  __SEED_CHURN__
  let report: Report = { label: `member-${seed}`, total: total }
  return report
}
",
    setup: "  let fallback: Report = { label: `none`, total: 0 }\n",
    calls: &["member(3)", "member(5)"],
    shows: &[
        "  print({r}.or(fallback).label)\n  print({r}.or(fallback).total.toString())\n",
        "  print({r}.or(fallback).label)\n  print({r}.or(fallback).total.toString())\n",
    ],
    expected: "member-3\n411208\nmember-5\n693323\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const FIXED_ERRORS_RESULT: TypedMemberCase = TypedMemberCase {
    name: "fixed_errors_result",
    functions: "function member(seed: Int) -> Fixed<Int, 3> errors {
  __SEED_CHURN__
  let row: Fixed<Int> = [total, seed, 7]
  return row
}
",
    setup: "  let fallback: Fixed<Int> = [0, 0, 0]\n",
    calls: &["member(3)", "member(5)"],
    shows: &[
        "  print({r}.or(fallback)[0].or(0).toString())\n",
        "  print({r}.or(fallback)[0].or(0).toString())\n  print({r}.or(fallback)[1].or(0).toString())\n",
    ],
    expected: "411208\n693323\n5\n",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

const THREE_MEMBERS: TypedMemberCase = TypedMemberCase {
    name: "three_members_one_borrowed_string",
    functions: "function member(label: String, step: Int) -> Int {
  let total = 0
  let i = 0
  while (i < __ITER__) {
    total = (total * 31 + i + step + label.count()) % 1000003
    i = i + 1
  }
  return total
}
",
    setup: "  let label = `alpha`\n",
    calls: &["member(label, 1)", "member(label, 2)", "member(label, 3)"],
    shows: &[
        "  print({r}.toString())\n",
        "  print({r}.toString())\n",
        "  print({r}.toString())\n",
    ],
    expected: "",
    timed_iterations: STEADY_TIMED_MEMBER_ITERATIONS,
    spawn_check_iterations: SPAWN_CHECK_MEMBER_ITERATIONS,
};

pub const CASES: [&TypedMemberCase; 16] = [
    &FLOAT_ARG,
    &STRING_ARG,
    &BOOLEAN_ARG,
    &ARRAY_ARG,
    &TWO_ARGS,
    &THREE_ARGS,
    &FLOAT_RESULT,
    &STRING_RESULT,
    &BOOLEAN_RESULT,
    &ARRAY_RESULT,
    &SHAPE_RESULT,
    &SHAPE_WITH_STRING_RESULT,
    &SHAPE_ERRORS_RESULT,
    &SHAPE_WITH_STRING_ERRORS_RESULT,
    &FIXED_ERRORS_RESULT,
    &THREE_MEMBERS,
];
