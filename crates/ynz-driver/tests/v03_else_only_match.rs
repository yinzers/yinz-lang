mod support;

use support::{
    at_both_optimization_levels, build_source, check_named_cases, named_case, run_built,
};

const PRELUDE: &str = "
shape Circle {
  name: String
}
shape Mixed = Circle or Int
options Color {
  red
  green
}
";

fn else_only_program(binding: &str, scrutinee: &str) -> String {
    format!(
        "{PRELUDE}
function show() -> String {{
  {binding}
  when ({scrutinee}) {{
    else => {{
      return `else ran`
    }}
  }}
}}

function fall_through() -> Nothing {{
  {binding}
  when ({scrutinee}) {{
    else => {{
      print(`inner`)
    }}
  }}
  print(`after`)
}}

function entrypoint() -> Nothing {{
  print(show())
  fall_through()
}}
"
    )
}

fn else_only_case(
    name: &'static str,
    binding: &'static str,
    scrutinee: &'static str,
) -> support::NamedCase {
    named_case(name, move || {
        let program = else_only_program(binding, scrutinee);
        at_both_optimization_levels(|no_optimize| {
            let built = build_source(&program, name, no_optimize);
            let run = run_built(&built);
            assert_eq!(
                (run.stdout.as_str(), run.exit_code),
                ("else ran\ninner\nafter\n", 0),
                "{name} (no_optimize={no_optimize}); stderr:\n{}",
                run.stderr
            );
        });
    })
}

#[test]
fn medium_else_only_match_leaves_the_else_block_without_a_terminator() {
    check_named_cases(vec![
        else_only_case(
            "else-only on an Int or String union",
            "let u: Int or String = 5",
            "u",
        ),
        else_only_case("else-only on a shape | Int union", "let u: Mixed = 5", "u"),
        else_only_case("else-only on an Int", "let u = 5", "u"),
        else_only_case("else-only on a String", "let u = `text`", "u"),
        else_only_case("else-only on an options value", "let u = Color.red", "u"),
    ]);
}

#[test]
fn medium_else_only_match_with_a_wait_in_the_else_leaves_the_state_machine_else_block_without_a_terminator(
) {
    let program = format!(
        "{PRELUDE}
function slow_show() -> String {{
  let u: Int or String = 5
  when (u) {{
    else => {{
      wait sleep(1)
      return `else ran`
    }}
  }}
}}

function entrypoint() -> Nothing {{
  let shown = slow_show()
  print(shown)
}}
"
    );
    at_both_optimization_levels(|no_optimize| {
        let run = run_built(&build_source(
            &program,
            "else-only with a wait",
            no_optimize,
        ));
        assert_eq!(
            (run.stdout.as_str(), run.exit_code),
            ("else ran\n", 0),
            "no_optimize={no_optimize}; stderr:\n{}",
            run.stderr
        );
    });
}
