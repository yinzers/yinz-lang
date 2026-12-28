use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ynz_runtime::runtime::{
    ynz_rt_join_handle_await_finish, ynz_rt_join_handle_free, ynz_rt_spawn_blocking_joinable,
    CpuJoinHandle, YnzCpuResult,
};

const MEMBER_RUN_TIME: Duration = Duration::from_millis(250);
const SCOPED: i32 = 1;
const DETACHED: i32 = 0;

static ONE_TEST_AT_A_TIME: Mutex<()> = Mutex::new(());

static MEMBER_FINISHED: AtomicBool = AtomicBool::new(false);
static MEMBER_STARTED: AtomicBool = AtomicBool::new(false);
static SIBLING_TASK_RAN: AtomicBool = AtomicBool::new(false);
static MEMBER_SAW_SIBLING: AtomicBool = AtomicBool::new(false);
static MEMBER_RAN_AT_ALL: AtomicUsize = AtomicUsize::new(0);

fn serialize_tests() -> std::sync::MutexGuard<'static, ()> {
    let guard = ONE_TEST_AT_A_TIME
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for flag in [
        &MEMBER_FINISHED,
        &MEMBER_STARTED,
        &SIBLING_TASK_RAN,
        &MEMBER_SAW_SIBLING,
    ] {
        flag.store(false, Ordering::SeqCst);
    }
    MEMBER_RAN_AT_ALL.store(0, Ordering::SeqCst);
    guard
}

fn run_serialised_on_runtime(worker_threads: usize, body: impl std::future::Future<Output = ()>) {
    let _serial = serialize_tests();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .enable_all()
        .build()
        .expect("build a multi-thread runtime")
        .block_on(body);
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !condition() {
        assert!(Instant::now() < deadline, "condition not met within 20s");
        std::thread::sleep(Duration::from_millis(2));
    }
}

extern "C-unwind" fn runs_for_a_while_then_marks_finished(_ctx: *mut u8) -> YnzCpuResult {
    MEMBER_STARTED.store(true, Ordering::SeqCst);
    std::thread::sleep(MEMBER_RUN_TIME);
    MEMBER_FINISHED.store(true, Ordering::SeqCst);
    YnzCpuResult([1, 0])
}

extern "C-unwind" fn panics_after_a_while(_ctx: *mut u8) -> YnzCpuResult {
    MEMBER_STARTED.store(true, Ordering::SeqCst);
    std::thread::sleep(MEMBER_RUN_TIME);
    MEMBER_FINISHED.store(true, Ordering::SeqCst);
    panic!("intentional member failure");
}

extern "C-unwind" fn needs_a_sibling_task_to_run_on_the_only_worker(_ctx: *mut u8) -> YnzCpuResult {
    MEMBER_STARTED.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if SIBLING_TASK_RAN.load(Ordering::SeqCst) {
            MEMBER_SAW_SIBLING.store(true, Ordering::SeqCst);
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    MEMBER_FINISHED.store(true, Ordering::SeqCst);
    YnzCpuResult([1, 0])
}

extern "C-unwind" fn must_never_run(_ctx: *mut u8) -> YnzCpuResult {
    MEMBER_RAN_AT_ALL.fetch_add(1, Ordering::SeqCst);
    YnzCpuResult([0, 0])
}

fn spawn_member(member: extern "C-unwind" fn(*mut u8) -> YnzCpuResult, scoped: i32) -> *mut u8 {
    // SAFETY: `member` ignores its null context, and the zero-length context needs no copy.
    let handle =
        unsafe { ynz_rt_spawn_blocking_joinable(member, std::ptr::null_mut(), 0, None, scoped) };
    assert!(!handle.is_null());
    handle
}

fn as_handle<'handle>(raw: *mut u8) -> &'handle CpuJoinHandle {
    // SAFETY: `raw` came from `spawn_member` and is not freed while the reference is used.
    unsafe { &*(raw as *const CpuJoinHandle) }
}

fn free_handle(handle: *mut u8) {
    // SAFETY: `handle` came from `spawn_member` and is freed exactly once.
    unsafe { ynz_rt_join_handle_free(handle) };
}

#[test]
fn high_scoped_handle_freed_while_its_member_runs_waits_for_the_member() {
    run_serialised_on_runtime(2, async {
        let handle = spawn_member(runs_for_a_while_then_marks_finished, SCOPED);
        wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));

        free_handle(handle);

        assert!(
            MEMBER_FINISHED.load(Ordering::SeqCst),
            "freeing a scoped handle returned while its member was still running"
        );
    });
}

