use ynz_diagnostics::{Diagnostic, DiagnosticKind, Severity};
use ynz_parser::{CompilerDb, SourceFile};

const RULE: &str = "string-appended-in-place";

fn lints_of(source: &str) -> Vec<Diagnostic> {
    let mut db = CompilerDb::default();
    let file = SourceFile::new(&db, "string_appended.ynz".to_string(), source.to_string());
    db.register_source(file);
    let check = ynz_typeck::check_query(&db, file);
    assert!(
        !check.diagnostics.has_errors(),
        "the lint is silent on a file with errors, so a quiet case proves nothing; source:\n{source}\n{:#?}",
        check.diagnostics
    );
    ynz_typeck::lint_query(&db, file)
        .iter()
        .filter(
            |lint| matches!(&lint.kind, Some(DiagnosticKind::LintRule { rule }) if *rule == RULE),
        )
        .cloned()
        .collect()
}

fn entrypoint_with(body: &str) -> String {
    format!("function entrypoint() -> Nothing {{\n{body}\n}}\n")
}

macro_rules! string_appended_case {
    ($($name:ident: $source:expr, $lints:expr;)+) => {
        $(
            #[test]
            fn $name() {
                let source: String = $source;
                let lints = lints_of(&source);
                assert_eq!(lints.len(), $lints, "lint count for:\n{source}\n{lints:#?}");
                for lint in &lints {
                    assert_eq!(lint.severity, Severity::Suggestion);
                }
            }
        )+
    };
}

string_appended_case! {
    medium_fires_once_on_a_string_grown_by_a_for_loop: entrypoint_with(
        "  let text = ``\n  for (index in range(0, 10)) {\n    text = `${text}${index},`\n  }\n  print(text)"), 1;
    medium_fires_once_on_a_string_grown_by_a_while_loop: entrypoint_with(
        "  let text = `start`\n  let index = 0\n  while (index < 3) {\n    text = `${text}x`\n    index = index + 1\n  }\n  print(text)"), 1;
    medium_fires_once_even_when_the_loop_appends_twice: entrypoint_with(
        "  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}a`\n    text = `${text}b`\n  }\n  print(text)"), 1;
    medium_fires_once_per_grown_string: entrypoint_with(
        "  let first = ``\n  let second = ``\n  for (index in range(0, 4)) {\n    first = `${first}a`\n    second = `${second}b`\n  }\n  print(first)\n  print(second)"), 2;
    medium_fires_on_a_string_with_a_written_type: entrypoint_with(
        "  let text: String = `abc`\n  for (index in range(0, 4)) {\n    text = `${text}${index}`\n  }\n  print(text)"), 1;
    medium_fires_when_one_append_sits_after_the_loop: entrypoint_with(
        "  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}a`\n  }\n  text = `${text}!`\n  print(text)"), 1;
    medium_is_quiet_on_an_append_outside_any_loop: entrypoint_with(
        "  let text = `a`\n  text = `${text}b`\n  print(text)"), 0;
    medium_is_quiet_when_the_new_text_goes_in_front: entrypoint_with(
        "  let text = ``\n  for (index in range(0, 4)) {\n    text = `${index}${text}`\n  }\n  print(text)"), 0;
    medium_is_quiet_when_the_string_is_reset_in_the_loop: entrypoint_with(
        "  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}a`\n    if (index == 2) {\n      text = `reset`\n    }\n  }\n  print(text)"), 0;
    medium_is_quiet_when_the_string_is_given_another_value_after_the_loop: entrypoint_with(
        "  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}a`\n  }\n  text = `${text.count()}`\n  print(text)"), 0;
    medium_is_quiet_when_the_new_text_reads_the_string_again: entrypoint_with(
        "  let text = `a`\n  for (index in range(0, 4)) {\n    text = `${text}${text.count()}`\n  }\n  print(text)"), 0;
    medium_is_quiet_in_a_generic_function: "function grow<T>(share value: T) -> String {\n  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}a`\n  }\n  return text\n}\n\nfunction entrypoint() -> Nothing {\n  print(grow(1))\n}\n".to_string(), 0;
    medium_is_quiet_in_a_function_that_waits: "function grow() -> String {\n  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}a`\n    wait sleep(1)\n  }\n  return text\n}\n\nfunction entrypoint() -> Nothing {\n  let grown = grow()\n  print(grown)\n}\n".to_string(), 0;
    medium_inner_binding_that_shadows_a_grown_string_does_not_hide_the_outer_one: entrypoint_with(
        "  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}a`\n    if (index == 2) {\n      let text = `inner`\n      text = `fresh`\n      print(text)\n    }\n  }\n  print(text)"), 1;
    medium_a_loop_variable_that_shares_the_name_does_not_count_as_a_write_to_the_string: entrypoint_with(
        "  let text = ``\n  for (text in range(0, 4)) {\n    print(text)\n  }\n  print(text)"), 0;
}

#[test]
fn medium_the_lint_marks_the_first_append_inside_a_loop_and_quotes_it() {
    let source = entrypoint_with(
        "  let text = ``\n  text = `${text}before`\n  for (index in range(0, 4)) {\n    text = `${text}${index}`\n  }\n  print(text)",
    );
    let lints = lints_of(&source);
    assert_eq!(lints.len(), 1);
    let lint = &lints[0];
    assert!(
        lint.what_instead.contains("`text = `${text}${index}``"),
        "the suggestion must quote the append in the loop, got: {}",
        lint.what_instead
    );
    assert_eq!(
        &source[lint.span.start..lint.span.end],
        "text = `${text}${index}`"
    );
}

#[test]
fn medium_the_suggested_text_keeps_the_program_building_and_the_lint_firing() {
    let source = entrypoint_with(
        "  let text = ``\n  for (index in range(0, 4)) {\n    text = `${text}${index}`\n  }\n  print(text)",
    );
    let lints = lints_of(&source);
    let (_, after_open) = lints[0]
        .what_instead
        .split_once("as in `")
        .expect("the suggestion quotes a line after `as in `");
    let (suggested_line, _) = after_open
        .split_once("`, and give it")
        .expect("the quoted line ends before `, and give it`");
    let applied = source.replace("text = `${text}${index}`", suggested_line);
    assert_eq!(
        applied, source,
        "the suggestion repeats the line that is already written"
    );
    assert_eq!(lints_of(&applied).len(), 1);
}

#[test]
fn medium_the_rule_is_registered_as_a_suggestion_with_its_design_doc() {
    let entry = ynz_registry::lint_rule_lookup(RULE).expect("the rule is registered");
    assert_eq!(entry.severity, "suggestion");
    assert_eq!(
        entry.design_doc,
        "docs/internal/implementation/IMP-strings.md"
    );
}
