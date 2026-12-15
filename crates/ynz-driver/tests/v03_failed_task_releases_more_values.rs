mod support;

use support::{
    assert_source_asan_and_leaks_clean, assert_source_balanced_and_asan_clean,
    background_task_source,
};

const PRELUDE: &str = "
shape Tag {
  name: String
}
shape Ring {
  size: Int
}
";

struct FieldKind {
    declared: &'static str,
    local: &'static str,
    setup: &'static str,
    made: &'static str,
}

const NESTED_SHAPE: FieldKind = FieldKind {
    declared: "Tag",
    local: "Tag",
    setup: "",
    made: "{ name: `t`.toUpperCase() }",
};
const MAYBE: FieldKind = FieldKind {
    declared: "Maybe<String>",
    local: "Maybe<String>",
    setup: "let labels: Array<String> = [`m`.toUpperCase()]\n  ",
    made: "labels.get(0)",
};
const UNION: FieldKind = FieldKind {
    declared: "Tag | Ring",
    local: "Tag | Ring",
    setup: "let tag: Tag = { name: `u`.toUpperCase() }\n  ",
    made: "tag.copy()",
};
const COERCED_SHAPE_UNION: FieldKind = FieldKind {
    declared: "Tag | Ring",
    local: "Tag",
    setup: "",
    made: "{ name: `u`.toUpperCase() }",
};
const COERCED_TEXT_UNION: FieldKind = FieldKind {
    declared: "String | Int",
    local: "String",
    setup: "",
    made: "`u`.toUpperCase()",
};
const FIXED: FieldKind = FieldKind {
    declared: "Fixed<String, 2>",
    local: "Fixed<String>",
    setup: "",
    made: "[`a`.toUpperCase(), `b`.toUpperCase()]",
};
const CHANNEL: FieldKind = FieldKind {
    declared: "Channel<Int>",
    local: "Channel<Int>",
    setup: "",
    made: "Channel<Int>(2)",
};

fn field_program(kind: &FieldKind, suspends: bool, seed: i64) -> String {
    let declarations = format!(
        "{PRELUDE}
shape Holder {{
  held: {declared}
  count: Int
}}",
        declared = kind.declared,
    );
    let task_body = format!(
        "{setup}let value: {local} = {made}
  let holder: Holder = {{ held: value, count: 5 / seed }}
  print(holder.count.toString())",
        local = kind.local,
        made = kind.made,
        setup = kind.setup,
    );
    background_task_source(&declarations, suspends, &task_body, seed)
}

fn check(label: &str, source: &str, expected: &str) {
    assert_source_balanced_and_asan_clean(label, source, expected);
    assert_source_asan_and_leaks_clean(label, source, expected);
}

macro_rules! field_cases {
    ($($case_name:ident, $kind:expr, $suspends:literal, $seed:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            check(stringify!($case_name), &field_program(&$kind, $suspends, $seed), $expected);
        }
    )+ };
}

field_cases! {
    high_2541_failed_cpu_task_leaks_nested_shape_moved_into_half_built_shape_literal, NESTED_SHAPE, false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_nested_shape_moved_into_half_built_shape_literal, NESTED_SHAPE, true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_nested_shape_field_of_shape_literal_once, NESTED_SHAPE, false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_nested_shape_field_of_shape_literal_once, NESTED_SHAPE, true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_maybe_moved_into_half_built_shape_literal, MAYBE, false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_maybe_moved_into_half_built_shape_literal, MAYBE, true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_maybe_field_of_shape_literal_once, MAYBE, false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_maybe_field_of_shape_literal_once, MAYBE, true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_union_moved_into_half_built_shape_literal, UNION, false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_union_moved_into_half_built_shape_literal, UNION, true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_union_field_of_shape_literal_once, UNION, false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_union_field_of_shape_literal_once, UNION, true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_fixed_moved_into_half_built_shape_literal, FIXED, false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_fixed_moved_into_half_built_shape_literal, FIXED, true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_fixed_field_of_shape_literal_once, FIXED, false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_fixed_field_of_shape_literal_once, FIXED, true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_channel_moved_into_half_built_shape_literal, CHANNEL, false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_channel_moved_into_half_built_shape_literal, CHANNEL, true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_channel_field_of_shape_literal_once, CHANNEL, false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_channel_field_of_shape_literal_once, CHANNEL, true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_shape_coerced_into_union_field_of_half_built_shape_literal, COERCED_SHAPE_UNION, false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_shape_coerced_into_union_field_of_half_built_shape_literal, COERCED_SHAPE_UNION, true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_shape_coerced_into_union_field_of_half_built_shape_literal_once, COERCED_SHAPE_UNION, false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_shape_coerced_into_union_field_of_half_built_shape_literal_once, COERCED_SHAPE_UNION, true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_text_coerced_into_union_field_of_half_built_shape_literal, COERCED_TEXT_UNION, false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_text_coerced_into_union_field_of_half_built_shape_literal, COERCED_TEXT_UNION, true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_text_coerced_into_union_field_of_half_built_shape_literal_once, COERCED_TEXT_UNION, false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_text_coerced_into_union_field_of_half_built_shape_literal_once, COERCED_TEXT_UNION, true, 1, "5\nstill running\n";
}

