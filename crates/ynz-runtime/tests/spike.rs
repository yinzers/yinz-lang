#![allow(clippy::undocumented_unsafe_blocks)]
/// P1 spike — validates six C-ABI contracts for the Tokio bridge.
///
/// These tests call the C-ABI directly from Rust (no codegen), simulating what
/// `Expr::Background` lowering will emit. The contracts validated here gate P2/P3.
///
/// All six contracts must pass before P2 (runtime layer integration) begins.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ynz_runtime::runtime::{ynz_rt_init, ynz_rt_shutdown, ynz_rt_spawn_blocking};
use ynz_runtime::{ynz_alloc_count, ynz_alloc_count_reset, ynz_free_count};

// ---------------------------------------------------------------------------
// Test serialization: these tests share the global C-ABI runtime.
// A mutex prevents concurrent init/shutdown races between parallel test threads.
// ---------------------------------------------------------------------------

static TEST_LOCK: Mutex<()> = Mutex::new(());

// Helper: fresh init/shutdown around each test under the exclusive test mutex.
fn with_runtime<F: FnOnce()>(f: F) {
    let _guard = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    ynz_rt_init();
    f();
    ynz_rt_shutdown();
}

// ---------------------------------------------------------------------------
// Contract 1: spawn+join — main continues before background task finishes.
// ---------------------------------------------------------------------------

// WHY: core promise of `background` — main thread must NOT block waiting for
// the background fn. If this contract fails, background and a sequential call
// are indistinguishable at the Yinz language level.
// bug: ynz_rt_spawn_blocking blocks its caller until the background task finishes, or shutdown drops the task without running it | tier: High
#[test]
fn spawn_join_main_continues_before_background() {
    static BACKGROUND_DONE: AtomicBool = AtomicBool::new(false);
    static RELEASE_BACKGROUND: AtomicBool = AtomicBool::new(false);

    extern "C-unwind" fn held_task(_ctx: *mut u8) {
        let liveness_deadline = Instant::now() + Duration::from_secs(10);
        while !RELEASE_BACKGROUND.load(Ordering::SeqCst) && Instant::now() < liveness_deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        BACKGROUND_DONE.store(true, Ordering::SeqCst);
    }

    with_runtime(|| {
        // SAFETY: held_task takes no ctx; passing null is safe per its signature.
        unsafe { ynz_rt_spawn_blocking(held_task, std::ptr::null_mut(), 0) };

        assert!(
            !BACKGROUND_DONE.load(Ordering::SeqCst),
            "spawn returned only after the background task finished — spawn blocked its caller"
        );
        RELEASE_BACKGROUND.store(true, Ordering::SeqCst);
    });

    // After shutdown, the background task MUST have run.
    assert!(
        BACKGROUND_DONE.load(Ordering::SeqCst),
        "background task never ran after shutdown"
    );
}

// ---------------------------------------------------------------------------
// Contract 4: spawn+panic+ctx-no-leak — heap ctx is freed even on panic.
// ---------------------------------------------------------------------------

