//! N7: `ynz_channel_create` accepts exactly the capacities `1..=2^61-1` and refuses every other
//! one with a named `RUNTIME ERROR`, in debug and release builds alike.
//!
//! Tier: High (untrusted input: a capacity computed at run time reaches the runtime unchecked by
//! typeck). A refusal aborts the process, so each edge runs in a child process: this test binary
//! re-runs itself on one case (`CHILD_CASE_VARIABLE` names the capacity) and the parent reads the
//! exit status and stderr. A panic across `extern "C"` would also abort, so a refusal must show
//! the named error and no panic message.

use std::os::unix::process::ExitStatusExt;
use std::process::Command;

use ynz_abi::MAX_CHANNEL_CAPACITY;
use ynz_runtime::{ynz_channel_create, ynz_channel_free};

const CHILD_CASE_VARIABLE: &str = "YNZ_CHANNEL_CAPACITY_EDGE_CASE";
const CHILD_TEST_NAME: &str = "child_creates_channel_with_capacity_from_environment";
const SIGABRT: i32 = 6;

enum Expected {
    Created,
    Refused { named_error: &'static str },
}

struct Edge {
    capacity: i64,
    expected: Expected,
}

fn edge_table() -> Vec<Edge> {
    vec![
        Edge {
            capacity: i64::MIN,
            expected: Expected::Refused {
                named_error: "is below the minimum of 1",
            },
        },
        Edge {
            capacity: -1,
            expected: Expected::Refused {
                named_error: "is below the minimum of 1",
            },
        },
        Edge {
            capacity: 0,
            expected: Expected::Refused {
                named_error: "is below the minimum of 1",
            },
        },
        Edge {
            capacity: 1,
            expected: Expected::Created,
        },
        Edge {
            capacity: 64,
            expected: Expected::Created,
        },
        Edge {
            capacity: MAX_CHANNEL_CAPACITY,
            expected: Expected::Created,
        },
        Edge {
            capacity: MAX_CHANNEL_CAPACITY + 1,
            expected: Expected::Refused {
                named_error: "is above the maximum of 2305843009213693951",
            },
        },
        Edge {
            capacity: i64::MAX,
            expected: Expected::Refused {
                named_error: "is above the maximum of 2305843009213693951",
            },
        },
    ]
}

#[test]
fn max_channel_capacity_is_two_to_the_61_minus_one() {
    assert_eq!(MAX_CHANNEL_CAPACITY, 2_305_843_009_213_693_951);
}

#[test]
fn child_creates_channel_with_capacity_from_environment() {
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

#[test]
#[cfg_attr(
    miri,
    ignore = "spawns a child process, which Miri cannot do; the in-crate `capacity_check_table` test covers the same edges under Miri"
)]
fn capacity_edges_create_or_refuse_with_a_named_runtime_error() {
    let this_test_binary = std::env::current_exe().expect("test binary path");
    for edge in edge_table() {
        let output = Command::new(&this_test_binary)
            .args([
                "--exact",
                CHILD_TEST_NAME,
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_CASE_VARIABLE, edge.capacity.to_string())
            .output()
            .expect("child test process starts");
        let stderr = String::from_utf8_lossy(&output.stderr);
        match edge.expected {
            Expected::Created => {
                assert!(
                    output.status.success(),
                    "capacity {} must create a channel; status {:?}, stderr:\n{stderr}",
                    edge.capacity,
                    output.status
                );
            }
            Expected::Refused { named_error } => {
                assert_eq!(
                    output.status.signal(),
                    Some(SIGABRT),
                    "capacity {} must abort the process; status {:?}, stderr:\n{stderr}",
                    edge.capacity,
                    output.status
                );
                let expected_line = format!(
                    "RUNTIME ERROR: Channel capacity {} {named_error}",
                    edge.capacity
                );
                assert!(
                    stderr.contains(&expected_line),
                    "capacity {} must print `{expected_line}`; stderr:\n{stderr}",
                    edge.capacity
                );
                assert!(
                    !stderr.contains("panicked"),
                    "capacity {} must not panic; stderr:\n{stderr}",
                    edge.capacity
                );
            }
        }
    }
}
