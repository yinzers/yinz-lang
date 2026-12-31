mod support;

use support::{
    at_both_optimization_levels, build_source, build_source_keeping_all_overflow_checks, run_built,
    Built, RunOutput,
};

const SOA_SIZE_THRESHOLD_PLUS_SIX: usize = 70;
const BATCHED_BLOCK_NAME: &str = "batch_fast";
const SOA_PHYSICS_LARGE: &str = include_str!("../benches/sweep/yinz/soa_physics_large.ynz");

struct Case {
    label: &'static str,
    starting_accumulator: i64,
    update: &'static str,
    element: fn(usize) -> (i64, i64),
}

impl Case {
    fn program(&self) -> String {
        let elements: Vec<String> = (0..SOA_SIZE_THRESHOLD_PLUS_SIX)
            .map(|position| {
                let (x, y) = (self.element)(position);
                format!("    {{ x: {x}, y: {y}, dx: 0, dy: 0 }}")
            })
            .collect();
        let starting = if self.starting_accumulator == i64::MIN {
            "-9223372036854775807 - 1".to_string()
        } else {
            self.starting_accumulator.to_string()
        };
        format!(
            "shape Player {{
  x: Int
  y: Int
  dx: Int
  dy: Int
}}

function entrypoint() -> Nothing {{
  let players: Array<Player> = [
{}
  ]
  let acc: Int = {starting}
  for (p in players) {{
    {}
  }}
  print(acc.toString())
}}
",
            elements.join(",\n"),
            self.update
        )
    }
}

fn without_temporary_directory(stderr: &str) -> String {
    stderr
        .split_inclusive(char::is_whitespace)
        .map(|word| match word.find("program.ynz") {
            Some(position) => word[position..].to_string(),
            None => word.to_string(),
        })
        .collect()
}

fn ir_names_the_batched_loop(built: &Built) -> bool {
    std::fs::read_to_string(&built.ir)
        .expect("read emitted IR")
        .contains(BATCHED_BLOCK_NAME)
}

fn run_both(case: &Case) -> (RunOutput, RunOutput) {
    let program = case.program();
    let outputs = std::sync::Mutex::new(None);
    at_both_optimization_levels(|no_optimize| {
        let batched_build = build_source(&program, case.label, no_optimize);
        let checked_build =
            build_source_keeping_all_overflow_checks(&program, case.label, no_optimize);
        if no_optimize {
            assert!(
                ir_names_the_batched_loop(&batched_build),
                "{}: the loop must be checked once after the loop",
                case.label
            );
            assert!(
                !ir_names_the_batched_loop(&checked_build),
                "{}: --keep-all-overflow-checks must keep the loop checked on every add",
                case.label
            );
        }
        let batched = run_built(&batched_build);
        let checked = run_built(&checked_build);
        assert_eq!(
            batched.stdout, checked.stdout,
            "{}: stdout differs",
            case.label
        );
        assert_eq!(
            without_temporary_directory(&batched.stderr),
            without_temporary_directory(&checked.stderr),
            "{}: the panic message or source place differs",
            case.label
        );
        assert_eq!(
            batched.exit_code, checked.exit_code,
            "{}: exit code differs",
            case.label
        );
        *outputs.lock().expect("outputs lock") = Some((batched, checked));
    });
    outputs
        .into_inner()
        .expect("outputs lock")
        .expect("at_both_optimization_levels runs the body")
}

fn assert_prints(case: &Case, expected: &str) {
    let (batched, _) = run_both(case);
    assert_eq!(
        batched.exit_code, 0,
        "{}: stderr:\n{}",
        case.label, batched.stderr
    );
    assert_eq!(batched.stdout, expected, "{}", case.label);
}

fn assert_overflows(case: &Case, operator: &str) {
    let (batched, _) = run_both(case);
    assert_ne!(
        batched.exit_code, 0,
        "{}: printed {}",
        case.label, batched.stdout
    );
    assert!(
        batched
            .stderr
            .contains(&format!("Int overflow in '{operator}'")),
        "{}: stderr was {}",
        case.label,
        batched.stderr
    );
}