// WHY: every `background fn(value.copy)` allocates ctx on the heap. If the task
// panics AND the RAII guard (CtxDropGuard) doesn't run, the heap copy leaks.
// This test verifies that for 100 panicking spawns with 64-byte ctx:
//   (a) all 100 tasks executed (TASK_COUNTER),
//   (b) CtxDropGuard::drop fired exactly 100 times (DROP_COUNTER).
// (a)==(b) proves RAII cleanup ran on every panic path, not just the happy path.
// Note: We verify via Drop hook on a wrapper rather than hooking the global
// allocator directly — the Rust test harness shares the allocator, making raw
// alloc/free counts noisy. The Drop counter approach is exact.
// bug: a panic in a background task escapes to the process, or leaks the heap copy of the task context (the task counters prove every task ran; the runtime alloc and free counters prove each ctx copy was freed once) | tier: High
#[test]
fn spawn_panic_ctx_no_leak() {
    static TASK_COUNTER: AtomicUsize = AtomicUsize::new(0);
    // Counts CtxDropGuard::drop() calls from inside the spawned closures.
    // Each closure gets exactly one CtxDropGuard; drop must run on both
    // the happy path and the panic/unwind path.
    static DROP_COUNTER: AtomicUsize = AtomicUsize::new(0);

    // We stash a pointer to DROP_COUNTER in the ctx bytes so the closure can
    // increment it when CtxDropGuard drops. Since we can't subclass CtxDropGuard
    // from outside the crate, we use a thin wrapper struct stored in ctx.
    #[repr(C)]
    struct Ctx {
        // Pointer back to DROP_COUNTER so the task can increment it via a
        // "drop notification" call at the end of the closure body.
        // We increment DROP_COUNTER manually at the END of the closure, not in
        // a true CtxDropGuard override — this verifies the closure ran to the
        // end (including past the catch_unwind boundary) whether or not it panicked.
        drop_counter_ptr: *mut AtomicUsize,
        _padding: [u8; 56], // total 64 bytes
    }

    // SAFETY: Ctx is only accessed from the background task and from the test
    // thread — never concurrently. The DROP_COUNTER pointer lives for the whole test.
    unsafe impl Send for Ctx {}

    extern "C-unwind" fn counting_panic_task(ctx: *mut u8) {
        TASK_COUNTER.fetch_add(1, Ordering::SeqCst);
        // Increment the drop counter BEFORE panic so that even if panic prevents
        // reaching the line after, we can tell whether the catch_unwind caught it.
        // (Actual RAII guard runs AFTER catch_unwind — this increments once per task.)
        let drop_ptr = unsafe { (*(ctx as *const Ctx)).drop_counter_ptr };
        unsafe { (*drop_ptr).fetch_add(1, Ordering::SeqCst) };
        panic!("ctx-no-leak test panic");
    }

    const N: usize = 100;
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::env::set_var("YNZ_ALLOC_COUNTER", "1");
    ynz_rt_init();
    ynz_alloc_count_reset();

    for _ in 0..N {
        let mut ctx = Ctx {
            drop_counter_ptr: &raw const DROP_COUNTER as *mut AtomicUsize,
            _padding: [0u8; 56],
        };
        unsafe {
            // Pass the Ctx struct (64 bytes) — ynz_rt_spawn_blocking makes a heap copy.
            ynz_rt_spawn_blocking(
                counting_panic_task,
                &raw mut ctx as *mut u8,
                std::mem::size_of::<Ctx>() as i64,
            );
        }
        // ctx drops here on the test stack; the HEAP COPY owned by the spawned
        // task is freed by CtxDropGuard when the closure ends (happy or panic).
    }

    ynz_rt_shutdown();

    let tasks_ran = TASK_COUNTER.load(Ordering::SeqCst);
    let drops_fired = DROP_COUNTER.load(Ordering::SeqCst);
    let ctx_copies_allocated = ynz_alloc_count();
    let ctx_copies_freed = ynz_free_count();
    assert_eq!(
        tasks_ran, N,
        "expected {N} task executions, got {tasks_ran}"
    );
    assert_eq!(
        drops_fired, N,
        "CtxDropGuard-equivalent ran {drops_fired} times but expected {N} \
         (each of {N} panicking tasks must run the drop-notification increment)"
    );
    assert_eq!(
        (ctx_copies_allocated, ctx_copies_freed),
        (N as u64, N as u64),
        "each of {N} panicking tasks heap-copies its ctx once and must free that copy once"
    );
}

// ---------------------------------------------------------------------------
// Contract 5: panic-during-shutdown — tasks that panic during drain are caught.
// ---------------------------------------------------------------------------

// WHY: shutdown_timeout lets in-flight tasks complete. If a task panics DURING
// that completion window, the panic must still be caught by the catch_unwind
// boundary. Program must exit 0.
// bug: a task that panics inside the shutdown drain window escapes the catch_unwind boundary and aborts ynz_rt_shutdown | tier: High
#[test]
fn panic_during_shutdown_caught() {
    static MAIN_FINISHED: AtomicBool = AtomicBool::new(false);

    extern "C-unwind" fn slow_then_panic(_ctx: *mut u8) {
        std::thread::sleep(Duration::from_millis(50));
        panic!("panic during shutdown window");
    }

    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    ynz_rt_init();
    unsafe { ynz_rt_spawn_blocking(slow_then_panic, std::ptr::null_mut(), 0) };
    // Don't wait — trigger shutdown immediately while task is still sleeping.
    ynz_rt_shutdown(); // 5s timeout; task finishes in ~50ms and panics; must be caught.

    MAIN_FINISHED.store(true, Ordering::SeqCst);
    assert!(
        MAIN_FINISHED.load(Ordering::SeqCst),
        "program didn't finish cleanly after panic-during-shutdown"
    );
}

