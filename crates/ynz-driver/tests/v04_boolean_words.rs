mod support;

use support::{assert_fixture_prints, at_both_optimization_levels};

#[test]
fn medium_boolean_words_keep_short_circuit_and_binding_order_at_both_levels() {
    at_both_optimization_levels(|no_optimize| {
        assert_fixture_prints(
            "v0_4_boolean_words.ynz",
            no_optimize,
            "and: left false\nand: left true\nand: right runs\nor: left true\nor: left false\nor: right runs\nfalse\nfalse\ntrue\ntrue\ntrue\nfalse\ntrue\ntrue\ntrue\n",
            "`and` and `or` must skip an unneeded right side, `or` must bind looser than `and`, and `not` must cover a whole comparison",
        );
    });
}
