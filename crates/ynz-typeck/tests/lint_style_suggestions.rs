use ynz_diagnostics::{Diagnostic, DiagnosticKind};
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::{check_query, lint_query};

fn with_entrypoint(source: &str) -> String {
    if source.contains("function entrypoint") {
        return source.to_string();
    }
    format!("{source}\nfunction entrypoint() -> Nothing {{\n  print(`ok`)\n}}\n")
}

fn lints_named(rule_name: &str, source: &str) -> Vec<Diagnostic> {
    let source = with_entrypoint(source);
    let source = source.as_str();
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "style.ynz".to_string(), source.to_string());
    db.register_source(source_file);
    let check = check_query(&db, source_file);
    assert!(
        !check.diagnostics.has_errors(),
        "the program must build for lints to run; program:\n{source}\ndiagnostics: {:#?}",
        check.diagnostics
    );
    lint_query(&db, source_file)
        .iter()
        .filter(|lint| {
            matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == rule_name)
        })
        .cloned()
        .collect()
}

fn assert_builds(source: &str) {
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "builds.ynz".to_string(), source.to_string());
    db.register_source(source_file);
    let check = check_query(&db, source_file);
    assert!(
        !check.diagnostics.has_errors(),
        "the program must build; program:\n{source}\ndiagnostics: {:#?}",
        check.diagnostics
    );
}

fn first_backticked_code(text: &str) -> &str {
    let after_opening = text
        .split_once('`')
        .expect("the text quotes code in backticks")
        .1;
    after_opening
        .split_once('`')
        .expect("the quoted code is closed")
        .0
}

fn function_with_body_lines(function_name: &str, body_lines: usize) -> String {
    let mut source = format!("function {function_name}() -> Nothing {{\n");
    for line_number in 0..body_lines {
        source.push_str(&format!("  print(`step {line_number}`)\n"));
    }
    source.push_str("}\n");
    source
}

#[test]
fn medium_max_function_length_names_the_loop_to_move_and_stays_quiet_at_the_limit() {
    let quiet = function_with_body_lines("setup", 48);
    let quiet_lints = lints_named("max-function-length", &quiet);
    assert!(quiet_lints.is_empty(), "got: {quiet_lints:#?}");

    let mut long = String::from("function setup() -> Nothing {\n  print(`start`)\n");
    long.push_str("  for (name in [`a`, `b`]) {\n");
    for line_number in 0..47 {
        long.push_str(&format!("    print(`${{name}} step {line_number}`)\n"));
    }
    long.push_str("  }\n}\n");
    let lints = lints_named("max-function-length", &long);
    assert_eq!(lints.len(), 1, "got: {lints:#?}");
    assert!(
        lints[0]
            .what_instead
            .contains("`for (name in [`a`, `b`]) {`"),
        "the fix must name the loop to move out; got: {}",
        lints[0].what_instead
    );
    assert!(lints[0].what.contains("`setup` is 52 lines long"));
}

#[test]
fn medium_max_function_length_names_a_step_to_start_from_when_no_block_is_big() {
    let lints = lints_named(
        "max-function-length",
        &function_with_body_lines("setup", 60),
    );
    assert_eq!(lints.len(), 1, "got: {lints:#?}");
    assert!(lints[0].what_instead.contains("`print(`step 30`)`"));
}

fn nested_blocks(levels: usize) -> String {
    let mut source = String::from("function check(share ready: Boolean) -> Nothing {\n");
    for level in 0..levels {
        source.push_str(&format!("{}if (ready) {{\n", "  ".repeat(level + 1)));
    }
    source.push_str(&format!("{}print(`deep`)\n", "  ".repeat(levels + 1)));
    for level in (0..levels).rev() {
        source.push_str(&format!("{}}}\n", "  ".repeat(level + 1)));
    }
    source.push_str("}\n");
    source
}

