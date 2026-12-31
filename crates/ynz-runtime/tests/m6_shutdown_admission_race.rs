#![allow(clippy::undocumented_unsafe_blocks)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use ynz_runtime::runtime::{ynz_rt_init, ynz_rt_shutdown, ynz_rt_spawn_blocking};

#[test]
fn high_a_task_spawned_by_a_running_task_after_shutdown_began_is_waited_for_not_discarded() {
    static OUTER_STARTED: AtomicBool = AtomicBool::new(false);
    static NESTED_RAN: AtomicBool = AtomicBool::new(false);

    extern "C-unwind" fn nested_task(_ctx: *mut u8) {
        std::thread::sleep(Duration::from_millis(200));
        NESTED_RAN.store(true, Ordering::SeqCst);
    }

    extern "C-unwind" fn outer_task(_ctx: *mut u8) {
        OUTER_STARTED.store(true, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(300));
        unsafe { ynz_rt_spawn_blocking(nested_task, std::ptr::null_mut(), 0) };
    }

    ynz_rt_init();

    // SAFETY: outer_task takes no ctx; passing null is safe per its signature.
    unsafe { ynz_rt_spawn_blocking(outer_task, std::ptr::null_mut(), 0) };

    let wait_start = Instant::now();
    while !OUTER_STARTED.load(Ordering::SeqCst) {
        assert!(
            wait_start.elapsed() < Duration::from_secs(5),
            "outer_task never started — blocking pool did not pick up the spawn"
        );
        std::thread::sleep(Duration::from_millis(5));
    }

    let shutdown_thread = std::thread::spawn(|| ynz_rt_shutdown());
    shutdown_thread.join().expect("shutdown thread panicked");

    assert!(
        NESTED_RAN.load(Ordering::SeqCst),
        "a task spawned from inside a still-running task after ynz_rt_shutdown began was not \
         waited for: shutdown returned before the nested task's body finished"
    );
}
