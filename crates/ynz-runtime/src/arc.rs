//! v0.3-M4 Phase 3 — auto-Arc runtime substrate.
//!
//! A minimal atomically-refcounted heap allocation for cross-thread SHARED READ-ONLY
//! state crossing a `background` boundary. Codegen wraps an Arc-eligible value (a
//! shape, array or map `arc_shareable` admits) in one of these allocations at the spawn site;
//! each spawned task's arg-drop ladder releases its reference with [`ynz_arc_free`]; the last
//! release runs the block's drop glue (it releases the heap the block owns) and frees the
//! allocation.
//!
//! # Layout
//!
//! One single `ynz_alloc` allocation:
//!
//! ```text
//! [ strong: AtomicU64 — 8 bytes ][ drop glue: fn pointer or null — 8 bytes ][ data: `size` bytes ... ]
//! ^ base pointer                                                              ^ DATA pointer (what codegen holds and passes)
//! ```
//!
//! The C-ABI surface hands out the DATA pointer, never the base pointer, so the spawned
//! callee receives a plain struct pointer indistinguishable from any other shape pointer
//! (same ABI as the heap-copy path). All three entry points recover the header at
//! `data_ptr - ARC_HEADER_SIZE` (16).
//!
//! The drop glue (C1o, card #503) is `void(data: ptr)`, given to [`ynz_arc_new`]: it releases
//! what the block's own bytes own (the strings a shape copy holds), and the LAST
//! [`ynz_arc_free`] runs it before freeing the allocation. Null means the data owns no heap.
//! The glue lives in the block, so every release site (the drop ladder, the closure-body free,
//! the caller's transient release) frees through the one path with no glue argument of its own.
//!
//! Allocation goes through the COUNTED [`crate::ynz_alloc`] / [`crate::ynz_free`] pair
//! deliberately: the `YNZ_ALLOC_COUNTER_OUTPUT` alloc=free gates then genuinely prove the
//! Arc control block is freed (the plan's R3 exit criterion), instead of exempting it the
//! way runtime-internal `Box` allocations are exempt.
//!
//! # Atomic ordering — acquire-release, never seq-cst
//!
//! Per `docs/internal/implementation/IMP-no-function-coloring.md` "Atomic Ordering
//! Default": Yinz's shared-state primitives use acquire-release, with seq-cst available
//! only as a (deferred, v0.4+) opt-in. The refcount discipline here is the standard Arc
//! protocol built from exactly those orderings:
//!
//! - **Clone: `Relaxed` increment.** The cloning thread already owns a reference, so the
//!   data is already published to it; the increment needs no synchronization of its own.
//! - **Free: `Release` decrement, `Acquire` fence before deallocating (under ThreadSanitizer, `ynz_tsan`, an `Acquire` load of the count instead, since TSan does not model standalone fences).** Every releasing
//!   thread's writes happen-before the decrement (Release); the thread that observes the
//!   count hit zero acquires all of them (the fence) before freeing — no read of the data
//!   can be torn loose from a stale cache line, and the free itself is ordered after every
//!   other thread's last use.
//!
//! This is the same pairing `std::sync::Arc` uses; none of it is sequentially consistent.
//!
//! # Who calls this (v0.3-M8 Phase 5 — the emission is live)
//!
//! `ynz-codegen`'s `prepare_bg_arg_for_ctx` emits the topology-(B) protocol from
//! `docs/internal/implementation/IMP-ownership.md` "Auto-Arc — Sharing Topology Across
//! `background` Boundaries": at the FIRST spawn of an admitted group, `ynz_arc_new(size, glue)` +
//! a copy of the shape bytes and of every string in them (C1o), held in a caller-side transient; `ynz_arc_clone` at EVERY
//! member spawn (the task's reference); `ynz_arc_free(transient, size)` right after the last
//! member's spawn call; and each task's drop ladder (`BG_ARG_KIND_ARC_BLOCK`, the CPU-arm
//! closure free, or the state-machine ladder in `runtime.rs`) releases its reference at
//! retire. Count: new=1, N clones → N+1, transient released → N, tasks retire → 0.
//! `loom_tests::arc_*` model-checks exactly that call pattern against this code.

use std::sync::atomic::Ordering;

#[cfg(not(ynz_tsan))]
use crate::sync::fence;
use crate::sync::AtomicU64;

/// Observation counter for the runtime's own tests and the loom models: how many blocks the
/// LAST release has freed (never read by generated code). A plain std atomic — under loom it
/// is not a modeled object, just a value the model reads at a schedule point, like Phase 3's
/// wake counters. Process-wide; the loom Arc models serialize on `loom_tests::ARC_MODEL_LANE`
/// so a concurrent model cannot perturb another's reading.
#[cfg(any(test, loom))]
pub(crate) static ARC_BLOCK_FREES: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Byte offset of the drop glue in the header: right after the refcount.
///
/// Production: 8 (`std::sync::atomic::AtomicU64` is one machine word — the layout the C-ABI
/// contract above documents). Under `--cfg loom` the refcount is loom's tracked atomic, which
/// is wider; the offset is rounded up to keep the glue 8-aligned. The loom build never produces
/// `libynz_runtime.a`.
const ARC_GLUE_OFFSET: usize = std::mem::size_of::<AtomicU64>().div_ceil(8) * 8;

