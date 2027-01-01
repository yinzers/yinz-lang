use ynz_diagnostics::Severity;
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::check_query;

const THREE_SHAPES: &str = "shape Circle { radius: Number }\n\
     shape Square { side: Number }\n\
     shape Triangle { width: Number }\n\
     shape Figure = Circle or Square or Triangle\n";

fn errors_of(body: &str) -> Vec<String> {
    let source = format!(
        "{THREE_SHAPES}function probe(share figure: Figure) -> Number {{\n{body}\n}}\n\
         function entrypoint() -> Nothing {{\n  print(`ok`)\n}}\n"
    );
    let db = CompilerDb::default();
    let file = SourceFile::new(&db, "is_type_list.ynz".to_string(), source);
    check_query(&db, file)
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, Severity::Error))
        .map(|diagnostic| {
            format!(
                "{} | {} | {}",
                diagnostic.what, diagnostic.what_instead, diagnostic.why
            )
        })
        .collect()
}

#[test]
fn high_the_false_branch_of_an_is_list_narrows_to_the_one_type_left() {
    let errors = errors_of(
        "  if (figure is Circle or Square) {\n    return 0.0\n  }\n  return figure.width",
    );
    assert_eq!(errors, Vec::<String>::new());
}

#[test]
fn high_the_true_branch_of_an_is_list_over_three_types_keeps_the_whole_union() {
    let errors = errors_of(
        "  if (figure is Circle or Square) {\n    return figure.radius\n  }\n  return 0.0",
    );
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("`Circle or Square or Triangle` values do not have fields"),
        "{errors:?}"
    );
}

#[test]
fn high_an_is_list_narrows_exactly_as_two_is_checks_joined_by_or() {
    let joined = errors_of(
        "  if (figure is Circle or Square) {\n    return 0.0\n  }\n  return figure.width",
    );
    let written_twice = errors_of(
        "  if (figure is Circle or figure is Square) {\n    return 0.0\n  }\n  return figure.width",
    );
    assert_eq!(joined, Vec::<String>::new());
    assert_eq!(joined, written_twice);
}

#[test]
fn high_a_type_listed_twice_names_it_and_says_to_remove_the_repeat() {
    let errors =
        errors_of("  if (figure is Circle or Circle) {\n    return 1.0\n  }\n  return 0.0");
    assert_eq!(
        errors,
        vec![
            "`Circle` is listed twice. | Remove the second `Circle`. | A value has one type, so a repeat adds no case."
                .to_string()
        ]
    );
}

#[test]
fn high_a_listed_type_that_is_not_a_variant_is_refused_by_name() {
    let errors =
        errors_of("  if (figure is Circle or Hexagon) {\n    return 1.0\n  }\n  return 0.0");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].starts_with("`Hexagon` is not a variant of this union."),
        "{errors:?}"
    );
}
