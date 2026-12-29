mod support;

use support::{
    at_both_optimization_levels, build_source, build_source_no_auto_parallel, check_named_cases,
    named_case, run_built,
};

const HELPER_FUNCTIONS: &str = "function other(n: Int) -> Int {
    wait sleep(1)
    return n * 10
}

function another(n: Int) -> Int {
    wait sleep(1)
    return n + 7
}

function plain(n: Int) -> Int {
    return n + 1
}

function crunch(seed: Int) -> Int {
    let total = 0
    let i = 0
    while (i < 200000) {
        total = (total * 31 + i + seed) % 1000003
        i = i + 1
    }
    return total
}
";

struct SelfCallShape {
    name: &'static str,
    statements: &'static str,
    result: &'static str,
}

const SHAPES: &[SelfCallShape] = &[
    SelfCallShape {
        name: "high_self_call_then_io_call",
        statements: "let a = down(n - 1)\n    let b = other(n)",
        result: "a + b",
    },
    SelfCallShape {
        name: "high_io_call_then_self_call",
        statements: "let b = other(n)\n    let a = down(n - 1)",
        result: "a + b",
    },
    SelfCallShape {
        name: "high_self_call_between_two_io_calls",
        statements: "let b = other(n)\n    let a = down(n - 1)\n    let c = another(n)",
        result: "a + b + c",
    },
    SelfCallShape {
        name: "high_self_call_then_cpu_call",
        statements: "let a = down(n - 1)\n    let b = crunch(n)",
        result: "a + b",
    },
    SelfCallShape {
        name: "high_cpu_call_then_self_call",
        statements: "let b = crunch(n)\n    let a = down(n - 1)",
        result: "a + b",
    },
    SelfCallShape {
        name: "high_self_call_beside_cpu_and_io_calls",
        statements: "let b = crunch(n)\n    let c = other(n)\n    let a = down(n - 1)",
        result: "a + b + c",
    },
    SelfCallShape {
        name: "high_self_call_then_plain_call",
        statements: "let a = down(n - 1)\n    let b = plain(n)",
        result: "a + b",
    },
    SelfCallShape {
        name: "high_two_self_calls",
        statements: "let a = down(n - 1)\n    let b = down(n - 2)",
        result: "a + b",
    },
    SelfCallShape {
        name: "high_two_self_calls_then_io_call",
        statements: "let a = down(n - 1)\n    let b = down(n - 2)\n    let c = other(n)",
        result: "a + b + c",
    },
];

fn program_of(shape: &SelfCallShape) -> String {
    format!(
        "{HELPER_FUNCTIONS}
function down(n: Int) -> Int {{
    wait sleep(1)
    if (n <= 0) {{
        return 0
    }}
    {}
    return {}
}}

function entrypoint() -> Nothing {{
    let result = down(4)
    print(result)
}}
",
        shape.statements, shape.result
    )
}

fn builds_and_prints_what_no_auto_parallel_prints(shape: &'static SelfCallShape) {
    let program = program_of(shape);
    at_both_optimization_levels(|no_optimize| {
        let sequential = build_source_no_auto_parallel(&program, shape.name, no_optimize);
        let sequential_run = run_built(&sequential);
        assert_eq!(
            sequential_run.exit_code, 0,
            "{} (no_optimize={no_optimize}): {}",
            shape.name, sequential_run.stderr
        );
        let overlapped = build_source(&program, shape.name, no_optimize);
        let overlapped_run = run_built(&overlapped);
        assert_eq!(
            overlapped_run.exit_code, 0,
            "{} (no_optimize={no_optimize}): {}",
            shape.name, overlapped_run.stderr
        );
        assert_eq!(
            overlapped_run.stdout, sequential_run.stdout,
            "{} (no_optimize={no_optimize}): the auto-parallel build prints something else than --no-auto-parallel",
            shape.name
        );
    });
}

#[test]
fn high_every_self_call_shape_builds_and_prints_what_no_auto_parallel_prints_at_both_levels() {
    check_named_cases(
        SHAPES
            .iter()
            .map(|shape| {
                named_case(shape.name, move || {
                    builds_and_prints_what_no_auto_parallel_prints(shape)
                })
            })
            .collect(),
    );
}
