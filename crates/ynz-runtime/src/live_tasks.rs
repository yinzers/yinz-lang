use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};

const CLOSED: usize = 1 << (usize::BITS - 1);

static STATE: AtomicUsize = AtomicUsize::new(0);
static EXIT_WAIT_IS_BLOCKED: AtomicBool = AtomicBool::new(false);
static WAKE_LOCK: Mutex<()> = Mutex::new(());
static ALL_FINISHED: Condvar = Condvar::new();

pub(crate) struct LiveTaskGuard;

impl LiveTaskGuard {
    pub(crate) fn admit() -> Option<Self> {
        replace_state(|state| (state & CLOSED == 0).then_some(state + 1)).then_some(Self)
    }
}

impl Drop for LiveTaskGuard {
    fn drop(&mut self) {
        let previous = STATE.fetch_sub(1, Ordering::SeqCst);
        if previous & !CLOSED == 1 && EXIT_WAIT_IS_BLOCKED.load(Ordering::SeqCst) {
            let _held = lock_ignoring_poison(&WAKE_LOCK);
            ALL_FINISHED.notify_all();
        }
    }
}

pub(crate) fn wait_for_all_then_close() {
    let mut held = lock_ignoring_poison(&WAKE_LOCK);
    EXIT_WAIT_IS_BLOCKED.store(true, Ordering::SeqCst);
    loop {
        let closed_with_no_live_tasks =
            replace_state(|state| (state & !CLOSED == 0).then_some(CLOSED));
        if closed_with_no_live_tasks {
            EXIT_WAIT_IS_BLOCKED.store(false, Ordering::SeqCst);
            return;
        }
        held = ALL_FINISHED
            .wait(held)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
    }
}

pub(crate) fn reopen() {
    STATE.fetch_and(!CLOSED, Ordering::SeqCst);
}

fn replace_state(next_state: impl Fn(usize) -> Option<usize>) -> bool {
    let mut observed = STATE.load(Ordering::SeqCst);
    loop {
        let Some(replacement) = next_state(observed) else {
            return false;
        };
        match STATE.compare_exchange_weak(observed, replacement, Ordering::SeqCst, Ordering::SeqCst)
        {
            Ok(_) => return true,
            Err(current) => observed = current,
        }
    }
}

fn lock_ignoring_poison(lock: &Mutex<()>) -> std::sync::MutexGuard<'_, ()> {
    lock.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}
