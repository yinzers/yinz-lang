mod support;

use support::{at_both_optimization_levels, build_source, run_built_with_env};

const ELEMENT_COUNT: i64 = 80;
const LINES_MENTIONING_ONE_CAPACITY_CHECK: usize = 3;

fn soa_program(loop_waits: bool) -> String {
    let items: Vec<String> = (0..ELEMENT_COUNT)
        .map(|item| format!("{{ x: {item}, y: {} }}", item * 2))
        .collect();
    let wait_in_loop = if loop_waits {
        "\n    wait sleep(0)"
    } else {
        ""
    };
    format!(
        "shape Point {{\n  x: Int\n  y: Int\n}}\n\n\
         function entrypoint() -> Nothing {{\n  \
         let pts: Array<Point> = [{items}]\n  \
         let fallback: Point = {{ x: 0 - 1, y: 0 - 1 }}\n  \
         let total: Int = 0\n  \
         for (p in pts) {{\n    total = total + p.x + p.y{wait_in_loop}\n  }}\n  \
         print(total)\n  \
         let first = pts[0].or(fallback)\n  \
         let last = pts[{last}].or(fallback)\n  \
         let past = pts[{count}].or(fallback)\n  \
         let before = pts[0 - 1].or(fallback)\n  \
         let past_by_total = pts[total].or(fallback)\n  \
         let before_by_total = pts[0 - total].or(fallback)\n  \
         print(`${{first.x}} ${{first.y}}`)\n  \
         print(`${{last.x}} ${{last.y}}`)\n  \
         print(`${{past.x}} ${{past.y}}`)\n  \
         print(`${{before.x}} ${{before.y}}`)\n  \
         print(`${{past_by_total.x}} ${{past_by_total.y}}`)\n  \
         print(`${{before_by_total.x}} ${{before_by_total.y}}`)\n}}\n",
        items = items.join(", "),
        last = ELEMENT_COUNT - 1,
        count = ELEMENT_COUNT,
    )
}

fn expected_output() -> String {
    let total: i64 = (0..ELEMENT_COUNT).map(|item| item * 3).sum();
    format!(
        "{total}\n0 0\n{} {}\n-1 -1\n-1 -1\n-1 -1\n-1 -1\n",
        ELEMENT_COUNT - 1,
        (ELEMENT_COUNT - 1) * 2
    )
}

fn lines_declaring_capacity_check(ir: &str, loop_site: &str) -> usize {
    ir.lines()
        .filter(|line| line.contains(&format!("%{loop_site}_soa_ib")))
        .count()
}

fn assert_loop_reads_skip_the_capacity_check_and_stray_reads_keep_it(
    label: &str,
    loop_waits: bool,
    loop_site: &str,
) {
    let program = soa_program(loop_waits);
    at_both_optimization_levels(|no_optimize| {
        let built = build_source(&program, label, no_optimize);
        let output = run_built_with_env(&built, &[]);
        assert_eq!(
            output.stdout,
            expected_output(),
            "{label} (no_optimize={no_optimize}): wrong output; stderr: {}",
            output.stderr
        );
        assert_eq!(
            output.exit_code, 0,
            "{label} (no_optimize={no_optimize}): the program must exit cleanly"
        );
        if no_optimize {
            let ir = std::fs::read_to_string(&built.ir).expect("read the emitted IR");
            assert!(
                ir.contains("_soa_ib"),
                "{label}: the indexed reads outside the loop must keep their capacity check, and the program must be SoA-admitted or this test proves nothing"
            );
            assert_eq!(
                lines_declaring_capacity_check(&ir, "arr_get"),
                2 * LINES_MENTIONING_ONE_CAPACITY_CHECK,
                "{label}: each of the two run-time-index reads outside the loop must keep its own capacity check"
            );
            assert_eq!(
                lines_declaring_capacity_check(&ir, loop_site),
                0,
                "{label}: the loop's element read must not re-check the index against the capacity"
            );
        }
    });
}

#[test]
fn high_extra_capacity_check_or_unchecked_stray_read_in_a_plain_soa_for_loop() {
    assert_loop_reads_skip_the_capacity_check_and_stray_reads_keep_it(
        "soa_loop_guard_plain",
        false,
        "for_get_call",
    );
}

#[test]
fn high_extra_capacity_check_or_unchecked_stray_read_in_a_suspending_soa_for_loop() {
    assert_loop_reads_skip_the_capacity_check_and_stray_reads_keep_it(
        "soa_loop_guard_suspending",
        true,
        "sm_a_get_call",
    );
}
