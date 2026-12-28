const TOKIO_DEFAULT_STACK_BYTES: usize = 2 * 1024 * 1024;
const FALLBACK_STACK_BYTES: usize = 8 * 1024 * 1024;
const MAX_STACK_BYTES: usize = 256 * 1024 * 1024;

#[cfg(all(unix, target_pointer_width = "64", not(miri)))]
#[repr(C)]
struct Rlimit {
    current: u64,
    _hard_limit: u64,
}

#[cfg(all(unix, target_pointer_width = "64", not(miri)))]
const RLIMIT_STACK: std::ffi::c_int = 3;

#[cfg(all(unix, target_pointer_width = "64", not(miri)))]
extern "C" {
    fn getrlimit(resource: std::ffi::c_int, limit: *mut Rlimit) -> std::ffi::c_int;
}

#[cfg(all(unix, target_pointer_width = "64", not(miri)))]
fn main_thread_stack_limit() -> Option<u64> {
    let mut limit = Rlimit {
        current: 0,
        _hard_limit: 0,
    };
    // SAFETY: `limit` is a valid, writable `struct rlimit` for the whole call.
    let status = unsafe { getrlimit(RLIMIT_STACK, &mut limit) };
    (status == 0).then_some(limit.current)
}

#[cfg(any(not(unix), not(target_pointer_width = "64"), miri))]
fn main_thread_stack_limit() -> Option<u64> {
    None
}

pub(crate) fn worker_stack_bytes_for(main_thread_limit: Option<u64>) -> usize {
    match main_thread_limit {
        Some(limit) => usize::try_from(limit)
            .unwrap_or(MAX_STACK_BYTES)
            .clamp(TOKIO_DEFAULT_STACK_BYTES, MAX_STACK_BYTES),
        None => FALLBACK_STACK_BYTES,
    }
}

pub(crate) fn worker_stack_bytes() -> usize {
    worker_stack_bytes_for(main_thread_stack_limit())
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEBIBYTE: u64 = 1024 * 1024;

    #[test]
    fn high_worker_stack_follows_the_main_thread_limit_inside_its_bounds() {
        let cases: [(Option<u64>, usize); 7] = [
            (Some(8 * MEBIBYTE), 8 * 1024 * 1024),
            (Some(16 * MEBIBYTE), 16 * 1024 * 1024),
            (Some(MEBIBYTE), TOKIO_DEFAULT_STACK_BYTES),
            (Some(0), TOKIO_DEFAULT_STACK_BYTES),
            (Some(u64::MAX), MAX_STACK_BYTES),
            (Some(1024 * MEBIBYTE), MAX_STACK_BYTES),
            (None, FALLBACK_STACK_BYTES),
        ];
        for (limit, expected) in cases {
            assert_eq!(worker_stack_bytes_for(limit), expected, "limit {limit:?}");
        }
    }

    #[cfg(all(unix, target_pointer_width = "64", not(miri)))]
    #[test]
    fn high_the_real_main_thread_limit_is_readable() {
        assert!(main_thread_stack_limit().is_some());
    }
}