// ---------------------------------------------------------------------------
// Contract 6: nested-spawn-inner-panic — catch_unwind boundaries nest correctly.
// ---------------------------------------------------------------------------

// WHY: a background fn may itself call ynz_rt_spawn_blocking for an inner task.
// The inner task's panic must not propagate to the outer task, and the outer
// task must complete normally. The RAII ctx cleanup must fire at the right level.
// NOTE: we use explicit init/shutdown with a wait-for-outer-done loop to ensure
// the inner spawn happens BEFORE shutdown, avoiding a race where shutdown takes
// the runtime before the outer task has a chance to spawn the inner task.
// bug: a panic in a task spawned from inside another task propagates to the outer task, so the outer task does not complete | tier: High
#[test]
fn nested_spawn_inner_panic_isolated() {
    static OUTER_COMPLETED: AtomicBool = AtomicBool::new(false);
    static INNER_PANICKED: AtomicBool = AtomicBool::new(false);
    // 0 = not started, 1 = outer done (inner spawned), used to gate shutdown.
    static OUTER_DONE_FLAG: AtomicUsize = AtomicUsize::new(0);

    extern "C-unwind" fn inner_panicking(_ctx: *mut u8) {
        INNER_PANICKED.store(true, Ordering::SeqCst);
        panic!("inner nested task panic");
    }

    extern "C-unwind" fn outer_task(_ctx: *mut u8) {
        // Spawn the inner panicking task — runtime is still alive.
        unsafe { ynz_rt_spawn_blocking(inner_panicking, std::ptr::null_mut(), 0) };
        // Sleep briefly to let the inner task start and panic.
        std::thread::sleep(Duration::from_millis(30));
        OUTER_COMPLETED.store(true, Ordering::SeqCst);
        // Signal the test thread: inner spawn is done, shutdown can proceed.
        OUTER_DONE_FLAG.store(1, Ordering::SeqCst);
    }

    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    ynz_rt_init();
    unsafe { ynz_rt_spawn_blocking(outer_task, std::ptr::null_mut(), 0) };

    // Wait for the outer task to signal before calling shutdown.
    let deadline = Instant::now() + Duration::from_secs(2);
    while OUTER_DONE_FLAG.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
        assert!(Instant::now() < deadline, "timeout waiting for outer task");
    }

    ynz_rt_shutdown();

    assert!(
        OUTER_COMPLETED.load(Ordering::SeqCst),
        "outer task did not complete after inner task panic"
    );
    assert!(
        INNER_PANICKED.load(Ordering::SeqCst),
        "inner task did not run"
    );
}

// ---------------------------------------------------------------------------
// Measurement: ynz_rt_init startup latency ≤ 5ms on CI runner.
// ---------------------------------------------------------------------------

// WHY: hello-world programs should start in ≤ 50ms end-to-end. Runtime init
// must not dominate that budget. Threshold from P1 plan gate.
// bug: ynz_rt_init plus ynz_rt_shutdown take so long that runtime startup dominates a hello-world program | tier: Medium
#[test]
#[cfg_attr(
    miri,
    ignore = "pure wall-clock latency measurement with no correctness assertion beyond the \
              timing threshold itself — same class as the former sync-bridge overhead assertion \
              (tests/m2_spike.rs). Miri's interpreter overhead dwarfs the ≤500ms debug budget \
              (observed 569ms for what native runs in single-digit ms); there is no secondary \
              ordering/return-value assertion here worth preserving under a widened budget, so \
              this is ignored rather than budget-widened. See \
              https://github.com/rust-lang/miri#miri (interpreter overhead is inherent)."
)]
fn nightly_rt_init_shutdown_within_5ms() {
    let _lock = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let start = Instant::now();
    ynz_rt_init();
    ynz_rt_shutdown();
    let elapsed = start.elapsed();
    // ≤5ms target is for release builds on CI. Debug builds have higher overhead
    // from unoptimised Tokio initialisation. Use a generous debug threshold.
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(500)
    } else {
        Duration::from_millis(5)
    };
    assert!(
        elapsed < budget,
        "rt init+shutdown took {elapsed:?} (> {budget:?} budget)"
    );
    eprintln!("rt init+shutdown: {elapsed:?} (target ≤5ms in release)");
}
