#[macro_use]
mod support;

use support::{
    at_both_optimization_levels, build, counted_allocations_of_trip_program, trip_program,
};

shared_block_high_cases! {
    for_loop_one_site, "m8_arc_loop_one_site.ynz", "tasks total 126\ncaller keeps Mazeroski 6x7\n";
    while_loop_one_site, "m8_arc_loop_while.ynz", "tasks total 126\ncaller keeps Mazeroski 6x7\n";
    wait_inside_loop_body, "m8_arc_loop_wait_inside_body.ynz", "tasks total 168\ncaller keeps Mazeroski 6x7\n";
    group_across_a_wait, "m8_arc_suspend_between_group.ynz", "tasks total 84\ncaller keeps Mazeroski 6x7\n";
    task_dropped_while_parked_holding_the_transient, "m8_arc_across_wait_dropped_while_parked.ynz", "parent done\n";
    loop_writing_its_binding, "m8_arc_loop_writes_binding.ynz", "tasks total 147\ncaller keeps Mazeroski 9x7\n";
    lone_spawn_across_a_wait, "m8_arc_lone_spawn_across_wait.ynz", "task saw 42\ncaller keeps Mazeroski 6x7\n";
}

fn frame_offsets_of(ir: &str, function: &str) -> Vec<u64> {
    let header = format!("define i32 @\"{function}@");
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
fn high_arc_slot_aliases_the_for_index_slot_or_the_frame_reserves_less_than_the_resume_function_touches(
) {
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
    trip_program(
        "shape Scene {
  name: String
  width: Int
  height: Int
}

function render(scene: Scene, results: Channel<Int>) -> Nothing {
  wait sleep(1)
  results.send(scene.width * scene.height)
}
",
        "let scene: Scene = { name: `Mazeroski`, width: 6, height: 7 }",
        "render",
        spawned_argument,
        trips,
    )
}

fn counted_allocations(trips: u32, spawned_argument: &str, no_optimize: bool) -> u64 {
    counted_allocations_of_trip_program(
        &loop_program(trips, spawned_argument),
        "w7_trips",
        trips,
        42,
        no_optimize,
    )
}

#[test]
fn high_each_loop_trip_copies_the_shape_instead_of_sharing_the_block_at_either_level() {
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
