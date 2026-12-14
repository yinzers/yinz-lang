//! #2458: `ynz_rt_spawn_handle` takes the handle's own reference on the given channel before
//! the task can run. No runtime is initialised in this test binary, so the spawn discards the
//! task at once and its drop ladder releases the task's reference deterministically, exactly
//! as a task that finishes before the spawner continues does.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Waker};

use ynz_abi::{BG_ARG_KIND_SHARED_CHANNEL, HANDLE_RET_KIND_VALUE_WORD};
use ynz_runtime::handle::{ynz_handle_free, ynz_rt_spawn_handle};
use ynz_runtime::runtime::BgArgDropEntry;
use ynz_runtime::{ynz_alloc, ynz_alloc_zeroed, ynz_channel_create, ynz_channel_send_poll};

const GIVEN_CHANNEL_SLOT_OFFSET: u64 = 32;
const CHANNEL_READY: i32 = 0;
const BUFFERED_VALUE: i64 = 7;

static BUFFERED_VALUES_RELEASED: AtomicUsize = AtomicUsize::new(0);

extern "C" fn count_released_buffered_value(_value_bits: i64) {
    BUFFERED_VALUES_RELEASED.fetch_add(1, Ordering::SeqCst);
}

unsafe extern "C-unwind" fn never_resumed(_frame: *mut u8, _waker: *mut u8) -> i32 {
    1
}

// bug: ynz_rt_spawn_handle shares the given channel after spawning the task, so a task that finishes first frees the channel under the handle (use after free in ynz_handle_free) | tier: High
#[test]
fn the_handle_holds_the_given_channel_alive_through_the_tasks_early_completion() {
    unsafe {
        let channel = ynz_channel_create(1, count_released_buffered_value as *mut u8);
        let waker = Waker::noop();
        let mut context = Context::from_waker(waker);
        assert_eq!(
            ynz_channel_send_poll(
                channel,
                BUFFERED_VALUE,
                &mut context as *mut Context<'_> as *mut u8,
                0xF
            ),
            CHANNEL_READY
        );

        let frame_size = GIVEN_CHANNEL_SLOT_OFFSET as usize + 8;
        let frame = ynz_alloc_zeroed(frame_size);
        *(frame.add(GIVEN_CHANNEL_SLOT_OFFSET as usize) as *mut i64) = channel as i64;
        let drop_entries = ynz_alloc(std::mem::size_of::<BgArgDropEntry>()) as *mut BgArgDropEntry;
        drop_entries.write(BgArgDropEntry {
            byte_offset: GIVEN_CHANNEL_SLOT_OFFSET,
            kind: BG_ARG_KIND_SHARED_CHANNEL,
            size: 0,
            cell: 0,
        });

        let handle = ynz_rt_spawn_handle(
            never_resumed,
            frame,
            frame_size as i64,
            -1,
            drop_entries,
            1,
            HANDLE_RET_KIND_VALUE_WORD,
            channel,
            std::ptr::null(),
            std::ptr::null(),
        );
        assert_eq!(
            BUFFERED_VALUES_RELEASED.load(Ordering::SeqCst),
            0,
            "the task released the given channel before the handle took its own reference"
        );

        ynz_handle_free(handle);
        assert_eq!(
            BUFFERED_VALUES_RELEASED.load(Ordering::SeqCst),
            1,
            "freeing the handle releases the last reference to the channel exactly once"
        );
    }
}