#[test]
fn high_tier_small_terms_print_the_same_sum_as_the_checked_build() {
    assert_prints(
        &Case {
            label: "small terms",
            starting_accumulator: 5,
            update: "acc = acc + p.x + p.y",
            element: |position| (position as i64, 2 * position as i64),
        },
        "7250\n",
    );
}

#[test]
fn high_tier_positive_overflow_fails_with_the_checked_builds_message() {
    assert_overflows(
        &Case {
            label: "positive overflow",
            starting_accumulator: 0,
            update: "acc = acc + p.x + p.y",
            element: |_| (2305843009213693952, 1),
        },
        "+",
    );
}

#[test]
fn high_tier_negative_overflow_fails_with_the_checked_builds_message() {
    assert_overflows(
        &Case {
            label: "negative overflow",
            starting_accumulator: 0,
            update: "acc = acc - p.x - p.y",
            element: |_| (2305843009213693952, 1),
        },
        "-",
    );
}

#[test]
fn high_tier_terms_that_cancel_out_print_the_checked_builds_result() {
    assert_prints(
        &Case {
            label: "terms that cancel",
            starting_accumulator: 0,
            update: "acc = acc + p.x - p.y",
            element: |_| (4611686018427387904, 4611686018427387904),
        },
        "0\n",
    );
}

#[test]
fn high_tier_cancelling_terms_that_overflow_before_they_cancel_still_fail() {
    assert_overflows(
        &Case {
            label: "cancel after overflowing",
            starting_accumulator: 4611686018427387904,
            update: "acc = acc + p.x - p.y",
            element: |_| (4611686018427387904, 4611686018427387904),
        },
        "+",
    );
}

#[test]
fn high_tier_overflow_at_an_intermediate_step_fails_though_the_final_sum_fits() {
    assert_overflows(
        &Case {
            label: "intermediate overflow",
            starting_accumulator: 0,
            update: "acc = acc + p.x + p.y",
            element: |position| match position {
                40 => (9223372036854775807, 0),
                41 => (-9223372036854775807, 0),
                _ => (1, 0),
            },
        },
        "+",
    );
}

#[test]
fn high_tier_a_large_start_value_that_still_fits_prints_the_checked_builds_sum() {
    assert_prints(
        &Case {
            label: "large start that fits",
            starting_accumulator: 4611686018427387905,
            update: "acc = acc + p.x + p.y",
            element: |_| (1, 1),
        },
        "4611686018427388045\n",
    );
}

#[test]
fn high_tier_a_large_start_value_one_step_from_the_limit_overflows_at_the_same_add() {
    assert_overflows(
        &Case {
            label: "large start overflows",
            starting_accumulator: 9223372036854775802,
            update: "acc = acc + p.x + p.y",
            element: |_| (1, 0),
        },
        "+",
    );
}

#[test]
fn high_tier_the_most_negative_start_value_prints_the_checked_builds_sum() {
    assert_prints(
        &Case {
            label: "Int.min start",
            starting_accumulator: i64::MIN,
            update: "acc = acc + p.x + p.y",
            element: |_| (1, 1),
        },
        "-9223372036854775668\n",
    );
}

#[test]
fn high_tier_the_soa_physics_large_loop_vectorizes_and_the_checked_build_does_not() {
    let batched = build_source(SOA_PHYSICS_LARGE, "soa physics large", false);
    let checked =
        build_source_keeping_all_overflow_checks(SOA_PHYSICS_LARGE, "soa physics large", false);
    let vector_bodies = |built: &Built| {
        std::fs::read_to_string(&built.ir)
            .expect("read emitted IR")
            .matches("vector.body")
            .count()
    };
    assert!(
        vector_bodies(&batched) > 0,
        "the batched loop must have a vector body"
    );
    assert_eq!(vector_bodies(&checked), 0);
    let batched_run = run_built(&batched);
    let checked_run = run_built(&checked);
    assert_eq!(batched_run.stdout, checked_run.stdout);
}
