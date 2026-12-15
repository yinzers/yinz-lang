//! N7: `ynz_channel_create` accepts exactly the capacities `1..=2^61-1` and refuses every other
//! one with a named `RUNTIME ERROR`, in debug and release builds alike.
//!
//! A refusal aborts the process, so each edge runs in a child process: this test binary
//! re-runs itself on one case (`CHILD_CASE_VARIABLE` names the capacity) and the parent reads the
//! exit status and stderr. A panic across `extern "C"` would also abort, so a refusal must show
//! the named error and no panic message.

use std::os::unix::process::ExitStatusExt;
use std::process::Command;

use ynz_abi::MAX_CHANNEL_CAPACITY;
use ynz_runtime::{ynz_channel_create, ynz_channel_free};

const CHILD_CASE_VARIABLE: &str = "YNZ_CHANNEL_CAPACITY_EDGE_CASE";
const CHILD_TEST_NAME: &str =
    "high_child_entry_creates_the_channel_with_the_capacity_named_by_the_environment";
const SIGABRT: i32 = 6;

#[test]
fn high_max_channel_capacity_drifts_from_two_to_the_61_minus_one() {
    assert_eq!(MAX_CHANNEL_CAPACITY, 2_305_843_009_213_693_951);
}

#[test]
fn high_child_entry_creates_the_channel_with_the_capacity_named_by_the_environment() {
    let Ok(capacity_text) = std::env::var(CHILD_CASE_VARIABLE) else {
        return;
    };
    let capacity: i64 = capacity_text
        .parse()
        .expect("the parent test passes an i64 capacity");
    // SAFETY: null drop glue is the documented no-glue form; the channel is freed exactly once.
    unsafe {
        let channel = ynz_channel_create(capacity, std::ptr::null_mut());
        assert!(!channel.is_null());
        ynz_channel_free(channel);
    }
}

fn run_capacity_in_child_process(capacity: i64) -> std::process::Output {
    let this_test_binary = std::env::current_exe().expect("test binary path");
    Command::new(&this_test_binary)
        .args([
            "--exact",
            CHILD_TEST_NAME,
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD_CASE_VARIABLE, capacity.to_string())
        .output()
        .expect("child test process starts")
}

fn assert_capacity_creates_a_channel(capacity: i64) {
    let output = run_capacity_in_child_process(capacity);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "capacity {capacity} must create a channel; status {:?}, stderr:\n{stderr}",
        output.status
    );
}

fn assert_capacity_is_refused_with(capacity: i64, named_error: &str) {
    let output = run_capacity_in_child_process(capacity);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.signal(),
        Some(SIGABRT),
        "capacity {capacity} must abort the process; status {:?}, stderr:\n{stderr}",
        output.status
    );
    let expected_line = format!("RUNTIME ERROR: Channel capacity {capacity} {named_error}");
    assert!(
        stderr.contains(&expected_line),
        "capacity {capacity} must print `{expected_line}`; stderr:\n{stderr}"
    );
    assert!(
        !stderr.contains("panicked"),
        "capacity {capacity} must not panic; stderr:\n{stderr}"
    );
}

const BELOW_MINIMUM: &str = "is below the minimum of 1";
const ABOVE_MAXIMUM: &str = "is above the maximum of 2305843009213693951";

macro_rules! capacity_edge_cases {
    ($($case_name:ident: $capacity:expr => $check:ident $(($named_error:expr))?;)+) => { $(
        #[test]
        #[cfg_attr(
            miri,
            ignore = "spawns a child process, which Miri cannot do; the in-crate `capacity_check_table` test covers the same edges under Miri"
        )]
        fn $case_name() {
            $check($capacity $(, $named_error)?);
        }
    )+ };
}

capacity_edge_cases! {
    high_capacity_i64_min_creates_a_channel_or_is_refused_without_the_named_error: i64::MIN => assert_capacity_is_refused_with(BELOW_MINIMUM);
    high_capacity_minus_one_creates_a_channel_or_is_refused_without_the_named_error: -1 => assert_capacity_is_refused_with(BELOW_MINIMUM);
    high_capacity_zero_creates_a_channel_or_is_refused_without_the_named_error: 0 => assert_capacity_is_refused_with(BELOW_MINIMUM);
    high_capacity_one_is_refused_though_it_is_the_smallest_valid_capacity: 1 => assert_capacity_creates_a_channel;
    high_capacity_sixty_four_is_refused_though_it_is_valid: 64 => assert_capacity_creates_a_channel;
    high_capacity_max_is_refused_though_it_is_the_largest_valid_capacity: MAX_CHANNEL_CAPACITY => assert_capacity_creates_a_channel;
    high_capacity_one_above_max_creates_a_channel_or_is_refused_without_the_named_error: MAX_CHANNEL_CAPACITY + 1 => assert_capacity_is_refused_with(ABOVE_MAXIMUM);
    high_capacity_i64_max_creates_a_channel_or_is_refused_without_the_named_error: i64::MAX => assert_capacity_is_refused_with(ABOVE_MAXIMUM);
}
