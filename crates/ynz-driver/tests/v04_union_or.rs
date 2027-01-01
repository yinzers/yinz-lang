mod support;

use support::{assert_fixture_prints, at_both_optimization_levels, build_source, Built};

const EITHER_OF_TWO_WRITTEN_AS_A_LIST: &str = "shape Circle { radius: Number }
shape Square { side: Number }
shape Triangle { width: Number }
shape Figure = Circle or Square or Triangle

function check(share figure: Figure) -> Boolean {
  return figure is Circle or Square
}

function entrypoint() -> Nothing {
  let circle: Circle = { radius: 1.0 }
  let figure: Figure = circle
  print(check(figure).toString())
}
";

fn the_same_program_with_two_checks() -> String {
    EITHER_OF_TWO_WRITTEN_AS_A_LIST.replace(
        "figure is Circle or Square",
        "(figure is Circle) or (figure is Square)",
    )
}

fn ir_without_the_temporary_directory(built: &Built) -> String {
    let ir = std::fs::read_to_string(&built.ir).expect("read IR");
    let directory = built.ir.parent().expect("IR has a directory");
    let without_directory = ir.replace(
        &directory.to_string_lossy().to_string(),
        "<temporary directory>",
    );
    let source_offsets = without_source_offsets(&without_directory);
    source_offsets
}

fn without_source_offsets(ir: &str) -> String {
    let mut out = String::with_capacity(ir.len());
    let mut rest = ir;
    while let Some(at) = rest.find("coerce_") {
        out.push_str(&rest[..at + "coerce_".len()]);
        rest = &rest[at + "coerce_".len()..];
        let digits_and_underscores = rest
            .find(|character: char| !(character.is_ascii_digit() || character == '_'))
            .unwrap_or(rest.len());
        out.push_str("<offsets>");
        rest = &rest[digits_and_underscores..];
    }
    out.push_str(rest);
    out
}

#[test]
fn high_an_is_list_picks_the_right_branch_at_both_optimization_levels() {
    at_both_optimization_levels(|no_optimize| {
        assert_fixture_prints(
            "union_is_either_of_two.ynz",
            no_optimize,
            "round or square\nround or square\ntriangle of width 3.0\n",
            "`figure is Circle or Square` must be true for a Circle and a Square and false for a Triangle",
        );
    });
}

#[test]
fn high_an_is_list_emits_the_ir_of_two_is_checks_joined_by_or() {
    let written_as_a_list = build_source(EITHER_OF_TWO_WRITTEN_AS_A_LIST, "is list", true);
    let written_twice = build_source(&the_same_program_with_two_checks(), "two checks", true);
    let list_ir = ir_without_the_temporary_directory(&written_as_a_list);
    let twice_ir = ir_without_the_temporary_directory(&written_twice);
    assert!(
        list_ir.contains("or_rhs"),
        "the program must contain the short-circuit the pair compiles to, or this proves nothing"
    );
    let differing_lines: Vec<String> = list_ir
        .lines()
        .zip(twice_ir.lines())
        .filter(|(list_line, twice_line)| list_line != twice_line)
        .map(|(list_line, twice_line)| format!("list:  {list_line}\ntwice: {twice_line}"))
        .collect();
    assert_eq!(differing_lines, Vec::<String>::new());
    assert_eq!(list_ir.lines().count(), twice_ir.lines().count());
}