/// Byte size of the header preceding the data bytes: the refcount, then the drop glue. A
/// multiple of 8, so the data stays 8-aligned.
const ARC_HEADER_SIZE: usize = ARC_GLUE_OFFSET + std::mem::size_of::<ArcDropGlue>();

/// The drop glue of a block: runs once, on the data, when the last reference is released.
/// `None` is the null pointer (the data owns no heap).
pub type ArcDropGlue = Option<unsafe extern "C" fn(data: *mut u8)>;

/// Recover the header pointer from a data pointer.
///
/// # Safety
///
/// `data_ptr` must have been returned by [`ynz_arc_new`] (or [`ynz_arc_clone`]) and not
/// yet released by the final [`ynz_arc_free`].
unsafe fn header<'a>(data_ptr: *mut u8) -> &'a AtomicU64 {
    &*(data_ptr.sub(ARC_HEADER_SIZE) as *const AtomicU64)
}

#[cfg(not(ynz_tsan))]
#[inline(always)]
unsafe fn acquire_every_release(_data_ptr: *mut u8) {
    fence(Ordering::Acquire);
}

#[cfg(ynz_tsan)]
#[inline(always)]
unsafe fn acquire_every_release(data_ptr: *mut u8) {
    header(data_ptr).load(Ordering::Acquire);
}

/// Allocate a refcounted block for `size` data bytes. Returns the DATA pointer
/// (header lives at `ptr - ARC_HEADER_SIZE`); strong count starts at 1. The caller copies the
/// value's bytes into the returned pointer, and passes `drop_glue` when those bytes own heap
/// (null otherwise): the last [`ynz_arc_free`] calls it with the data pointer before freeing.
///
/// Data alignment: the data starts 16 bytes into a `malloc`-aligned allocation (16-aligned), so
/// a block can hold a 16-byte `number` field inline.
///
/// # Safety
///
/// The returned pointer is valid for `size` bytes. Each reference (the initial one plus
/// every [`ynz_arc_clone`]) must be released exactly once via [`ynz_arc_free`] with the
/// same `size`.
#[no_mangle]
pub unsafe extern "C" fn ynz_arc_new(size: usize, drop_glue: ArcDropGlue) -> *mut u8 {
    let base = crate::ynz_alloc(ARC_HEADER_SIZE + size);
    (base as *mut AtomicU64).write(AtomicU64::new(1));
    (base.add(ARC_GLUE_OFFSET) as *mut ArcDropGlue).write(drop_glue);
    base.add(ARC_HEADER_SIZE)
}

/// Take one additional reference to an Arc allocation. Returns the same data pointer.
///
/// # Safety
///
/// `data_ptr` must be a live pointer from [`ynz_arc_new`]/[`ynz_arc_clone`]; the caller
/// must already own at least one reference (this is what makes `Relaxed` sound).
#[no_mangle]
pub unsafe extern "C" fn ynz_arc_clone(data_ptr: *mut u8) -> *mut u8 {
    header(data_ptr).fetch_add(1, Ordering::Relaxed);
    data_ptr
}

/// Release one reference. When the last reference is released, frees the whole
/// allocation (header + data) through the counted `ynz_free`; first it runs the block's drop glue
/// (see [`ynz_arc_new`]) on the data, so the heap the block owns is released exactly once.
///
/// # Safety
///
/// `data_ptr` must be a live pointer from [`ynz_arc_new`]/[`ynz_arc_clone`]; each
/// reference is released at most once; `size` must match the `ynz_arc_new` size.
/// Null is a safe no-op (mirrors `ynz_free`'s null tolerance).
#[no_mangle]
pub unsafe extern "C" fn ynz_arc_free(data_ptr: *mut u8, size: usize) {
    if data_ptr.is_null() {
        return;
    }
    if header(data_ptr).fetch_sub(1, Ordering::Release) == 1 {
        acquire_every_release(data_ptr);
        let glue_slot = data_ptr.sub(ARC_HEADER_SIZE).add(ARC_GLUE_OFFSET) as *const ArcDropGlue;
        if let Some(drop_glue) = glue_slot.read() {
            drop_glue(data_ptr);
        }
        // Loom's atomic is a tracked object that must be dropped inside the model; the
        // production `std` atomic has no drop glue, so this is a no-op there (and the
        // header's raw bytes are freed with the block either way).
        #[cfg(loom)]
        std::ptr::drop_in_place(data_ptr.sub(ARC_HEADER_SIZE) as *mut AtomicU64);
        #[cfg(any(test, loom))]
        ARC_BLOCK_FREES.fetch_add(1, Ordering::Relaxed);
        crate::ynz_free(data_ptr.sub(ARC_HEADER_SIZE), ARC_HEADER_SIZE + size);
    }
}

