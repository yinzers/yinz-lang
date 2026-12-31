mod promotion_lint_support;

use promotion_lint_support::{
    assert_lint_count_is_the_same_in_every_parallel_mode, assert_only_suggestions, entrypoint_with,
    lints_of_error_free_source, source_file_of,
};
use ynz_diagnostics::Diagnostic;
use ynz_parser::CompilerDb;
use ynz_typeck::{map_to_shape_promotion_hints, static_key_map_rewrite::apply_rewrites};

const RULE: &str = "prefer-shape-when-static-keys";

const FILE_NAME: &str = "static_keys.ynz";

fn lints_of(source: &str) -> Vec<Diagnostic> {
    lints_of_error_free_source(FILE_NAME, source, RULE)
}

fn hint_count_of(source: &str) -> usize {
    let mut db = CompilerDb::default();
    let file = source_file_of(&mut db, FILE_NAME, source);
    map_to_shape_promotion_hints(&db, file).len()
}

const SCORES: &str = "  let scores: Map<String, Int> = { `alice`: 90, `bob`: 85 }\n";

macro_rules! static_key_case {
    ($($name:ident: $source:expr, $lints:expr;)+) => {
        $(
            #[test]
            fn $name() {
                let source: String = $source;
                let lints = lints_of(&source);
                assert_eq!(
                    hint_count_of(&source),
                    $lints,
                    "the editor hint fires exactly where the lint does, for:\n{source}"
                );
                assert_only_suggestions(&source, &lints, $lints);
            }
        )+
    };
}

