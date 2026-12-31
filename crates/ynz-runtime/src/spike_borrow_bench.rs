use super::*;
use crate::runtime::{ynz_rt_init, ynz_rt_join_poll, ynz_rt_spawn_blocking_joinable, YnzCpuResult};
use std::task::{Context, Waker};
use std::time::Instant;

extern "C-unwind" fn member_that_returns_at_once(_ctx: *mut u8) -> YnzCpuResult {
    YnzCpuResult([0, 0])
}

unsafe fn spawn_and_join(borrowed_word: *const u8, scoped: i32) {
    let ctx_words = [borrowed_word as i64];
    let handle = ynz_rt_spawn_blocking_joinable(
        member_that_returns_at_once,
        ctx_words.as_ptr() as *mut u8,
        8,
        None,
        scoped,
    );
    let mut context = Context::from_waker(Waker::noop());
    let mut result = [0i64; 2];
    while ynz_rt_join_poll(
        handle,
        &mut context as *mut Context as *mut u8,
        result.as_mut_ptr() as *mut u8,
    ) != 0
    {
        std::hint::spin_loop();
    }
}

fn nanoseconds_per_group(borrowed_word: *const u8, scoped: i32) -> f64 {
    let groups = 4000;
    let mut best = f64::MAX;
    for _trial in 0..9 {
        let started = Instant::now();
        for _ in 0..groups {
            unsafe { spawn_and_join(borrowed_word, scoped) };
        }
        best = best.min(started.elapsed().as_nanos() as f64 / groups as f64);
    }
    best
}

#[test]
#[ignore]
fn spike_group_start_cost_by_borrowed_element_count() {
    ynz_rt_init();
    let text = heap_string_with_count(b"alpha-a-fairly-long-shared-string-over-23-bytes-7", 49);
    println!(
        "borrowed String  : unscoped-borrow(main) {:8.0} ns/group   frozen {:8.0} ns/group",
        nanoseconds_per_group(text, 1),
        nanoseconds_per_group(text, 1 | (1 << 1))
    );
    for elements in [10usize, 1000, 100_000] {
        let array = unsafe { ynz_array_new(8) };
        for _ in 0..elements {
            let element =
                heap_string_with_count(b"alpha-a-fairly-long-shared-string-over-23-bytes-7", 49);
            unsafe { ynz_array_push(array, &element as *const *const u8 as *const u8) };
        }
        println!("borrowed Array<String> of {elements:>6}: main {:10.0} ns/group   frozen {:10.0} ns/group",
            nanoseconds_per_group(array as *const u8, 1),
            nanoseconds_per_group(array as *const u8, 1 | (2 << 1)));
    }
}
