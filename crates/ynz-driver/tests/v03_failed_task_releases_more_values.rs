mod support;

use support::{
    background_task_case, background_task_source, check_background_task_cases as check_every_case,
    BackgroundTaskCase,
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
    name: &'static str,
    declared: &'static str,
    local: &'static str,
    setup: &'static str,
    made: &'static str,
}

const NESTED_SHAPE: FieldKind = FieldKind {
    name: "nested shape",
    declared: "Tag",
    local: "Tag",
    setup: "",
    made: "{ name: `t`.toUpperCase() }",
};
const MAYBE: FieldKind = FieldKind {
    name: "maybe",
    declared: "Maybe<String>",
    local: "Maybe<String>",
    setup: "let labels: Map<Int, String> = {0: `m`.toUpperCase()}\n  ",
    made: "labels.get(0)",
};
const UNION: FieldKind = FieldKind {
    name: "union",
    declared: "Tag or Ring",
    local: "Tag or Ring",
    setup: "let tag: Tag = { name: `u`.toUpperCase() }\n  ",
    made: "tag.copy()",
};
const COERCED_SHAPE_UNION: FieldKind = FieldKind {
    name: "shape coerced into union field",
    declared: "Tag or Ring",
    local: "Tag",
    setup: "",
    made: "{ name: `u`.toUpperCase() }",
};
const COERCED_TEXT_UNION: FieldKind = FieldKind {
    name: "text coerced into union field",
    declared: "String or Int",
    local: "String",
    setup: "",
    made: "`u`.toUpperCase()",
};
const FIXED: FieldKind = FieldKind {
    name: "fixed",
    declared: "Fixed<String, 2>",
    local: "Fixed<String>",
    setup: "",
    made: "[`a`.toUpperCase(), `b`.toUpperCase()]",
};
const CHANNEL: FieldKind = FieldKind {
    name: "channel",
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

fn failing_and_finishing_cases(
    name: &str,
    finished_stdout: &str,
    program: impl Fn(bool, i64) -> String,
) -> Vec<BackgroundTaskCase> {
    let mut cases = Vec::new();
    for (path, suspends) in [("cpu", false), ("state machine", true)] {
        cases.push(background_task_case(
            &format!("{name}, failed {path} task"),
            program(suspends, 0),
            suspends,
            "still running\n",
        ));
        cases.push(background_task_case(
            &format!("{name}, finished {path} task"),
            program(suspends, 1),
            suspends,
            &format!("{finished_stdout}still running\n"),
        ));
    }
    cases
}

#[test]
fn high_2541_failed_task_leaks_value_moved_into_field_of_half_built_shape_literal() {
    let kinds = [
        NESTED_SHAPE,
        MAYBE,
        UNION,
        FIXED,
        CHANNEL,
        COERCED_SHAPE_UNION,
        COERCED_TEXT_UNION,
    ];
    let cases = kinds
        .iter()
        .flat_map(|kind| {
            failing_and_finishing_cases(kind.name, "5\n", |suspends, seed| {
                field_program(kind, suspends, seed)
            })
        })
        .collect();
    check_every_case(cases);
}

const MAYBE_AND_EITHER_HELPERS: &str = "shape Either = Tag or Ring
function maybeLabel(labels: Map<Int, String>, divisor: Int) -> Maybe<String> {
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
            "let xs: Array<String> = [`ab`.toUpperCase(), (5 / seed).toString()]\n  print(xs[0])",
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
            "let labels: Map<Int, String> = {0: `m`.toUpperCase()}\n  let label: Maybe<String> = labels.get(0)\n  let shown = show(label, 5 / seed)\n  print(shown.toString())",
        ),
        "call_given_union" => (
            "function show(give either: Tag or Ring, count: Int) -> Int {\n  return count\n}\n",
            "let tag: Tag = { name: `ab`.toUpperCase() }\n  let either: Tag or Ring = tag.copy()\n  let shown = show(either, 5 / seed)\n  print(shown.toString())",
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
            "let labels: Map<Int, String> = {0: `m`.toUpperCase()}\n  let xs: Fixed<Maybe<String> > = [labels.get(0), maybeLabel(labels, seed)]\n  print(xs.count().toString())",
        ),
        "fixed_local_maybe_string" => (
            MAYBE_AND_EITHER_HELPERS,
            "let labels: Map<Int, String> = {0: `m`.toUpperCase()}\n  let first: Maybe<String> = labels.get(0)\n  let xs: Fixed<Maybe<String> > = [first, maybeLabel(labels, seed)]\n  print(xs.count().toString())",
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

fn literal_cases(forms: &[(&str, &str)]) -> Vec<BackgroundTaskCase> {
    forms
        .iter()
        .flat_map(|(form, finished_stdout)| {
            failing_and_finishing_cases(form, finished_stdout, |suspends, seed| {
                literal_program(form, suspends, seed)
            })
        })
        .collect()
}

#[test]
fn high_2541_failed_task_leaks_owned_element_before_raising_element_of_array_literal() {
    check_every_case(literal_cases(&[
        ("array", "AB\n"),
        ("array_of_shapes", "2\n"),
    ]));
}

#[test]
fn high_2541_failed_task_leaks_owned_value_before_raising_value_of_map_literal() {
    check_every_case(literal_cases(&[("map", "2\n"), ("map_named_keys", "2\n")]));
}

#[test]
fn high_2541_failed_task_leaks_given_argument_before_raising_later_argument() {
    check_every_case(literal_cases(&[
        ("call_given", "5\n"),
        ("call_given_shape", "5\n"),
        ("call_given_local", "5\n"),
        ("call_given_maybe", "5\n"),
        ("call_given_union", "5\n"),
    ]));
}

#[test]
fn high_2541_failed_task_leaks_owned_element_before_raising_element_of_fixed_literal() {
    check_every_case(literal_cases(&[
        ("fixed_strings", "2\n"),
        ("fixed_shapes", "2\n"),
        ("fixed_local_string", "2\n"),
    ]));
}

#[test]
fn high_2635_failed_task_leaks_maybe_or_union_element_before_raising_element_of_fixed_literal() {
    check_every_case(literal_cases(&[
        ("fixed_maybe_string", "2\n"),
        ("fixed_local_maybe_string", "2\n"),
        ("fixed_call_union", "2\n"),
        ("fixed_local_union", "2\n"),
    ]));
}