static_key_case! {
    medium_fires_on_a_map_read_with_or_by_its_literal_keys: entrypoint_with(&format!(
        "{SCORES}  print(scores[`alice`].or(0))")), 1;
    medium_fires_on_a_map_read_with_get_and_or: entrypoint_with(&format!(
        "{SCORES}  print(scores.get(`bob`).or(0))")), 1;
    medium_fires_on_a_map_written_by_index_assignment: entrypoint_with(&format!(
        "{SCORES}  scores[`alice`] = 5\n  print(scores[`alice`].or(0))")), 1;
    medium_fires_on_a_map_written_by_set: entrypoint_with(&format!(
        "{SCORES}  scores.set(`bob`, 7)\n  print(scores[`bob`].or(0))")), 1;
    medium_fires_on_a_map_never_used_after_its_literal: entrypoint_with(SCORES), 1;
    medium_fires_on_a_float_map: entrypoint_with(
        "  let ratios: Map<String, Float> = { `half`: 0.5 }\n  print(ratios[`half`].or(0.0))"), 1;
    medium_fires_on_a_boolean_map: entrypoint_with(
        "  let flags: Map<String, Boolean> = { `ready`: true }\n  print(flags[`ready`].or(false))"), 1;
    medium_fires_once_per_map: entrypoint_with(
        "  let first: Map<String, Int> = { `a`: 1 }\n  let second: Map<String, Int> = { `b`: 2 }\n  print(first[`a`].or(0) + second[`b`].or(0))"), 2;
    medium_fires_on_a_read_inside_a_loop_and_inside_an_interpolation: entrypoint_with(&format!(
        "{SCORES}  for (index in range(0, 3)) {{\n    print(`${{scores[`alice`].or(0)}} ${{index}}`)\n  }}")), 1;
    medium_is_quiet_when_a_key_is_held_in_a_variable: entrypoint_with(&format!(
        "{SCORES}  let key = `alice`\n  print(scores[key].or(0))")), 0;
    medium_is_quiet_on_has: entrypoint_with(&format!(
        "{SCORES}  print(scores.has(`alice`))")), 0;
    medium_is_quiet_on_count: entrypoint_with(&format!(
        "{SCORES}  print(scores.count())")), 0;
    medium_is_quiet_when_the_map_is_looped_over: entrypoint_with(&format!(
        "{SCORES}  for ((name, score) in scores) {{\n    print(score)\n  }}")), 0;
    medium_is_quiet_when_the_map_is_passed_to_a_function: "function total(share scores: Map<String, Int>) -> Int {\n  return scores[`alice`].or(0)\n}\n\nfunction entrypoint() -> Nothing {\n  let scores: Map<String, Int> = { `alice`: 90 }\n  print(total(scores))\n}\n".to_string(), 0;
    medium_is_quiet_when_a_missing_key_is_written: entrypoint_with(&format!(
        "{SCORES}  scores[`carol`] = 70\n  print(scores[`alice`].or(0))")), 0;
    medium_is_quiet_when_a_missing_key_is_read: entrypoint_with(&format!(
        "{SCORES}  print(scores[`carol`].or(0))")), 0;
    medium_is_quiet_when_a_read_has_no_literal_fallback: entrypoint_with(&format!(
        "{SCORES}  let fallback = 3\n  print(scores[`alice`].or(fallback))")), 0;
    medium_is_quiet_when_the_read_is_not_followed_by_or: entrypoint_with(&format!(
        "{SCORES}  let found = scores[`alice`]\n  print(found.or(0))")), 0;
    medium_is_quiet_when_the_map_is_given_a_new_value: entrypoint_with(&format!(
        "{SCORES}  scores = {{ `alice`: 1, `bob`: 2 }}\n  print(scores[`alice`].or(0))")), 0;
    medium_is_quiet_on_a_map_of_text: entrypoint_with(
        "  let names: Map<String, String> = { `a`: `x` }\n  print(names[`a`].or(`y`))"), 0;
    medium_is_quiet_on_a_map_with_an_integer_key: entrypoint_with(
        "  let table: Map<Int, Int> = { 1: 10 }\n  print(table[1].or(0))"), 0;
    medium_is_quiet_when_a_key_is_not_a_field_name: entrypoint_with(
        "  let table: Map<String, Int> = { `two words`: 1 }\n  print(table[`two words`].or(0))"), 0;
    medium_is_quiet_when_a_key_is_a_keyword: entrypoint_with(
        "  let table: Map<String, Int> = { `function`: 1 }\n  print(table[`function`].or(0))"), 0;
    medium_is_quiet_when_a_key_is_a_collection_method_name: entrypoint_with(
        "  let table: Map<String, Int> = { `count`: 1 }\n  print(table[`count`].or(0))"), 0;
    medium_is_quiet_in_a_generic_function: "function use<T>(share value: T) -> Int {\n  let scores: Map<String, Int> = { `alice`: 90 }\n  return scores[`alice`].or(0)\n}\n\nfunction entrypoint() -> Nothing {\n  print(use(1))\n}\n".to_string(), 0;
    medium_is_quiet_in_a_function_that_waits: "function read() -> Int {\n  let scores: Map<String, Int> = { `alice`: 90 }\n  wait sleep(1)\n  return scores[`alice`].or(0)\n}\n\nfunction entrypoint() -> Nothing {\n  let value = read()\n  print(value)\n}\n".to_string(), 0;
    medium_is_quiet_when_the_map_is_read_inside_a_background_call: "function show(give value: Int) -> Nothing {\n  print(value)\n}\n\nfunction entrypoint() -> Nothing {\n  let scores: Map<String, Int> = { `alice`: 90 }\n  background show(scores[`alice`].or(0))\n}\n".to_string(), 0;
    medium_an_inner_map_that_shadows_a_promoted_one_does_not_hide_the_outer_one: entrypoint_with(&format!(
        "{SCORES}  if (true) {{\n    let scores: Map<String, Int> = {{ `x`: 1 }}\n    print(scores.count())\n  }}\n  print(scores[`alice`].or(0))")), 1;
    medium_a_loop_variable_that_shares_the_name_does_not_count_as_a_use_of_the_map: entrypoint_with(&format!(
        "{SCORES}  for (scores in range(0, 3)) {{\n    print(scores)\n  }}\n  print(scores[`alice`].or(0))")), 1;
}

#[test]
fn medium_the_lint_marks_the_map_keyword_and_names_the_users_own_keys() {
    let source = entrypoint_with(&format!(
        "{SCORES}  scores[`bob`] = 5\n  print(scores[`alice`].or(0))"
    ));
    let lints = lints_of(&source);
    assert_eq!(lints.len(), 1);
    let lint = &lints[0];
    assert_eq!(&source[lint.span.start..lint.span.end], "Map");
    assert!(
        lint.what_instead
            .contains("shape Scores {\n  alice: Int\n  bob: Int\n}"),
        "the suggestion declares one field per key, got: {}",
        lint.what_instead
    );
    assert!(
        lint.what_instead
            .contains("let scores: Scores = { alice: 90, bob: 85 }"),
        "the suggestion writes the binding with the shape, got: {}",
        lint.what_instead
    );
    assert!(
        lint.what_instead
            .contains("`scores[`alice`].or(0)` becomes `scores.alice`"),
        "the suggestion shows a read rewritten, got: {}",
        lint.what_instead
    );
}

