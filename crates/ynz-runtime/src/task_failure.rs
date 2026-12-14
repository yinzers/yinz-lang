use std::cell::Cell;
use std::collections::HashMap;
use std::io::Write;
use std::sync::{Mutex, OnceLock};

extern "C" {
    fn fflush(stream: *mut core::ffi::c_void) -> i32;
}

pub(crate) struct TaskFailure {
    pub(crate) message: String,
}

thread_local! {
    static TASK_DEPTH: Cell<u32> = const { Cell::new(0) };
}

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

pub(crate) fn flush_stdout() {
    // SAFETY: a null stream flushes every open C output stream.
    unsafe { fflush(std::ptr::null_mut()) };
    let _ = std::io::stdout().flush();
}

pub(crate) fn stop_program() -> ! {
    flush_stdout();
    std::process::abort();
}

pub(crate) fn raise(message: String) -> ! {
    if inside_task() {
        std::panic::resume_unwind(Box::new(TaskFailure { message }));
    }
    stop_program();
}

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
