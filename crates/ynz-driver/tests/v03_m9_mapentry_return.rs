mod support;

use support::assert_refused_with;

macro_rules! returned_map_entry_is_refused {
    ($($case_name:ident, $fixture:literal;)+) => { $(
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
    medium_returned_map_entry_with_int_value_is_a_dangling_stack_slot_and_is_refused, "mapentry_return_int_value.ynz";
    medium_returned_map_entry_with_shape_value_is_a_dangling_stack_slot_and_is_refused, "mapentry_return_shape_value.ynz";
    medium_returned_map_entry_with_string_value_is_a_dangling_stack_slot_and_is_refused, "mapentry_return_string_value.ynz";
}
