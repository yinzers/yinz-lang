use std::cell::Cell;
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

extern "C" {
    fn fflush(stream: *mut core::ffi::c_void) -> i32;
}

/// The payload a runtime error (divide by zero, overflow) unwinds with. The task boundary that
/// catches it recognizes it by type and reports `message` to whoever waits on the task.
pub(crate) struct TaskFailure {
    pub(crate) message: String,
}

thread_local! {
    static TASK_DEPTH: Cell<u32> = const { Cell::new(0) };
}

/// Marks the current thread as running inside a task for as long as the guard lives. A runtime
/// error raised while a guard lives unwinds to the task boundary; with none alive it stops the
/// program.
pub(crate) struct TaskScope;

impl TaskScope {
    pub(crate) fn enter() -> Self {
        TASK_DEPTH.with(|depth| depth.set(depth.get() + 1));
        TaskScope
    }
}

impl Drop for TaskScope {
    fn drop(&mut self) {
        TASK_DEPTH.with(|depth| depth.set(depth.get() - 1));
    }
}

pub(crate) fn inside_task() -> bool {
    TASK_DEPTH.with(|depth| depth.get() > 0)
}

/// Write everything the program printed so far, through both the C and the Rust stdout buffers.
pub(crate) fn flush_stdout() {
    // SAFETY: a null stream flushes every open C output stream.
    unsafe { fflush(std::ptr::null_mut()) };
    let _ = std::io::stdout().flush();
}

/// Stop the program after a runtime error nothing can catch: the output printed so far is
/// flushed first, so the failure message is not the only thing the user sees.
pub(crate) fn stop_program() -> ! {
    flush_stdout();
    std::process::abort();
}

/// Raise a runtime error: unwind to the task boundary inside a task, stop the program outside one.
pub(crate) fn raise(message: String) -> ! {
    if inside_task() {
        std::panic::resume_unwind(Box::new(TaskFailure { message }));
    }
    stop_program();
}

/// A static Yinz string (zero capacity header, then NUL-terminated bytes) holding `text`, the
/// shape `ynz_error_new` stores without copying. One allocation per distinct text, kept for the
/// life of the process so a failure message outlives the error that carries it.
pub(crate) fn interned_static_string(text: &str) -> *const u8 {
    static INTERNED: OnceLock<Mutex<HashMap<String, usize>>> = OnceLock::new();
    let mut interned = match INTERNED.get_or_init(Default::default).lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    if let Some(&address) = interned.get(text) {
        return address as *const u8;
    }
    const HEADER_BYTES: usize = 8;
    let words = (HEADER_BYTES + text.len() + 1).div_ceil(8);
    let storage: &'static mut [u64] = Box::leak(vec![0u64; words].into_boxed_slice());
    let base = storage.as_mut_ptr() as *mut u8;
    // SAFETY: `storage` holds `words * 8 >= HEADER_BYTES + text.len() + 1` zeroed bytes, so the
    // copy stays inside it and the byte after the text is the NUL.
    let address = unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), base.add(HEADER_BYTES), text.len());
        base.add(HEADER_BYTES)
    };
    interned.insert(text.to_owned(), address as usize);
    address
}