const MAYBE_AND_EITHER_HELPERS: &str = "shape Either = Tag | Ring
function maybeLabel(labels: Array<String>, divisor: Int) -> Maybe<String> {
  return labels.get(5 / divisor - 5)
}
function eitherTag(divisor: Int) -> Either {
  let tag: Tag = { name: (5 / divisor).toString() }
  return tag
}
";

fn literal_program(form: &str, suspends: bool, seed: i64) -> String {
    let (helpers, built) = match form {
        "array" => (
            "",
            "let xs: Array<String> = [`ab`.toUpperCase(), (5 / seed).toString()]\n  print(xs[0].or(`?`))",
        ),
        "array_of_shapes" => (
            "",
            "let xs: Array<Tag> = [{ name: `ab`.toUpperCase() }, { name: (5 / seed).toString() }]\n  print(xs.count().toString())",
        ),
        "map" => (
            "",
            "let xs: Map<String, String> = { `k`: `ab`.toUpperCase(), `j`: (5 / seed).toString() }\n  print(xs.count().toString())",
        ),
        "call_given" => (
            "function show(give text: String, count: Int) -> Int {\n  return count\n}\n",
            "let shown = show(`ab`.toUpperCase(), 5 / seed)\n  print(shown.toString())",
        ),
        "call_given_shape" => (
            "function show(give tag: Tag, count: Int) -> Int {\n  return count\n}\n",
            "let shown = show({ name: `ab`.toUpperCase() }, 5 / seed)\n  print(shown.toString())",
        ),
        "call_given_local" => (
            "function show(give text: String, count: Int) -> Int {\n  return count\n}\n",
            "let text: String = `ab`.toUpperCase()\n  let shown = show(text, 5 / seed)\n  print(shown.toString())",
        ),
        "call_given_maybe" => (
            "function show(give label: Maybe<String>, count: Int) -> Int {\n  return count\n}\n",
            "let labels: Array<String> = [`m`.toUpperCase()]\n  let label: Maybe<String> = labels.get(0)\n  let shown = show(label, 5 / seed)\n  print(shown.toString())",
        ),
        "call_given_union" => (
            "function show(give either: Tag | Ring, count: Int) -> Int {\n  return count\n}\n",
            "let tag: Tag = { name: `ab`.toUpperCase() }\n  let either: Tag | Ring = tag.copy()\n  let shown = show(either, 5 / seed)\n  print(shown.toString())",
        ),
        "map_named_keys" => (
            "",
            "let xs: Map<String, String> = { first: `ab`.toUpperCase(), second: (5 / seed).toString() }\n  print(xs.count().toString())",
        ),
        "fixed_strings" => (
            "",
            "let xs: Fixed<String> = [`ab`.toUpperCase(), (5 / seed).toString()]\n  print(xs.count().toString())",
        ),
        "fixed_shapes" => (
            "",
            "let xs: Fixed<Tag> = [{ name: `ab`.toUpperCase() }, { name: (5 / seed).toString() }]\n  print(xs.count().toString())",
        ),
        "fixed_local_string" => (
            "",
            "let text: String = `ab`.toUpperCase()\n  let xs: Fixed<String> = [text, (5 / seed).toString()]\n  print(xs.count().toString())",
        ),
        "fixed_maybe_string" => (
            MAYBE_AND_EITHER_HELPERS,
            "let labels: Array<String> = [`m`.toUpperCase()]\n  let xs: Fixed<Maybe<String> > = [labels.get(0), maybeLabel(labels, seed)]\n  print(xs.count().toString())",
        ),
        "fixed_local_maybe_string" => (
            MAYBE_AND_EITHER_HELPERS,
            "let labels: Array<String> = [`m`.toUpperCase()]\n  let first: Maybe<String> = labels.get(0)\n  let xs: Fixed<Maybe<String> > = [first, maybeLabel(labels, seed)]\n  print(xs.count().toString())",
        ),
        "fixed_call_union" => (
            MAYBE_AND_EITHER_HELPERS,
            "let xs: Fixed<Either> = [eitherTag(1), eitherTag(seed)]\n  print(xs.count().toString())",
        ),
        "fixed_local_union" => (
            MAYBE_AND_EITHER_HELPERS,
            "let tag: Tag = { name: `u`.toUpperCase() }\n  let first: Either = tag.copy()\n  let xs: Fixed<Either> = [first, eitherTag(seed)]\n  print(xs.count().toString())",
        ),
        _ => unreachable!(),
    };
    background_task_source(&format!("{PRELUDE}{helpers}"), suspends, built, seed)
}