/// Read the live strong count — an observation point for the runtime's own tests and the
/// loom models (never called by generated code).
///
/// # Safety
///
/// Same contract as [`ynz_arc_clone`]: `data_ptr` is live.
#[cfg(test)]
pub(crate) unsafe fn arc_strong_count(data_ptr: *mut u8) -> u64 {
    header(data_ptr).load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Read the live strong count (test-only observation point).
    unsafe fn strong(data_ptr: *mut u8) -> u64 {
        arc_strong_count(data_ptr)
    }

    // bug: ynz_arc_clone returns another block or miscounts, so a free releases the block while a reference is still live (use after free) or never frees it | tier: High
    #[test]
    fn new_clone_free_lifecycle_counts_correctly() {
        unsafe {
            let p = ynz_arc_new(16, None);
            assert_eq!(strong(p), 1);
            // Data bytes are writable and stable across clones.
            (p as *mut u64).write(0xDEAD_BEEF);
            (p.add(8) as *mut u64).write(42);
            let q = ynz_arc_clone(p);
            assert_eq!(q, p, "clone returns the same data pointer");
            assert_eq!(strong(p), 2);
            ynz_arc_free(p, 16);
            assert_eq!(strong(q), 1, "one reference remains after first free");
            assert_eq!((q as *const u64).read(), 0xDEAD_BEEF);
            assert_eq!((q.add(8) as *const u64).read(), 42);
            ynz_arc_free(q, 16);
            // Freed — nothing left to observe; miri/asan would flag a double free here.
        }
    }

    static GLUE_RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    static GLUE_SAW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    unsafe extern "C" fn count_and_read_glue(data: *mut u8) {
        GLUE_RUNS.fetch_add(1, Ordering::SeqCst);
        GLUE_SAW.store((data as *const u64).read(), Ordering::SeqCst);
    }

    // A non-last release running the glue would release strings a task still reads.
    // bug: ynz_arc_free skips a block's drop glue, runs it on a non-last release (strings freed under a reader) or runs it twice (a double free) | tier: High
    #[test]
    fn drop_glue_runs_once_on_the_last_release_with_the_data_intact() {
        unsafe {
            let block = ynz_arc_new(8, Some(count_and_read_glue));
            (block as *mut u64).write(0xC10);
            let second_reference = ynz_arc_clone(block);
            ynz_arc_free(block, 8);
            assert_eq!(
                GLUE_RUNS.load(Ordering::SeqCst),
                0,
                "not the last reference"
            );
            ynz_arc_free(second_reference, 8);
            assert_eq!(
                GLUE_RUNS.load(Ordering::SeqCst),
                1,
                "the last release runs it once"
            );
            assert_eq!(
                GLUE_SAW.load(Ordering::SeqCst),
                0xC10,
                "the glue sees the live data"
            );
        }
    }

    // bug: a block's data is not 16-aligned, so a `number` field inline in it is read misaligned and faults | tier: High
    #[test]
    fn high_block_data_is_sixteen_byte_aligned_for_an_inline_number_field() {
        unsafe {
            for size in [8usize, 16, 32, 72] {
                let block = ynz_arc_new(size, None);
                assert_eq!(block as usize % 16, 0, "size {size}");
                ynz_arc_free(block, size);
            }
        }
    }

    // bug: ynz_arc_free of a null pointer (a moved-out or none slot) dereferences it and crashes | tier: High
    #[test]
    fn free_of_null_is_a_safe_no_op() {
        unsafe { ynz_arc_free(std::ptr::null_mut(), 16) }
    }

    // bug: concurrent ynz_arc_clone and ynz_arc_free lose a count update or free the block under another thread (a data race the sanitizers see; the loom models cover the interleavings) | tier: High
    #[test]
    fn concurrent_clone_free_hammer_keeps_the_count_exact() {
        // 8 threads × 1000 clone+free pairs against one shared allocation while the main
        // thread holds the original reference. A lost update (wrong ordering / non-atomic
        // RMW) would leave the count != 1 at join; a premature zero would free the block
        // under the hammer and crash.
        unsafe {
            let p = ynz_arc_new(8, None);
            (p as *mut u64).write(7);
            let addr = p as usize;
            let mut joins = Vec::new();
            for _ in 0..8 {
                joins.push(std::thread::spawn(move || {
                    let p = addr as *mut u8;
                    for _ in 0..1000 {
                        let q = ynz_arc_clone(p);
                        assert_eq!((q as *const u64).read(), 7, "data stable under hammer");
                        ynz_arc_free(q, 8);
                    }
                }));
            }
            for j in joins {
                j.join().expect("hammer thread panicked");
            }
            assert_eq!(strong(p), 1, "exactly the original reference remains");
            ynz_arc_free(p, 8);
        }
    }
}
