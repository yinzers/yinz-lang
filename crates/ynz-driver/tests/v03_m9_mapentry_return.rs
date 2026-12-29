mod support;

use support::assert_refused_with;

macro_rules! returned_map_entry_is_refused {
    ($($case_name:ident, $fixture:literal;)+) => { $(
        // bug: a function returning the loop's `MapEntry` handed the caller a pointer to its own dead stack slot (a wrong value at -O2, SIGSEGV for shape and String values) | tier: Medium
        #[test]
        fn $case_name() {
            assert_refused_with(
                $fixture,
                &["`return` cannot hand back a `MapEntry<", "the loop's view of one slot, not a value of its own", "`return entry.key`"],
            );
        }
    )+ };
}

returned_map_entry_is_refused! {
    a_returned_map_entry_with_an_int_value_is_refused, "mapentry_return_int_value.ynz";
    a_returned_map_entry_with_a_shape_value_is_refused, "mapentry_return_shape_value.ynz";
    a_returned_map_entry_with_a_string_value_is_refused, "mapentry_return_string_value.ynz";
}
