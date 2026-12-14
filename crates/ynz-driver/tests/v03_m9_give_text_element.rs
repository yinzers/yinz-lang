mod support;

use support::{assert_fixture_balanced_and_asan_clean, assert_refused_with};

#[test]
fn high_a_text_element_given_away_double_frees_so_it_is_refused_with_copy_advice() {
    assert_refused_with(
        "v0_3_m9_give_text_element_refused.ynz",
        &[
            "`names.get(1)` away",
            "`names.first()` away",
            "`table.get(1)` away",
            "`slots.last()` away",
            "`makeNames().get(0)` away",
            "Give away a copy instead: `names.get(1).copy()`",
            "Give away a copy instead: `slots.last().copy()`",
        ],
    );
}

#[test]
fn high_the_advised_copy_of_a_text_element_is_freed_once_across_wait_and_background() {
    assert_fixture_balanced_and_asan_clean(
        "v0_3_m9_give_text_element_copied.ynz",
        "3\n2\n3\n5\n2\n3\n2\n3\n",
    );
}
