mod support;

use support::{
    at_both_optimization_levels, build_source, build_source_no_auto_parallel, check_named_cases,
    named_case, run_built, NamedCase,
};

const CHANNEL_PRELUDE: &str = "
shape Circle {
  radius: Number
}
shape Mixed = Circle or Int

function feed(lend wire: Channel<Int>) -> Nothing {
  wire.send(5)
  wire.close()
}

function doubler(lend commands: Channel<Int>) -> Int errors {
  let command = commands.receive()
  return command.or(0) + command.or(0)
}
";

fn arm_around(arm_kind: &str, body: &str) -> String {
    match arm_kind {
        "literal" => format!(
            "when (code) {{
    2 => {{
      {body}
    }}
    else => {{
      print(`other`)
    }}
  }}"
        ),
        "else" => format!(
            "when (code) {{
    1 => {{
      print(`one`)
    }}
    else => {{
      {body}
    }}
  }}"
        ),
        "is" => format!(
            "when (mixed) {{
    is Circle => {{
      {body}
    }}
    else => {{
      print(`int`)
    }}
  }}"
        ),
        other => panic!("unknown arm kind {other}"),
    }
}

fn channel_receive_program(arm_kind: &str) -> String {
    let match_statement = arm_around(
        arm_kind,
        "let got = wire.receive()
      print(got.or(-1).toString())",
    );
    format!(
        "{CHANNEL_PRELUDE}
function entrypoint() -> Nothing {{
  let code = 2
  let circle: Circle = {{ radius: 1.0 }}
  let mixed: Mixed = circle
  let wire: Channel<Int> = Channel<Int>(2)
  background feed(wire)
  {match_statement}
}}
"
    )
}

fn channel_send_program(arm_kind: &str) -> String {
    let match_statement = arm_around(arm_kind, "wire.send(7)");
    format!(
        "{CHANNEL_PRELUDE}
function entrypoint() -> Nothing {{
  let code = 2
  let circle: Circle = {{ radius: 1.0 }}
  let mixed: Mixed = circle
  let wire: Channel<Int> = Channel<Int>(2)
  {match_statement}
  let got = wire.receive()
  print(got.or(-1).toString())
}}
"
    )
}

fn handle_roundtrip_program(arm_kind: &str) -> String {
    let match_statement = arm_around(
        arm_kind,
        "handle.send(21)
      let reply = handle.receive()
      print(reply.or(0).toString())",
    );
    format!(
        "{CHANNEL_PRELUDE}
function entrypoint() -> Nothing {{
  let code = 2
  let circle: Circle = {{ radius: 1.0 }}
  let mixed: Mixed = circle
  let commands: Channel<Int> = Channel<Int>(4)
  let handle = background doubler(commands)
  {match_statement}
}}
"
    )
}

fn prints_what_no_auto_parallel_prints(label: &str, program: &str, expected: &str) {
    at_both_optimization_levels(|no_optimize| {
        let sequential_run = run_built(&build_source_no_auto_parallel(program, label, no_optimize));
        let default_run = run_built(&build_source(program, label, no_optimize));
        assert_eq!(
            (sequential_run.stdout.as_str(), sequential_run.exit_code),
            (expected, 0),
            "{label} (no_optimize={no_optimize}): the --no-auto-parallel reference; stderr:\n{}",
            sequential_run.stderr
        );
        assert_eq!(
            (default_run.stdout, default_run.exit_code),
            (sequential_run.stdout, sequential_run.exit_code),
            "{label} (no_optimize={no_optimize}): the default build differs from --no-auto-parallel; stderr:\n{}",
            default_run.stderr
        );
    });
}

fn conduit_case(
    name: String,
    make_program: fn(&str) -> String,
    arm_kind: &'static str,
    expected: &'static str,
) -> NamedCase {
    let label = name.clone();
    named_case(&name, move || {
        prints_what_no_auto_parallel_prints(&label, &make_program(arm_kind), expected);
    })
}

#[test]
fn medium_conduit_call_in_a_multi_case_arm_is_a_compiler_bug_instead_of_a_suspension() {
    let mut cases = Vec::new();
    for arm_kind in ["literal", "else", "is"] {
        cases.push(conduit_case(
            format!("channel_receive_in_{arm_kind}_arm"),
            channel_receive_program,
            arm_kind,
            "5\n",
        ));
        cases.push(conduit_case(
            format!("channel_send_in_{arm_kind}_arm"),
            channel_send_program,
            arm_kind,
            "7\n",
        ));
        cases.push(conduit_case(
            format!("handle_roundtrip_in_{arm_kind}_arm"),
            handle_roundtrip_program,
            arm_kind,
            "42\n",
        ));
    }
    check_named_cases(cases);
}
