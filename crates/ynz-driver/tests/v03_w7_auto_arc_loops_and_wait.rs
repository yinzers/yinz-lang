mod support;

use support::{
    assert_fixture_balanced_and_asan_clean, at_both_optimization_levels, build, build_source,
    build_without_auto_parallel, run_built_with_env, run_counted, run_plain,
};

fn assert_prints_what_the_no_auto_parallel_build_prints(fixture: &str, expected: &str) {
    at_both_optimization_levels(|no_optimize| {
        let shared = run_plain(fixture, no_optimize);
        let reference = run_built_with_env(&build_without_auto_parallel(fixture, no_optimize), &[]);
        assert_eq!(reference.exit_code, 0, "{fixture}: reference must exit 0");
        assert_eq!(
            shared.stdout, reference.stdout,
            "{fixture} (no_optimize={no_optimize}): output differs from --no-auto-parallel"
        );
        assert_eq!(shared.stdout, expected, "{fixture}");
    });
}

macro_rules! loop_and_across_wait_high_case {
    ($($case_name:ident, $fixture:literal, $expected_stdout:literal;)+) => { $(
        mod $case_name {
            use super::*;

            #[test]
            fn high_shared_block_leaks_tears_or_double_frees_and_is_not_asan_clean() {
                assert_fixture_balanced_and_asan_clean($fixture, $expected_stdout);
            }

            #[test]
            fn high_shared_build_prints_something_other_than_the_no_auto_parallel_build() {
                assert_prints_what_the_no_auto_parallel_build_prints($fixture, $expected_stdout);
            }
        }
    )+ };
}

loop_and_across_wait_high_case! {
    for_loop_one_site, "m8_arc_loop_one_site.ynz", "tasks total 126\ncaller keeps Mazeroski 6x7\n";
    while_loop_one_site, "m8_arc_loop_while.ynz", "tasks total 126\ncaller keeps Mazeroski 6x7\n";
    wait_inside_loop_body, "m8_arc_loop_wait_inside_body.ynz", "tasks total 168\ncaller keeps Mazeroski 6x7\n";
    group_across_a_wait, "m8_arc_suspend_between_group.ynz", "tasks total 84\ncaller keeps Mazeroski 6x7\n";
    task_dropped_while_parked_holding_the_transient, "m8_arc_across_wait_dropped_while_parked.ynz", "parent done\n";
    loop_writing_its_binding, "m8_arc_loop_writes_binding.ynz", "tasks total 147\ncaller keeps Mazeroski 9x7\n";
    lone_spawn_across_a_wait, "m8_arc_lone_spawn_across_wait.ynz", "task saw 42\ncaller keeps Mazeroski 6x7\n";
}

fn frame_offsets_of(ir: &str, function: &str) -> Vec<u64> {
    let header = format!("define i32 @{function}(");
    let body: Vec<&str> = ir
        .lines()
        .skip_while(|line| !line.starts_with(&header))
        .take_while(|line| *line != "}")
        .collect();
    let mut offsets: Vec<u64> = body
        .iter()
        .filter_map(|line| line.split("getelementptr i8, ptr %0, i64 ").nth(1))
        .filter_map(|rest| {
            rest.split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        })
        .collect();
    offsets.sort_unstable();
    offsets.dedup();
    offsets
}

fn frame_offset_named(ir: &str, slot_name: &str) -> u64 {
    let line = ir
        .lines()
        .find(|line| line.contains(&format!("%{slot_name}_slot")) && line.contains("getelementptr"))
        .unwrap_or_else(|| panic!("no frame slot named `{slot_name}` in the resume function"));
    line.rsplit("i64 ")
        .next()
        .and_then(|digits| digits.trim().parse().ok())
        .unwrap_or_else(|| panic!("unparseable slot offset in {line}"))
}

#[test]
fn the_arc_slot_and_the_for_index_slot_are_distinct_slots_inside_the_frame() {
    let built = build("m8_arc_loop_one_site.ynz", true);
    let ir = std::fs::read_to_string(&built.ir).expect("the emitted .ll is readable");
    let arc_slot = frame_offset_named(&ir, "__ynz_arc_0");
    let index_slot = frame_offset_named(&ir, "__ynz_for_idx_0");
    assert_ne!(
        arc_slot, index_slot,
        "the two synthetic locals share a slot"
    );
    let offsets = frame_offsets_of(&ir, "ynz_sm_entrypoint_resume");
    let frame_size = ir
        .lines()
        .filter(|line| line.contains("@ynz_alloc_zeroed(i64"))
        .filter_map(|line| {
            line.rsplit("i64 ")
                .next()?
                .trim_end_matches(')')
                .parse::<u64>()
                .ok()
        })
        .max()
        .expect("the entrypoint frame is allocated");
    let highest = *offsets.last().expect("the resume function reads the frame");
    assert_eq!(
        highest + 8,
        frame_size,
        "the highest slot the resume function touches must be the last slot the frame reserves"
    );
}

fn loop_program(trips: u32, spawned_argument: &str) -> String {
    format!(
        "shape Scene {{
  name: String
  width: Int
  height: Int
}}

function render(scene: Scene, results: Channel<Int>) -> Nothing {{
  wait sleep(1)
  results.send(scene.width * scene.height)
}}

function entrypoint() -> Nothing {{
  let results: Channel<Int> = Channel<Int>()
  let scene: Scene = {{ name: `Mazeroski`, width: 6, height: 7 }}
  for (k in range(0, {trips})) {{
    background render({spawned_argument}, results)
  }}
  let total = 0
  for (k in range(0, {trips})) {{
    let got = results.receive()
    if (got.exists()) {{
      total = total + got.value
    }}
  }}
  print(`tasks total ${{total}}`)
}}
"
    )
}

fn counted_allocations(trips: u32, spawned_argument: &str, no_optimize: bool) -> u64 {
    let built = build_source(
        &loop_program(trips, spawned_argument),
        "w7_trips",
        no_optimize,
    );
    let (run, counters) = run_counted(&built);
    assert_eq!(run.exit_code, 0, "stderr:\n{}", run.stderr);
    assert_eq!(
        run.stdout,
        format!("tasks total {}\n", u64::from(trips) * 42),
        "{trips} trips"
    );
    assert_eq!(counters.alloc, counters.free, "{trips} trips: {counters:?}");
    counters.alloc
}

#[test]
fn allocations_per_extra_trip_exclude_the_shape_copy_at_both_levels() {
    at_both_optimization_levels(|no_optimize| {
        let shared = counted_allocations(30, "scene", no_optimize)
            - counted_allocations(3, "scene", no_optimize);
        let copied = counted_allocations(30, "scene.copy()", no_optimize)
            - counted_allocations(3, "scene.copy()", no_optimize);
        assert!(
            shared < copied,
            "no_optimize={no_optimize}: 27 extra trips allocated {shared} shared and {copied} copied"
        );
        assert_eq!(
            copied - shared,
            27,
            "no_optimize={no_optimize}: each copied trip costs exactly one shape copy more than a shared trip"
        );
    });
}
