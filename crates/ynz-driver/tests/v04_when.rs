mod support;

use support::{assert_fixture_prints, assert_refused_with, at_both_optimization_levels, compile};

#[test]
fn medium_when_picks_the_right_case_for_unions_options_and_values_at_both_levels() {
    at_both_optimization_levels(|no_optimize| {
        assert_fixture_prints(
            "v0_4_when.ynz",
            no_optimize,
            "24\n18\n20\n10\n0\n5\nok\nnot found\nother\n26\n",
            "a `when` over a union, an options value and plain values must run the arm of the matching case, and a `when` that covers every case must need no `return` after it",
        );
    });
}

#[test]
fn medium_when_missing_a_union_variant_names_it() {
    assert_refused_with(
        "v0_4_when_missing_arm.ynz",
        &[
            "Non-exhaustive union `when` — 1 variant is not handled: Triangle.",
            "Add the missing arms (e.g. `is Triangle =>`)",
        ],
    );
}

#[test]
fn medium_when_arm_joining_every_union_variant_with_or_gives_one_error_and_no_exhaustiveness_cascade(
) {
    let compiled = compile("v0_4_when_or_arm_refused.ynz");
    assert!(
        !compiled.success,
        "an `is A or B =>` arm must be refused:\n{}",
        compiled.diagnostics
    );
    assert_eq!(
        compiled.diagnostics.matches("Error:").count(),
        1,
        "the `or` arm must be the only error, with no follow-up about missing arms:\n{}",
        compiled.diagnostics
    );
    assert!(
        compiled.diagnostics.contains("one `is` line per case"),
        "the one error must be the `or` arm error:\n{}",
        compiled.diagnostics
    );
    assert!(
        !compiled.diagnostics.contains("Non-exhaustive"),
        "a joined arm must not also report missing arms:\n{}",
        compiled.diagnostics
    );
}

#[test]
fn medium_when_over_plain_values_without_else_still_needs_a_return_after_it() {
    assert_refused_with(
        "v0_4_when_values_need_return.ynz",
        &["must return a `String` on every path"],
    );
}

#[test]
fn medium_if_holding_arms_is_refused_and_points_to_when() {
    assert_refused_with(
        "v0_4_when_if_arms_refused.ynz",
        &[
            "An `if` block cannot hold `=>` arms.",
            "Write `when` instead of `if`",
        ],
    );
}

#[test]
fn medium_return_after_a_when_that_covers_every_case_is_reported_as_never_running() {
    let compiled = compile("v0_4_when_dead_return.ynz");
    assert!(
        compiled.success,
        "a dead `return` is a warning, not an error:\n{}",
        compiled.diagnostics
    );
    assert!(
        compiled.diagnostics.contains(
            "This code will never run, because the code before it never lets this block carry on"
        ),
        "the `return` after a full-cover `when` must be reported as dead code:\n{}",
        compiled.diagnostics
    );
}

#[test]
fn medium_when_whose_arms_wait_and_return_needs_no_return_after_it_at_both_levels() {
    at_both_optimization_levels(|no_optimize| {
        assert_fixture_prints(
            "v0_4_when_suspending.ynz",
            no_optimize,
            "0\n10\n",
            "a function that waits inside every arm of a `when` that covers every case must return from the arm it picked",
        );
    });
}