fn rewritten_source_of(source: &str) -> String {
    let mut db = CompilerDb::default();
    let file = source_file_of(&mut db, FILE_NAME, source);
    let hints = map_to_shape_promotion_hints(&db, file);
    assert_eq!(hints.len(), 1);
    apply_rewrites(source, &hints[0].rewrite_edits)
}

#[test]
fn medium_the_suggested_edits_keep_the_program_building_and_the_lint_silent() {
    let source = entrypoint_with(&format!(
        "{SCORES}  scores[`bob`] = 5\n  scores.set(`alice`, scores[`bob`].or(0) + 1)\n  print(scores.get(`alice`).or(0))\n  print(`${{scores[`bob`].or(0)}}`)"
    ));
    assert_eq!(lints_of(&source).len(), 1);
    let rewritten = rewritten_source_of(&source);
    assert_eq!(
        rewritten,
        "shape Scores {\n  alice: Int\n  bob: Int\n}\n\nfunction entrypoint() -> Nothing {\n  let scores: Scores = { alice: 90, bob: 85 }\n  scores.bob = 5\n  scores.alice = scores.bob + 1\n  print(scores.alice)\n  print(`${scores.bob}`)\n}\n"
    );
    assert_eq!(lints_of(&rewritten).len(), 0);
}

#[test]
fn medium_the_shape_is_declared_above_the_doc_comment_of_the_function() {
    let source = format!(
        "/// Prints a score.\nfunction entrypoint() -> Nothing {{\n{SCORES}  print(scores[`alice`].or(0))\n}}\n"
    );
    let rewritten = rewritten_source_of(&source);
    assert!(
        rewritten.starts_with("shape Scores {"),
        "the shape goes above the doc comment so the comment stays on the function, got:\n{rewritten}"
    );
    assert!(rewritten.contains("}\n\n/// Prints a score.\nfunction entrypoint()"));
}

#[test]
fn medium_the_shape_name_avoids_a_name_the_file_already_uses() {
    let source = format!(
        "shape Scores {{\n  other: Int\n}}\n\nfunction entrypoint() -> Nothing {{\n{SCORES}  print(scores[`alice`].or(0))\n}}\n"
    );
    let rewritten = rewritten_source_of(&source);
    assert!(rewritten.contains("shape Scores2 {"), "{rewritten}");
    assert!(rewritten.contains("let scores: Scores2 = "), "{rewritten}");
}

#[test]
fn medium_the_rule_is_registered_as_a_suggestion_with_its_design_doc() {
    let entry = ynz_registry::lint_rule_lookup(RULE).expect("the rule is registered");
    assert_eq!(entry.severity, "suggestion");
    assert_eq!(
        entry.design_doc,
        "docs/internal/implementation/IMP-collections.md"
    );
}

#[test]
fn medium_the_lint_says_the_same_words_as_the_hint_hover() {
    let hover = ynz_registry::muted_hint_domain_lookup("map_to_shape_promotion")
        .expect("the map_to_shape_promotion hint domain is registered");
    let lint = ynz_registry::lint_rule_lookup(RULE).expect("the rule is registered");
    assert_eq!(
        lint.what_template,
        hover
            .hover_what
            .expect("the hint domain has its own hover WHAT")
    );
    assert_eq!(
        lint.why_template,
        hover
            .hover_why
            .expect("the hint domain has its own hover WHY")
    );
    for shared in [
        "Declare a `shape` with one field per key",
        "If you need keys that change while the program runs, keep `Map`.",
    ] {
        assert!(
            lint.what_instead_template.contains(shared),
            "lint lacks: {shared}"
        );
        assert!(
            hover
                .hover_what_instead
                .expect("the hint domain has its own hover WHAT INSTEAD")
                .contains(shared),
            "hover lacks: {shared}"
        );
    }
    assert_eq!(hover.placement_category, "Replacement");
}

#[test]
fn medium_a_function_that_hosts_a_cpu_group_gets_the_same_answer_in_every_parallel_mode() {
    let source = format!(
        "function spin(n: Int) -> Int {{\n  let acc = 0\n  let i = 0\n  while (i < 11) {{\n    acc = acc + i + n\n    i = i + 1\n  }}\n  return acc\n}}\n\nfunction host() -> Nothing {{\n{SCORES}  let first = spin(3)\n  let second = spin(6)\n  let third = spin(9)\n  print(first.toString())\n  print(second.toString())\n  print(third.toString())\n}}\n\nfunction entrypoint() -> Nothing {{\n  host()\n}}\n"
    );
    assert_lint_count_is_the_same_in_every_parallel_mode(FILE_NAME, &source, RULE);
}
