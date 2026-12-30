mod support;

use support::{
    assert_source_asan_and_leaks_clean, at_both_optimization_levels, build_asan, build_source,
    check_cases_in_parallel, run_asan_binary_detecting_leaks, run_built, source_case,
};

fn print_converted_float(setup: &str) -> String {
    format!(
        "function entrypoint() -> Nothing {{
  let zero: Float = 0.0
{setup}
  let converted = value.toNumber()
  print(converted * converted)
}}
"
    )
}

fn print_converted_float_unsquared(setup: &str) -> String {
    format!(
        "function entrypoint() -> Nothing {{
  let zero: Float = 0.0
{setup}
  print(value.toNumber())
}}
"
    )
}

#[test]
fn high_float_to_number_fails_to_link_instead_of_converting_to_the_shortest_decimal() {
    check_cases_in_parallel(&vec![
        source_case(
            "tenth squared",
            print_converted_float("  let value: Float = 0.1"),
            "0.01\n",
        ),
        source_case(
            "digits already lost by adding",
            print_converted_float_unsquared(
                "  let first: Float = 0.1\n  let second: Float = 0.2\n  let value: Float = first + second",
            ),
            "0.30000000000000004\n",
        ),
        source_case(
            "whole value",
            print_converted_float_unsquared("  let value: Float = 3.0"),
            "3\n",
        ),
        source_case(
            "negative value",
            print_converted_float_unsquared(
                "  let magnitude: Float = 2.5\n  let value: Float = zero - magnitude",
            ),
            "-2.5\n",
        ),
        source_case(
            "negative zero",
            print_converted_float_unsquared(
                "  let magnitude: Float = 2.5\n  let negative: Float = zero - magnitude\n  let value: Float = zero * negative",
            ),
            "0\n",
        ),
        source_case(
            "tiny magnitude",
            print_converted_float_unsquared(
                "  let value: Float = 0.000000000000000000000000000000000000001",
            ),
            "0.000000000000000000000000000000000000001\n",
        ),
        source_case(
            "largest Float keeps its 17 shortest digits",
            print_converted_float_unsquared("  let value: Float = Float.max"),
            &format!("17976931348623157{}\n", "0".repeat(292)),
        ),
    ], |case| case.name.clone(), |case| {
        assert_source_asan_and_leaks_clean(&case.name, &case.source, &case.expected);
    });
}

struct UnconvertibleFloat {
    name: &'static str,
    setup: &'static str,
    message_start: &'static str,
}

const UNCONVERTIBLE_FLOATS: [UnconvertibleFloat; 3] = [
    UnconvertibleFloat {
        name: "not a number",
        setup: "  let value: Float = zero / zero",
        message_start: "RUNTIME ERROR: Float.toNumber() cannot convert NaN at ",
    },
    UnconvertibleFloat {
        name: "infinity",
        setup: "  let one: Float = 1.0\n  let value: Float = one / zero",
        message_start: "RUNTIME ERROR: Float.toNumber() cannot convert infinity at ",
    },
    UnconvertibleFloat {
        name: "negative infinity",
        setup: "  let one: Float = 1.0\n  let below: Float = zero - one\n  let value: Float = below / zero",
        message_start: "RUNTIME ERROR: Float.toNumber() cannot convert negative infinity at ",
    },
];

#[test]
fn high_float_to_number_fails_to_link_instead_of_stopping_on_nan_and_infinity() {
    for unconvertible in &UNCONVERTIBLE_FLOATS {
        let program = format!(
            "function entrypoint() -> Nothing {{
  let zero: Float = 0.0
  print(`before`)
{}
  let converted = value.toNumber()
  print(converted)
}}
",
            unconvertible.setup
        );
        at_both_optimization_levels(|no_optimize| {
            let built = build_source(&program, unconvertible.name, no_optimize);
            let runs = [
                ("plain", run_built(&built)),
                (
                    "asan with leaks",
                    run_asan_binary_detecting_leaks(&build_asan(&built)),
                ),
            ];
            for (how, run) in runs {
                let context = format!("{} ({how}, no_optimize={no_optimize})", unconvertible.name);
                assert_ne!(run.exit_code, 0, "{context}: must stop the program");
                assert!(
                    run.stderr.starts_with(unconvertible.message_start),
                    "{context}: stderr:\n{}",
                    run.stderr
                );
                assert!(
                    run.stderr.contains("Float.min && value <= Float.max"),
                    "{context}: the message names what to do instead; stderr:\n{}",
                    run.stderr
                );
                assert!(
                    !run.stderr.contains("Sanitizer"),
                    "{context}: sanitizer report:\n{}",
                    run.stderr
                );
                assert_eq!(
                    run.stdout, "before\n",
                    "{context}: stdout is flushed before the stop"
                );
            }
        });
    }
}
