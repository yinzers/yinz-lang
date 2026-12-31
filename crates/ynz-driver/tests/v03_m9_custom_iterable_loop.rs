mod support;

use support::assert_fixture_balanced_and_asan_clean as assert_balanced;

#[test]
fn medium_loop_over_a_map_get_iterable_of_strings_leaks_each_item() {
    assert_balanced("v0_4713_iter_map_string.ynz", "ann\nbo\ncy\n");
}

#[test]
fn medium_loop_over_a_map_get_iterable_of_shapes_leaks_each_item() {
    assert_balanced("v0_4713_iter_map_shape.ynz", "hi\n2\nthere\n5\n");
}

#[test]
fn medium_loop_over_a_map_get_iterable_of_ints_stays_balanced() {
    assert_balanced("v0_4713_iter_map_int.ynz", "50\n40\n30\n");
}

#[test]
fn medium_loop_over_a_some_list_iterable_of_strings_leaks_each_item() {
    assert_balanced("v0_4713_iter_list_string.ynz", "ann\nbo\ncy\nabc\n");
}

#[test]
fn medium_loop_over_a_some_list_iterable_of_shapes_leaks_each_item() {
    assert_balanced("v0_4713_iter_list_shape.ynz", "hi\n2\nthere\n5\n");
}

#[test]
fn medium_return_of_a_shape_item_from_inside_a_custom_iterable_loop_leaks_or_double_frees() {
    assert_balanced("v0_4713_iter_return_inside_loop.ynz", "long\n");
}

#[test]
fn medium_loop_over_a_some_list_iterable_of_arrays_leaks_each_item() {
    assert_balanced("v0_4771_iter_list_array.ynz", "2\n1\n3\n3\n");
}

#[test]
fn medium_loop_over_a_some_list_iterable_of_maps_leaks_each_item() {
    assert_balanced("v0_4771_iter_list_map.ynz", "2\n1\n");
}

#[test]
fn medium_loop_over_a_map_get_iterable_of_arrays_leaks_each_item() {
    assert_balanced("v0_4771_iter_map_get_array.ynz", "2\n1\n3\n3\n1\n6\n");
}

#[test]
fn medium_return_of_an_array_item_from_inside_a_custom_iterable_loop_leaks_or_double_frees() {
    assert_balanced("v0_4771_iter_return_inside_loop.ynz", "3\n");
}

#[test]
fn medium_loop_over_a_shape_imported_from_another_file_cannot_find_its_next() {
    assert_balanced("v0_4771_iter_imported_next", "2\n3\n");
}