#[test]
fn high_detached_handle_freed_while_its_member_runs_does_not_wait() {
    run_serialised_on_runtime(2, async {
        let handle = spawn_member(runs_for_a_while_then_marks_finished, DETACHED);
        wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));

        free_handle(handle);

        assert!(
            !MEMBER_FINISHED.load(Ordering::SeqCst),
            "a handle spawned without the scoped flag must keep the detach behaviour"
        );
        wait_until(|| MEMBER_FINISHED.load(Ordering::SeqCst));
    });
}

#[test]
fn high_scoped_handle_whose_member_panics_still_waits_before_it_is_freed() {
    run_serialised_on_runtime(2, async {
        let handle = spawn_member(panics_after_a_while, SCOPED);
        wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));

        free_handle(handle);

        assert!(MEMBER_FINISHED.load(Ordering::SeqCst));
    });
}

#[test]
fn high_await_finish_waits_for_a_scoped_member_and_leaves_the_handle_usable() {
    run_serialised_on_runtime(2, async {
        let handle = spawn_member(runs_for_a_while_then_marks_finished, SCOPED);
        wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));

        ynz_rt_join_handle_await_finish(Some(as_handle(handle)));

        assert!(MEMBER_FINISHED.load(Ordering::SeqCst));
        free_handle(handle);
    });
}

#[test]
fn high_await_finish_of_no_handle_returns_at_once() {
    run_serialised_on_runtime(2, async {
        ynz_rt_join_handle_await_finish(None);
    });
}

#[test]
fn high_scoped_wait_on_the_only_runtime_worker_lets_other_tasks_run() {
    run_serialised_on_runtime(1, async {
        tokio::spawn(async {
            let handle = spawn_member(needs_a_sibling_task_to_run_on_the_only_worker, SCOPED);
            wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));
            tokio::spawn(async {
                SIBLING_TASK_RAN.store(true, Ordering::SeqCst);
            });

            free_handle(handle);
        })
        .await
        .expect("the task freeing the handle panicked");

        assert!(
            MEMBER_SAW_SIBLING.load(Ordering::SeqCst),
            "the wait held the only runtime worker, so a sibling task never ran"
        );
    });
}

#[test]
fn high_scoped_wait_on_a_current_thread_runtime_does_not_panic_and_still_waits() {
    let _serial = serialize_tests();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("build a current-thread runtime");
    runtime.block_on(async {
        let handle = spawn_member(runs_for_a_while_then_marks_finished, SCOPED);
        wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));

        free_handle(handle);

        assert!(MEMBER_FINISHED.load(Ordering::SeqCst));
    });
}

#[test]
fn high_scoped_handle_freed_from_a_thread_outside_any_runtime_waits_directly() {
    let _serial = serialize_tests();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("build a multi-thread runtime");
    let raw_handle = {
        let _inside = runtime.enter();
        spawn_member(runs_for_a_while_then_marks_finished, SCOPED) as usize
    };
    wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));

    std::thread::spawn(move || {
        assert!(tokio::runtime::Handle::try_current().is_err());
        free_handle(raw_handle as *mut u8);
    })
    .join()
    .expect("freeing thread panicked");

    assert!(MEMBER_FINISHED.load(Ordering::SeqCst));
}

static SHUTDOWN_BEGAN: AtomicBool = AtomicBool::new(false);
static SPAWNED_AFTER_SHUTDOWN_AND_FREED: AtomicBool = AtomicBool::new(false);

#[test]
fn high_scoped_handle_whose_closure_the_pool_drops_unrun_stops_waiting() {
    let _serial = serialize_tests();
    SHUTDOWN_BEGAN.store(false, Ordering::SeqCst);
    SPAWNED_AFTER_SHUTDOWN_AND_FREED.store(false, Ordering::SeqCst);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .expect("build a runtime");
    {
        let _inside = runtime.enter();
        drop(tokio::task::spawn_blocking(|| {
            MEMBER_STARTED.store(true, Ordering::SeqCst);
            wait_until(|| SHUTDOWN_BEGAN.load(Ordering::SeqCst));
            std::thread::sleep(Duration::from_millis(200));
            let handle = spawn_member(must_never_run, SCOPED);
            free_handle(handle);
            SPAWNED_AFTER_SHUTDOWN_AND_FREED.store(true, Ordering::SeqCst);
        }));
    }
    wait_until(|| MEMBER_STARTED.load(Ordering::SeqCst));

    SHUTDOWN_BEGAN.store(true, Ordering::SeqCst);
    runtime.shutdown_timeout(Duration::from_secs(10));

    assert!(
        SPAWNED_AFTER_SHUTDOWN_AND_FREED.load(Ordering::SeqCst),
        "freeing a scoped handle whose closure the pool dropped unrun never returned"
    );
    assert_eq!(
        MEMBER_RAN_AT_ALL.load(Ordering::SeqCst),
        0,
        "the closure must have been dropped unrun for this test to prove the wait ends"
    );
}
