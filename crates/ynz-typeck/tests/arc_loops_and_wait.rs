#[macro_use]
mod support;

use std::collections::HashSet;

use support::{errors, run};
use ynz_ast::nodes::{FunctionDecl, Item};
use ynz_typeck::check::BgOwnership;
use ynz_typeck::frame_home::arc_transient_name;
use ynz_typeck::release_plan::Names;
use ynz_typeck::CheckOutput;

const SCENE_AND_RENDER: &str = "shape Scene {
  name: String
  width: Int
}
function render(scene: Scene) -> Nothing {
  wait sleep(2)
  print(scene.name)
}
";

fn program(body: &str) -> String {
    format!("{SCENE_AND_RENDER}{body}")
}

fn clean(source: &str) -> CheckOutput {
    let output = run(source);
    let found = errors(&output);
    assert!(found.is_empty(), "expected a clean program, got {found:#?}");
    output
}

fn arc_members(output: &CheckOutput) -> Vec<(u32, bool, bool)> {
    let mut members: Vec<(u32, bool, bool)> = output
        .typed_module
        .background_arg_inferred_ownership
        .values()
        .filter_map(|ownership| match ownership {
            BgOwnership::Arc {
                group, first, last, ..
            } => Some((*group, *first, *last)),
            _ => None,
        })
        .collect();
    members.sort_unstable();
    members
}

fn function_of<'a>(output: &'a CheckOutput, name: &str) -> &'a FunctionDecl {
    output
        .typed_module
        .module
        .items
        .iter()
        .find_map(|item| match item {
            Item::Function(function) if function.name == name => Some(function),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no function `{name}`"))
}

fn crossing_names(output: &CheckOutput, function: &str) -> Vec<String> {
    let function = function_of(output, function);
    let params: Vec<&str> = function
        .params
        .iter()
        .map(|param| param.name.as_str())
        .collect();
    let reads = output
        .typed_module
        .release_plan
        .reads(&function.name, Names::Codegen);
    ynz_typeck::crossing_local_names(
        &function.body.stmts,
        &params,
        &HashSet::new(),
        &output.typed_module.expr_types,
        &reads,
    )
}

fn only_group(output: &CheckOutput) -> u32 {
    let members = arc_members(output);
    assert!(!members.is_empty(), "no Auto-Arc group was recorded");
    members[0].0
}

const ACROSS_WAIT_GROUP: &str = "function launch() -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  background render(scene)
  wait sleep(1)
  background render(scene)
}
";

const STRAIGHT_LINE_GROUP: &str = "function launch() -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  background render(scene)
  background render(scene)
}
";

const LONE_SPAWN_THEN_WAIT: &str = "function launch() -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  background render(scene)
  wait sleep(1)
  print(scene.name)
}
";

const LOOP_ONE_SITE: &str = "function launch() -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  for (k in range(0, 3)) {
    background render(scene)
  }
}
";

const LOOP_WITH_WAIT_IN_BODY: &str = "function launch() -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  for (k in range(0, 3)) {
    background render(scene)
    wait sleep(1)
  }
}
";

const LOOP_WRITES_BINDING: &str = "function launch() -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  for (k in range(0, 3)) {
    background render(scene)
    scene.width = scene.width + 1
  }
}
";

const LOOP_REBINDS_BINDING: &str = "function launch() -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  for (k in range(0, 3)) {
    background render(scene)
    let other: Scene = { name: `b`, width: k }
    scene = other
  }
}
";

const LOOP_WITH_RETURN: &str = "function launch(stop: Int) -> Nothing {
  let scene: Scene = { name: `a`, width: 6 }
  for (k in range(0, 3)) {
    background render(scene)
    if (k == stop) {
      return
    }
  }
}
";

const ERRORS_CAPABLE_LOOP: &str = "function launch() -> Int errors {
  let scene: Scene = { name: `a`, width: 6 }
  for (k in range(0, 3)) {
    background render(scene)
  }
  return 0
}
";

const ERRORS_CAPABLE_ACROSS_WAIT: &str = "function launch() -> Int errors {
  let scene: Scene = { name: `a`, width: 6 }
  background render(scene)
  wait sleep(1)
  background render(scene)
  return 0
}
";

macro_rules! arc_cases {
    ($($case:ident: $body:expr, |$output:ident| $check:block;)+) => { $(
        #[test]
        fn $case() {
            let $output = clean(&program($body));
            $check
        }
    )+ };
}

arc_cases! {
    a_wait_between_two_spawns_keeps_one_group: ACROSS_WAIT_GROUP, |output| {
        let members = arc_members(&output);
        assert_eq!(members.len(), 2);
        assert_eq!(members[0].0, members[1].0);
        assert!(members.contains(&(members[0].0, true, false)));
        assert!(members.contains(&(members[0].0, false, true)));
    };
    a_wait_between_the_spawns_gives_the_transient_a_frame_slot: ACROSS_WAIT_GROUP, |output| {
        let slot = arc_transient_name(only_group(&output));
        assert!(
            crossing_names(&output, "launch").contains(&slot),
            "the transient lives across the wait and must cross it: {:?}",
            crossing_names(&output, "launch")
        );
    };
    spawns_with_no_wait_between_keep_the_transient_out_of_the_crossing_set: STRAIGHT_LINE_GROUP, |output| {
        let slot = arc_transient_name(only_group(&output));
        assert!(!crossing_names(&output, "launch").contains(&slot));
    };
    a_lone_spawn_before_a_wait_records_no_group: LONE_SPAWN_THEN_WAIT, |output| {
        assert_eq!(arc_members(&output), Vec::new());
    };
    a_loop_spawning_a_read_only_binding_records_one_hoist_with_clone_only_members: LOOP_ONE_SITE, |output| {
        assert_eq!(arc_members(&output).len(), 1);
        let (_, first, last) = arc_members(&output)[0];
        assert!(!first && !last, "a loop member only clones");
        assert_eq!(
            output.typed_module.arc_loop_hoists.values().map(Vec::len).sum::<usize>(),
            1
        );
    };
    a_loop_whose_body_waits_gives_the_loop_transient_a_frame_slot: LOOP_WITH_WAIT_IN_BODY, |output| {
        let slot = arc_transient_name(only_group(&output));
        assert!(crossing_names(&output, "launch").contains(&slot));
    };
    a_loop_that_writes_the_binding_records_nothing: LOOP_WRITES_BINDING, |output| {
        assert_eq!(arc_members(&output), Vec::new());
        assert!(output.typed_module.arc_loop_hoists.is_empty());
    };
    a_loop_that_rebinds_the_binding_records_nothing: LOOP_REBINDS_BINDING, |output| {
        assert_eq!(arc_members(&output), Vec::new());
        assert!(output.typed_module.arc_loop_hoists.is_empty());
    };
    a_loop_with_a_return_records_nothing: LOOP_WITH_RETURN, |output| {
        assert_eq!(arc_members(&output), Vec::new());
    };
    an_errors_capable_function_declines_the_loop_hoist: ERRORS_CAPABLE_LOOP, |output| {
        assert_eq!(arc_members(&output), Vec::new());
    };
    an_errors_capable_function_still_ends_the_group_at_a_wait: ERRORS_CAPABLE_ACROSS_WAIT, |output| {
        assert_eq!(arc_members(&output), Vec::new());
    };
}