#[test]
fn medium_max_nesting_depth_fires_once_at_the_fifth_level_and_not_at_the_fourth() {
    assert!(lints_named("max-nesting-depth", &nested_blocks(4)).is_empty());
    let lints = lints_named("max-nesting-depth", &nested_blocks(7));
    assert_eq!(lints.len(), 1, "got: {lints:#?}");
    assert!(lints[0].what.contains("`check`"));
    assert!(lints[0].what_instead.contains("`if (ready) {`"));
}

#[test]
fn medium_single_letter_variables_name_comes_from_the_initializer_and_builds() {
    let source = "shape Player {\n  name: String\n  score: Int\n}\n\nfunction getBest(share player: Player) -> Int {\n  return player.score\n}\n\nfunction entrypoint() -> Nothing {\n  let player: Player = { name: `Ana`, score: 7 }\n  let n = getBest(player)\n  let s = player.score\n  let i = 0\n  let x = 5\n  print(`${n} ${s} ${i} ${x}`)\n}\n";
    let lints = lints_named("single-letter-variables", source);
    assert_eq!(
        lints.len(),
        2,
        "i and x have nothing to take a name from: {lints:#?}"
    );
    let suggested_line = first_backticked_code(&lints[0].what_instead);
    assert_eq!(suggested_line, "let best = getBest(player)");
    let renamed = source
        .replace("let n = getBest(player)", suggested_line)
        .replace("${n}", "${best}");
    assert_builds(&renamed);
}

#[test]
fn medium_magic_numbers_fire_on_calculations_and_stay_quiet_on_named_or_listed_numbers() {
    let source = "shape Player {\n  health: Int\n}\n\nfunction isWeak(share player: Player) -> Boolean {\n  return player.health < 25\n}\n\nfunction entrypoint() -> Nothing {\n  let player: Player = { health: 100 }\n  let scores = [10, 20, 30]\n  let start = 0\n  let step = -1\n  let next = start + 1\n  const maxHealth = 100\n  let top = maxHealth\n  print(`${isWeak(player)} ${scores.count()} ${next} ${step} ${top}`)\n}\n";
    let lints = lints_named("magic-numbers", source);
    assert_eq!(lints.len(), 1, "got: {lints:#?}");
    assert!(lints[0].what.contains("`25`"));
    let constant = first_backticked_code(&lints[0].what_instead);
    assert_eq!(constant, "const healthLimit = 25");
    let renamed = source.replace(
        "  return player.health < 25",
        &format!("  {constant}\n  return player.health < healthLimit"),
    );
    assert_builds(&renamed);
    assert!(lints_named("magic-numbers", &renamed).is_empty());
}

#[test]
fn medium_magic_numbers_fire_on_negative_and_decimal_operands_but_not_on_call_arguments() {
    let source = "function entrypoint() -> Nothing {\n  let amount = 40\n  let offset = amount + -5\n  let ratio: Number = 2.5\n  let taxed = ratio * 1.25\n  print(`${offset} ${taxed}`)\n  wait sleep(250)\n}\n";
    let lints = lints_named("magic-numbers", source);
    assert_eq!(lints.len(), 2, "got: {lints:#?}");
    assert!(lints[0].what.contains("`-5`") && lints[1].what.contains("`1.25`"));
}

fn describe_function(name: &str, parameter: &str, local: &str, scale: &str) -> String {
    format!(
        "function {name}({parameter}: Int) -> Int {{\n  let {local} = {parameter} + 2\n  let doubled = {local} + {local}\n  if (doubled > {scale}) {{\n    return doubled\n  }}\n  let result = doubled + {local}\n  return result\n}}\n"
    )
}