macro_rules! literal_cases {
    ($($case_name:ident, $form:literal, $suspends:literal, $seed:literal, $expected:literal;)+) => { $(
        #[test]
        fn $case_name() {
            check(stringify!($case_name), &literal_program($form, $suspends, $seed), $expected);
        }
    )+ };
}

literal_cases! {
    high_2541_failed_cpu_task_leaks_owned_element_before_raising_element_of_array_literal, "array", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_owned_element_before_raising_element_of_array_literal, "array", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_owned_element_before_raising_element_of_array_literal_once, "array", false, 1, "AB\nstill running\n";
    high_2541_finished_state_machine_task_releases_owned_element_before_raising_element_of_array_literal_once, "array", true, 1, "AB\nstill running\n";
    high_2541_failed_cpu_task_leaks_shape_element_before_raising_element_of_array_literal, "array_of_shapes", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_shape_element_before_raising_element_of_array_literal, "array_of_shapes", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_shape_element_before_raising_element_of_array_literal_once, "array_of_shapes", false, 1, "2\nstill running\n";
    high_2541_finished_state_machine_task_releases_shape_element_before_raising_element_of_array_literal_once, "array_of_shapes", true, 1, "2\nstill running\n";
    high_2541_failed_cpu_task_leaks_owned_value_before_raising_value_of_map_literal, "map", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_owned_value_before_raising_value_of_map_literal, "map", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_owned_value_before_raising_value_of_map_literal_once, "map", false, 1, "2\nstill running\n";
    high_2541_finished_state_machine_task_releases_owned_value_before_raising_value_of_map_literal_once, "map", true, 1, "2\nstill running\n";
    high_2541_failed_cpu_task_leaks_given_string_argument_before_raising_argument, "call_given", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_given_string_argument_before_raising_argument, "call_given", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_given_string_argument_before_raising_argument_once, "call_given", false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_given_string_argument_before_raising_argument_once, "call_given", true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_given_shape_argument_before_raising_argument, "call_given_shape", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_given_shape_argument_before_raising_argument, "call_given_shape", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_given_shape_argument_before_raising_argument_once, "call_given_shape", false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_given_shape_argument_before_raising_argument_once, "call_given_shape", true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_given_local_argument_before_raising_argument, "call_given_local", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_given_local_argument_before_raising_argument, "call_given_local", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_given_local_argument_before_raising_argument_once, "call_given_local", false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_given_local_argument_before_raising_argument_once, "call_given_local", true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_given_maybe_argument_before_raising_argument, "call_given_maybe", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_given_maybe_argument_before_raising_argument, "call_given_maybe", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_given_maybe_argument_before_raising_argument_once, "call_given_maybe", false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_given_maybe_argument_before_raising_argument_once, "call_given_maybe", true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_given_union_argument_before_raising_argument, "call_given_union", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_given_union_argument_before_raising_argument, "call_given_union", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_given_union_argument_before_raising_argument_once, "call_given_union", false, 1, "5\nstill running\n";
    high_2541_finished_state_machine_task_releases_given_union_argument_before_raising_argument_once, "call_given_union", true, 1, "5\nstill running\n";
    high_2541_failed_cpu_task_leaks_owned_value_before_raising_value_of_named_key_map_literal, "map_named_keys", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_owned_value_before_raising_value_of_named_key_map_literal, "map_named_keys", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_owned_value_before_raising_value_of_named_key_map_literal_once, "map_named_keys", false, 1, "2\nstill running\n";
    high_2541_finished_state_machine_task_releases_owned_value_before_raising_value_of_named_key_map_literal_once, "map_named_keys", true, 1, "2\nstill running\n";
    high_2541_failed_cpu_task_leaks_owned_string_element_before_raising_element_of_fixed_literal, "fixed_strings", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_owned_string_element_before_raising_element_of_fixed_literal, "fixed_strings", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_owned_string_element_before_raising_element_of_fixed_literal_once, "fixed_strings", false, 1, "2\nstill running\n";
    high_2541_finished_state_machine_task_releases_owned_string_element_before_raising_element_of_fixed_literal_once, "fixed_strings", true, 1, "2\nstill running\n";
    high_2541_failed_cpu_task_leaks_shape_element_before_raising_element_of_fixed_literal, "fixed_shapes", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_shape_element_before_raising_element_of_fixed_literal, "fixed_shapes", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_shape_element_before_raising_element_of_fixed_literal_once, "fixed_shapes", false, 1, "2\nstill running\n";
    high_2541_finished_state_machine_task_releases_shape_element_before_raising_element_of_fixed_literal_once, "fixed_shapes", true, 1, "2\nstill running\n";
    high_2541_failed_cpu_task_leaks_local_string_element_before_raising_element_of_fixed_literal, "fixed_local_string", false, 0, "still running\n";
    high_2541_failed_state_machine_task_leaks_local_string_element_before_raising_element_of_fixed_literal, "fixed_local_string", true, 0, "still running\n";
    high_2541_finished_cpu_task_releases_local_string_element_before_raising_element_of_fixed_literal_once, "fixed_local_string", false, 1, "2\nstill running\n";
    high_2541_finished_state_machine_task_releases_local_string_element_before_raising_element_of_fixed_literal_once, "fixed_local_string", true, 1, "2\nstill running\n";
    high_2635_failed_cpu_task_leaks_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_maybe_string", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_maybe_string", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_maybe_string", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_maybe_string", true, 1, "2\nstill running\n";
    high_2635_failed_cpu_task_leaks_local_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_local_maybe_string", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_local_maybe_string_element_before_raising_element_of_fixed_literal, "fixed_local_maybe_string", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_local_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_local_maybe_string", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_local_maybe_string_element_before_raising_element_of_fixed_literal_once, "fixed_local_maybe_string", true, 1, "2\nstill running\n";
    high_2635_failed_cpu_task_leaks_call_union_element_before_raising_element_of_fixed_literal, "fixed_call_union", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_call_union_element_before_raising_element_of_fixed_literal, "fixed_call_union", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_call_union_element_before_raising_element_of_fixed_literal_once, "fixed_call_union", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_call_union_element_before_raising_element_of_fixed_literal_once, "fixed_call_union", true, 1, "2\nstill running\n";
    high_2635_failed_cpu_task_leaks_local_union_element_before_raising_element_of_fixed_literal, "fixed_local_union", false, 0, "still running\n";
    high_2635_failed_state_machine_task_leaks_local_union_element_before_raising_element_of_fixed_literal, "fixed_local_union", true, 0, "still running\n";
    high_2635_finished_cpu_task_releases_local_union_element_before_raising_element_of_fixed_literal_once, "fixed_local_union", false, 1, "2\nstill running\n";
    high_2635_finished_state_machine_task_releases_local_union_element_before_raising_element_of_fixed_literal_once, "fixed_local_union", true, 1, "2\nstill running\n";
}