#[test]
fn medium_duplicate_code_fires_on_functions_equal_after_renaming_locals() {
    let mut source = describe_function("first", "price", "total", "9");
    source.push_str(&describe_function("second", "cost", "sum", "9"));
    source.push_str(&describe_function("third", "price", "total", "10"));
    source.push_str("\nfunction entrypoint() -> Nothing {\n  print(`${first(1)} ${second(1)} ${third(1)}`)\n}\n");
    let lints = lints_named("duplicate-code", &source);
    assert_eq!(
        lints.len(),
        1,
        "third differs in a literal, so only second repeats first: {lints:#?}"
    );
    assert!(lints[0].what.contains("`second`") && lints[0].what.contains("`first`"));
    assert_builds(&source);
}

#[test]
fn medium_duplicate_code_stays_quiet_for_tiny_functions_and_for_each_file_alone() {
    let tiny = "function first(price: Int) -> Int {\n  return price + 2\n}\n\nfunction second(cost: Int) -> Int {\n  return cost + 2\n}\n";
    assert!(lints_named("duplicate-code", tiny).is_empty());
    let only_first = describe_function("first", "price", "total", "9");
    assert!(lints_named("duplicate-code", &only_first).is_empty());
    let only_second = describe_function("second", "cost", "sum", "9");
    assert!(lints_named("duplicate-code", &only_second).is_empty());
}

#[test]
fn medium_duplicate_code_tells_apart_functions_that_differ_only_in_an_operator() {
    let mut source = describe_function("first", "price", "total", "9");
    source.push_str(
        &describe_function("second", "cost", "sum", "9").replace("doubled + sum", "doubled - sum"),
    );
    assert!(lints_named("duplicate-code", &source).is_empty());
}

const FIGURES: &str = "shape Circle {\n  radius: Number\n}\n\nshape Square {\n  side: Number\n}\n\nshape Figure = Circle or Square\n\nfunction make() -> Figure {\n  let circle: Circle = { radius: 1.0 }\n  return circle\n}\n";

#[test]
fn medium_prefer_no_redundant_is_fires_on_a_value_already_known_to_be_that_type_and_stays_quiet_on_a_real_union_check(
) {
    let plain_shape = format!("{FIGURES}\nfunction entrypoint() -> Nothing {{\n  let circle: Circle = {{ radius: 2.0 }}\n  if (circle is Circle) {{\n    print(`yes`)\n  }}\n}}\n");
    let inside_check = format!("{FIGURES}\nfunction entrypoint() -> Nothing {{\n  let figure = make()\n  if (figure is Circle) {{\n    if (figure is Circle) {{\n      print(`yes`)\n    }}\n  }}\n}}\n");
    let after_assignment = format!("{FIGURES}\nfunction entrypoint() -> Nothing {{\n  let figure = make()\n  let square: Square = {{ side: 3.0 }}\n  figure = square\n  if (figure is Square) {{\n    print(`yes`)\n  }}\n}}\n");
    let real_check = format!("{FIGURES}\nfunction entrypoint() -> Nothing {{\n  let figure = make()\n  if (figure is Circle) {{\n    print(`yes`)\n  }}\n}}\n");
    for (label, source, checked) in [
        ("a shape that is not a union", &plain_shape, "circle"),
        ("inside the same check", &inside_check, "figure"),
        ("after the assignment", &after_assignment, "figure"),
    ] {
        let lints = lints_named("prefer-no-redundant-is", source);
        assert_eq!(lints.len(), 1, "{label}: {lints:#?}");
        assert!(
            lints[0].what.contains(&format!("`{checked} is ")),
            "{label}: {}",
            lints[0].what
        );
    }
    assert!(lints_named("prefer-no-redundant-is", &real_check).is_empty());
}

#[test]
fn medium_an_is_check_for_a_different_type_than_a_non_union_value_holds_is_still_an_error() {
    let source = format!("{FIGURES}\nfunction entrypoint() -> Nothing {{\n  let circle: Circle = {{ radius: 2.0 }}\n  if (circle is Square) {{\n    print(`yes`)\n  }}\n}}\n");
    let mut db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "mismatch.ynz".to_string(), source);
    db.register_source(source_file);
    let check = check_query(&db, source_file);
    assert!(check
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.what.contains("which is not a union type")));
}
