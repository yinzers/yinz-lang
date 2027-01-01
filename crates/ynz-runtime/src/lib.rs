#![allow(clippy::undocumented_unsafe_blocks)]
#[used]
static RUNTIME_SOURCE_STAMP: &str = env!("YNZ_RUNTIME_STAMP_TEXT");

pub mod arc;
pub mod channel;
pub mod handle;
pub(crate) mod live_tasks;
pub mod runtime;
pub(crate) mod scoped_wait;
pub(crate) mod stuck_task_error;
pub(crate) mod sync;
pub(crate) mod task_failure;
pub(crate) mod task_parking;
pub(crate) mod worker_stack;

/// Loom model-checking harness (v0.3-M8 Phase 3) — compiled ONLY under
/// `RUSTFLAGS='--cfg loom' cargo test`; see `sync.rs` for the swap and the boundary.
#[cfg(all(test, loom))]
mod loom_tests;
pub use arc::{ynz_arc_clone, ynz_arc_free, ynz_arc_new};
pub use channel::{
    ynz_channel_create, ynz_channel_free, ynz_channel_recv_poll, ynz_channel_send_poll, YnzChannel,
};
pub use runtime::{
    ynz_rt_async_sleep_create, ynz_rt_async_sleep_poll, ynz_rt_init, ynz_rt_join_handle_free,
    ynz_rt_join_poll, ynz_rt_preempt_wake, ynz_rt_run_entrypoint, ynz_rt_shutdown, ynz_rt_spawn,
    ynz_rt_spawn_blocking, ynz_rt_spawn_blocking_joinable, ynz_thread_sleep_ms, YnzCpuResult,
};

use unicode_normalization::UnicodeNormalization;
/// C-ABI runtime shims for Yinz-compiled binaries.
///
/// # Memory model (M2)
///
/// All `number` values at the ABI boundary are passed as `*const [u8; 16]` (in) or
/// `*mut [u8; 16]` (out).  The 16 bytes are the raw BID bit pattern in native-endian
/// byte order.  Callers (the LLVM codegen) use `alloca [16 x i8]` for stack-allocated
/// `number` locals and pass their addresses directly.
///
/// # String ownership
///
/// A `string` is a pointer to NUL-terminated bytes with a 16-byte header in front: a capacity word
/// (see `ynz_abi::STATIC_STRING_HEADER`: 0 for static bytes, the byte capacity for a heap string)
/// then the code-point count.
/// Every function that returns a string (`.toString()` conversions included) returns either a
/// fresh heap string or static bytes; `ynz_string_release` frees the first and ignores the second.
use ynz_numerics::{abs, add, compare, div, format, mul, neg, parse, sub};

/// Raw decimal128 storage: 16 bytes = 128 bits, BID encoding.
type D128 = [u8; 16];

/// Convert a `D128` byte array (little-endian on LE hosts) to the internal u128.
#[inline]
fn load(p: *const D128) -> u128 {
    // SAFETY: caller guarantees the pointer is valid and aligned to 1 byte.
    u128::from_ne_bytes(unsafe { *p })
}

/// Store a u128 into a `D128` byte array.
#[inline]
fn store(p: *mut D128, v: u128) {
    // SAFETY: caller guarantees the pointer is valid and aligned to 1 byte.
    unsafe { *p = v.to_ne_bytes() }
}

#[no_mangle]
pub extern "C" fn ynz_decimal_add(a: *const D128, b: *const D128, out: *mut D128) {
    store(out, add(load(a), load(b)));
}

#[no_mangle]
pub extern "C" fn ynz_decimal_sub(a: *const D128, b: *const D128, out: *mut D128) {
    store(out, sub(load(a), load(b)));
}

#[no_mangle]
pub extern "C" fn ynz_decimal_mul(a: *const D128, b: *const D128, out: *mut D128) {
    store(out, mul(load(a), load(b)));
}

#[no_mangle]
pub extern "C" fn ynz_decimal_div(a: *const D128, b: *const D128, out: *mut D128) {
    store(out, div(load(a), load(b)));
}

/// Returns -1, 0, or 1 (or 2 for unordered/NaN).
#[no_mangle]
pub extern "C" fn ynz_decimal_compare(a: *const D128, b: *const D128) -> i32 {
    compare(load(a), load(b))
}

#[no_mangle]
pub extern "C" fn ynz_decimal_neg(a: *const D128, out: *mut D128) {
    store(out, neg(load(a)));
}

#[no_mangle]
pub extern "C" fn ynz_decimal_abs(a: *const D128, out: *mut D128) {
    store(out, abs(load(a)));
}

/// Construct a decimal128 from an i64 integer.
#[no_mangle]
pub extern "C" fn ynz_decimal_from_int(x: i64, out: *mut D128) {
    let s = if x < 0 {
        format!("-{}", x.unsigned_abs())
    } else {
        format!("{x}")
    };
    let bits = parse(&s).unwrap_or(ynz_numerics::QUIET_NAN);
    store(out, bits);
}

#[no_mangle]
pub extern "C-unwind" fn ynz_decimal_from_float(
    x: f64,
    out: *mut D128,
    file: *const u8,
    line: u32,
    col: u32,
) {
    if !x.is_finite() {
        let src = source_file_name(file);
        let (what, kind) = if x.is_nan() {
            ("NaN", "a value that is not a number (NaN)")
        } else if x > 0.0 {
            ("infinity", "positive infinity")
        } else {
            ("negative infinity", "negative infinity")
        };
        let what = format!("Float.toNumber() cannot convert {what}");
        eprintln!(
            "RUNTIME ERROR: {what} at {src}:{line}:{col}\n\n  \
             Check that the Float holds a real value before converting it:\n    \
             if (value >= Float.min and value <= Float.max) {{ let converted = value.toNumber() }}\n\n  \
             Why: A `Number` always holds a real value, and this Float holds {kind}. \
             Yinz stops here instead of inventing a `Number` for it."
        );
        task_failure::raise(format!("{what} at {src}:{line}:{col}"));
    }
    let shortest = if x == 0.0 {
        "0".to_owned()
    } else {
        format!("{x:e}")
    };
    let bits =
        parse(&shortest).expect("a finite f64 in exponent form always parses as a decimal128");
    store(out, bits);
}

/// Convert a decimal128 to its string representation.
///
/// Returns a fresh heap string the caller owns (`ynz_string_release` frees it).
#[no_mangle]
pub extern "C" fn ynz_decimal_to_string(a: *const D128) -> *const u8 {
    heap_string_from_str(&format(load(a)))
}

/// Called by compiled code on integer overflow.
///
/// `op_name` is a static C string (null-terminated) describing the operation,
/// e.g. `"Int overflow in '+'"`. `file` is the source file name; `line` and
/// `col` are 1-based source positions.
///
/// # Safety
/// `op_name` and `file` must be valid, null-terminated C strings or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn ynz_panic_overflow(
    op_name: *const u8,
    file: *const u8,
    line: u32,
    col: u32,
) -> ! {
    let msg = cstr_to_str(op_name);
    let src = cstr_to_str(file);
    // The WHAT/WHAT-INSTEAD/WHY three-part format is embedded here; it cannot
    // go through ariadne because the runtime has no source map at abort time.
    eprintln!(
        "RUNTIME ERROR: {msg} at {src}:{line}:{col}\n\n  \
         The value wrapped past the maximum (or minimum) for this type.\n\n  \
         Use .wrappingAdd() if wrap-around is intentional.\n\n  \
         Why: Yinz panics on integer overflow by default to prevent silent data corruption."
    );
    task_failure::raise(format!("{msg} at {src}:{line}:{col}"));
}

/// Called by compiled code on division by zero.
///
/// `op_name` is a static C string (null-terminated). `file`, `line`, `col`
/// are the source location of the division expression.
///
/// # Safety
/// `op_name` and `file` must be valid, null-terminated C strings or null.
#[no_mangle]
pub unsafe extern "C-unwind" fn ynz_panic_div_by_zero(
    op_name: *const u8,
    file: *const u8,
    line: u32,
    col: u32,
) -> ! {
    let msg = cstr_to_str(op_name);
    let src = cstr_to_str(file);
    eprintln!(
        "RUNTIME ERROR: {msg} at {src}:{line}:{col}\n\n  \
         Check that the denominator is not zero before dividing:\n    \
         if (denominator != 0) {{ let result = numerator / denominator }}\n\n  \
         Why: Dividing by zero produces an undefined result. Yinz panics rather\n  \
         than silently producing garbage."
    );
    task_failure::raise(format!("{msg} at {src}:{line}:{col}"));
}

fn source_file_name(file: *const u8) -> &'static str {
    // SAFETY: compiled code passes the module's null-terminated source path global, or null.
    unsafe { cstr_to_str(file) }
}

fn array_holds_text(count: i64) -> String {
    match count {
        0 => "the array is empty".to_owned(),
        1 => "the array holds 1 item (position 0)".to_owned(),
        _ => format!(
            "the array holds {count} items (positions 0 to {})",
            count - 1
        ),
    }
}

#[no_mangle]
pub extern "C-unwind" fn ynz_panic_array_remove_out_of_range(
    index: i64,
    count: i64,
    file: *const u8,
    line: u32,
    col: u32,
) -> ! {
    let src = source_file_name(file);
    let what = format!("array remove out of range (index {index}, count {count})");
    let held = array_holds_text(count);
    eprintln!(
        "RUNTIME ERROR: {what} at {src}:{line}:{col}\n\n  \
         Check that the position exists before removing it:\n    \
         if (position < items.count()) {{ let removed = items.remove(position) }}\n\n  \
         Why: Removing takes an item out and gives it back to you, so there has to be an item at that \
         position. Position {index} has no item, because {held}. Yinz stops here instead of \
         inventing a value."
    );
    task_failure::raise(format!("{what} at {src}:{line}:{col}"));
}

const LIST_READ_BY_POSITION: i64 = 0;
const LIST_READ_FIRST: i64 = 1;
const LIST_READ_LAST: i64 = 2;

#[no_mangle]
pub extern "C-unwind" fn ynz_panic_list_read_out_of_range(
    kind: i64,
    index: i64,
    count: i64,
    file: *const u8,
    line: u32,
    col: u32,
) -> ! {
    let src = source_file_name(file);
    let held = array_holds_text(count);
    let (what, check, why) = match kind {
        LIST_READ_FIRST => (
            "first() of an empty array".to_owned(),
            "if (items.count() > 0) { let item = items.first() }",
            format!(
                "first() gives you the first item itself, so the array needs at least one item, and {held}. \
                 Yinz stops here instead of inventing a value."
            ),
        ),
        LIST_READ_LAST => (
            "last() of an empty array".to_owned(),
            "if (items.count() > 0) { let item = items.last() }",
            format!(
                "last() gives you the last item itself, so the array needs at least one item, and {held}. \
                 Yinz stops here instead of inventing a value."
            ),
        ),
        LIST_READ_BY_POSITION => (
            format!("array read out of range (index {index}, count {count})"),
            "if (position < items.count()) { let item = items[position] }",
            format!(
                "Reading by position gives you the item itself, so there has to be an item at that \
                 position. Position {index} has no item, because {held}. Yinz stops here instead of \
                 inventing a value."
            ),
        ),
        unknown_kind => {
            task_failure::raise(format!("internal: unknown list read kind {unknown_kind}"))
        }
    };
    eprintln!(
        "RUNTIME ERROR: {what} at {src}:{line}:{col}\n\n  \
         Check that the item exists before reading it:\n    \
         {check}\n\n  \
         Why: {why}"
    );
    task_failure::raise(format!("{what} at {src}:{line}:{col}"));
}

const STRING_READ_CHARACTER: i64 = 0;
const STRING_READ_GRAPHEME: i64 = 1;
const STRING_READ_BYTE: i64 = 2;

fn string_holds_text(subject: &str, kind: i64, count: i64) -> String {
    let unit = match kind {
        STRING_READ_GRAPHEME => "grapheme",
        STRING_READ_BYTE => "byte",
        _ => "character",
    };
    match count {
        0 => format!("{subject} is empty"),
        1 => format!("{subject} holds 1 {unit} (position 0)"),
        _ => format!(
            "{subject} holds {count} {unit}s (positions 0 to {})",
            count - 1
        ),
    }
}

struct StringReadSite {
    name: *const u8,
    file: *const u8,
    line: u32,
    col: u32,
}

fn string_read_text<'a>(text: *const u8) -> &'a [u8] {
    // SAFETY: compiled code passes a valid null-terminated string.
    unsafe { std::ffi::CStr::from_ptr(text as *const i8) }.to_bytes()
}

fn string_read_name(name: *const u8) -> Option<&'static str> {
    if name.is_null() {
        return None;
    }
    // SAFETY: compiled code passes null or a valid null-terminated name.
    Some(unsafe { cstr_to_str(name) })
}

fn raise_string_read_out_of_range(
    kind: i64,
    index: i64,
    text: *const u8,
    site: &StringReadSite,
) -> ! {
    let src = source_file_name(site.file);
    let (line, col) = (site.line, site.col);
    let text_bytes = string_read_text(text);
    let text_str = std::str::from_utf8(text_bytes).unwrap_or("");
    let (count, count_method, item) = match kind {
        STRING_READ_GRAPHEME => {
            use unicode_segmentation::UnicodeSegmentation;
            (
                text_str.graphemes(true).count() as i64,
                "graphemeCount",
                "grapheme",
            )
        }
        STRING_READ_BYTE => (text_bytes.len() as i64, "byteCount", "byte"),
        _ => (text_str.chars().count() as i64, "count", "character"),
    };
    let name = string_read_name(site.name);
    let read_name = name.map_or("the string".to_owned(), |name| format!("`{name}`"));
    let check_name = name.unwrap_or("text");
    let read = match kind {
        STRING_READ_GRAPHEME => format!("{check_name}.graphemeAt(position)"),
        STRING_READ_BYTE => format!("{check_name}.byteAt(position)"),
        _ => format!("{check_name}[position]"),
    };
    let held = string_holds_text(&read_name, kind, count);
    let what = format!("string read out of range (index {index}, length {count})");
    eprintln!(
        "RUNTIME ERROR: {what} at {src}:{line}:{col}\n\n  \
         Check that the position exists before reading it:\n    \
         if (position < {check_name}.{count_method}()) {{ let found = {read} }}\n\n  \
         Why: Reading by position gives you the {item} itself, so there has to be one at that \
         position. Position {index} has none, because {held}. \
         Yinz stops here instead of inventing a value."
    );
    task_failure::raise(format!("{what} at {src}:{line}:{col}"));
}

fn read_character_or_raise(text: *const u8, index: i64, site: &StringReadSite) -> *const u8 {
    // SAFETY: compiled code passes a valid null-terminated string.
    let character = unsafe { ynz_string_codepoint_at(text, index) };
    if character.is_null() {
        raise_string_read_out_of_range(STRING_READ_CHARACTER, index, text, site);
    }
    character
}

fn read_grapheme_or_raise(text: *const u8, index: i64, site: &StringReadSite) -> *const u8 {
    // SAFETY: compiled code passes a valid null-terminated string.
    let grapheme = unsafe { ynz_string_grapheme_at(text, index) };
    if grapheme.is_null() {
        raise_string_read_out_of_range(STRING_READ_GRAPHEME, index, text, site);
    }
    grapheme
}

fn read_byte_or_raise(text: *const u8, index: i64, site: &StringReadSite) -> i64 {
    // SAFETY: compiled code passes a valid null-terminated string.
    let byte = unsafe { ynz_string_byte_at(text, index) };
    if byte < 0 {
        raise_string_read_out_of_range(STRING_READ_BYTE, index, text, site);
    }
    byte
}

#[no_mangle]
pub extern "C-unwind" fn ynz_string_read_character(
    text: *const u8,
    index: i64,
    name: *const u8,
    file: *const u8,
    line: u32,
    col: u32,
) -> *const u8 {
    read_character_or_raise(
        text,
        index,
        &StringReadSite {
            name,
            file,
            line,
            col,
        },
    )
}

#[no_mangle]
pub extern "C-unwind" fn ynz_string_read_grapheme(
    text: *const u8,
    index: i64,
    name: *const u8,
    file: *const u8,
    line: u32,
    col: u32,
) -> *const u8 {
    read_grapheme_or_raise(
        text,
        index,
        &StringReadSite {
            name,
            file,
            line,
            col,
        },
    )
}

#[no_mangle]
pub extern "C-unwind" fn ynz_string_read_byte(
    text: *const u8,
    index: i64,
    name: *const u8,
    file: *const u8,
    line: u32,
    col: u32,
) -> i64 {
    read_byte_or_raise(
        text,
        index,
        &StringReadSite {
            name,
            file,
            line,
            col,
        },
    )
}

#[no_mangle]
pub extern "C-unwind" fn ynz_panic_array_write_out_of_range(
    index: i64,
    count: i64,
    file: *const u8,
    line: u32,
    col: u32,
) -> ! {
    let src = source_file_name(file);
    let what = format!("array write out of range (index {index}, count {count})");
    let held = array_holds_text(count);
    eprintln!(
        "RUNTIME ERROR: {what} at {src}:{line}:{col}\n\n  \
         To add an item at the end, use .add(value). To replace an item, check the position first:\n    \
         if (position < items.count()) {{ items[position] = value }}\n\n  \
         Why: Writing by position replaces an item that is already there. Position {index} has no item, \
         because {held}. Yinz stops here instead of guessing where the value should go."
    );
    task_failure::raise(format!("{what} at {src}:{line}:{col}"));
}

/// Write `x`'s decimal digits at the end of `buffer`, with a NUL after them, and return the
/// index of the first digit (a `-` counts as one). O(1) time, no allocation.
fn write_int_digits(x: i64, buffer: &mut [u8; I64_DECIMAL_MAX_BYTES + 1]) -> usize {
    buffer[I64_DECIMAL_MAX_BYTES] = 0;
    let mut first_digit = I64_DECIMAL_MAX_BYTES;
    let mut remaining = x.unsigned_abs();
    loop {
        first_digit -= 1;
        buffer[first_digit] = b'0' + (remaining % 10) as u8;
        remaining /= 10;
        if remaining == 0 {
            break;
        }
    }
    if x < 0 {
        first_digit -= 1;
        buffer[first_digit] = b'-';
    }
    first_digit
}

/// Convert an i64 to its decimal string representation.
///
/// Returns a fresh heap string the caller owns (`ynz_string_release` frees it). O(1) time and
/// one allocation: the digits are written to a stack buffer, then copied once.
#[no_mangle]
pub extern "C" fn ynz_int_to_string(x: i64) -> *const u8 {
    let mut digits = [0u8; I64_DECIMAL_MAX_BYTES + 1];
    let first_digit = write_int_digits(x, &mut digits);
    heap_string_from_ascii(&digits[first_digit..I64_DECIMAL_MAX_BYTES])
}

/// Convert an f64 to its decimal string representation.
///
/// Returns a fresh heap string the caller owns (`ynz_string_release` frees it).
#[no_mangle]
pub extern "C" fn ynz_float_to_string(x: f64) -> *const u8 {
    heap_string_from_str(&format!("{x}"))
}

// ── Print and interpolation of a number ───────────────────────────────────────
//
// `print(n)` and `${n}` read the text of an `int`, `float` or `number` once and drop it, so the
// text is never a Yinz `string`: these entries format and write (`puts`) or append it directly,
// with no headered heap string and no release. Owned results are `ynz_*_to_string` above.

extern "C" {
    fn puts(text: *const core::ffi::c_char) -> i32;
}

/// Longest text `{f64}` prints: `-0.` then 307 zeros then 17 digits (`-2.2250738585072014e-308`
/// written out), 328 bytes; 330 leaves a margin. The max-length test pins it.
const F64_DISPLAY_MAX_BYTES: usize = 330;

/// A fixed-capacity text buffer on the stack that `write!` can fill and `puts` can read.
/// Holds `CAPACITY` bytes of text plus the NUL.
struct StackText<const CAPACITY: usize> {
    bytes: [u8; CAPACITY],
    len: usize,
}

impl<const CAPACITY: usize> StackText<CAPACITY> {
    fn new() -> Self {
        StackText {
            bytes: [0u8; CAPACITY],
            len: 0,
        }
    }

    /// Write the NUL after the text and `puts` it. The caller guarantees the text holds no NUL.
    fn puts(&mut self) {
        self.bytes[self.len] = 0;
        // SAFETY: `bytes[..=len]` is NUL-terminated text that lives through the call.
        unsafe { puts(self.bytes.as_ptr() as *const core::ffi::c_char) };
    }
}

impl<const CAPACITY: usize> core::fmt::Write for StackText<CAPACITY> {
    fn write_str(&mut self, piece: &str) -> core::fmt::Result {
        let end = self.len + piece.len();
        if end > CAPACITY - 1 {
            return Err(core::fmt::Error);
        }
        self.bytes[self.len..end].copy_from_slice(piece.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Text up to this many bytes (plus its NUL) is printed from the stack; longer decimal text
/// (a number with a large positive exponent writes its zeros out) reuses its `String`'s buffer.
const PRINT_STACK_TEXT_BYTES: usize = 128;

/// `puts` text that came back from the numerics crate as an owned `String`. O(n) time; no
/// allocation beyond the `String` the caller already paid for, except that text of
/// `PRINT_STACK_TEXT_BYTES` or more may grow that `String` by its NUL.
fn puts_formatted(text: String) {
    if text.len() < PRINT_STACK_TEXT_BYTES {
        let mut stack_text = StackText::<PRINT_STACK_TEXT_BYTES>::new();
        let written = core::fmt::Write::write_str(&mut stack_text, &text);
        debug_assert!(written.is_ok(), "text shorter than the buffer always fits");
        stack_text.puts();
    } else {
        let mut bytes = text.into_bytes();
        bytes.push(0);
        // SAFETY: `bytes` is NUL-terminated text that lives through the call.
        unsafe { puts(bytes.as_ptr() as *const core::ffi::c_char) };
    }
}

struct StringBuilder {
    bytes: Vec<u8>,
    code_point_count: u64,
}

/// The state a string builder handle owns.
///
/// # Safety
/// `builder` must be a live handle from `ynz_string_builder_new`, used by one caller at a time.
unsafe fn string_builder<'builder>(builder: *mut u8) -> &'builder mut StringBuilder {
    &mut *(builder as *mut StringBuilder)
}

fn append_ascii_text(builder: &mut StringBuilder, ascii_text: &[u8]) {
    builder.bytes.extend_from_slice(ascii_text);
    builder.code_point_count += ascii_text.len() as u64;
}

/// `print(int)`: write the decimal text and a newline to stdout. O(1) time, no allocation: the
/// digits live on this call's stack, so two prints never share a buffer.
#[no_mangle]
pub extern "C" fn ynz_int_print(x: i64) {
    let mut digits = [0u8; I64_DECIMAL_MAX_BYTES + 1];
    let first_digit = write_int_digits(x, &mut digits);
    // SAFETY: `write_int_digits` NUL-terminated `digits`, and it outlives the call.
    unsafe { puts(digits[first_digit..].as_ptr() as *const core::ffi::c_char) };
}

/// `${int}`: append the decimal text to a string builder. O(1) time, no allocation.
///
/// # Safety
/// `builder` must be a valid handle returned by `ynz_string_builder_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_int_append(builder: *mut u8, x: i64) {
    let mut digits = [0u8; I64_DECIMAL_MAX_BYTES + 1];
    let first_digit = write_int_digits(x, &mut digits);
    append_ascii_text(
        string_builder(builder),
        &digits[first_digit..I64_DECIMAL_MAX_BYTES],
    );
}

/// `print(float)`: write the text and a newline to stdout. O(1) time (bounded text), no
/// allocation: the text is formatted into a stack buffer.
#[no_mangle]
pub extern "C" fn ynz_float_print(x: f64) {
    let mut stack_text = StackText::<{ F64_DISPLAY_MAX_BYTES + 1 }>::new();
    if core::fmt::Write::write_fmt(&mut stack_text, format_args!("{x}")).is_err() {
        // Unreachable while F64_DISPLAY_MAX_BYTES holds (a test pins it); never print cut text.
        eprintln!(
            "INTERNAL ERROR: the text of a Float is longer than {F64_DISPLAY_MAX_BYTES} bytes. \
             This is a compiler bug — please file an issue at \
             https://github.com/yinz-lang/yinz/issues with the source file attached."
        );
        std::process::abort();
    }
    stack_text.puts();
}

/// `${float}`: append the text to a string builder. O(1) time (bounded text); formats straight
/// into the builder's buffer, so it allocates only when that buffer grows.
///
/// # Safety
/// `builder` must be a valid handle returned by `ynz_string_builder_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_float_append(builder: *mut u8, x: f64) {
    use std::io::Write;
    let builder = string_builder(builder);
    let length_before = builder.bytes.len();
    let written = write!(builder.bytes, "{x}");
    builder.code_point_count += (builder.bytes.len() - length_before) as u64;
    if written.is_err() {
        // Writing into a `Vec` cannot fail.
        eprintln!(
            "INTERNAL ERROR: appending the text of a Float to a String builder failed. \
             This is a compiler bug — please file an issue at \
             https://github.com/yinz-lang/yinz/issues with the source file attached."
        );
        std::process::abort();
    }
}

/// `print(number)` for a decimal128 value: write the text and a newline to stdout. One
/// allocation (the numerics crate's `String`), as before C3a.
#[no_mangle]
pub extern "C" fn ynz_decimal_print(decimal: *const D128) {
    puts_formatted(format(load(decimal)));
}

/// `${number}` for a decimal128 value: append the text to a string builder. One allocation
/// (the numerics crate's `String`), as before C3a.
///
/// # Safety
/// `builder` must be a valid handle returned by `ynz_string_builder_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_decimal_append(builder: *mut u8, decimal: *const D128) {
    append_ascii_text(string_builder(builder), format(load(decimal)).as_bytes());
}

/// Compare two null-terminated UTF-8 strings for NFC canonical equivalence.
///
/// Returns 1 if NFC-normalized forms are equal, 0 otherwise. Used by codegen for
/// `when` on string scrutinees and `==` on strings.
///
/// Fast path: pointer equality or ASCII-only inputs (ASCII is always NFC). Slow path:
/// normalize both to NFC then compare — closes the M3 catch-up obligation for Unicode
/// canonical equivalence (e.g., precomposed `é` == decomposed `e` + combining accent).
///
/// # Safety
///
/// Both `a` and `b` must be valid pointers to null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_eq(a: *const u8, b: *const u8) -> i32 {
    if a == b {
        return 1;
    }
    let a_str = unsafe { std::ffi::CStr::from_ptr(a as *const i8) }
        .to_str()
        .unwrap_or("");
    let b_str = unsafe { std::ffi::CStr::from_ptr(b as *const i8) }
        .to_str()
        .unwrap_or("");
    // Fast path: ASCII-only strings are always NFC; byte comparison is sufficient.
    if a_str.is_ascii() && b_str.is_ascii() {
        return (a_str == b_str) as i32;
    }
    // Slow path: normalize both strings to NFC then compare.
    let a_nfc: String = a_str.nfc().collect();
    let b_nfc: String = b_str.nfc().collect();
    (a_nfc == b_nfc) as i32
}

/// What `ynz_sensitive_to_string` returns unless the value is revealed: static bytes, so a
/// release of the result leaves them alone.
static REDACTED_TEXT: StaticString<11> = StaticString::new(*b"[REDACTED]\0");

/// Format a `sensitive string` value for output.
///
/// Checks `YNZ_REVEAL_SENSITIVE` once per process (via `OnceLock`). If the env var
/// is set to `"1"`, returns `raw_ptr` unchanged so the value prints normally.
/// Otherwise returns a pointer to the static `"[REDACTED]"` string.
///
/// # Safety
///
/// `raw_ptr` must be a valid pointer to a null-terminated C string, or null.
#[no_mangle]
pub unsafe extern "C" fn ynz_sensitive_to_string(raw_ptr: *const u8) -> *const u8 {
    use std::sync::OnceLock;
    static REVEAL: OnceLock<bool> = OnceLock::new();
    let reveal =
        *REVEAL.get_or_init(|| std::env::var("YNZ_REVEAL_SENSITIVE").as_deref() == Ok("1"));
    if reveal {
        raw_ptr
    } else {
        REDACTED_TEXT.string_pointer()
    }
}

#[no_mangle]
pub extern "C" fn ynz_sensitive_redacted(_raw_ptr: *const u8) -> *const u8 {
    REDACTED_TEXT.string_pointer()
}

unsafe fn cstr_to_str<'a>(p: *const u8) -> &'a str {
    if p.is_null() {
        return "<unknown operation>";
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    std::str::from_utf8(unsafe { std::slice::from_raw_parts(p, len) })
        .unwrap_or("<invalid utf-8 in op name>")
}

// ── Heap allocator shims (M4) ─────────────────────────────────────────────────
//
// Thin wrappers over libc malloc/free with a consistent ABI for the LLVM backend.
// `_size` in ynz_free is reserved for kernel-mode plug-in allocators (v0.3+)
// that need the size at deallocation time; libc free ignores it.

extern "C" {
    fn malloc(size: usize) -> *mut core::ffi::c_void;
    fn free(ptr: *mut core::ffi::c_void);
}

// ── Test-instrumentation alloc counter ───────────────────────────────────────
//
// Counts ynz_alloc and ynz_free calls when the `YNZ_ALLOC_COUNTER` env var is set
// to any non-empty value at process start (`ynz_rt_init`).
//
// The env var is read ONCE at `ynz_rt_init` time and stored in `ALLOC_COUNTER_ENABLED`
// (a `static AtomicBool`). Per-alloc cost is a single relaxed atomic load — zero
// syscall/heap/lock overhead on the hot allocation path. Reading the env var on
// every allocation (lock + heap + UTF-8 validation) violated Golden Rule 6 (zero-cost).
//
// Used by Phase 7 composed-single-alloc proof: a 3-level synchronous SM call tree
// must allocate exactly ONE frame (the root), not one per call.
//
// CARVE-OUT: these are runtime internals with no user-facing Yinz surface. They
// are not registered in registry/features.toml per the feature-registry.md carve-out
// policy (compiler-internal bookkeeping, no IDE or error-message surface).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Set once at `ynz_rt_init` time from the `YNZ_ALLOC_COUNTER` env var.
/// Per-alloc gate is a relaxed atomic load (no syscall, no lock, no heap allocation).
// test-only: tests set `YNZ_ALLOC_COUNTER` before the process starts; ynz_rt_init
// reads it once here. Production runs that don't set the env var pay zero overhead.
static ALLOC_COUNTER_ENABLED: AtomicBool = AtomicBool::new(false);

/// Running count of `ynz_alloc` calls since last reset.
static YNZ_ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
/// Running count of `ynz_free` calls since last reset.
static YNZ_FREE_COUNT: AtomicU64 = AtomicU64::new(0);

/// Running count of `CpuJoinHandle` boxes created since last reset (one per CPU-group
/// member spawn). Counted separately from `YNZ_ALLOC_COUNT` because the handle Box lives
/// on the RUST allocator (`Box::new`), which `ynz_alloc`/`ynz_free` never see — a leaked
/// handle is invisible to the alloc/free pair and needs its own parity counters.
static YNZ_HANDLE_ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
/// Running count of `CpuJoinHandle` drops since last reset. Every free path (Ready poll,
/// detach free, cancellation cleanup) destroys the handle VALUE, so `CpuJoinHandle`'s
/// `Drop` is the one choke point that observes them all.
static YNZ_HANDLE_FREE_COUNT: AtomicU64 = AtomicU64::new(0);

/// Running count of heap strings allocated since last reset, across EVERY string allocator
/// (`heap_string_buffer` is the single allocation point). Strings are raw `malloc` buffers, not
/// `ynz_alloc` ones, so `YNZ_ALLOC_COUNT`/`YNZ_FREE_COUNT` never see them and they need their own
/// pair.
static YNZ_STRING_ALLOC_COUNT: AtomicU64 = AtomicU64::new(0);
/// Total bytes of those string allocations (length + 1 NUL), so a leak of one long string cannot
/// hide behind a balanced count of short ones.
static YNZ_STRING_ALLOC_BYTES: AtomicU64 = AtomicU64::new(0);
/// Running count of heap strings released through `ynz_string_release` since last reset.
static YNZ_STRING_FREE_COUNT: AtomicU64 = AtomicU64::new(0);
/// Total bytes of those releases (length + 1 NUL, measured at free time).
static YNZ_STRING_FREE_BYTES: AtomicU64 = AtomicU64::new(0);

/// Return true when alloc-counter instrumentation is enabled.
///
/// Reads a `static AtomicBool` set once at `ynz_rt_init`; cost is a single
/// relaxed atomic load. Call-site overhead is negligible.
#[inline]
fn alloc_counter_enabled() -> bool {
    ALLOC_COUNTER_ENABLED.load(Ordering::Relaxed)
}

/// Called by `ynz_rt_init` to latch the env-var check once per process.
pub(crate) fn init_alloc_counter_flag() {
    let enabled = std::env::var("YNZ_ALLOC_COUNTER")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    ALLOC_COUNTER_ENABLED.store(enabled, Ordering::Relaxed);
}

/// Set once at `ynz_rt_init` time from the `YNZ_SKIP_RECURSION_DROP` env var.
/// Same latch pattern as `ALLOC_COUNTER_ENABLED` above — one authoritative
/// cached-flag scheme, not a second ad-hoc one.
// test-only: the negative-control leak tests set `YNZ_SKIP_RECURSION_DROP` before
// the child process starts; `ynz_rt_init` reads it once here. Production runs never
// set it, so the `false` default means the recursion-chain drop walk always runs.
static SKIP_RECURSION_DROP: AtomicBool = AtomicBool::new(false);

/// Return true when the test-only recursion-chain drop-walk bypass is armed.
///
/// Reads a `static AtomicBool` set once at `ynz_rt_init`; cost is a single relaxed
/// atomic load. `SpawnStateFnFuture::drop` runs on every task completion AND
/// cancellation — a hot path where an env-var read per drop (process-env lock +
/// String allocation + UTF-8 validation) violates Golden Rule 6 (zero-cost),
/// exactly like the per-alloc case above.
#[inline]
pub(crate) fn skip_recursion_drop() -> bool {
    SKIP_RECURSION_DROP.load(Ordering::Relaxed)
}

/// Called by `ynz_rt_init` to latch the env-var check once per process.
/// Identical semantics to the per-drop read it replaces: any non-empty value ⇒ skip.
pub(crate) fn init_skip_recursion_drop_flag() {
    let skip = std::env::var("YNZ_SKIP_RECURSION_DROP")
        .map(|v| !v.is_empty())
        .unwrap_or(false); // production default: run the chain walk
    SKIP_RECURSION_DROP.store(skip, Ordering::Relaxed);
}

/// Read the current alloc call count. Zero when counter not enabled.
#[no_mangle]
pub extern "C" fn ynz_alloc_count() -> u64 {
    YNZ_ALLOC_COUNT.load(Ordering::Relaxed)
}

/// Read the current free call count. Zero when counter not enabled.
#[no_mangle]
pub extern "C" fn ynz_free_count() -> u64 {
    YNZ_FREE_COUNT.load(Ordering::Relaxed)
}

/// Reset all counters to zero (frame alloc/free, CpuJoinHandle alloc/free AND heap-string
/// alloc/free).
#[no_mangle]
pub extern "C" fn ynz_alloc_count_reset() {
    YNZ_ALLOC_COUNT.store(0, Ordering::Relaxed);
    YNZ_FREE_COUNT.store(0, Ordering::Relaxed);
    YNZ_HANDLE_ALLOC_COUNT.store(0, Ordering::Relaxed);
    YNZ_HANDLE_FREE_COUNT.store(0, Ordering::Relaxed);
    YNZ_STRING_ALLOC_COUNT.store(0, Ordering::Relaxed);
    YNZ_STRING_ALLOC_BYTES.store(0, Ordering::Relaxed);
    YNZ_STRING_FREE_COUNT.store(0, Ordering::Relaxed);
    YNZ_STRING_FREE_BYTES.store(0, Ordering::Relaxed);
}

#[inline]
pub(crate) fn channel_reference_counter_record_alloc() {
    if alloc_counter_enabled() {
        YNZ_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

#[inline]
pub(crate) fn channel_reference_counter_record_free() {
    if alloc_counter_enabled() {
        YNZ_FREE_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// Record one `CpuJoinHandle` creation. No-op unless the alloc counter is enabled
/// (same `YNZ_ALLOC_COUNTER` gate as the frame counters — no separate env var).
#[inline]
pub(crate) fn handle_counter_record_alloc() {
    if alloc_counter_enabled() {
        YNZ_HANDLE_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// Record one `CpuJoinHandle` drop. No-op unless the alloc counter is enabled.
#[inline]
pub(crate) fn handle_counter_record_free() {
    if alloc_counter_enabled() {
        YNZ_HANDLE_FREE_COUNT.fetch_add(1, Ordering::Relaxed);
    }
}

/// Read the current `CpuJoinHandle` alloc count. Zero when counter not enabled.
pub(crate) fn ynz_handle_alloc_count() -> u64 {
    YNZ_HANDLE_ALLOC_COUNT.load(Ordering::Relaxed)
}

/// Read the current `CpuJoinHandle` free count. Zero when counter not enabled.
pub(crate) fn ynz_handle_free_count() -> u64 {
    YNZ_HANDLE_FREE_COUNT.load(Ordering::Relaxed)
}

#[repr(C, align(16))]
pub struct StaticString<const BYTE_COUNT: usize> {
    header: u64,
    code_point_count: u64,
    bytes: [u8; BYTE_COUNT],
}

const fn code_point_count_before_nul(bytes: &[u8]) -> u64 {
    let mut code_point_count = 0;
    let mut index = 0;
    while index < bytes.len() && bytes[index] != 0 {
        if bytes[index] & 0xC0 != 0x80 {
            code_point_count += 1;
        }
        index += 1;
    }
    code_point_count
}

impl<const BYTE_COUNT: usize> StaticString<BYTE_COUNT> {
    pub const fn new(bytes: [u8; BYTE_COUNT]) -> Self {
        Self {
            header: ynz_abi::STATIC_STRING_HEADER,
            code_point_count: code_point_count_before_nul(&bytes),
            bytes,
        }
    }

    pub fn string_pointer(&'static self) -> *const u8 {
        let whole = std::ptr::from_ref(self).cast::<u8>();
        // SAFETY: `bytes` lies inside `self`, `offset_of!` bytes past its start.
        unsafe { whole.add(std::mem::offset_of!(Self, bytes)) }
    }
}

const _: () = assert!(
    std::mem::offset_of!(StaticString<1>, header) + ynz_abi::STRING_CAPACITY_BACK_OFFSET as usize
        == std::mem::offset_of!(StaticString<1>, bytes)
);
const _: () = assert!(
    std::mem::offset_of!(StaticString<1>, code_point_count)
        + ynz_abi::STRING_COUNT_BACK_OFFSET as usize
        == std::mem::offset_of!(StaticString<1>, bytes)
);

static LEAKED_STRINGS: std::sync::Mutex<Vec<std::sync::atomic::AtomicPtr<u8>>> =
    std::sync::Mutex::new(Vec::new());

#[doc(hidden)]
pub fn leaked_static_string(text: &[u8]) -> *const u8 {
    let header_bytes = ynz_abi::STRING_HEADER_BYTES as usize;
    let words = (header_bytes + text.len() + 1).div_ceil(std::mem::size_of::<u128>());
    let storage: &'static mut [u128] = Box::leak(vec![0u128; words].into_boxed_slice());
    let whole = storage.as_mut_ptr().cast::<u8>();
    // SAFETY: `storage` holds `words * 16 >= header_bytes + text.len() + 1` zeroed bytes, so the
    // copy and both header words lie inside it and the byte after the text is the NUL.
    let first_byte = unsafe {
        let first_byte = whole.add(header_bytes);
        std::ptr::copy_nonoverlapping(text.as_ptr(), first_byte, text.len());
        first_byte
            .sub(ynz_abi::STRING_CAPACITY_BACK_OFFSET as usize)
            .cast::<u64>()
            .write(ynz_abi::STATIC_STRING_HEADER);
        first_byte
            .sub(ynz_abi::STRING_COUNT_BACK_OFFSET as usize)
            .cast::<u64>()
            .write(code_point_count_of(text));
        first_byte
    };
    LEAKED_STRINGS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .push(std::sync::atomic::AtomicPtr::new(whole));
    first_byte
}

fn code_point_count_of(bytes: &[u8]) -> u64 {
    const LOW_BIT_OF_EACH_BYTE: u64 = 0x0101_0101_0101_0101;
    let mut chunks = bytes.chunks_exact(8);
    let mut continuation_bytes: u64 = 0;
    for chunk in &mut chunks {
        let word = u64::from_ne_bytes(chunk.try_into().expect("chunks_exact(8) yields 8 bytes"));
        let continuation_flags = (word >> 7) & !(word >> 6) & LOW_BIT_OF_EACH_BYTE;
        continuation_bytes += continuation_flags.wrapping_mul(LOW_BIT_OF_EACH_BYTE) >> 56;
    }
    continuation_bytes += chunks
        .remainder()
        .iter()
        .filter(|byte| **byte & 0xC0 == 0x80)
        .count() as u64;
    bytes.len() as u64 - continuation_bytes
}

/// Allocate a heap string buffer of `size` bytes (the caller includes the NUL terminator).
/// Aborts on OOM — Yinz programs cannot recover from OOM.
///
/// THE single allocation point for every heap string (`ynz_string_from_static`,
/// `ynz_string_concat`, `ynz_string_codepoint_at`, `ynz_string_builder_finalize`,
/// `heap_string_from_str` and so everything built on it). Counting here, in one place, is what
/// makes a string alloc/free balance check trustworthy: a sixth allocator that bypassed this
/// helper would be invisible to the counter and make a leak assertion pass vacuously.
///
/// The allocation is `STRING_HEADER_BYTES` of header (the byte capacity `size`, never 0, then the
/// `code_point_count` the caller passes) then the bytes; the pointer returned is the first byte. `ynz_string_release` reads the header to
/// tell this string from static bytes.
///
/// Why abort instead of returning null or a static empty string: a static fallback is not
/// something this allocator's callers can tell from heap bytes, and `ynz_string_codepoint_at`
/// uses null as its out-of-bounds sentinel, so a null on OOM would be indistinguishable from a
/// normal miss.
///
/// Cost: one relaxed atomic load when the counter is off (same `YNZ_ALLOC_COUNTER` gate as
/// `ynz_alloc`), two 8-byte stores for the header; O(1) time, `size + 16` bytes of memory.
unsafe fn heap_string_buffer(size: usize, code_point_count: u64) -> *mut u8 {
    debug_assert!(size > 0, "a heap string holds at least its NUL terminator");
    if alloc_counter_enabled() {
        YNZ_STRING_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
        YNZ_STRING_ALLOC_BYTES.fetch_add(size as u64, Ordering::Relaxed);
    }
    let header_bytes = ynz_abi::STRING_HEADER_BYTES as usize;
    let allocation = malloc(header_bytes + size) as *mut u8;
    if allocation.is_null() {
        std::process::abort();
    }
    let capacity_word = allocation
        .add(header_bytes - ynz_abi::STRING_CAPACITY_BACK_OFFSET as usize)
        .cast::<u64>();
    let count_word = allocation
        .add(header_bytes - ynz_abi::STRING_COUNT_BACK_OFFSET as usize)
        .cast::<u64>();
    capacity_word.write(size as u64);
    count_word.write(code_point_count);
    allocation.add(header_bytes)
}

/// Release a string: free its bytes if the runtime owns them, do nothing if they are static.
///
/// THE one release entry point for string bytes. It accepts every string value, so a caller
/// never has to know where a string came from: static bytes (a literal, `true`/`false`, a
/// display name, `[REDACTED]`) carry `STATIC_STRING_HEADER` and are left alone; a heap string
/// carries its byte capacity and is freed, counted (count and bytes) when the
/// `YNZ_ALLOC_COUNTER` gate is on. A null pointer is a no-op.
///
/// Does NOT decide whether the caller still holds another pointer to the same bytes: the
/// caller must be the string's only owner (one owner per heap string; a store copies).
///
/// Cost: one load, one compare, then `free`; no atomics. O(1) time.
///
/// # Safety
/// `string` must be null or a string pointer produced by Yinz code or a string allocator of
/// this module (header in front), and an owned one must not have been released already.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_release(string: *const u8) {
    if string.is_null() {
        return;
    }
    let header_bytes = ynz_abi::STRING_HEADER_BYTES as usize;
    let allocation = string.sub(header_bytes);
    let byte_capacity = string
        .sub(ynz_abi::STRING_CAPACITY_BACK_OFFSET as usize)
        .cast::<u64>()
        .read();
    if byte_capacity == ynz_abi::STATIC_STRING_HEADER {
        return;
    }
    if alloc_counter_enabled() {
        YNZ_STRING_FREE_COUNT.fetch_add(1, Ordering::Relaxed);
        YNZ_STRING_FREE_BYTES.fetch_add(byte_capacity, Ordering::Relaxed);
    }
    free(allocation as *mut core::ffi::c_void);
}

/// Copy a string: a fresh heap string with the same bytes, which the caller owns
/// (`ynz_string_release` frees it). THE copy a store makes of a borrowed string (a literal, a
/// field or element read, a parameter, an `.or()` result) so the place holds bytes of its own;
/// accepts static and heap strings alike, and a null string stays null (the `none` of a
/// `T | nothing` union).
///
/// Cost: one `strlen`, one allocation, one `memcpy`; O(n) time, n + 17 bytes of memory.
///
/// # Safety
/// `string` must be null or a valid pointer to a null-terminated string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_clone(string: *const u8) -> *const u8 {
    if string.is_null() {
        return string;
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(string as *const i8) }.to_bytes();
    heap_string_with_count(bytes, string_code_point_count(string))
}

/// Read the current heap-string alloc count. Zero when counter not enabled.
#[no_mangle]
pub extern "C" fn ynz_string_alloc_count() -> u64 {
    YNZ_STRING_ALLOC_COUNT.load(Ordering::Relaxed)
}

/// Read the total bytes of heap-string allocations. Zero when counter not enabled.
#[no_mangle]
pub extern "C" fn ynz_string_alloc_bytes() -> u64 {
    YNZ_STRING_ALLOC_BYTES.load(Ordering::Relaxed)
}

/// Read the current heap-string free count. Zero when counter not enabled.
#[no_mangle]
pub extern "C" fn ynz_string_free_count() -> u64 {
    YNZ_STRING_FREE_COUNT.load(Ordering::Relaxed)
}

/// Read the total bytes of heap-string frees. Zero when counter not enabled.
#[no_mangle]
pub extern "C" fn ynz_string_free_bytes() -> u64 {
    YNZ_STRING_FREE_BYTES.load(Ordering::Relaxed)
}

/// Allocate `size` bytes. Aborts on OOM — Yinz programs cannot recover from OOM.
///
/// # Safety
///
/// The returned pointer is valid for `size` bytes and properly aligned.
/// The caller must free it with `ynz_free` using the same `size`.
#[no_mangle]
pub unsafe extern "C" fn ynz_alloc(size: usize) -> *mut u8 {
    if alloc_counter_enabled() {
        YNZ_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    let ptr = malloc(size) as *mut u8;
    if ptr.is_null() {
        std::process::abort();
    }
    ptr
}

/// Allocate `size` zeroed bytes. Used for state-machine frames where ALL fields must
/// be deterministically zero-initialized (in particular the recursion_slot pointer, which
/// `SpawnStateFnFuture::Drop` reads to walk the recursion chain — a non-null garbage value
/// from uninitialized memory would cause a use-after-free or double-free on cancellation).
///
/// # Safety
///
/// The returned pointer is valid for `size` zero-initialized bytes and properly aligned.
/// The caller must free it with `ynz_free` using the same `size`.
#[no_mangle]
pub unsafe extern "C" fn ynz_alloc_zeroed(size: usize) -> *mut u8 {
    if alloc_counter_enabled() {
        YNZ_ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    // malloc + memset is portable; calloc is equivalent but may not be exposed in all targets.
    let ptr = malloc(size) as *mut u8;
    if ptr.is_null() {
        std::process::abort();
    }
    // Zero all bytes so recursion_slot + any other pointer slots start null.
    std::ptr::write_bytes(ptr, 0, size);
    ptr
}

/// Free a heap allocation previously returned by `ynz_alloc`.
///
/// `_size` is unused in M4 (libc free doesn't need it) but is part of the
/// allocator ABI for kernel-mode plug-in support in v0.3+.
///
/// # Safety
///
/// `ptr` must have been returned by `ynz_alloc` and not yet freed.
/// Passing a null pointer is safe (no-op via libc free semantics).
#[no_mangle]
pub unsafe extern "C" fn ynz_free(ptr: *mut u8, _size: usize) {
    if alloc_counter_enabled() {
        YNZ_FREE_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    free(ptr as *mut core::ffi::c_void);
}

// ── Capacity / buffer size constants ─────────────────────────────────────────
//
// Named here so the rationale is co-located with the values and tuning them
// updates all uses automatically.

/// Longest decimal text of an i64: 19 digits plus the sign of `i64::MIN` (`-9223372036854775808`).
const I64_DECIMAL_MAX_BYTES: usize = 20;

/// Initial insertion-order buffer capacity for a new map.
///
/// 64 entries: accommodates typical Yinz maps without a growth step; tuned
/// alongside `INITIAL_MAP_CAPACITY` so the order buffer only grows when the
/// hash table itself has already grown at least twice.
const INITIAL_ORDER_CAP: i64 = 64;

/// Initial hash-table capacity for a new map.
///
/// 16 slots: gives room for up to 12 entries before the 75% load-factor
/// threshold triggers the first ×2 growth. Power-of-two required by the
/// bitmask probe arithmetic `(hash >> 7) & (cap - 1)`.
const INITIAL_MAP_CAPACITY: i64 = 16;

/// Initial data-buffer capacity for a new array (in elements).
///
/// 8 elements × 8 bytes = 64 bytes = one typical cache line; avoids an
/// immediate realloc on the first push while keeping initial allocation small.
const INITIAL_ARRAY_CAPACITY: i64 = 8;

// ── SipHash-2-4 (M5 P4b) ─────────────────────────────────────────────────────
//
// Algorithm: SipHash-2-4 (Aumasson & Bernstein, 2012).
//   Reference: https://131002.net/siphash/siphash.pdf
//   2 compression rounds per 8-byte block, 4 finalization rounds.
//
// Key: 128-bit, seeded from /dev/urandom once per process via SIPHASH_KEY (OnceLock).
//   Per-process randomization provides hash-DoS protection: an attacker who can
//   observe map iteration order cannot predict insertion-hash collisions in a
//   subsequent request. Maps with user-controlled keys (Yinz user programs) use
//   this key. Compiler-internal maps (ExportTable etc.) may use a zero key via
//   get_or_init fallback — acceptable because their keys are not attacker-controlled.
//
// Magic constants (v0, v1, v2, v3 initialization XOR masks) are the standard
// SipHash IV values from the paper §2.1:
//   0x736f6d6570736575 = "somepseu"
//   0x646f72616e646f6d = "dorandom"
//   0x6c7967656e657261 = "lygenera"
//   0x7465646279746573 = "tedbytes"

use std::sync::OnceLock;

static SIPHASH_KEY: OnceLock<[u8; 16]> = OnceLock::new();

fn read_os_entropy(key: &mut [u8; 16]) -> std::io::Result<()> {
    // Linux, macOS, and the BSDs all expose /dev/urandom. Using `unix` (not just
    // `linux`) means macOS gets a real entropy-seeded key instead of all-zeros.
    #[cfg(unix)]
    {
        use std::io::Read;
        std::fs::File::open("/dev/urandom")?.read_exact(key)
    }
    #[cfg(not(unix))]
    {
        let _ = key;
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "no entropy source on this platform",
        ))
    }
}

/// Initialize the per-process SipHash key from OS entropy.
/// Must be called before any map operation. Idempotent.
#[no_mangle]
pub extern "C" fn ynz_siphash_init() {
    SIPHASH_KEY.get_or_init(|| {
        let mut key = [0u8; 16];
        let _ = read_os_entropy(&mut key);
        key
    });
}

fn draw_siphash_key(
    read_entropy: impl FnOnce(&mut [u8; 16]) -> std::io::Result<()>,
) -> Result<[u8; 16], String> {
    let mut key = [0u8; 16];
    read_entropy(&mut key).map_err(|reason| {
        format!(
            "This program stopped before it began: the computer did not give it a random number ({reason}).\n\
             Make sure the program is allowed to read `/dev/urandom` (some sandboxes and containers block it), then run it again.\n\
             Why: a release program mixes a random number into its maps so that nobody can send it data picked to make it slow, and it refuses to run without one."
        )
    })?;
    Ok(key)
}

#[no_mangle]
pub extern "C" fn ynz_siphash_init_release() {
    if SIPHASH_KEY.get().is_some() {
        return;
    }
    match draw_siphash_key(read_os_entropy) {
        Ok(key) => {
            let _ = SIPHASH_KEY.set(key);
        }
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(1);
        }
    }
}

fn siphash_key() -> (u64, u64) {
    let k = SIPHASH_KEY.get_or_init(|| [0u8; 16]);
    let k0 = u64::from_le_bytes([k[0], k[1], k[2], k[3], k[4], k[5], k[6], k[7]]);
    let k1 = u64::from_le_bytes([k[8], k[9], k[10], k[11], k[12], k[13], k[14], k[15]]);
    (k0, k1)
}

macro_rules! sipround {
    ($v0:expr, $v1:expr, $v2:expr, $v3:expr) => {
        $v0 = $v0.wrapping_add($v1);
        $v1 = $v1.rotate_left(13);
        $v1 ^= $v0;
        $v0 = $v0.rotate_left(32);
        $v2 = $v2.wrapping_add($v3);
        $v3 = $v3.rotate_left(16);
        $v3 ^= $v2;
        $v0 = $v0.wrapping_add($v3);
        $v3 = $v3.rotate_left(21);
        $v3 ^= $v0;
        $v2 = $v2.wrapping_add($v1);
        $v1 = $v1.rotate_left(17);
        $v1 ^= $v2;
        $v2 = $v2.rotate_left(32);
    };
}

fn siphash24(data: &[u8]) -> u64 {
    let (k0, k1) = siphash_key();
    let mut v0 = k0 ^ 0x736f6d6570736575u64;
    let mut v1 = k1 ^ 0x646f72616e646f6du64;
    let mut v2 = k0 ^ 0x6c7967656e657261u64;
    let mut v3 = k1 ^ 0x7465646279746573u64;

    let len = data.len();
    let blocks = len / 8;
    for i in 0..blocks {
        let b = &data[i * 8..];
        let m = u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]);
        v3 ^= m;
        sipround!(v0, v1, v2, v3);
        sipround!(v0, v1, v2, v3);
        v0 ^= m;
    }

    let rem = len % 8;
    let mut last = ((len as u64) << 56) & 0xff00000000000000u64;
    let base = blocks * 8;
    for i in (0..rem).rev() {
        last |= (data[base + i] as u64) << (i * 8);
    }
    v3 ^= last;
    sipround!(v0, v1, v2, v3);
    sipround!(v0, v1, v2, v3);
    v0 ^= last;

    v2 ^= 0xff;
    sipround!(v0, v1, v2, v3);
    sipround!(v0, v1, v2, v3);
    sipround!(v0, v1, v2, v3);
    sipround!(v0, v1, v2, v3);
    v0 ^ v1 ^ v2 ^ v3
}

/// Hash an i64 value (for int/bool/float keys).
#[no_mangle]
pub extern "C" fn ynz_siphash_i64(value: i64) -> u64 {
    siphash24(&value.to_le_bytes())
}

/// Hash a null-terminated string key.
///
/// # Safety
/// `ptr` must be a non-null pointer to a valid null-terminated byte string.
#[no_mangle]
pub unsafe extern "C" fn ynz_siphash_str(ptr: *const u8) -> u64 {
    let mut len = 0;
    while *ptr.add(len) != 0 {
        len += 1;
    }
    siphash24(std::slice::from_raw_parts(ptr, len))
}

// ── Swiss Tables map runtime (M5 P4b; by-value elem_size ABI since v0.3-M5 P3) ──
//
// Open-addressing hash map. Each slot has:
//   1 byte control: 0x80 = empty, 0xFE = deleted, low 7 bits of hash = present.
//   `key_size` bytes key: 8 (stored as i64 — int/bool/float by value, string/ptr as i64 cast), or 16
//   for a decimal128 `number` key, held INLINE (a key that pointed into the producing frame read a
//   dead frame once that returned). A decimal key is hashed and compared as its 16 stored BYTES,
//   nothing more: the same value in the same scale is one key, while `1.0` and `1.00` are two (a
//   key is not normalized: that is a hashing semantic the storage does not need).
//   `elem_size` bytes value, stored BY VALUE inline in one contiguous `vals`
//   buffer of `elem_size`-byte cells (mirrors the array ABI 1:1 — no twin):
//     - non-shape values: elem_size = 8 (i64 bits by value, or stable pointer bits),
//     - shape values: elem_size = the shape's LLVM ABI byte size; the value's
//       struct bytes live inline in the buffer (the map OWNS them — no heap-cell
//       indirection, no re-set-over-key leak, no dangling stack element pointers).
//
// Insertion order is tracked in a separate buffer for deterministic for-loop iteration.
// All five buffers (header/ctrl/keys/vals/order) route through `ynz_alloc`/`ynz_free`
// so the alloc counter (`YNZ_ALLOC_COUNTER_OUTPUT`, E8 leak-parity gate) SEES every
// map allocation: +5 counted allocs per live map, balanced in `ynz_map_drop`.
// Growth is alloc-new + copy + free-old — never `realloc`, which is invisible to
// the counter (FRAGO 005).

const CTRL_EMPTY: u8 = 0x80;
const CTRL_DELETED: u8 = 0xFE;

#[repr(C)]
pub struct YnzMap {
    ctrl: *mut u8,
    keys: *mut i64,
    vals: *mut u8,
    insert_order: *mut i64,
    count: i64,
    capacity: i64,
    order_cap: i64,
    elem_size: i64,
    /// Bytes of one key: [`INT_KEY_SIZE`] (an int, bool, float or string pointer) or
    /// [`DECIMAL_KEY_SIZE`] (a decimal128 held inline). It sizes `keys` and `insert_order`.
    key_size: i64,
    deleted_slots: i64,
}

/// Bytes of an i64 map key (an int, bool or float by value, a string by pointer).
const INT_KEY_SIZE: i64 = 8;

/// Bytes of a decimal128 `number` map key, held inline.
const DECIMAL_KEY_SIZE: i64 = 16;

/// THE value-slot address derivation: `vals + idx * elem_size`. Every read and
/// write of a value cell against the map's OWN `vals` field routes through this
/// one helper (authoritative-derivation — no second derivation of the
/// value-slot address against the map's own `vals` field). `map_grow`
/// computes raw destination addresses into a NEW, not-yet-installed
/// `vals` buffer during growth — that's a different field, not a second
/// derivation of this one, and `val_slot` can't address a buffer that isn't
/// installed on the map yet.
unsafe fn val_slot(map: *const YnzMap, idx: usize) -> *mut u8 {
    (*map).vals.add(idx * (*map).elem_size as usize)
}

/// The address of key slot `slot_index` of a map of decimal128 keys: `keys + slot_index * 16`. Only a map made
/// by [`ynz_map_new_decimal_keys`] has such slots; int and string maps index `keys` as i64.
unsafe fn decimal_key_slot(map: *const YnzMap, slot_index: usize) -> *mut u8 {
    ((*map).keys as *mut u8).add(slot_index * DECIMAL_KEY_SIZE as usize)
}

/// The address of position `position` of a decimal-keyed map's insertion-order buffer.
unsafe fn decimal_order_slot(map: *const YnzMap, position: usize) -> *mut u8 {
    ((*map).insert_order as *mut u8).add(position * DECIMAL_KEY_SIZE as usize)
}

unsafe fn map_alloc(capacity: i64, elem_size: i64, key_size: i64) -> *mut YnzMap {
    // ynz_alloc aborts on OOM (Yinz programs cannot recover from OOM), so no null
    // checks are needed; routing through it keeps all five buffers visible to the
    // alloc counter (E8).
    let hdr = ynz_alloc(std::mem::size_of::<YnzMap>()) as *mut YnzMap;
    let ctrl = ynz_alloc(capacity as usize);
    let keys = ynz_alloc((capacity * key_size) as usize) as *mut i64;
    let vals = ynz_alloc((capacity * elem_size) as usize);
    let order_cap: i64 = INITIAL_ORDER_CAP;
    let order = ynz_alloc((order_cap * key_size) as usize) as *mut i64;
    std::ptr::write_bytes(ctrl, CTRL_EMPTY, capacity as usize);
    *hdr = YnzMap {
        ctrl,
        keys,
        vals,
        insert_order: order,
        count: 0,
        capacity,
        order_cap,
        elem_size,
        key_size,
        deleted_slots: 0,
    };
    hdr
}

/// Allocate a new empty map of `elem_size`-byte values with initial capacity
/// [`INITIAL_MAP_CAPACITY`].
///
/// Aborts on `elem_size <= 0` — the compiler always passes the value type's real
/// ABI size (≥ 1); anything else is a codegen bug, not a recoverable state.
///
/// # Safety
/// The returned pointer is valid and must be freed with [`ynz_map_drop`].
#[no_mangle]
pub unsafe extern "C" fn ynz_map_new(elem_size: i64) -> *mut YnzMap {
    check_map_elem_size(elem_size);
    map_alloc(INITIAL_MAP_CAPACITY, elem_size, INT_KEY_SIZE)
}

/// Allocate a new empty map of `elem_size`-byte values keyed by decimal128 `number`s, each key
/// held inline (16 bytes). Use it with [`ynz_map_set_decimal`], [`ynz_map_get_decimal`] and
/// [`ynz_map_iter_get_decimal`] only; the i64 and string entry points would read a 16-byte key as 8.
/// Same abort and ownership contract as [`ynz_map_new`]; [`ynz_map_drop`] and [`ynz_map_clone`]
/// read the key size from the map, and a number key owns nothing to release.
///
/// # Safety
/// The returned pointer is valid and must be freed with [`ynz_map_drop`].
#[no_mangle]
pub unsafe extern "C" fn ynz_map_new_decimal_keys(elem_size: i64) -> *mut YnzMap {
    check_map_elem_size(elem_size);
    map_alloc(INITIAL_MAP_CAPACITY, elem_size, DECIMAL_KEY_SIZE)
}

/// Aborts on `elem_size <= 0`: the compiler always passes the value type's real ABI size (>= 1).
fn check_map_elem_size(elem_size: i64) {
    if elem_size <= 0 {
        eprintln!(
            "INTERNAL ERROR: Map created with a non-positive element size \
                  ({elem_size}). This is a compiler bug — please file an issue at \
                  https://github.com/yinz-lang/yinz/issues with the source file attached."
        );
        std::process::abort();
    }
}

/// THE bucket-math derivation shared by `find_slot` and `find_slot_str`: the h2
/// control byte and starting probe index, both derived from the same hash under
/// the same capacity. Authoritative-derivation choke point (per
/// `.claude/rules/authoritative-derivation.md`) — both probes call this ONE
/// helper instead of hand-duplicating the `hash & 0x7f` / `(hash >> 7) & (cap-1)`
/// arithmetic, so the two probes can never silently drift apart.
#[inline(always)]
fn h2_and_start(hash: u64, cap: usize) -> (u8, usize) {
    let h2 = (hash & 0x7f) as u8;
    let start = (hash >> 7) as usize & (cap - 1);
    (h2, start)
}

unsafe fn find_slot(map: *const YnzMap, hash: u64, key: i64) -> Option<usize> {
    let cap = (*map).capacity as usize;
    let (h2, start) = h2_and_start(hash, cap);
    let mut idx = start;
    loop {
        let ctrl = *(*map).ctrl.add(idx);
        if ctrl == CTRL_EMPTY {
            return None;
        }
        if ctrl == h2 && *(*map).keys.add(idx) == key {
            return Some(idx);
        }
        idx = (idx + 1) & (cap - 1);
        if idx == start {
            return None;
        }
    }
}

/// THE string-key slot probe: hash-bucket probing with CONTENT equality
/// (`cstr_eq_raw`) at candidate slots. Mirrors `find_slot`'s structure exactly —
/// same h2 filter, same wraparound, same `CTRL_EMPTY` termination — differing only
/// in the key comparison (stored pointers compared by string content, since equal
/// content always produces an equal `ynz_siphash_str` hash and therefore an equal
/// h2). Every string-key lookup (`ynz_map_get_str`, `ynz_map_set_str`'s overwrite
/// check, `ynz_map_iter_get_str`) routes through this one helper — no second scan
/// (authoritative-derivation).
///
/// Time: O(1) expected, O(cap) worst case. Space: O(1).
unsafe fn find_slot_str(map: *const YnzMap, hash: u64, key: *const u8) -> Option<usize> {
    let cap = (*map).capacity as usize;
    let (h2, start) = h2_and_start(hash, cap);
    let mut idx = start;
    loop {
        let ctrl = *(*map).ctrl.add(idx);
        if ctrl == CTRL_EMPTY {
            return None;
        }
        if ctrl == h2 && cstr_eq_raw(*(*map).keys.add(idx) as *const u8, key) {
            return Some(idx);
        }
        idx = (idx + 1) & (cap - 1);
        if idx == start {
            return None;
        }
    }
}

/// The decimal128 bits stored at `key`, 16 bytes of a key slot or of a caller's number.
unsafe fn decimal_key_bits(key: *const u8) -> u128 {
    u128::from_ne_bytes(std::ptr::read_unaligned(key as *const [u8; 16]))
}

/// The hash of a decimal128 key: SipHash-2-4 of its 16 stored bytes. Two keys hash alike exactly
/// when [`find_slot_decimal`] holds them equal (the same 16 bytes). The one hash every decimal-key
/// probe, growth and lookup uses.
///
/// O(1) time, O(1) space.
fn decimal_key_hash(bits: u128) -> u64 {
    siphash24(&bits.to_ne_bytes())
}

/// THE decimal-key slot probe: the same bucket walk as `find_slot` and `find_slot_str`, comparing
/// the 16 stored bytes of a candidate slot with the 16 bytes of `key`. A bit comparison is all the
/// inline storage needs; the bytes are not normalized, so `1.0` and `1.00` are two keys. Every
/// decimal-key lookup (`ynz_map_get_decimal`, `ynz_map_set_decimal`'s overwrite check,
/// `ynz_map_iter_get_decimal`) routes through this one helper.
///
/// Time: O(1) expected, O(cap) worst case. Space: O(1).
unsafe fn find_slot_decimal(map: *const YnzMap, hash: u64, key: *const u8) -> Option<usize> {
    let cap = (*map).capacity as usize;
    let (h2, start) = h2_and_start(hash, cap);
    let wanted = decimal_key_bits(key);
    let mut slot_index = start;
    loop {
        let ctrl = *(*map).ctrl.add(slot_index);
        if ctrl == CTRL_EMPTY {
            return None;
        }
        if ctrl == h2 && decimal_key_bits(decimal_key_slot(map, slot_index)) == wanted {
            return Some(slot_index);
        }
        slot_index = (slot_index + 1) & (cap - 1);
        if slot_index == start {
            return None;
        }
    }
}

unsafe fn map_needs_growth(map: *const YnzMap) -> bool {
    ((*map).count + (*map).deleted_slots) * 4 >= (*map).capacity * 3
}

unsafe fn find_insert_slot(map: *mut YnzMap, hash: u64) -> usize {
    let cap = (*map).capacity as usize;
    let (_h2, mut idx) = h2_and_start(hash, cap);
    let mut probes = 0usize;
    loop {
        let ctrl = *(*map).ctrl.add(idx);
        if ctrl == CTRL_EMPTY {
            return idx;
        }
        if ctrl == CTRL_DELETED {
            (*map).deleted_slots -= 1;
            return idx;
        }
        probes += 1;
        if probes >= cap {
            eprintln!(
                "RUNTIME ERROR: Map full and unable to grow. \
                      This should be impossible — please file a compiler bug with \
                      the program that triggered it."
            );
            std::process::abort();
        }
        idx = (idx + 1) & (cap - 1);
    }
}

/// How a map hashes one of its stored keys while rehashing: the key's bytes in, the hash out.
type KeyHash = unsafe fn(key: *const u8) -> u64;

unsafe fn hash_stored_int_key(key: *const u8) -> u64 {
    ynz_siphash_i64(std::ptr::read_unaligned(key as *const i64))
}

unsafe fn hash_stored_str_key(key: *const u8) -> u64 {
    // The slot holds the string's address as an `i64` (`ynz_map_set_str` writes `key as i64`), so
    // it is read back as an `i64` and cast, as `find_slot_str` does. Reading the same bytes as a
    // pointer would give a pointer that carries no provenance, and hashing it is undefined
    // behavior (Miri: "dangling pointer (it has no provenance)").
    ynz_siphash_str(std::ptr::read_unaligned(key as *const i64) as *const u8)
}

unsafe fn hash_stored_decimal_key(key: *const u8) -> u64 {
    decimal_key_hash(decimal_key_bits(key))
}

/// Grow a map to ×2 capacity: THE one growth for int, string and decimal keys, which differ
/// only in how a stored key is hashed (`hash_key`) and in `key_size` (read from the map).
///
/// # Side effects
///
/// - Allocates three new arrays (ctrl, keys, vals) of `2 × capacity` slots each
///   (keys cells are `key_size` bytes, vals cells `elem_size` bytes), all via counted `ynz_alloc`.
/// - Rehashes all live entries into the new arrays (key and value cells memcpy'd whole; a string
///   key's POINTER is preserved — the map stores pointers, not copies).
/// - Frees the old ctrl, keys, and vals arrays via counted `ynz_free` with their
///   true old byte sizes (ctrl = cap, keys = cap*key_size, vals = cap*elem_size).
/// - Updates `map.ctrl`, `map.keys`, `map.vals`, and `map.capacity` in place.
///   Any previously obtained raw pointers into these arrays are INVALIDATED.
///   The `insert_order` / `order_cap` / `count` / `elem_size` fields are NOT modified.
/// - Aborts the process on OOM inside `ynz_alloc` (Yinz programs cannot recover).
///
/// # Growth trigger
///
/// Called by `ynz_map_set*` when `count * 4 >= capacity * 3` (75% load factor).
///
/// O(capacity) time and space.
unsafe fn map_grow(map: *mut YnzMap, hash_key: KeyHash) {
    let old_cap = (*map).capacity;
    let elem_size = (*map).elem_size;
    let key_size = (*map).key_size as usize;
    let new_cap = old_cap * 2;
    let new_ctrl = ynz_alloc(new_cap as usize);
    let new_keys = ynz_alloc((new_cap as usize) * key_size);
    let new_vals = ynz_alloc((new_cap * elem_size) as usize);
    std::ptr::write_bytes(new_ctrl, CTRL_EMPTY, new_cap as usize);

    let old_keys = (*map).keys as *mut u8;
    for i in 0..old_cap as usize {
        let ctrl = *(*map).ctrl.add(i);
        if ctrl == CTRL_EMPTY || ctrl == CTRL_DELETED {
            continue;
        }
        let old_key = old_keys.add(i * key_size);
        let hash = hash_key(old_key);
        let (h2, mut slot_index) = h2_and_start(hash, new_cap as usize);
        while *new_ctrl.add(slot_index) != CTRL_EMPTY {
            slot_index = (slot_index + 1) & (new_cap as usize - 1);
        }
        *new_ctrl.add(slot_index) = h2;
        std::ptr::copy_nonoverlapping(old_key, new_keys.add(slot_index * key_size), key_size);
        std::ptr::copy_nonoverlapping(
            val_slot(map, i),
            new_vals.add(slot_index * elem_size as usize),
            elem_size as usize,
        );
    }

    ynz_free((*map).ctrl, old_cap as usize);
    ynz_free(old_keys, (old_cap as usize) * key_size);
    ynz_free((*map).vals, (old_cap * elem_size) as usize);
    (*map).ctrl = new_ctrl;
    (*map).keys = new_keys as *mut i64;
    (*map).vals = new_vals;
    (*map).capacity = new_cap;
    (*map).deleted_slots = 0;
}

/// Record `key` (`key_size` bytes) as the newest entry of the insertion-order buffer, growing the
/// buffer when full. Call it BEFORE `count` is incremented.
unsafe fn order_push(map: *mut YnzMap, key: *const u8) {
    let key_size = (*map).key_size as usize;
    if (*map).count >= (*map).order_cap {
        let old_cap = (*map).order_cap;
        let new_cap = old_cap * 2;
        // Counted growth path: alloc-new + copy + free-old. NOT realloc — the alloc
        // counter instruments ynz_alloc/ynz_free only, and a raw realloc would make
        // E8's parity accounting blind to the grown buffer (FRAGO 005).
        let new_order = ynz_alloc((new_cap as usize) * key_size);
        std::ptr::copy_nonoverlapping(
            (*map).insert_order as *const u8,
            new_order,
            (*map).count as usize * key_size,
        );
        ynz_free(
            (*map).insert_order as *mut u8,
            (old_cap as usize) * key_size,
        );
        (*map).insert_order = new_order as *mut i64;
        (*map).order_cap = new_cap;
    }
    std::ptr::copy_nonoverlapping(
        key,
        ((*map).insert_order as *mut u8).add((*map).count as usize * key_size),
        key_size,
    );
}

unsafe fn cstr_eq_raw(a: *const u8, b: *const u8) -> bool {
    let mut i = 0;
    loop {
        let ca = *a.add(i);
        let cb = *b.add(i);
        if ca != cb {
            return false;
        }
        if ca == 0 {
            return true;
        }
        i += 1;
    }
}

/// Get a value by i64 key: copies `elem_size` bytes into `out` and returns 1 on
/// hit; zeroes `out` and returns 0 on miss.
///
/// The has-flag is the RETURN VALUE (not part of an out-struct) because the value
/// width varies per map — a fixed `[i64; 2]` envelope cannot carry a variable-width
/// value. Codegen re-packs `{flag, value}` maybe envelopes at its choke point. A
/// miss zeroes `out` so an unconditionally-loaded staging value is a deterministic
/// 0, matching `ynz_array_get`'s contract.
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
/// - `out` must be a writable pointer valid for `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_get(map: *const YnzMap, key: i64, out: *mut u8) -> i64 {
    let elem_size = (*map).elem_size;
    let hash = ynz_siphash_i64(key);
    match find_slot(map, hash, key) {
        Some(idx) => {
            std::ptr::copy_nonoverlapping(val_slot(map, idx), out, elem_size as usize);
            1
        }
        None => {
            std::ptr::write_bytes(out, 0, elem_size as usize);
            0
        }
    }
}

/// Get a value by string key (pointer to null-terminated bytes): copies `elem_size`
/// bytes into `out` and returns 1 on hit; zeroes `out` and returns 0 on miss.
/// Same flag-return contract as [`ynz_map_get`].
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
/// - `key` must be a non-null pointer to a valid null-terminated byte string.
/// - `out` must be a writable pointer valid for `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_get_str(map: *const YnzMap, key: *const u8, out: *mut u8) -> i64 {
    let elem_size = (*map).elem_size;
    let hash = ynz_siphash_str(key);
    match find_slot_str(map, hash, key) {
        Some(idx) => {
            std::ptr::copy_nonoverlapping(val_slot(map, idx), out, elem_size as usize);
            1
        }
        None => {
            std::ptr::write_bytes(out, 0, elem_size as usize);
            0
        }
    }
}

unsafe fn blank_value_slot(map: *const YnzMap, slot: Option<usize>) {
    if let Some(slot_index) = slot {
        std::ptr::write_bytes(val_slot(map, slot_index), 0, (*map).elem_size as usize);
    }
}

#[no_mangle]
unsafe extern "C" fn ynz_map_blank_value(map: *mut YnzMap, key: i64) {
    let hash = ynz_siphash_i64(key);
    blank_value_slot(map, find_slot(map, hash, key));
}

#[no_mangle]
unsafe extern "C" fn ynz_map_blank_value_str(map: *mut YnzMap, key: *const u8) {
    let hash = ynz_siphash_str(key);
    blank_value_slot(map, find_slot_str(map, hash, key));
}

#[no_mangle]
unsafe extern "C" fn ynz_map_blank_value_decimal(map: *mut YnzMap, key: *const u8) {
    let hash = decimal_key_hash(decimal_key_bits(key));
    blank_value_slot(map, find_slot_decimal(map, hash, key));
}

/// Release the value a `set` is about to overwrite at slot `idx`, with the glue for the value type
/// (none when the value owns nothing). The map owns its values, so the replaced one has no other
/// holder.
unsafe fn release_replaced_value(
    map: *const YnzMap,
    idx: usize,
    value_glue: Option<ReleaseGlue>,
    values_inline: i32,
) {
    if let Some(glue) = value_glue {
        glue(item_argument(val_slot(map, idx), values_inline));
    }
}

/// Set a key-value pair with an i64 key: copies `elem_size` bytes from `src` into
/// the value cell (overwrite on hit, insert on miss).
///
/// The bytes are copied BEFORE this call returns — `src` may point at a stack
/// staging slot or struct alloca that dies immediately afterwards; the map never
/// retains the source pointer.
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
/// - `src` must be valid for `elem_size` bytes.
/// - May grow the map (×2 capacity at 75% load factor), invalidating any previously
///   obtained slot pointers into the map's internal arrays.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_set(
    map: *mut YnzMap,
    key: i64,
    src: *const u8,
    value_glue: Option<ReleaseGlue>,
    values_inline: i32,
) {
    if map_needs_growth(map) {
        map_grow(map, hash_stored_int_key);
    }
    let elem_size = (*map).elem_size;
    let hash = ynz_siphash_i64(key);
    if let Some(idx) = find_slot(map, hash, key) {
        release_replaced_value(map, idx, value_glue, values_inline);
        std::ptr::copy_nonoverlapping(src, val_slot(map, idx), elem_size as usize);
        return;
    }
    let (h2, _) = h2_and_start(hash, (*map).capacity as usize);
    let idx = find_insert_slot(map, hash);
    *(*map).ctrl.add(idx) = h2;
    *(*map).keys.add(idx) = key;
    std::ptr::copy_nonoverlapping(src, val_slot(map, idx), elem_size as usize);
    order_push(map, &key as *const i64 as *const u8);
    (*map).count += 1;
}

/// Set a key-value pair with a string key (pointer to null-terminated bytes):
/// copies `elem_size` bytes from `src` into the value cell (overwrite on hit,
/// insert on miss). Same copy-before-return contract as [`ynz_map_set`].
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
/// - `key` must be a non-null pointer to a valid null-terminated byte string that
///   remains valid for the lifetime of the map (the map stores the pointer, not a copy of the
///   bytes: codegen hands it a string the map owns, an owned copy of a borrowed key or a moved
///   fresh one, `IMP-strings.md` "Storing a string").
/// - `src` must be valid for `elem_size` bytes.
/// - May grow the map (×2 capacity at 75% load factor), invalidating any previously
///   obtained slot pointers into the map's internal arrays.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_set_str(
    map: *mut YnzMap,
    key: *const u8,
    src: *const u8,
    key_glue: Option<ReleaseGlue>,
    value_glue: Option<ReleaseGlue>,
    values_inline: i32,
) {
    if map_needs_growth(map) {
        map_grow(map, hash_stored_str_key);
    }
    let elem_size = (*map).elem_size;
    let hash = ynz_siphash_str(key);
    if let Some(idx) = find_slot_str(map, hash, key) {
        // The map keeps the key it already owns; the one handed in is the caller's to free, and
        // is released here unless it IS the stored one (a read of the map's own key).
        if let Some(glue) = key_glue {
            if *(*map).keys.add(idx) as *const u8 != key {
                glue(key as *mut u8);
            }
        }
        release_replaced_value(map, idx, value_glue, values_inline);
        std::ptr::copy_nonoverlapping(src, val_slot(map, idx), elem_size as usize);
        return;
    }
    let (h2, _) = h2_and_start(hash, (*map).capacity as usize);
    let idx = find_insert_slot(map, hash);
    *(*map).ctrl.add(idx) = h2;
    *(*map).keys.add(idx) = key as i64;
    std::ptr::copy_nonoverlapping(src, val_slot(map, idx), elem_size as usize);
    order_push(map, &(key as i64) as *const i64 as *const u8);
    (*map).count += 1;
}

/// Get a value by decimal128 key (a pointer to the number's 16 bytes): copies `elem_size` bytes
/// into `out` and returns 1 on hit; zeroes `out` and returns 0 on miss. The key matches when its
/// 16 bytes equal the stored ones, so `2.50` does not find the entry stored under `2.5`. Same
/// flag-return contract as [`ynz_map_get`]; a map holds `has` as this flag too.
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new_decimal_keys` and not yet freed.
/// - `key` must be valid for 16 bytes (the runtime reads them before returning).
/// - `out` must be a writable pointer valid for `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_get_decimal(
    map: *const YnzMap,
    key: *const u8,
    out: *mut u8,
) -> i64 {
    let elem_size = (*map).elem_size;
    let hash = decimal_key_hash(decimal_key_bits(key));
    match find_slot_decimal(map, hash, key) {
        Some(slot_index) => {
            std::ptr::copy_nonoverlapping(val_slot(map, slot_index), out, elem_size as usize);
            1
        }
        None => {
            std::ptr::write_bytes(out, 0, elem_size as usize);
            0
        }
    }
}

/// Set a key-value pair with a decimal128 key (a pointer to the number's 16 bytes): copies the 16
/// key bytes and `elem_size` value bytes out of `key` and `src` BEFORE returning (overwrite on a
/// hit, insert on a miss), so both may point at stack slots that die at once. A hit is a key whose
/// 16 bytes equal the stored ones (`2.5` and `2.50` are two keys); it keeps the stored key and
/// replaces only the value, as `ynz_map_set_str` keeps its stored key. Same value-glue contract as
/// [`ynz_map_set`]; a number key owns nothing to release.
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new_decimal_keys` and not yet freed.
/// - `key` must be valid for 16 bytes; `src` must be valid for `elem_size` bytes.
/// - May grow the map (×2 capacity at 75% load factor), invalidating any previously
///   obtained slot pointers into the map's internal arrays.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_set_decimal(
    map: *mut YnzMap,
    key: *const u8,
    src: *const u8,
    value_glue: Option<ReleaseGlue>,
    values_inline: i32,
) {
    if map_needs_growth(map) {
        map_grow(map, hash_stored_decimal_key);
    }
    let elem_size = (*map).elem_size;
    let hash = decimal_key_hash(decimal_key_bits(key));
    if let Some(slot_index) = find_slot_decimal(map, hash, key) {
        release_replaced_value(map, slot_index, value_glue, values_inline);
        std::ptr::copy_nonoverlapping(src, val_slot(map, slot_index), elem_size as usize);
        return;
    }
    let (h2, _) = h2_and_start(hash, (*map).capacity as usize);
    let slot_index = find_insert_slot(map, hash);
    *(*map).ctrl.add(slot_index) = h2;
    std::ptr::copy_nonoverlapping(
        key,
        decimal_key_slot(map, slot_index),
        DECIMAL_KEY_SIZE as usize,
    );
    std::ptr::copy_nonoverlapping(src, val_slot(map, slot_index), elem_size as usize);
    order_push(map, key);
    (*map).count += 1;
}

/// Get the entry at insertion-order position `position` of a decimal-keyed map: copies the 16 key
/// bytes into `key_out`, `elem_size` value bytes into `val_out`, and returns the has-flag (1 on
/// success; 0 on out of range, with `key_out` and `val_out` zeroed).
///
/// The slot lookup DELEGATES to `find_slot_decimal`, like `ynz_map_iter_get_str` to its probe: a key
/// is stored once, so the recorded key finds its own slot.
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new_decimal_keys` and not yet freed.
/// - `key_out` must be writable for 16 bytes; `val_out` must be writable for `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_iter_get_decimal(
    map: *const YnzMap,
    position: i64,
    key_out: *mut u8,
    val_out: *mut u8,
) -> i64 {
    let elem_size = (*map).elem_size as usize;
    if position < 0 || position >= (*map).count {
        std::ptr::write_bytes(key_out, 0, DECIMAL_KEY_SIZE as usize);
        std::ptr::write_bytes(val_out, 0, elem_size);
        return 0;
    }
    let recorded_key = decimal_order_slot(map, position as usize);
    std::ptr::copy_nonoverlapping(recorded_key, key_out, DECIMAL_KEY_SIZE as usize);
    ynz_map_get_decimal(map, key_out, val_out)
}

unsafe fn map_unlink_slot(
    map: *mut YnzMap,
    slot_index: usize,
    same_key: unsafe fn(*const u8, *const u8) -> bool,
) {
    let key_size = (*map).key_size as usize;
    let order = (*map).insert_order as *mut u8;
    let stored_key = ((*map).keys as *const u8).add(slot_index * key_size);
    let count = (*map).count as usize;
    let mut position = 0;
    while position < count && !same_key(order.add(position * key_size), stored_key) {
        position += 1;
    }
    if position < count {
        std::ptr::copy(
            order.add((position + 1) * key_size),
            order.add(position * key_size),
            (count - position - 1) * key_size,
        );
    }
    let capacity = (*map).capacity as usize;
    let next_is_empty = *(*map).ctrl.add((slot_index + 1) & (capacity - 1)) == CTRL_EMPTY;
    if next_is_empty {
        *(*map).ctrl.add(slot_index) = CTRL_EMPTY;
    } else {
        *(*map).ctrl.add(slot_index) = CTRL_DELETED;
        (*map).deleted_slots += 1;
    }
    (*map).count -= 1;
}

unsafe fn stored_keys_are_equal(left: *const u8, right: *const u8) -> bool {
    std::ptr::read_unaligned(left as *const i64) == std::ptr::read_unaligned(right as *const i64)
}

unsafe fn stored_decimal_keys_are_equal(left: *const u8, right: *const u8) -> bool {
    decimal_key_bits(left) == decimal_key_bits(right)
}

#[no_mangle]
unsafe extern "C" fn ynz_map_remove(map: *mut YnzMap, key: i64, out: *mut u8) -> i64 {
    let hash = ynz_siphash_i64(key);
    match find_slot(map, hash, key) {
        Some(slot_index) => {
            std::ptr::copy_nonoverlapping(
                val_slot(map, slot_index),
                out,
                (*map).elem_size as usize,
            );
            map_unlink_slot(map, slot_index, stored_keys_are_equal);
            1
        }
        None => {
            std::ptr::write_bytes(out, 0, (*map).elem_size as usize);
            0
        }
    }
}

#[no_mangle]
unsafe extern "C" fn ynz_map_remove_str(
    map: *mut YnzMap,
    key: *const u8,
    out: *mut u8,
    key_glue: Option<ReleaseGlue>,
) -> i64 {
    let hash = ynz_siphash_str(key);
    match find_slot_str(map, hash, key) {
        Some(slot_index) => {
            std::ptr::copy_nonoverlapping(
                val_slot(map, slot_index),
                out,
                (*map).elem_size as usize,
            );
            let stored_key = *(*map).keys.add(slot_index) as *mut u8;
            map_unlink_slot(map, slot_index, stored_keys_are_equal);
            if let Some(glue) = key_glue {
                glue(stored_key);
            }
            1
        }
        None => {
            std::ptr::write_bytes(out, 0, (*map).elem_size as usize);
            0
        }
    }
}

#[no_mangle]
unsafe extern "C" fn ynz_map_remove_decimal(map: *mut YnzMap, key: *const u8, out: *mut u8) -> i64 {
    let hash = decimal_key_hash(decimal_key_bits(key));
    match find_slot_decimal(map, hash, key) {
        Some(slot_index) => {
            std::ptr::copy_nonoverlapping(
                val_slot(map, slot_index),
                out,
                (*map).elem_size as usize,
            );
            map_unlink_slot(map, slot_index, stored_decimal_keys_are_equal);
            1
        }
        None => {
            std::ptr::write_bytes(out, 0, (*map).elem_size as usize);
            0
        }
    }
}

/// Return the number of key-value pairs.
///
/// # Safety
/// `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_count(map: *const YnzMap) -> i64 {
    (*map).count
}

/// Check if an i64 key exists. Returns 1 if found, 0 otherwise.
///
/// # Safety
/// `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_has(map: *const YnzMap, key: i64) -> i64 {
    let hash = ynz_siphash_i64(key);
    match find_slot(map, hash, key) {
        Some(_) => 1,
        None => 0,
    }
}

/// Get the entry at insertion-order position `pos`: writes the key into `key_out`,
/// copies `elem_size` value bytes into `val_out`, and returns the has-flag (1 on
/// success; 0 on OOB with `*key_out = 0` and `val_out` zeroed).
///
/// The value lookup DELEGATES to [`ynz_map_get`] — one slot-scan choke point, no
/// second derivation of the find logic.
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
/// - `key_out` must point to a writable i64; `val_out` must be a writable pointer
///   valid for `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_iter_get(
    map: *const YnzMap,
    pos: i64,
    key_out: *mut i64,
    val_out: *mut u8,
) -> i64 {
    if pos < 0 || pos >= (*map).count {
        *key_out = 0;
        std::ptr::write_bytes(val_out, 0, (*map).elem_size as usize);
        return 0;
    }
    let key = *(*map).insert_order.add(pos as usize);
    let flag = ynz_map_get(map, key, val_out);
    *key_out = key;
    flag
}

/// Get the entry at insertion-order position `pos` for string-keyed maps: writes
/// the key POINTER (cast to i64) into `key_out`, copies `elem_size` value bytes
/// into `val_out`, and returns the has-flag.
///
/// The slot lookup DELEGATES to `find_slot_str` (one string-key probe choke
/// point, no second derivation of the scan logic — same contract as
/// `ynz_map_iter_get`'s delegation to `ynz_map_get`). Content-hash probing finds
/// the same slot the recorded pointer lives in: `ynz_map_set_str` deduplicates by
/// content, so exactly one slot holds this key's content — the one whose pointer
/// the insertion-order buffer recorded.
///
/// (Deliberately supersedes the 2026-07-03 "do NOT switch to cstr_eq_raw" guard —
/// that directive was scoped to the full-scan world where pointer-identity was
/// load-bearing; content-dedup on insert now guarantees slot uniqueness, locked
/// by tests/map_str_hash_probe.rs.)
///
/// # Safety
/// - `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
/// - `key_out` must point to a writable i64; `val_out` must be a writable pointer
///   valid for `elem_size` bytes.
/// - The key written into `*key_out` is a pointer cast to i64; callers must cast
///   it back to `*const u8` before dereferencing.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_iter_get_str(
    map: *const YnzMap,
    pos: i64,
    key_out: *mut i64,
    val_out: *mut u8,
) -> i64 {
    let elem_size = (*map).elem_size;
    if pos < 0 || pos >= (*map).count {
        *key_out = 0;
        std::ptr::write_bytes(val_out, 0, elem_size as usize);
        return 0;
    }
    let key_ptr = *(*map).insert_order.add(pos as usize);
    let key = key_ptr as *const u8;
    let hash = ynz_siphash_str(key);
    match find_slot_str(map, hash, key) {
        Some(idx) => {
            std::ptr::copy_nonoverlapping(val_slot(map, idx), val_out, elem_size as usize);
            *key_out = key_ptr;
            1
        }
        None => {
            *key_out = 0;
            std::ptr::write_bytes(val_out, 0, elem_size as usize);
            0
        }
    }
}

/// Free all memory associated with the map: five counted `ynz_free` calls with the
/// buffers' true byte sizes, balancing `map_alloc`'s five counted `ynz_alloc`s (E8).
/// Element-blind by design (value cells are freed with the buffer, not per-cell —
/// same D6 contract as `ynz_array_drop`).
///
/// # Safety
/// `map` must be a non-null pointer returned by `ynz_map_new` and not yet freed.
/// After this call, `map` is a dangling pointer and must not be used.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_drop(map: *mut YnzMap) {
    free_map_buffers(map);
    ynz_free(map as *mut u8, std::mem::size_of::<YnzMap>());
}

/// Free one 16-byte decimal128 cell minted by a channel/handle `send` of a `number` (fr12,
/// v0.3-M8 Phase 4 step 3d). A named C-ABI entry so the channel drop-glue table's arms are
/// all function values (`ChannelElemDrop::NumberCell → ynz_number_cell_free`); it performs
/// exactly the counted `ynz_free(ptr, 16)` the bg-arg ladder's `HeapShape { byte_size: 16 }`
/// arm performs for the same cell shape. Compiler-internal glue — registry-invisible
/// (feature-registry carve-out).
///
/// # Safety
/// `cell` must be a live pointer from a counted 16-byte `ynz_alloc` (a `number_to_heap_cell`
/// cell) not yet freed, or null (a no-op, matching the other free entries).
#[no_mangle]
pub unsafe extern "C" fn ynz_number_cell_free(cell: *mut u8) {
    if cell.is_null() {
        return;
    }
    ynz_free(cell, 16);
}

/// One-level deep copy of a map — the `map<K, V>` half of `.copy()` (v0.3-M8 Phase 4 step
/// 3a; Patrick's ruling 2026-09-03). Mirrors [`ynz_array_clone_primitive`]: a fresh header
/// and fresh `ctrl`/`keys`/`vals`/`insert_order` buffers through counted [`ynz_alloc`] (five
/// counted allocs, so the alloc counter's parity gates see the copy exactly as they see a
/// `ynz_map_new`), each byte-copied from `src`, with `count`/`capacity`/`order_cap`/
/// `elem_size` preserved. Pointer-valued cells (a `string` value, a `maybe` cell) copy as
/// pointers — one level, the same D12/D13 stance as arrays.
///
/// Before this entry existed `table.copy()` fell through codegen's `_ => Ok(recv_val)`
/// catch-all and returned `table` itself (FRAGO 014's alias-no-op stub class); the
/// independence lock `v0_3_m8_p4_map_copy_independent.ynz` was committed RED on that stub.
///
/// # Safety
/// `src` must be a valid non-null pointer returned by `ynz_map_new` and not yet dropped.
/// Returns null if `src` is null (caller should treat null as a bug, but this avoids UB).
/// The returned map must be freed with [`ynz_map_drop`].
#[no_mangle]
pub unsafe extern "C" fn ynz_map_clone(src: *mut YnzMap) -> *mut YnzMap {
    if src.is_null() {
        return std::ptr::null_mut();
    }
    let s = &*src;
    let cap = s.capacity as usize;
    let elem_size = s.elem_size as usize;
    let order_cap = s.order_cap as usize;
    let key_size = s.key_size as usize;
    let hdr = ynz_alloc(std::mem::size_of::<YnzMap>()) as *mut YnzMap;
    let ctrl = ynz_alloc(cap);
    let keys = ynz_alloc(cap * key_size) as *mut i64;
    let vals = ynz_alloc(cap * elem_size);
    let order = ynz_alloc(order_cap * key_size) as *mut i64;
    std::ptr::copy_nonoverlapping(s.ctrl, ctrl, cap);
    std::ptr::copy_nonoverlapping(s.keys as *const u8, keys as *mut u8, cap * key_size);
    std::ptr::copy_nonoverlapping(s.vals, vals, cap * elem_size);
    std::ptr::copy_nonoverlapping(
        s.insert_order as *const u8,
        order as *mut u8,
        order_cap * key_size,
    );
    *hdr = YnzMap {
        ctrl,
        keys,
        vals,
        insert_order: order,
        count: s.count,
        capacity: s.capacity,
        order_cap: s.order_cap,
        elem_size: s.elem_size,
        key_size: s.key_size,
        deleted_slots: s.deleted_slots,
    };
    hdr
}

/// Give a just-cloned map strings of its own: replace, in place, every string key (when
/// `clone_keys` is non-zero) and every string value (when `clone_values` is non-zero) of
/// `map` with a fresh copy (`ynz_string_clone`). [`ynz_map_clone`] copies the cells, so a clone
/// of a `map<string, V>` or `map<K, string>` still points at the source's strings, and two
/// maps holding one string would free it twice. The caller passes the flags because the map does
/// not record what its keys and values are.
///
/// A key lives in two places (`keys` and `insert_order`); both get the same copy.
///
/// O(capacity + count) time, one allocation per string copied; O(distinct keys) memory.
///
/// # Safety
/// `map` must be a valid non-null pointer returned by [`ynz_map_clone`] (or `ynz_map_new`), whose
/// keys (when `clone_keys` is set) and values (when `clone_values` is set) are string pointers.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_clone_strings(
    map: *mut YnzMap,
    clone_keys: i32,
    clone_values: i32,
) {
    if map.is_null() {
        return;
    }
    let capacity = (*map).capacity as usize;
    let mut renamed_keys: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    for slot in 0..capacity {
        let control = *(*map).ctrl.add(slot);
        if control == CTRL_EMPTY || control == CTRL_DELETED {
            continue;
        }
        if clone_keys != 0 {
            let old_key = *(*map).keys.add(slot);
            let new_key = ynz_string_clone(old_key as *const u8) as i64;
            *(*map).keys.add(slot) = new_key;
            renamed_keys.insert(old_key, new_key);
        }
        if clone_values != 0 {
            let value_slot = val_slot(map, slot) as *mut *const u8;
            *value_slot = ynz_string_clone(*value_slot);
        }
    }
    if clone_keys != 0 {
        for position in 0..(*map).count as usize {
            let entry = (*map).insert_order.add(position);
            if let Some(new_key) = renamed_keys.get(&*entry) {
                *entry = *new_key;
            }
        }
    }
}

// ── Array runtime (M5 P4a; by-value elem_size ABI since v0.3-M5 P2) ──────────
//
// array<T> is a heap-allocated growable list storing elements BY VALUE, inline in
// one contiguous buffer of `elem_size`-byte cells:
//   - non-shape elements: elem_size = 8 (int/float/bool as i64 bits by value;
//     string/other pointer types as pointer bits — scratch-doc Option A),
//   - decimal128 `number` elements: elem_size = 16, the decimal inline in the cell,
//   - shape elements: elem_size = the shape's LLVM ABI byte size; the element's
//     struct bytes live inline in the buffer (the array OWNS them — no dangling
//     stack/global element pointers, the M3a-guard miscompile class by construction).
// The header struct lives on the heap; the data buffer is a separate allocation.
// Both allocations route through `ynz_alloc`/`ynz_free` so the alloc counter
// (`YNZ_ALLOC_COUNTER_OUTPUT`, E8 leak-parity gate) SEES every array buffer.
// Growth is alloc-new + copy + free-old — never `realloc`, which is invisible
// to the counter (no counted realloc exists; FRAGO 005).

#[repr(C)]
pub struct YnzArray {
    data: *mut u8,
    len: i64,
    cap: i64,
    elem_size: i64,
}

const _: () = assert!(std::mem::offset_of!(YnzArray, data) == 0);
const _: () = assert!(std::mem::offset_of!(YnzArray, len) == 8);

/// Allocate a new empty array of `elem_size`-byte elements with an initial capacity
/// of [`INITIAL_ARRAY_CAPACITY`] elements.
///
/// Aborts on `elem_size <= 0` — the compiler always passes the element type's real
/// ABI size (≥ 1); anything else is a codegen bug, not a recoverable state.
///
/// # Safety
/// Returns a heap pointer. Caller must free with `ynz_array_drop`.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_new(elem_size: i64) -> *mut YnzArray {
    if elem_size <= 0 {
        eprintln!(
            "INTERNAL ERROR: Array created with a non-positive element size \
                  ({elem_size}). This is a compiler bug — please file an issue at \
                  https://github.com/yinz-lang/yinz/issues with the source file attached."
        );
        std::process::abort();
    }
    let cap: i64 = INITIAL_ARRAY_CAPACITY;
    // ynz_alloc aborts on OOM (Yinz programs cannot recover from OOM), so no null
    // check is needed here; routing through it keeps the buffer visible to the
    // alloc counter (E8).
    let data = ynz_alloc((cap * elem_size) as usize);
    let hdr = ynz_alloc(std::mem::size_of::<YnzArray>()) as *mut YnzArray;
    (*hdr) = YnzArray {
        data,
        len: 0,
        cap,
        elem_size,
    };
    hdr
}

/// Allocate a new array with an EXACT compile-time capacity, len pre-set to `cap`.
///
/// The SoA construction path (v0.3-M5 P5, recorded decision D2) sizes the ONE
/// segmented buffer as `cap × elem_size` bytes with `cap` = the compile-time
/// provable element count; codegen scatters every element's fields into the
/// buffer immediately after this call, so `len` starts at `cap` (admitted arrays
/// are growth-free — D3 — and constructed full; `len == cap` holds for the
/// array's whole lifetime). The buffer contents are UNINITIALIZED until the
/// caller's scatter stores complete. Same `YnzArray` header, same element-blind
/// `ynz_array_drop` path as every other array (D6) — this is a sized
/// constructor, not a second representation.
///
/// Aborts on `elem_size <= 0` or `cap <= 0` — the compiler always passes real
/// positive values; anything else is a codegen bug.
///
/// # Safety
/// Returns a heap pointer. Caller must free with `ynz_array_drop`.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_new_sized(elem_size: i64, cap: i64) -> *mut YnzArray {
    if elem_size <= 0 || cap <= 0 {
        eprintln!(
            "INTERNAL ERROR: sized Array created with a non-positive element size \
                  or capacity (elem_size {elem_size}, cap {cap}). This is a compiler \
                  bug — please file an issue at \
                  https://github.com/yinz-lang/yinz/issues with the source file attached."
        );
        std::process::abort();
    }
    // ynz_alloc aborts on OOM; routing through it keeps the buffer visible to the
    // alloc counter (E8), exactly like ynz_array_new.
    let data = ynz_alloc((cap * elem_size) as usize);
    let hdr = ynz_alloc(std::mem::size_of::<YnzArray>()) as *mut YnzArray;
    (*hdr) = YnzArray {
        data,
        len: cap,
        cap,
        elem_size,
    };
    hdr
}

/// Push one element: copies `elem_size` bytes from `src` into the next inline cell.
///
/// The bytes are copied BEFORE this call returns — `src` may point at a stack
/// staging slot or struct alloca that dies immediately afterwards; the array never
/// retains the source pointer.
///
/// Doubles the capacity when full (amortized O(1) push).
///
/// # Safety
/// `arr` must be a non-null pointer returned by `ynz_array_new` and not yet freed.
/// `src` must be valid for `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_push(arr: *mut YnzArray, src: *const u8) {
    let elem_size = (*arr).elem_size;
    if (*arr).len == (*arr).cap {
        let new_cap = (*arr).cap * 2;
        // Counted growth path: alloc-new + copy + free-old. NOT realloc — the alloc
        // counter instruments ynz_alloc/ynz_free only, and a raw realloc would make
        // E8's parity accounting blind to the grown buffer (FRAGO 005).
        let new_data = ynz_alloc((new_cap * elem_size) as usize);
        std::ptr::copy_nonoverlapping((*arr).data, new_data, ((*arr).len * elem_size) as usize);
        ynz_free((*arr).data, ((*arr).cap * elem_size) as usize);
        (*arr).data = new_data;
        (*arr).cap = new_cap;
    }
    let slot = (*arr).data.add(((*arr).len * elem_size) as usize);
    std::ptr::copy_nonoverlapping(src, slot, elem_size as usize);
    (*arr).len += 1;
}

/// Get element at `idx`: copies `elem_size` bytes into `out` and returns 1 on
/// success; zeroes `out` and returns 0 on OOB.
///
/// The has-flag is the RETURN VALUE (not part of an out-struct) because the element
/// width varies per array — the old fixed `[i64; 2]` envelope cannot carry a
/// variable-width element. Codegen re-packs `{flag, value}` maybe envelopes at its
/// choke point. OOB zeroes `out` so an unconditionally-loaded staging value is a
/// deterministic 0, matching the old `[0, 0]` contract.
///
/// # Safety
/// `arr` and `out` must be valid non-null pointers; `out` must be valid for
/// `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_get(arr: *const YnzArray, idx: i64, out: *mut u8) -> i64 {
    let elem_size = (*arr).elem_size;
    if idx < 0 || idx >= (*arr).len {
        std::ptr::write_bytes(out, 0, elem_size as usize);
        0
    } else {
        let slot = (*arr).data.add((idx * elem_size) as usize);
        std::ptr::copy_nonoverlapping(slot, out, elem_size as usize);
        1
    }
}

/// Set element at `idx`: copies `elem_size` bytes from `src` over the inline cell.
/// Aborts if out of bounds (contract: typeck rejects literal OOB) — parity with the
/// pre-M5 uniform-slot `ynz_array_set`.
///
/// # Safety
/// `arr` must be a valid non-null pointer. `idx` must be in [0, len).
/// `src` must be valid for `elem_size` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_set(
    arr: *mut YnzArray,
    idx: i64,
    src: *const u8,
    item_glue: Option<ReleaseGlue>,
    items_inline: i32,
) {
    if idx < 0 || idx >= (*arr).len {
        std::process::abort();
    }
    let elem_size = (*arr).elem_size;
    let slot = (*arr).data.add((idx * elem_size) as usize);
    // The array owns its items, so the one being replaced has no other holder: release it with
    // the glue for the element type (none when the caller overwrites a cell it does not own, or
    // the items own nothing).
    if let Some(glue) = item_glue {
        glue(item_argument(slot, items_inline));
    }
    std::ptr::copy_nonoverlapping(src, slot, elem_size as usize);
}

#[no_mangle]
unsafe extern "C" fn ynz_array_remove(arr: *mut YnzArray, idx: i64, out: *mut u8) {
    if idx < 0 || idx >= (*arr).len {
        std::process::abort();
    }
    let elem_size = (*arr).elem_size as usize;
    let slot = (*arr).data.add(idx as usize * elem_size);
    std::ptr::copy_nonoverlapping(slot, out, elem_size);
    let later_elements = ((*arr).len - idx - 1) as usize;
    std::ptr::copy(slot.add(elem_size), slot, later_elements * elem_size);
    (*arr).len -= 1;
}

/// Blank the cell at `idx`: zero all `elem_size` bytes of it, owning nothing afterwards.
///
/// The hand-over of a loop row (C1q): the row's new holder took what the cell owned, so the list's
/// own release must skip the cell. An all-zero cell is a null pointer (a string, array, map or
/// `fixed` item) or an inline cell whose heap fields are null (a shape, a union slot), and every
/// release glue skips a null (`ynz_string_release`, `ynz_array_release`, `ynz_map_release`, the
/// `fixed` cell walk's filled check). Aborts when `idx` is out of range, as `ynz_array_set` does.
///
/// O(elem_size) time, O(1) memory.
///
/// # Safety
/// `arr` must be a valid non-null pointer returned by `ynz_array_new`; the cell's old contents
/// must already be owned elsewhere (or garbage the caller means to leak).
#[no_mangle]
pub unsafe extern "C" fn ynz_array_blank_cell(arr: *mut YnzArray, idx: i64) {
    if idx < 0 || idx >= (*arr).len {
        std::process::abort();
    }
    let elem_size = (*arr).elem_size;
    std::ptr::write_bytes(
        (*arr).data.add((idx * elem_size) as usize),
        0,
        elem_size as usize,
    );
}

/// Return the number of elements in the array.
///
/// # Safety
/// `arr` must be a valid non-null pointer returned by `ynz_array_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_count(arr: *const YnzArray) -> i64 {
    (*arr).len
}

/// Free the array's data buffer and header. Does not run element destructors
/// (element-blind by design — recorded decision D6; the E8 alloc=free parity gate
/// guards the no-new-leak-class claim).
///
/// elem_size-aware: the buffer free passes its true byte size (`cap * elem_size`)
/// so the sized-dealloc ABI stays honest — the pre-M5 header layout compatibility
/// was accidental, never a contract.
///
/// # Safety
/// `arr` must be a valid non-null pointer returned by `ynz_array_new` and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_drop(arr: *mut YnzArray) {
    free_array_buffer(arr);
    ynz_free(arr as *mut u8, std::mem::size_of::<YnzArray>());
}

/// The release glue codegen emits for a type (`ynz_release_<type>`): frees everything the value at
/// the pointer owns. THE one callback shape every container walk and the task drop ladder share.
pub type ReleaseGlue = unsafe extern "C" fn(*mut u8);

/// Release an array and everything its cells own: call `item_glue` on each item, then
/// [`ynz_array_drop`] the header and buffer. The array does not record what its cells are, so the
/// caller passes the glue for the element type, or none when the cells own nothing (`int`, `float`,
/// `bool`, a `number` cell that points into a frame).
///
/// `items_inline` says where the item lives: non-zero for an element stored inline in the cell (a
/// shape's bytes, an envelope-union slot) where the glue gets the cell's address; zero for a cell
/// holding a pointer (a `string`, an `array`, a `map`) where the glue gets that pointer.
///
/// A null array is a no-op. O(len) time plus what the glue costs per item; O(1) memory.
///
/// # Safety
/// `arr` is null or a live array not yet dropped, and `item_glue` frees exactly what the element
/// type owns.
#[no_mangle]
pub unsafe extern "C" fn ynz_array_release(
    arr: *mut YnzArray,
    item_glue: Option<ReleaseGlue>,
    items_inline: i32,
) {
    if arr.is_null() {
        return;
    }
    ynz_array_release_contents(arr, item_glue, items_inline);
    ynz_free(arr as *mut u8, std::mem::size_of::<YnzArray>());
}

#[no_mangle]
unsafe extern "C" fn ynz_array_release_contents(
    arr: *mut YnzArray,
    item_glue: Option<ReleaseGlue>,
    items_inline: i32,
) {
    if let Some(glue) = item_glue {
        let elem_size = (*arr).elem_size as usize;
        for index in 0..(*arr).len as usize {
            let cell = (*arr).data.add(index * elem_size);
            glue(item_argument(cell, items_inline));
        }
    }
    free_array_buffer(arr);
}

unsafe fn free_array_buffer(arr: *mut YnzArray) {
    if !(*arr).data.is_null() {
        ynz_free((*arr).data, ((*arr).cap * (*arr).elem_size) as usize);
        (*arr).data = std::ptr::null_mut();
    }
}

const _: () = assert!(std::mem::size_of::<YnzArray>() == ynz_abi::ARRAY_HEADER_BYTES as usize);
const _: () = assert!(std::mem::size_of::<YnzMap>() == ynz_abi::MAP_HEADER_BYTES as usize);

/// What a glue receives for one cell: the cell's own address for an inline item, the pointer the
/// cell holds otherwise.
unsafe fn item_argument(cell: *mut u8, inline: i32) -> *mut u8 {
    if inline != 0 {
        cell
    } else {
        *(cell as *const *mut u8)
    }
}

/// Release a map and everything its entries own: for each occupied slot call `key_glue` on the key
/// (a string key is a raw pointer the map owns) and `value_glue` on the value, then
/// [`ynz_map_drop`] the buffers. `values_inline` is as in [`ynz_array_release`]. Either glue may
/// be none (an `int` key, a value that owns nothing). The insertion-order buffer repeats the keys
/// as pointers it does not own, so keys are released from the key buffer only.
///
/// A null map is a no-op. O(capacity) time plus the glue's cost per entry; O(1) memory.
///
/// # Safety
/// `map` is null or a live map not yet dropped; the glues free exactly what the key and value
/// types own.
#[no_mangle]
pub unsafe extern "C" fn ynz_map_release(
    map: *mut YnzMap,
    key_glue: Option<ReleaseGlue>,
    value_glue: Option<ReleaseGlue>,
    values_inline: i32,
) {
    if map.is_null() {
        return;
    }
    ynz_map_release_contents(map, key_glue, value_glue, values_inline);
    ynz_free(map as *mut u8, std::mem::size_of::<YnzMap>());
}

#[no_mangle]
unsafe extern "C" fn ynz_map_release_contents(
    map: *mut YnzMap,
    key_glue: Option<ReleaseGlue>,
    value_glue: Option<ReleaseGlue>,
    values_inline: i32,
) {
    if key_glue.is_some() || value_glue.is_some() {
        for slot in 0..(*map).capacity as usize {
            let control = *(*map).ctrl.add(slot);
            if control == CTRL_EMPTY || control == CTRL_DELETED {
                continue;
            }
            if let Some(glue) = key_glue {
                glue(*(*map).keys.add(slot) as *mut u8);
            }
            if let Some(glue) = value_glue {
                glue(item_argument(val_slot(map, slot), values_inline));
            }
        }
    }
    free_map_buffers(map);
}

unsafe fn free_map_buffers(map: *mut YnzMap) {
    let cap = (*map).capacity;
    let elem_size = (*map).elem_size;
    let key_size = (*map).key_size;
    ynz_free((*map).ctrl, cap as usize);
    ynz_free((*map).keys as *mut u8, (cap * key_size) as usize);
    ynz_free((*map).vals, (cap * elem_size) as usize);
    ynz_free(
        (*map).insert_order as *mut u8,
        ((*map).order_cap * key_size) as usize,
    );
}

/// Clone an array of primitive elements (int/float/bool — each an 8-byte i64 bit
/// pattern, elem_size = 8) into a fresh independent heap allocation.
///
/// No element-level indirection. The cloned array has its own data buffer and its
/// own header — mutating either the original's elements OR growing/shrinking the
/// original after this call has NO effect on the clone. elem_size is carried over
/// from the source header (byte-copy of `len * elem_size` — the routine is in fact
/// elem_size-generic; the `_primitive` name records its only call-site class).
/// Both allocations are counted (`ynz_alloc`) so the drop's counted frees stay in
/// parity (E8).
///
/// Used when a `background` task receives an `array<int>` / `array<float>` / `array<bool>`
/// argument: the caller's array must remain independent of the task's array so that
/// post-spawn mutations by the caller are invisible to the task.
///
/// The caller (background task closure) must free the returned pointer with
/// `ynz_array_drop` when the task completes.
///
/// # Safety
/// `src` must be a valid non-null pointer returned by `ynz_array_new` and not yet dropped.
/// Returns null if `src` is null (caller should treat null as a bug, but this avoids UB).
#[no_mangle]
pub unsafe extern "C" fn ynz_array_clone_primitive(src: *mut YnzArray) -> *mut YnzArray {
    if src.is_null() {
        return std::ptr::null_mut();
    }
    let src_ref = &*src;
    let elem_size = src_ref.elem_size;
    let cap = if src_ref.cap > 0 { src_ref.cap } else { 1 };
    // ynz_alloc aborts on OOM — no null checks needed; counted so the task-exit
    // ynz_array_drop's counted frees balance (E8).
    let new_data = ynz_alloc((cap * elem_size) as usize);
    if src_ref.len > 0 && !src_ref.data.is_null() {
        std::ptr::copy_nonoverlapping(src_ref.data, new_data, (src_ref.len * elem_size) as usize);
    }
    let hdr = ynz_alloc(std::mem::size_of::<YnzArray>()) as *mut YnzArray;
    (*hdr) = YnzArray {
        data: new_data,
        len: src_ref.len,
        cap,
        elem_size,
    };
    hdr
}

// ── M4/M5: decimal128 → f64 conversion (needed by (Number).toFloat() and (Number).toInt()) ──

/// Convert a decimal128 value (stored as *const [u8;16]) to f64.
///
/// Used by the `.toFloat()` and `.toInt()` intrinsics on `number` values.
/// The conversion formats the decimal128 as a string then parses as f64 —
/// not bit-exact, but correct for any representable decimal128 value.
///
/// # Safety
/// `num_ptr` must be a valid pointer to 16 bytes of decimal128 data.
#[no_mangle]
pub unsafe extern "C" fn ynz_decimal_to_float(num_ptr: *const u8) -> f64 {
    let raw: [u8; 16] = std::slice::from_raw_parts(num_ptr, 16)
        .try_into()
        .unwrap_or([0u8; 16]);
    let bits = u128::from_ne_bytes(raw);
    // Use the ynz-numerics formatter to get a string, then parse as f64.
    let s = ynz_numerics::format(bits);
    s.parse::<f64>().unwrap_or(0.0)
}

// ── M6: string-to-numeric fallible conversions ────────────────────────────────
//
// All functions return a `{ has_value: i64, value: i64 }` pair via a pointer
// (the codegen stores the result into a stack-allocated maybe<T> struct).
// Locked parsing rules from design/narrowing.md:
//   a. Strip ASCII whitespace [0x20, 0x09, 0x0A, 0x0D] from both ends.
//   b. Accept optional leading '+' or '-'.
//   c. .toInt(): only [0-9]+ digits; no prefix, no decimal, no sci notation.
//   d. .toFloat()/.toNumber(): accepts decimal + scientific notation.
//   e. Any failure (empty, lone sign, non-digit chars) → none.

/// ABI: `(ptr: *const u8, len: i64, out: *mut [i64; 2]) -> void`
/// out[0] = has_value (1 or 0), out[1] = the i64 value on success.
///
/// # Safety
/// `ptr` must be valid for `len` bytes. `out` must point to a writable i64[2] array.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_to_int(ptr: *const u8, len: i64, out: *mut i64) {
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let result = parse_string_to_int(bytes);
    match result {
        Some(n) => {
            *out = 1;
            *out.add(1) = n;
        }
        None => {
            *out = 0;
            *out.add(1) = 0;
        }
    }
}

/// ABI: `(ptr: *const u8, len: i64, out: *mut [i64; 2]) -> void`
/// out[0] = has_value, out[1] = f64 bits (bit-cast from the double).
///
/// # Safety
/// `ptr` must be valid for `len` bytes. `out` must point to a writable i64[2] array.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_to_float(ptr: *const u8, len: i64, out: *mut i64) {
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let result = parse_string_to_float(bytes);
    match result {
        Some(f) => {
            *out = 1;
            *out.add(1) = f64::to_bits(f) as i64;
        }
        None => {
            *out = 0;
            *out.add(1) = 0;
        }
    }
}

/// ABI: `(ptr: *const u8, len: i64, out: *mut [i64; 3]) -> void`
/// out[0] = has_value, out[1..3] = 16-byte decimal128 on success.
///
/// # Safety
/// `ptr` must be valid for `len` bytes. `out` must point to a writable i64[3] array.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_to_number(ptr: *const u8, len: i64, out: *mut i64) {
    let bytes = std::slice::from_raw_parts(ptr, len as usize);
    let trimmed = trim_ascii_ws(bytes);
    // Use ynz-numerics parse (decimal128 string parser).
    // parse() is infallible but returns 0 on bad input; we pre-validate here.
    match std::str::from_utf8(trimmed) {
        Err(_) => {
            *out = 0;
        }
        Ok(s) => {
            if is_valid_number_str(s.as_bytes()) {
                match parse(s) {
                    Some(val) => {
                        let bytes_le = val.to_ne_bytes();
                        *out = 1;
                        let data = out.add(1) as *mut u8;
                        std::ptr::copy_nonoverlapping(bytes_le.as_ptr(), data, 16);
                    }
                    None => {
                        *out = 0;
                    }
                }
            } else {
                *out = 0;
            }
        }
    }
}

/// ABI: `(ptr: *const u8, len: i64) -> *const u8` (null-terminated string, heap-alloc'd copy).
///
/// Used by options .toString() to produce a heap-owned Yinz string from a static byte literal.
/// Allocates and copies the bytes + null terminator. Caller is responsible for freeing
/// (though in practice, toString() results are printed then dropped in the same expression).
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_from_static(ptr: *const u8, len: i64) -> *const u8 {
    let size = len as usize + 1; // +1 for null terminator
    let source_bytes = std::slice::from_raw_parts(ptr, len as usize);
    let buffer = heap_string_buffer(size, code_point_count_of(source_bytes));
    std::ptr::copy_nonoverlapping(ptr, buffer, len as usize);
    *buffer.add(len as usize) = 0;
    buffer as *const u8
}

// ── M6 helper: float → maybe<int> (locked codegen sequence from design/narrowing.md) ──
// This is codegen-side (LLVM IR) in P4; the Rust version is for unit tests only.
// The ACTUAL codegen emits the locked IR directly; this version validates the semantics.

/// Reference implementation of `(float).toInt()` semantics — used in Rust unit tests.
/// The actual codegen emits explicit LLVM IR (see P4 codegen, not this function).
pub fn float_to_int_ref(x: f64) -> Option<i64> {
    if x.is_nan() {
        return None;
    }
    // i64::MAX (2^63-1) is not exactly representable in f64; nearest is 2^63.
    // Upper check: x must be < 2^63 (strictly less, i.e. fits after truncation).
    const I64_MAX_F64: f64 = 9.223372036854776e18_f64; // 2^63
    const I64_MIN_F64: f64 = -9.223372036854776e18_f64; // -2^63
    if !(I64_MIN_F64..I64_MAX_F64).contains(&x) {
        return None;
    }
    Some(x as i64) // truncate toward zero; in-range proven above
}

// ── Private helpers ──────────────────────────────────────────────────────────

fn trim_ascii_ws(bytes: &[u8]) -> &[u8] {
    let is_ws = |b: &u8| matches!(b, 0x20 | 0x09 | 0x0A | 0x0D);
    let start = bytes.iter().position(|b| !is_ws(b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_ws(b))
        .map(|i| i + 1)
        .unwrap_or(0);
    if start >= end {
        &[]
    } else {
        &bytes[start..end]
    }
}

fn parse_sign(bytes: &[u8]) -> (bool, &[u8]) {
    match bytes.first() {
        Some(b'+') => (false, &bytes[1..]),
        Some(b'-') => (true, &bytes[1..]),
        _ => (false, bytes),
    }
}

fn parse_string_to_int(bytes: &[u8]) -> Option<i64> {
    let trimmed = trim_ascii_ws(bytes);
    let (neg, digits) = parse_sign(trimmed);
    if digits.is_empty() {
        return None;
    }
    if !digits.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    // Parse decimal digits without any prefix.
    let mut acc: i64 = 0;
    for &d in digits {
        let digit = (d - b'0') as i64;
        acc = acc.checked_mul(10)?.checked_add(digit)?;
    }
    Some(if neg { acc.checked_neg()? } else { acc })
}

fn parse_string_to_float(bytes: &[u8]) -> Option<f64> {
    let trimmed = trim_ascii_ws(bytes);
    // Peel optional sign, validate the digit structure, then parse the full trimmed string.
    let (_, digits_only) = parse_sign(trimmed);
    if digits_only.is_empty() {
        return None;
    }
    if !is_valid_float_digits(digits_only) {
        return None;
    }
    let s = std::str::from_utf8(trimmed).ok()?;
    let f: f64 = s.parse().ok()?; // Rust parser handles the sign
    if f.is_infinite() {
        return None;
    }
    Some(f)
}

fn is_valid_float_digits(bytes: &[u8]) -> bool {
    // Accepts: [0-9]+ ([\.[0-9]+]? ([eE][+-]?[0-9]+)?
    // Rejects: 0x prefix, 0o prefix, 0b prefix, non-digit chars
    if bytes.starts_with(b"0x") || bytes.starts_with(b"0b") || bytes.starts_with(b"0o") {
        return false;
    }
    let mut i = 0;
    let n = bytes.len();
    // Integer part
    while i < n && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return false;
    }
    // Decimal part
    if i < n && bytes[i] == b'.' {
        i += 1;
        while i < n && bytes[i].is_ascii_digit() {
            i += 1;
        }
    }
    // Exponent
    if i < n && (bytes[i] == b'e' || bytes[i] == b'E') {
        i += 1;
        if i < n && (bytes[i] == b'+' || bytes[i] == b'-') {
            i += 1;
        }
        let start = i;
        while i < n && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        } // exponent with no digits
    }
    i == n
}

fn is_valid_number_str(bytes: &[u8]) -> bool {
    // Same rules as float — decimal128 parser uses same format
    is_valid_float_digits(bytes)
}

// ── M7 P4b: string runtime — UTF-8 validation, methods, builder ──────────────
//
// All string functions operate on null-terminated UTF-8 C strings (`*const u8`).
// Functions that return new strings allocate on the heap via `malloc`; callers are
// responsible for freeing the returned pointer (though in practice, short-lived string
// results are consumed by `puts` or another call and the pointer is dropped).
// The SSO 24-byte struct layout is a v0.2 optimization; M7 uses null-terminated UTF-8
// everywhere as the ABI wire format.

/// Validate that `len` bytes starting at `ptr` are valid UTF-8.
///
/// Uses SIMD-accelerated validation via the `simdutf8` crate on supported architectures,
/// with a scalar fallback on unsupported targets.
///
/// Returns 1 if valid UTF-8, 0 otherwise.
///
/// # Safety
/// `ptr` must be valid for `len` bytes.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_validate_utf8(ptr: *const u8, len: usize) -> i32 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    (simdutf8::basic::from_utf8(bytes).is_ok()) as i32
}

/// Concatenate two null-terminated strings, returning a new heap-allocated null-terminated string.
///
/// # Safety
/// Both `a` and `b` must be valid pointers to null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_concat(a: *const u8, b: *const u8) -> *const u8 {
    let a_str = unsafe { std::ffi::CStr::from_ptr(a as *const i8) }.to_bytes();
    let b_str = unsafe { std::ffi::CStr::from_ptr(b as *const i8) }.to_bytes();
    let total = a_str.len() + b_str.len() + 1;
    let buffer = heap_string_buffer(
        total,
        string_code_point_count(a) + string_code_point_count(b),
    );
    std::ptr::copy_nonoverlapping(a_str.as_ptr(), buffer, a_str.len());
    std::ptr::copy_nonoverlapping(b_str.as_ptr(), buffer.add(a_str.len()), b_str.len());
    *buffer.add(a_str.len() + b_str.len()) = 0;
    buffer as *const u8
}

#[no_mangle]
pub extern "C" fn ynz_string_append(
    string: *const u8,
    byte_length: i64,
    piece: *const u8,
) -> *const u8 {
    append_piece_to_string(string, byte_length as usize, piece)
}

fn append_piece_to_string(string: *const u8, byte_length: usize, piece: *const u8) -> *const u8 {
    unsafe {
        let piece_bytes = std::ffi::CStr::from_ptr(piece as *const i8).to_bytes();
        let (existing_length, existing_count) = if string.is_null() {
            (0, 0)
        } else {
            (byte_length, string_code_point_count(string))
        };
        let needed = existing_length + piece_bytes.len() + 1;
        let capacity_word = if string.is_null() {
            ynz_abi::STATIC_STRING_HEADER
        } else {
            string
                .sub(ynz_abi::STRING_CAPACITY_BACK_OFFSET as usize)
                .cast::<u64>()
                .read()
        };
        let piece_count = string_code_point_count(piece);
        if capacity_word != ynz_abi::STATIC_STRING_HEADER && needed as u64 <= capacity_word {
            let buffer = string as *mut u8;
            std::ptr::copy_nonoverlapping(
                piece_bytes.as_ptr(),
                buffer.add(existing_length),
                piece_bytes.len(),
            );
            *buffer.add(existing_length + piece_bytes.len()) = 0;
            string
                .sub(ynz_abi::STRING_COUNT_BACK_OFFSET as usize)
                .cast::<u64>()
                .cast_mut()
                .write(existing_count + piece_count);
            return string;
        }
        let grown_capacity = needed.max((capacity_word as usize).saturating_mul(2));
        let buffer = heap_string_buffer(grown_capacity, existing_count + piece_count);
        if !string.is_null() {
            std::ptr::copy_nonoverlapping(string, buffer, existing_length);
        }
        std::ptr::copy_nonoverlapping(
            piece_bytes.as_ptr(),
            buffer.add(existing_length),
            piece_bytes.len(),
        );
        *buffer.add(existing_length + piece_bytes.len()) = 0;
        ynz_string_release(string);
        buffer as *const u8
    }
}

pub(crate) unsafe fn string_code_point_count(string: *const u8) -> u64 {
    string
        .sub(ynz_abi::STRING_COUNT_BACK_OFFSET as usize)
        .cast::<u64>()
        .read()
}

/// # Safety
/// `s` must be a string pointer with its header in front (a static string, or one a string
/// allocator of this module returned).
#[no_mangle]
pub unsafe extern "C" fn ynz_string_count(s: *const u8) -> i64 {
    string_code_point_count(s) as i64
}

/// Return the byte length (strlen) of a null-terminated string.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_byte_count(s: *const u8) -> i64 {
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }.to_bytes();
    s_str.len() as i64
}

/// Return the Unicode code point at index `n` (0-based) as a new null-terminated string.
///
/// Returns null if `n` is out of bounds.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_codepoint_at(s: *const u8, n: i64) -> *const u8 {
    if n < 0 {
        return std::ptr::null();
    }
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    match s_str.chars().nth(n as usize) {
        None => std::ptr::null(),
        Some(ch) => {
            let mut buf = [0u8; 5];
            let encoded = ch.encode_utf8(&mut buf[..4]);
            let len = encoded.len();
            let heap = heap_string_buffer(len + 1, 1);
            std::ptr::copy_nonoverlapping(encoded.as_ptr(), heap, len);
            *heap.add(len) = 0;
            heap as *const u8
        }
    }
}

/// Return the byte value at index `n` (0-based), or -1 if out of bounds.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_byte_at(s: *const u8, n: i64) -> i64 {
    if n < 0 {
        return -1;
    }
    let s_bytes = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }.to_bytes();
    match s_bytes.get(n as usize) {
        Some(&b) => b as i64,
        None => -1,
    }
}

/// Test whether `s` contains `substr` as a substring.
///
/// Uses SIMD-accelerated search via the `memchr` crate's `memmem::find`.
///
/// Returns 1 if found, 0 otherwise.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_contains(s: *const u8, substr: *const u8) -> i32 {
    let haystack = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }.to_bytes();
    let needle = unsafe { std::ffi::CStr::from_ptr(substr as *const i8) }.to_bytes();
    if needle.is_empty() {
        return 1;
    }
    (memchr::memmem::find(haystack, needle).is_some()) as i32
}

/// Return the byte offset of the first occurrence of `substr` in `s`, or -1 if not found.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_index_of(s: *const u8, substr: *const u8) -> i64 {
    let haystack = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }.to_bytes();
    let needle = unsafe { std::ffi::CStr::from_ptr(substr as *const i8) }.to_bytes();
    if needle.is_empty() {
        return 0;
    }
    match memchr::memmem::find(haystack, needle) {
        Some(offset) => offset as i64,
        None => -1,
    }
}

/// Test whether `s` starts with `prefix`.
///
/// Returns 1 if true, 0 otherwise.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_starts_with(s: *const u8, prefix: *const u8) -> i32 {
    let s_bytes = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }.to_bytes();
    let p_bytes = unsafe { std::ffi::CStr::from_ptr(prefix as *const i8) }.to_bytes();
    s_bytes.starts_with(p_bytes) as i32
}

/// Test whether `s` ends with `suffix`.
///
/// Returns 1 if true, 0 otherwise.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_ends_with(s: *const u8, suffix: *const u8) -> i32 {
    let s_bytes = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }.to_bytes();
    let sfx_bytes = unsafe { std::ffi::CStr::from_ptr(suffix as *const i8) }.to_bytes();
    s_bytes.ends_with(sfx_bytes) as i32
}

/// Convert a null-terminated UTF-8 string to uppercase using locale-invariant Unicode rules.
///
/// Returns a new heap-allocated null-terminated string.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_to_upper(s: *const u8) -> *const u8 {
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    // unicase::UniCase provides locale-invariant case conversion; we use the standard
    // Unicode uppercase mapping directly since UniCase focuses on case folding.
    let upper: String = s_str.chars().flat_map(|c| c.to_uppercase()).collect();
    heap_string_from_str(&upper)
}

/// Convert a null-terminated UTF-8 string to lowercase using locale-invariant Unicode rules.
///
/// Returns a new heap-allocated null-terminated string.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_to_lower(s: *const u8) -> *const u8 {
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    // Use locale-invariant Unicode lowercase mapping (avoids Turkish I problem).
    let lower: String = s_str.chars().flat_map(|c| c.to_lowercase()).collect();
    heap_string_from_str(&lower)
}

/// Return a substring of `s` from code-point index `start` (inclusive) to `end` (exclusive).
///
/// Clamps indices to valid range. Returns a new heap-allocated null-terminated string.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_substring(s: *const u8, start: i64, end: i64) -> *const u8 {
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    let len = s_str.chars().count() as i64;
    let start = start.max(0).min(len) as usize;
    let end = end.max(0).min(len) as usize;
    let slice: String = s_str
        .chars()
        .skip(start)
        .take(end.saturating_sub(start))
        .collect();
    heap_string_from_str(&slice)
}

/// Trim leading and trailing ASCII whitespace from `s`.
///
/// Returns a new heap-allocated null-terminated string.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_trim(s: *const u8) -> *const u8 {
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    heap_string_from_str(s_str.trim())
}

/// Count Unicode grapheme clusters in a null-terminated UTF-8 string.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_grapheme_count(s: *const u8) -> i64 {
    use unicode_segmentation::UnicodeSegmentation;
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    s_str.graphemes(true).count() as i64
}

/// Return the grapheme cluster at index `n` (0-based) as a new heap-allocated null-terminated string.
///
/// Returns null if `n` is out of bounds.
///
/// # Safety
/// `s` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_grapheme_at(s: *const u8, n: i64) -> *const u8 {
    use unicode_segmentation::UnicodeSegmentation;
    if n < 0 {
        return std::ptr::null();
    }
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    match s_str.graphemes(true).nth(n as usize) {
        None => std::ptr::null(),
        Some(g) => heap_string_from_str(g),
    }
}

/// Split `s` on every occurrence of `sep`, returning a heap-allocated `YnzArray` of string pointers.
///
/// Each string in the array is a heap-allocated null-terminated copy.
///
/// # Safety
/// Both pointers must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_split(s: *const u8, sep: *const u8) -> *mut YnzArray {
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    let sep_str = unsafe { std::ffi::CStr::from_ptr(sep as *const i8) }
        .to_str()
        .unwrap_or("");
    // String elements are pointer slots: elem_size = 8, cell = the string's heap
    // pointer as i64 bits (by-value ABI, non-shape convention).
    let arr = ynz_array_new(8);
    if sep_str.is_empty() {
        // Split into individual code-point strings.
        for ch in s_str.chars() {
            let mut buf = [0u8; 5];
            let enc = ch.encode_utf8(&mut buf[..4]);
            let bits = heap_string_from_str(enc) as i64;
            ynz_array_push(arr, (&bits as *const i64) as *const u8);
        }
    } else {
        for part in s_str.split(sep_str) {
            let bits = heap_string_from_str(part) as i64;
            ynz_array_push(arr, (&bits as *const i64) as *const u8);
        }
    }
    arr
}

/// Replace all occurrences of `from` in `s` with `to`.
///
/// Returns a new heap-allocated null-terminated string.
///
/// # Safety
/// All pointers must be valid null-terminated C strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_replace(
    s: *const u8,
    from: *const u8,
    to: *const u8,
) -> *const u8 {
    let s_str = unsafe { std::ffi::CStr::from_ptr(s as *const i8) }
        .to_str()
        .unwrap_or("");
    let from_str = unsafe { std::ffi::CStr::from_ptr(from as *const i8) }
        .to_str()
        .unwrap_or("");
    let to_str = unsafe { std::ffi::CStr::from_ptr(to as *const i8) }
        .to_str()
        .unwrap_or("");
    if from_str.is_empty() {
        return ynz_string_from_static(s, ynz_string_byte_count(s));
    }
    let result = s_str.replace(from_str, to_str);
    heap_string_from_str(&result)
}

// ── String interpolation builder ──────────────────────────────────────────────
//
// The builder accumulates segments into a growable Vec<u8>, then finalizes into
// a null-terminated heap string. Represented as a `Box<StringBuilder>` passed as `*mut u8`.

/// Create a new string builder. Returns an opaque `*mut u8` handle.
///
/// The caller must eventually call `ynz_string_builder_finalize` or
/// `ynz_string_builder_drop` to free the builder's memory.
#[no_mangle]
pub extern "C" fn ynz_string_builder_new() -> *mut u8 {
    Box::into_raw(Box::new(StringBuilder {
        bytes: Vec::new(),
        code_point_count: 0,
    })) as *mut u8
}

/// # Safety
/// `builder` must be a valid handle returned by `ynz_string_builder_new`.
/// `text` must be a valid pointer to a null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_builder_append_text(builder: *mut u8, text: *const u8) {
    let builder = unsafe { string_builder(builder) };
    let bytes = unsafe { std::ffi::CStr::from_ptr(text as *const i8) }.to_bytes();
    builder.bytes.extend_from_slice(bytes);
    builder.code_point_count += code_point_count_of(bytes);
}

/// # Safety
/// `builder` must be a valid handle returned by `ynz_string_builder_new`.
/// `string` must be a string pointer with its header in front.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_builder_append_string(builder: *mut u8, string: *const u8) {
    let builder = unsafe { string_builder(builder) };
    let bytes = unsafe { std::ffi::CStr::from_ptr(string as *const i8) }.to_bytes();
    builder.bytes.extend_from_slice(bytes);
    builder.code_point_count += unsafe { string_code_point_count(string) };
}

/// Finalize the builder into a new heap-allocated null-terminated string.
///
/// The builder handle is consumed (freed) by this call.
///
/// # Safety
/// `builder` must be a valid handle returned by `ynz_string_builder_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_builder_finalize(builder: *mut u8) -> *const u8 {
    let StringBuilder {
        mut bytes,
        code_point_count,
    } = unsafe { *Box::from_raw(builder as *mut StringBuilder) };
    bytes.push(0); // null-terminate
    let len = bytes.len();
    let buffer = heap_string_buffer(len, code_point_count);
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, len);
    buffer as *const u8
}

/// Free the builder without producing a string.
///
/// # Safety
/// `builder` must be a valid handle returned by `ynz_string_builder_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_string_builder_drop(builder: *mut u8) {
    drop(unsafe { Box::from_raw(builder as *mut StringBuilder) });
}

/// Internal helper: allocate a heap null-terminated copy of a Rust `&str`.
fn heap_string_from_str(text: &str) -> *const u8 {
    heap_string_from_bytes(text.as_bytes())
}

/// Internal helper: allocate a heap null-terminated copy of `bytes` (which hold no NUL).
fn heap_string_from_bytes(bytes: &[u8]) -> *const u8 {
    heap_string_with_count(bytes, code_point_count_of(bytes))
}

fn heap_string_from_ascii(bytes: &[u8]) -> *const u8 {
    heap_string_with_count(bytes, bytes.len() as u64)
}

fn heap_string_with_count(bytes: &[u8], code_point_count: u64) -> *const u8 {
    let len = bytes.len();
    let buffer = unsafe { heap_string_buffer(len + 1, code_point_count) };
    // SAFETY: `buffer` holds `len + 1` bytes.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, len);
        *buffer.add(len) = 0;
    }
    buffer as *const u8
}

// ── M7 P4a: errors runtime — YnzError, YnzFrame, frame stack ─────────────────
//
// Error struct carries a message and a snapshot of the call-chain at the moment
// ynz_error_new was called.  The frame stack is thread-local; each errors-capable
// function pushes a frame on entry and pops on exit (normal or early-return).
//
// ABI contract (locked M7 P4a):
//   - ynz_error_new: caller owns the message pointer (usually a static string
//     from IR). The runtime copies the frame stack snapshot but NOT the message
//     bytes — the message must outlive the error (static string literals do).
//   - ynz_error_drop: frees the frame snapshot. Does NOT free the message.
//   - ynz_frame_push / ynz_frame_pop: thread-local stack; capped at 1024.

/// C-ABI representation of a single call-chain frame.
#[repr(C)]
pub struct YnzFrame {
    pub file: *const u8,
    /// Source line, or -1 when not available.
    pub line: i64,
    pub function: *const u8,
}

/// C-ABI representation of a runtime error.
///
/// Layout fields 0–1 are for suggestions (not yet populated in M7 P4a —
/// null pointer + 0 length). Fields 2–3 are the trace snapshot.
#[repr(C)]
pub struct YnzError {
    /// Null-terminated UTF-8 message string. NOT owned by this struct.
    pub message: *const u8,
    /// Reserved: suggestion strings. Always null / 0 in M7 P4a.
    pub suggestions_ptr: *const *const u8,
    pub suggestions_len: i64,
    /// Heap-allocated copy of the frame stack at ynz_error_new time.
    pub trace_ptr: *mut YnzFrame,
    pub trace_len: i64,
    pub source_file: *const u8,
    /// -1 when no source location is available.
    pub source_line: i64,
}

const FRAME_STACK_LIMIT: usize = 1024;

thread_local! {
    static FRAME_STACK: std::cell::RefCell<Vec<(*const u8, i64, *const u8)>> =
        std::cell::RefCell::new(Vec::with_capacity(64));
}

/// Push a frame onto the thread-local call-chain stack.
///
/// `file` and `function` must be valid null-terminated C strings for the duration
/// of the call. In practice they are static string literals from the compiled IR.
///
/// Frames beyond the 1024-entry limit are silently dropped (truncation, not abort).
///
/// # Safety
/// `file` and `function` must be valid pointers to null-terminated byte strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_frame_push(file: *const u8, line: i64, function: *const u8) {
    FRAME_STACK.with(|stack| {
        let mut s = stack.borrow_mut();
        if s.len() < FRAME_STACK_LIMIT {
            s.push((file, line, function));
        }
    });
}

/// Pop the most recent frame from the thread-local call-chain stack.
///
/// No-op when the stack is already empty.
#[no_mangle]
pub extern "C" fn ynz_frame_pop() {
    FRAME_STACK.with(|stack| {
        stack.borrow_mut().pop();
    });
}

/// Allocate a new `YnzError` with the given message.
///
/// The current thread-local frame stack is snapshotted into the error's trace
/// buffer. The message pointer is stored as-is (not copied) — it MUST be a
/// static string literal (which all IR-generated error messages are).
///
/// # Safety
/// `message` must be a valid pointer to a null-terminated byte string.
#[no_mangle]
pub unsafe extern "C" fn ynz_error_new(message: *const u8) -> *mut YnzError {
    let err = malloc(std::mem::size_of::<YnzError>()) as *mut YnzError;
    if err.is_null() {
        std::process::abort();
    }

    // Snapshot the frame stack.
    let (trace_ptr, trace_len) = FRAME_STACK.with(|stack| {
        let s = stack.borrow();
        let len = s.len();
        if len == 0 {
            return (std::ptr::null_mut::<YnzFrame>(), 0i64);
        }
        let frames_mem = malloc(len * std::mem::size_of::<YnzFrame>()) as *mut YnzFrame;
        if frames_mem.is_null() {
            std::process::abort();
        }
        for (i, &(file, line, function)) in s.iter().enumerate() {
            *frames_mem.add(i) = YnzFrame {
                file,
                line,
                function,
            };
        }
        (frames_mem, len as i64)
    });

    *err = YnzError {
        message,
        suggestions_ptr: std::ptr::null(),
        suggestions_len: 0,
        trace_ptr,
        trace_len,
        source_file: std::ptr::null(),
        source_line: -1,
    };
    err
}

/// Free an error and its trace snapshot.
///
/// Does NOT free the `message` pointer (it is static; owned by the IR).
///
/// # Safety
/// `err` must be a valid non-null pointer returned by `ynz_error_new` and not
/// yet freed.
#[no_mangle]
pub unsafe extern "C" fn ynz_error_drop(err: *mut YnzError) {
    if err.is_null() {
        return;
    }
    if !(*err).trace_ptr.is_null() {
        free((*err).trace_ptr as *mut core::ffi::c_void);
    }
    free(err as *mut core::ffi::c_void);
}

/// Return the message pointer from an error.
///
/// # Safety
/// `err` must be a valid non-null pointer returned by `ynz_error_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_error_message(err: *const YnzError) -> *const u8 {
    (*err).message
}

/// Return the number of frames in the error's trace.
///
/// # Safety
/// `err` must be a valid non-null pointer returned by `ynz_error_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_error_trace_len(err: *const YnzError) -> i64 {
    (*err).trace_len
}

/// Return a pointer to the frame at `idx` in the error's trace.
///
/// Returns null if `idx` is out of range.
///
/// # Safety
/// `err` must be a valid non-null pointer returned by `ynz_error_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_error_trace_frame(err: *const YnzError, idx: i64) -> *const YnzFrame {
    if idx < 0 || idx >= (*err).trace_len {
        return std::ptr::null();
    }
    (*err).trace_ptr.add(idx as usize) as *const YnzFrame
}

/// Return the file pointer from a frame.
///
/// # Safety
/// `frame` must be a valid non-null pointer returned by `ynz_error_trace_frame`.
#[no_mangle]
pub unsafe extern "C" fn ynz_frame_file(frame: *const YnzFrame) -> *const u8 {
    (*frame).file
}

/// Return the source line from a frame (-1 when not available).
///
/// # Safety
/// `frame` must be a valid non-null pointer returned by `ynz_error_trace_frame`.
#[no_mangle]
pub unsafe extern "C" fn ynz_frame_line(frame: *const YnzFrame) -> i64 {
    (*frame).line
}

/// Return the function name pointer from a frame.
///
/// # Safety
/// `frame` must be a valid non-null pointer returned by `ynz_error_trace_frame`.
#[no_mangle]
pub unsafe extern "C" fn ynz_frame_function(frame: *const YnzFrame) -> *const u8 {
    (*frame).function
}

/// Called when an errors-capable error propagates out of `main()` without being
/// handled.  Prints the error message and trace to stderr then exits with code 1.
///
/// # Safety
/// `err` must be a valid non-null pointer returned by `ynz_error_new`.
#[no_mangle]
pub unsafe extern "C" fn ynz_unhandled_error(err: *const YnzError) -> ! {
    let msg = if (*err).message.is_null() {
        "<no message>"
    } else {
        cstr_to_str((*err).message)
    };
    eprintln!("RUNTIME ERROR: unhandled error: {msg}");
    if (*err).trace_len > 0 {
        eprintln!("  Call trace (most recent last):");
        for i in 0..(*err).trace_len {
            let frame = (*err).trace_ptr.add(i as usize);
            let fn_name = if (*frame).function.is_null() {
                "<unknown>"
            } else {
                cstr_to_str((*frame).function)
            };
            let file = if (*frame).file.is_null() {
                "<unknown>"
            } else {
                cstr_to_str((*frame).file)
            };
            let line = (*frame).line;
            if line >= 0 {
                eprintln!("    {fn_name} ({file}:{line})");
            } else {
                eprintln!("    {fn_name} ({file})");
            }
        }
    }
    std::process::exit(1);
}

// Unit tests for M6 string parsing semantics (locked test vectors from design/narrowing.md)
#[cfg(test)]
mod m6_string_parsing {
    use super::*;

    /// `ynz_string_to_int` through its ABI pair: `Some(value)` when the has-flag is set.
    fn string_to_int(bytes: &[u8]) -> Option<i64> {
        let mut out = [0i64; 2];
        // SAFETY: `bytes` is valid for its length and `out` is a writable i64[2].
        unsafe { ynz_string_to_int(bytes.as_ptr(), bytes.len() as i64, out.as_mut_ptr()) };
        (out[0] == 1).then_some(out[1])
    }

    /// `ynz_string_to_float` through its ABI pair: the value word is the f64 bit pattern.
    fn string_to_float(bytes: &[u8]) -> Option<f64> {
        let mut out = [0i64; 2];
        // SAFETY: `bytes` is valid for its length and `out` is a writable i64[2].
        unsafe { ynz_string_to_float(bytes.as_ptr(), bytes.len() as i64, out.as_mut_ptr()) };
        (out[0] == 1).then(|| f64::from_bits(out[1] as u64))
    }

    /// One named test per input class: a static case list the runner names and parallelizes.
    macro_rules! int_cases {
        ($($name:ident: $input:expr => $expected:expr,)*) => {$(
            // bug: ynz_string_to_int accepts text outside [whitespace][sign]digits[whitespace] (hex, fraction, exponent, trailing text, non-breaking space) or rejects a padded or signed integer, so a conversion yields the wrong maybe<int> | tier: High
            #[test]
            fn $name() {
                assert_eq!(string_to_int($input), $expected);
            }
        )*};
    }
    int_cases! {
        int_basic: b"42" => Some(42),
        int_whitespace_sign: b"  +42  " => Some(42),
        int_negative: b"-42" => Some(-42),
        int_empty: b"" => None,
        int_whitespace_only: b"  " => None,
        int_lone_sign: b"+" => None,
        int_hex_prefix: b"0x1A" => None,
        int_trailing_chars: b"42 hello" => None,
        int_fractional: b"42.5" => None,
        int_scientific: b"1e3" => None,
        int_tab_lf: b"\t42\n" => Some(42),
        int_non_breaking_space: b"\xC2\xA042" => None, // UTF-8 U+00A0
    }

    macro_rules! float_cases {
        ($($name:ident: $input:expr => $expected:expr,)*) => {$(
            // bug: ynz_string_to_float accepts malformed float text (a second dot, letters) or mis-parses a signed, padded or scientific float, so a conversion yields the wrong maybe<float> | tier: High
            #[test]
            fn $name() {
                assert_eq!(string_to_float($input), $expected);
            }
        )*};
    }
    float_cases! {
        float_basic: b"1.5" => Some(1.5),
        float_scientific: b"1.5e2" => Some(150.0),
        float_negative: b"  -1.5  " => Some(-1.5),
        float_bad: b"abc" => None,
        float_double_dot: b"1.5.5" => None,
    }

    macro_rules! float_to_int_cases {
        ($($name:ident: $input:expr => $expected:expr,)*) => {$(
            // bug: float_to_int_ref (the locked .toInt() semantics) returns a value for NaN, an infinity or an out-of-range float, or rounds instead of truncating toward zero, or mis-handles the 2^63 boundary | tier: High
            #[test]
            fn $name() {
                assert_eq!(float_to_int_ref($input), $expected);
            }
        )*};
    }
    float_to_int_cases! {
        float_to_int_nan: f64::NAN => None,
        float_to_int_inf: f64::INFINITY => None,
        float_to_int_oor: 1e30 => None,
        float_to_int_truncate: 2.5 => Some(2),
        float_to_int_neg_truncate: -2.5 => Some(-2),
        float_to_int_boundary_upper: 9.223372036854776e18 => None,
        float_to_int_boundary_lower: -9.223372036854776e18 => Some(i64::MIN),
    }
}

// ── M7 P4a: errors runtime tests ──────────────────────────────────────────────
#[cfg(test)]
mod m7_errors_runtime {
    use super::*;

    // bug: ynz_frame_push and ynz_frame_pop are not symmetric (a push left on the stack pollutes every later error trace) or a pop on an empty stack panics across the C ABI | tier: Medium
    #[test]
    fn frame_push_pop_round_trip() {
        FRAME_STACK.with(|s| s.borrow_mut().clear());
        unsafe {
            ynz_frame_push(c"test.ynz".as_ptr().cast(), 10, c"myFn".as_ptr().cast());
            assert_eq!(FRAME_STACK.with(|s| s.borrow().len()), 1);
            ynz_frame_pop();
            assert_eq!(FRAME_STACK.with(|s| s.borrow().len()), 0);
        }
        // Early-return paths pop even when an earlier error path already cleared the stack.
        ynz_frame_pop();
    }

    // bug: ynz_error_new keeps the wrong message pointer, snapshots the frame stack late (auto-propagation pops frames before the caller sees the error) or invents a trace when no frame is pushed, so an unhandled error prints the wrong message or trace | tier: Medium
    #[test]
    fn error_new_captures_message_and_the_frame_stack_at_creation() {
        FRAME_STACK.with(|s| s.borrow_mut().clear());
        unsafe {
            let message = b"something went wrong\0";
            let message_error = ynz_error_new(message.as_ptr());
            assert!(!message_error.is_null());
            assert_eq!(ynz_error_message(message_error), message.as_ptr());
            assert_eq!(
                ynz_error_trace_len(message_error),
                0,
                "no frame pushed: zero-length trace"
            );
            assert!(ynz_error_trace_frame(message_error, 0).is_null());
            ynz_error_drop(message_error);

            ynz_frame_push(c"a.ynz".as_ptr().cast(), 1, c"fn_a".as_ptr().cast());
            ynz_frame_push(c"b.ynz".as_ptr().cast(), 2, c"fn_b".as_ptr().cast());
            let traced_error = ynz_error_new(c"oops".as_ptr().cast());
            assert_eq!(ynz_error_trace_len(traced_error), 2);
            let first_frame = ynz_error_trace_frame(traced_error, 0);
            assert!(!first_frame.is_null());
            assert_eq!(ynz_frame_line(first_frame), 1);
            let second_frame = ynz_error_trace_frame(traced_error, 1);
            assert!(!second_frame.is_null());
            assert_eq!(ynz_frame_line(second_frame), 2);
            assert!(ynz_error_trace_frame(traced_error, 5).is_null());
            ynz_error_drop(traced_error);
            ynz_frame_pop();
            ynz_frame_pop();
        }
    }

    // bug: the frame stack grows without bound on deep recursion (or aborts at the cap) instead of truncating at FRAME_STACK_LIMIT | tier: Medium
    #[test]
    fn frame_stack_caps_at_1024() {
        FRAME_STACK.with(|s| s.borrow_mut().clear());
        unsafe {
            for line in 0..2000i64 {
                ynz_frame_push(c"f.ynz".as_ptr().cast(), line, c"deep".as_ptr().cast());
            }
            assert_eq!(FRAME_STACK.with(|s| s.borrow().len()), FRAME_STACK_LIMIT);
            FRAME_STACK.with(|s| s.borrow_mut().clear());
        }
    }
}

// ── M7 P4b: string runtime tests ──────────────────────────────────────────────
#[cfg(test)]
mod m7_string_runtime {
    use super::*;

    unsafe fn c(bytes_with_nul: &'static [u8]) -> *const u8 {
        let text_length = bytes_with_nul
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(bytes_with_nul.len());
        leaked_static_string(&bytes_with_nul[..text_length])
    }
    unsafe fn str_from_ptr(p: *const u8) -> &'static str {
        std::ffi::CStr::from_ptr(p as *const i8).to_str().unwrap()
    }

    /// `string_eq_case!(case_name: left_bytes, right_bytes => expected_answer)`: the ASCII bytes
    /// compare by the byte fast path; precomposed é (U+00E9) and decomposed e + U+0301 compare
    /// equal only through NFC normalization.
    macro_rules! string_eq_case {
        ($($name:ident: $left:expr, $right:expr => $expected:expr,)*) => {$(
            // bug: ynz_string_eq reports equal text unequal (an ASCII pair, or a precomposed and a decomposed spelling because NFC normalization is skipped) or different ASCII text equal | tier: Medium
            #[test]
            fn $name() {
                unsafe {
                    assert_eq!(ynz_string_eq(c($left), c($right)), $expected);
                }
            }
        )*};
    }
    string_eq_case! {
        nfc_equality_ascii_fast_path_equal: b"hello\0", b"hello\0" => 1,
        nfc_equality_ascii_fast_path_different: b"hello\0", b"world\0" => 0,
        nfc_equality_precomposed_vs_decomposed: b"\xC3\xA9\0", b"\x65\xCC\x81\0" => 1,
    }

    /// `string_concat_case!(case_name: left, right => expected_text)`: the result is non-null,
    /// NUL-terminated (readable as a C string, as `puts` reads it) and holds both sides.
    macro_rules! string_concat_case {
        ($($name:ident: $left:expr, $right:expr => $expected:expr,)*) => {$(
            // bug: ynz_string_concat returns null or text that is not NUL-terminated or loses a side (two empty strings included), so puts reads past the string | tier: Medium
            #[test]
            fn $name() {
                unsafe {
                    let result = ynz_string_concat(c($left), c($right));
                    assert!(!result.is_null());
                    assert_eq!(str_from_ptr(result), $expected);
                    ynz_string_release(result);
                }
            }
        )*};
    }
    string_concat_case! {
        string_concat_produces_null_terminated: b"Hello\0", b" World\0" => "Hello World",
        string_concat_empty_strings: b"\0", b"\0" => "",
    }

    unsafe fn release_after_checking_count(string: *const u8, expected_count: usize) {
        assert!(!string.is_null());
        let text = str_from_ptr(string);
        assert_eq!(text.chars().count(), expected_count);
        assert_eq!(string_code_point_count(string), expected_count as u64);
        assert_eq!(ynz_string_count(string), expected_count as i64);
        ynz_string_release(string);
    }

    unsafe fn append_text(
        string: *const u8,
        byte_length: usize,
        text: &[u8],
    ) -> (*const u8, usize) {
        let piece = ynz_string_from_static(text.as_ptr(), text.len() as i64 - 1);
        let grown = ynz_string_append(string, byte_length as i64, piece);
        ynz_string_release(piece);
        (grown, byte_length + text.len() - 1)
    }

    #[test]
    fn high_string_append_keeps_the_text_and_writes_its_code_point_count() {
        unsafe {
            let mut string = ynz_string_clone(c(b"caf\xC3\xA9\0"));
            let mut byte_length = 5;
            for piece in [&b"\xC3\xA9x\0"[..], b"\xF0\x9F\x98\x80\0", b"\0", b"abc\0"] {
                (string, byte_length) = append_text(string, byte_length, piece);
            }
            let expected = "caf\u{e9}\u{e9}x\u{1f600}abc";
            assert_eq!(
                std::ffi::CStr::from_ptr(string as *const i8)
                    .to_str()
                    .unwrap(),
                expected
            );
            assert_eq!(byte_length, expected.len());
            assert_eq!(ynz_string_count(string), expected.chars().count() as i64);
            ynz_string_release(string);
        }
    }

    #[test]
    fn high_string_append_grows_the_capacity_by_doubling_and_keeps_the_pointer_between_growths() {
        unsafe {
            let mut string = ynz_string_clone(c(b"\0"));
            let mut byte_length = 0;
            let mut distinct_buffers = 0;
            for _ in 0..1000 {
                let before = string;
                (string, byte_length) = append_text(string, byte_length, b"abcd\0");
                if string != before {
                    distinct_buffers += 1;
                }
            }
            assert_eq!(byte_length, 4000);
            assert_eq!(ynz_string_count(string), 4000);
            assert!(
                distinct_buffers <= 14,
                "1000 appends of 4 bytes must move to a new buffer about once per doubling, moved {distinct_buffers} times"
            );
            ynz_string_release(string);
        }
    }

    #[test]
    fn high_string_append_copies_a_static_string_instead_of_writing_into_it() {
        unsafe {
            let literal = c(b"fixed\0");
            let (grown, byte_length) = append_text(literal, 5, b"!\0");
            assert_ne!(grown, literal);
            assert_eq!(byte_length, 6);
            assert_eq!(
                std::ffi::CStr::from_ptr(literal as *const i8).to_bytes(),
                b"fixed"
            );
            assert_eq!(
                std::ffi::CStr::from_ptr(grown as *const i8).to_bytes(),
                b"fixed!"
            );
            ynz_string_release(grown);
        }
    }

    #[test]
    fn high_string_append_treats_a_taken_string_as_empty() {
        unsafe {
            let (grown, _) = append_text(std::ptr::null(), 99, b"ab\0");
            assert_eq!(ynz_string_count(grown), 2);
            assert_eq!(
                std::ffi::CStr::from_ptr(grown as *const i8).to_bytes(),
                b"ab"
            );
            ynz_string_release(grown);
        }
    }

    macro_rules! string_count_case {
        ($($name:ident: $text:literal,)*) => {$(
            // bug: a string producer writes a count that differs from the string's code points (bytes instead of code points, one producer skipping the count, or a sum of the wrong operands), so `.count()` and `for (c in s)` give a wrong answer | tier: High
            #[test]
            fn $name() {
                const TEXT_WITH_NUL: &[u8] = concat!($text, "\0").as_bytes();
                let text: &str = $text;
                let expected = text.chars().count();
                unsafe {
                    let source = c(TEXT_WITH_NUL);
                    assert_eq!(ynz_string_count(source), expected as i64);

                    let copied = ynz_string_from_static(source, ynz_string_byte_count(source));
                    release_after_checking_count(copied, expected);

                    let cloned = ynz_string_clone(source);
                    release_after_checking_count(cloned, expected);

                    let joined = ynz_string_concat(source, source);
                    release_after_checking_count(joined, 2 * expected);

                    let joined_with_empty = ynz_string_concat(c(b"\0"), source);
                    release_after_checking_count(joined_with_empty, expected);

                    let sliced = ynz_string_substring(source, 1, 3);
                    release_after_checking_count(sliced, expected.saturating_sub(1).min(2));

                    let upper = ynz_string_to_upper(source);
                    release_after_checking_count(
                        upper,
                        text.chars().flat_map(|letter| letter.to_uppercase()).count(),
                    );

                    let trimmed = ynz_string_trim(source);
                    release_after_checking_count(trimmed, text.trim().chars().count());

                    let replaced = ynz_string_replace(source, c(b"a\0"), c(b"bb\0"));
                    release_after_checking_count(replaced, text.replace('a', "bb").chars().count());

                    let first_code_point = ynz_string_codepoint_at(source, 0);
                    if expected == 0 {
                        assert!(first_code_point.is_null());
                    } else {
                        release_after_checking_count(first_code_point, 1);
                    }

                    let builder = ynz_string_builder_new();
                    ynz_string_builder_append_string(builder, source);
                    ynz_string_builder_append_text(builder, c(b"!\0"));
                    ynz_string_builder_append_text(builder, source);
                    release_after_checking_count(
                        ynz_string_builder_finalize(builder),
                        2 * expected + 1,
                    );

                    let integer = ynz_int_to_string(-120345);
                    release_after_checking_count(integer, 7);
                }
            }
        )*};
    }
    string_count_case! {
        string_count_of_empty_text: "",
        string_count_of_ascii_text: "banana split",
        string_count_of_two_byte_code_points: "caf\u{e9}",
        string_count_of_three_byte_code_points: "\u{65e5}\u{672c}\u{8a9e}",
        string_count_of_four_byte_code_points: "\u{1f600}a\u{1f600}",
        string_count_of_combining_mark_as_its_own_code_point: "e\u{301}a",
        string_count_of_text_with_outer_spaces: "  a b  ",
    }

    // bug: a static string's header has no count (or the runtime's own layout differs from the one codegen emits), so `.count()` of a literal reads a zero or a neighbour's word | tier: High
    #[test]
    fn static_string_header_holds_its_count() {
        static NON_ASCII: StaticString<8> = StaticString::new(*b"caf\xC3\xA9 x\0");
        let pointer = NON_ASCII.string_pointer();
        unsafe {
            assert_eq!(ynz_string_count(pointer), 6);
            ynz_string_release(pointer);
        }
    }

    // bug: ynz_string_byte_count returns the code point count instead of the byte count of a multibyte string | tier: Medium
    #[test]
    fn string_byte_count_vs_code_point_count() {
        // WHY: byteCount must return the byte count, not the code-point count.
        unsafe {
            let s = b"caf\xC3\xA9\0"; // 4 code points, 5 bytes (+ null terminator)
            assert_eq!(ynz_string_byte_count(c(s)), 5);
        }
    }

    /// `string_codepoint_at_case!(case_name: text, index => expected)`: `Some(character)` for an
    /// in-range index, `None` (a null pointer) for an index past the end or below zero.
    macro_rules! string_codepoint_at_case {
        ($($name:ident: $text:expr, $index:expr => $expected:expr,)*) => {$(
            // bug: ynz_string_codepoint_at returns the wrong character for an in-range index, or garbage or a panic instead of null for an out-of-range or negative one | tier: Medium
            #[test]
            fn $name() {
                unsafe {
                    let character = ynz_string_codepoint_at(c($text), $index);
                    let expected: Option<&str> = $expected;
                    match expected {
                        Some(text) => {
                            assert!(!character.is_null());
                            assert_eq!(str_from_ptr(character), text);
                            ynz_string_release(character);
                        }
                        None => assert!(character.is_null()),
                    }
                }
            }
        )*};
    }
    string_codepoint_at_case! {
        string_codepoint_at_ascii: b"hello\0", 1 => Some("e"),
        string_codepoint_at_past_the_end_returns_null: b"hi\0", 10 => None,
        string_codepoint_at_negative_index_returns_null: b"hi\0", -1 => None,
    }

    // bug: ynz_string_contains misses a present substring, finds an absent one, or rejects the empty needle | tier: Medium
    #[test]
    fn string_contains_basic() {
        // WHY: contains must correctly find a substring.
        unsafe {
            assert_eq!(ynz_string_contains(c(b"Hello World\0"), c(b"World\0")), 1);
            assert_eq!(ynz_string_contains(c(b"Hello World\0"), c(b"xyz\0")), 0);
            assert_eq!(ynz_string_contains(c(b"Hello\0"), c(b"\0")), 1); // empty string
        }
    }

    // bug: ynz_string_starts_with matches a prefix anywhere in the string, or misses a real prefix | tier: Medium
    #[test]
    fn string_starts_with() {
        unsafe {
            assert_eq!(
                ynz_string_starts_with(c(b"Hello World\0"), c(b"Hello\0")),
                1
            );
            assert_eq!(
                ynz_string_starts_with(c(b"Hello World\0"), c(b"World\0")),
                0
            );
        }
    }

    // bug: ynz_string_ends_with matches a suffix anywhere in the string, or misses a real suffix | tier: Medium
    #[test]
    fn string_ends_with() {
        unsafe {
            assert_eq!(ynz_string_ends_with(c(b"Hello World\0"), c(b"World\0")), 1);
            assert_eq!(ynz_string_ends_with(c(b"Hello World\0"), c(b"Hello\0")), 0);
        }
    }

    // bug: ynz_string_to_upper returns the text unconverted or wrongly cased | tier: Medium
    #[test]
    fn string_to_upper() {
        unsafe {
            let upper = ynz_string_to_upper(c(b"hello\0"));
            assert!(!upper.is_null());
            assert_eq!(str_from_ptr(upper), "HELLO");
            ynz_string_release(upper);
        }
    }

    // bug: ynz_string_to_lower returns the text unconverted or wrongly cased | tier: Medium
    #[test]
    fn string_to_lower() {
        unsafe {
            let lower = ynz_string_to_lower(c(b"HELLO\0"));
            assert!(!lower.is_null());
            assert_eq!(str_from_ptr(lower), "hello");
            ynz_string_release(lower);
        }
    }

    // bug: ynz_string_trim keeps outer whitespace or removes interior whitespace | tier: Medium
    #[test]
    fn string_trim_removes_whitespace() {
        // WHY: trim must remove leading and trailing whitespace, not interior whitespace.
        unsafe {
            let trimmed = ynz_string_trim(c(b"  hello  \0"));
            assert!(!trimmed.is_null());
            assert_eq!(str_from_ptr(trimmed), "hello");
            ynz_string_release(trimmed);
        }
    }

    // bug: ynz_string_substring slices the wrong half-open range | tier: Medium
    #[test]
    fn string_substring_basic() {
        // WHY: substring must slice by code-point index, not byte index.
        unsafe {
            let sub = ynz_string_substring(c(b"hello\0"), 1, 4); // "ell"
            assert!(!sub.is_null());
            assert_eq!(str_from_ptr(sub), "ell");
            ynz_string_release(sub);
        }
    }

    // bug: ynz_string_grapheme_count counts code points, so a base letter plus a combining accent reports two graphemes | tier: Medium
    #[test]
    fn string_grapheme_count_combining() {
        // WHY: grapheme count must count grapheme clusters, not code points.
        // 'a' + combining acute accent (U+0301) = 1 grapheme cluster, 2 code points.
        unsafe {
            // 'a' = 0x61, U+0301 combining acute = UTF-8 0xCC 0x81
            let s = b"a\xCC\x81\0";
            assert_eq!(ynz_string_grapheme_count(c(s)), 1);
        }
    }

    // bug: the string builder drops or reorders an appended segment, so an interpolated string is wrong | tier: Medium
    #[test]
    fn string_builder_round_trip() {
        // WHY: the builder must correctly assemble multiple segments into a single string.
        // Used by interpolated string codegen: builder_new, N×builder_append, builder_finalize.
        unsafe {
            let b = ynz_string_builder_new();
            ynz_string_builder_append_text(b, c(b"Hello\0"));
            ynz_string_builder_append_text(b, c(b", \0"));
            ynz_string_builder_append_text(b, c(b"World!\0"));
            let result = ynz_string_builder_finalize(b);
            assert!(!result.is_null());
            assert_eq!(str_from_ptr(result), "Hello, World!");
            ynz_string_release(result);
        }
    }

    // bug: ynz_string_builder_drop leaks the builder (observable only by the Miri and ASan leak check) | tier: High
    #[test]
    fn string_builder_drop_cleans_up() {
        // WHY: builder_drop must not leak memory. Valgrind-clean programs depend on this.
        // We can't test for leaks directly, but we can assert no panic occurs.
        let b = ynz_string_builder_new();
        unsafe {
            ynz_string_builder_drop(b);
        }
    }

    // bug: ynz_string_split returns the wrong number of segments or wrong text for a known separator | tier: Medium
    #[test]
    fn string_split_basic() {
        // WHY: split must produce the correct number of segments for a known separator.
        unsafe {
            let parts = ynz_string_split(c(b"a,b,c\0"), c(b",\0"));
            assert!(!parts.is_null());
            assert_eq!(ynz_array_count(parts), 3);
            // String elements are 8-byte pointer cells (by-value ABI): get copies the
            // pointer bits into the out buffer and returns the has-flag.
            let mut bits: i64 = 0;
            let flag = ynz_array_get(parts, 0, (&mut bits as *mut i64) as *mut u8);
            assert_eq!(flag, 1);
            assert_eq!(str_from_ptr(bits as *const u8), "a");
            // ynz_array_drop is element-blind by design (D6) — it frees the pointer-cell
            // buffer, never the strings the cells point to. Real Yinz codegen emits an
            // explicit per-element free for an owned array<string> before the array drop;
            // this test must do the same, or each split-off string leaks (confirmed via
            // Miri, M6 Phase 6b — this test leaked 3 strings before this fix).
            for i in 0..ynz_array_count(parts) {
                let mut elem_bits: i64 = 0;
                let has = ynz_array_get(parts, i, (&mut elem_bits as *mut i64) as *mut u8);
                assert_eq!(has, 1);
                ynz_string_release(elem_bits as *const u8);
            }
            ynz_array_drop(parts);
        }
    }

    // bug: ynz_string_replace leaves the old text or corrupts the surrounding text | tier: Medium
    #[test]
    fn string_replace_basic() {
        // WHY: replace must substitute all occurrences of `from` with `to`.
        unsafe {
            let result = ynz_string_replace(c(b"hello world\0"), c(b"world\0"), c(b"Yinz\0"));
            assert!(!result.is_null());
            assert_eq!(str_from_ptr(result), "hello Yinz");
            ynz_string_release(result);
        }
    }

    // bug: ynz_string_index_of returns the wrong offset on a hit or not -1 on a miss | tier: Medium
    #[test]
    fn string_index_of_found_and_not_found() {
        // WHY: indexOf must return the byte offset on hit and -1 on miss.
        unsafe {
            assert_eq!(ynz_string_index_of(c(b"hello world\0"), c(b"world\0")), 6);
            assert_eq!(ynz_string_index_of(c(b"hello world\0"), c(b"xyz\0")), -1);
        }
    }

    /// One named test per input class of the UTF-8 validator.
    macro_rules! validate_utf8_cases {
        ($($name:ident: $bytes:expr => $expected:expr,)*) => {$(
            // bug: ynz_string_validate_utf8 accepts an ill-formed byte sequence (or rejects a well-formed one), so invalid text enters a string | tier: High
            #[test]
            fn $name() {
                let bytes: &[u8] = $bytes;
                assert_eq!(
                    unsafe { ynz_string_validate_utf8(bytes.as_ptr(), bytes.len()) },
                    $expected
                );
            }
        )*};
    }
    validate_utf8_cases! {
        string_validate_utf8_ascii: b"hello" => 1,
        string_validate_utf8_two_byte_sequence: b"\xC3\xA9" => 1,
        string_validate_utf8_orphan_continuation_byte: b"\x80" => 0,
    }
}

// ── M5 P4a: array runtime tests ───────────────────────────────────────────────
#[cfg(test)]
mod array_runtime {
    use super::*;

    /// Push one i64 by value through the byte-pointer ABI.
    unsafe fn push_i64(arr: *mut YnzArray, v: i64) {
        ynz_array_push(arr, (&v as *const i64) as *const u8);
    }

    /// Get one i64 element; returns (has_flag, value).
    unsafe fn get_i64(arr: *const YnzArray, idx: i64) -> (i64, i64) {
        let mut out: i64 = 0;
        let flag = ynz_array_get(arr, idx, (&mut out as *mut i64) as *mut u8);
        (flag, out)
    }

    // bug: ynz_array_new_sized returns an array whose count is not its capacity, or whose cells are not writable, so a struct-of-arrays column reads or writes out of bounds | tier: High
    #[test]
    fn array_new_sized_len_cap_set_drop() {
        // WHY: guards the SoA sized-constructor contract (v0.3-M5 P5 / D2):
        // len == cap at birth, header fields honest (count reads cap), cells
        // writable via ynz_array_set, and the ordinary element-blind drop path
        // frees the exact cap × elem_size buffer (D6 — same header, same drop).
        unsafe {
            let arr = ynz_array_new_sized(8, 5);
            assert!(!arr.is_null(), "ynz_array_new_sized must return non-null");
            assert_eq!(ynz_array_count(arr), 5, "len must be pre-set to cap");
            let v: i64 = 42;
            ynz_array_set(arr, 4, (&v as *const i64) as *const u8, None, 0);
            let (flag, got) = get_i64(arr, 4);
            assert_eq!(flag, 1, "index 4 must be in range (len == cap == 5)");
            assert_eq!(got, 42, "set/get roundtrip through the sized buffer");
            ynz_array_drop(arr);
        }
    }

    // bug: ynz_array_push copies the wrong number of bytes, or ynz_array_get returns a wrong value or an unzeroed out-buffer for an out-of-range index | tier: High
    #[test]
    fn array_new_push_get_count() {
        // WHY: guards that ynz_array_new initialises a valid empty array and that
        // ynz_array_push copies elem_size bytes correctly. Any regression in the
        // elem_size arithmetic or the has-flag return trips these asserts.
        unsafe {
            let arr = ynz_array_new(8);
            assert!(!arr.is_null(), "ynz_array_new must return non-null");
            assert_eq!(ynz_array_count(arr), 0, "new array must have count 0");

            push_i64(arr, 10);
            push_i64(arr, 20);
            push_i64(arr, 30);
            assert_eq!(ynz_array_count(arr), 3, "count must equal number of pushes");

            assert_eq!(get_i64(arr, 0), (1, 10), "get(0) must return (1, 10)");
            assert_eq!(get_i64(arr, 2), (1, 30), "get(2) must return (1, 30)");
            assert_eq!(
                get_i64(arr, 3),
                (0, 0),
                "get(OOB) must return flag 0 and zero the out buffer"
            );

            ynz_array_drop(arr);
        }
    }

    // bug: array growth past the initial capacity loses or corrupts stored elements | tier: High
    #[test]
    fn array_push_beyond_initial_capacity_grows() {
        // WHY: INITIAL_ARRAY_CAPACITY = 8; pushing 16 elements forces one growth step
        // (counted alloc-new + copy + free-old — no realloc). Verifies growth preserves
        // element bytes.
        unsafe {
            let arr = ynz_array_new(8);
            for i in 0..16i64 {
                push_i64(arr, i * 100);
            }
            assert_eq!(
                ynz_array_count(arr),
                16,
                "must have 16 elements after growth"
            );
            assert_eq!(
                get_i64(arr, 15),
                (1, 1500),
                "element 15 must be 15*100 = 1500"
            );
            ynz_array_drop(arr);
        }
    }

    // bug: a multibyte element is stored by reference, not copied, so clobbering the source or growing the array changes the stored element | tier: High
    #[test]
    fn array_multibyte_elements_stored_by_value() {
        // WHY: the by-value contract itself — a 16-byte element (a two-field shape's
        // worth of bytes) is COPIED inline at push/set time; mutating or dropping the
        // source afterwards must not affect the stored element. get/set round-trip
        // through elem_size-wide memcpy, including across a growth step.
        unsafe {
            let arr = ynz_array_new(16);
            for i in 0..10i64 {
                let mut elem = [i, i * 10];
                ynz_array_push(arr, elem.as_ptr() as *const u8);
                // Clobber the source AFTER the push — the array owns its own copy.
                elem[0] = -1;
                elem[1] = -1;
                // Read `elem` back so the clobber isn't a compiler-eliminable dead store —
                // the proof this test cares about is the LATER ynz_array_get assertion on
                // the array's own stored copy, but the clobber itself must actually execute.
                std::hint::black_box(elem);
            }
            assert_eq!(ynz_array_count(arr), 10);

            let mut out = [0i64; 2];
            let flag = ynz_array_get(arr, 9, out.as_mut_ptr() as *mut u8);
            assert_eq!(flag, 1);
            assert_eq!(
                out,
                [9, 90],
                "element bytes must survive source clobber + growth"
            );

            let replacement = [7i64, 70];
            ynz_array_set(arr, 4, replacement.as_ptr() as *const u8, None, 0);
            let flag = ynz_array_get(arr, 4, out.as_mut_ptr() as *mut u8);
            assert_eq!(flag, 1);
            assert_eq!(out, [7, 70], "set must overwrite the full 16-byte cell");

            let flag = ynz_array_get(arr, 10, out.as_mut_ptr() as *mut u8);
            assert_eq!(flag, 0);
            assert_eq!(out, [0, 0], "OOB get must zero all elem_size bytes");

            ynz_array_drop(arr);
        }
    }
}

// ── M8 P6: bignum runtime — `number<N>` for N > 34 ──────────────────────────
//
// Bignum values at the ABI boundary are null-terminated decimal strings
// (pointer to i8). Every result string comes from the counted heap-string
// allocator (`heap_string_from_str`), so it is a heap string like any other:
// the caller owns it and `ynz_string_release` releases it. Generated code releases only
// the temporaries `print`/`${}` make of numbers; the scope-exit release pass frees the rest.

use ynz_numerics::decimal_n::{
    add as bignum_add_op, compare as bignum_compare_op, div as bignum_div_op, format_bignum,
    mul as bignum_mul_op, parse_bignum, sub as bignum_sub_op,
};
use ynz_numerics::BigNum;

/// Parse a decimal string and compute `a + b` at `precision` digits.
/// Returns a newly-allocated C string. Caller owns the memory.
///
/// # Safety
/// `a` and `b` must be valid null-terminated UTF-8 strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_bignum_add(a: *const i8, b: *const i8, precision: u16) -> *mut i8 {
    bignum_binop(a, b, precision, bignum_add_op)
}

/// Subtract: `a - b` at `precision` digits.
///
/// # Safety
/// Same as `ynz_bignum_add`.
#[no_mangle]
pub unsafe extern "C" fn ynz_bignum_sub(a: *const i8, b: *const i8, precision: u16) -> *mut i8 {
    bignum_binop(a, b, precision, bignum_sub_op)
}

/// Multiply: `a * b` at `precision` digits.
///
/// # Safety
/// Same as `ynz_bignum_add`.
#[no_mangle]
pub unsafe extern "C" fn ynz_bignum_mul(a: *const i8, b: *const i8, precision: u16) -> *mut i8 {
    bignum_binop(a, b, precision, bignum_mul_op)
}

/// Divide: `a / b` at `precision` digits.
///
/// # Safety
/// Same as `ynz_bignum_add`.
#[no_mangle]
pub unsafe extern "C" fn ynz_bignum_div(a: *const i8, b: *const i8, precision: u16) -> *mut i8 {
    bignum_binop(a, b, precision, bignum_div_op)
}

/// Compare `left_text` and `right_text` as exact decimal numbers: -1 (left < right), 0 (equal),
/// 1 (left > right), or 2 (unordered: either side is NaN, so every ordering test is false and
/// only `!=` holds).
///
/// Both texts are parsed at `precision` digits like the arithmetic above, so a compare sees
/// the same rounded operands a `+` would. `2.5` equals `2.50`, and `9` is less than `10`.
/// O(digits) time and memory; allocates nothing the caller must release.
///
/// # Safety
/// `left_text` and `right_text` must be valid null-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn ynz_bignum_compare(
    left_text: *const i8,
    right_text: *const i8,
    precision: u16,
) -> i32 {
    let left = parse_bignum_operand(left_text, precision);
    let right = parse_bignum_operand(right_text, precision);
    match bignum_compare_op(&left, &right) {
        Some(std::cmp::Ordering::Less) => -1,
        Some(std::cmp::Ordering::Equal) => 0,
        Some(std::cmp::Ordering::Greater) => 1,
        None => 2,
    }
}

/// Negate: `0 - text` at `precision` digits (the same result a decimal128 `0 - text` gives).
///
/// # Safety
/// Same as `ynz_bignum_add`.
#[no_mangle]
pub unsafe extern "C" fn ynz_bignum_neg(text: *const i8, precision: u16) -> *mut i8 {
    bignum_binop(c"0".as_ptr().cast(), text, precision, bignum_sub_op)
}

/// Parse one bignum operand of an arithmetic or comparison entry point. Text that is not a
/// number is a compiler bug (every bignum text comes from a bignum operation or a decimal128
/// conversion): abort loudly rather than compute with a made-up zero.
///
/// # Safety
/// `text` must be a valid null-terminated string.
unsafe fn parse_bignum_operand(text: *const i8, precision: u16) -> BigNum {
    let parsed = std::ffi::CStr::from_ptr(text)
        .to_str()
        .ok()
        .and_then(|decimal_text| parse_bignum(decimal_text, precision));
    match parsed {
        Some(number) => number,
        None => {
            eprintln!(
                "INTERNAL ERROR: a bignum operation was given text that is not a number. \
                 This is a compiler bug — please file an issue at \
                 https://github.com/yinz-lang/yinz/issues with the source file attached."
            );
            std::process::abort();
        }
    }
}

/// Convert a bignum (null-terminated decimal string) to the nearest `f64`.
///
/// Backs `(number<N>).toFloat()` and `.toInt()` for N > 34, the same f64 route the
/// decimal128 path takes (`ynz_decimal_to_float`). A bignum string is produced only by
/// `format_bignum`, so it always parses; a string that does not is a runtime-contract
/// breach and yields NaN (which `.toInt()` turns into `nothing`) rather than a silent 0.
///
/// # Safety
/// `num_ptr` must be a valid null-terminated C string.
#[no_mangle]
pub unsafe extern "C" fn ynz_bignum_to_float(num_ptr: *const i8) -> f64 {
    std::ffi::CStr::from_ptr(num_ptr)
        .to_str()
        .ok()
        .and_then(|text| text.parse::<f64>().ok())
        .unwrap_or(f64::NAN)
}

/// Helper: parse, apply op, format, return as heap-allocated C string.
///
/// # Safety
/// `left_text` and `right_text` must be valid null-terminated UTF-8 strings.
unsafe fn bignum_binop(
    left_text: *const i8,
    right_text: *const i8,
    precision: u16,
    op: fn(&BigNum, &BigNum) -> BigNum,
) -> *mut i8 {
    let left = parse_bignum_operand(left_text, precision);
    let right = parse_bignum_operand(right_text, precision);
    let result = op(&left, &right);
    let formatted = format_bignum(&result);
    if formatted.as_bytes().contains(&0) {
        eprintln!(
            "INTERNAL ERROR: bignum formatting produced an unexpected NUL byte. \
                  This is a compiler bug — please file an issue at \
                  https://github.com/yinz-lang/yinz/issues with the source file attached."
        );
        std::process::abort();
    }
    // A high-precision `number` is a heap string like any other: it must come from the ONE
    // counted, libc-`malloc` string allocator (`heap_string_from_str`), never `CString::into_raw`
    // (the Rust allocator, invisible to the string alloc/free counter and not freeable by
    // `ynz_string_release`).
    heap_string_from_str(&formatted) as *mut i8
}

// The CPU-parallel join shim tests exercise the three production C-ABI shims in isolation —
// without any Yinz codegen involved — pinning the poll-based join ABI contract so codegen can
// emit calls against it without re-litigating the runtime semantics.
//
// All tests run through a real Tokio runtime (not mocked) to confirm:
//   1. value roundtrip per return class — int, float (bit-cast), pointer, decimal128
//      ([lo, hi] with an explicit 16-byte-aligned i128 load), and the `T errors` pair —
//      the result bytes ynz_rt_join_poll writes match what fn_ptr returned, no truncation
//   2. saturation — i64::MIN/i64::MAX survive the [i64;2] ABI AND ≥600 concurrent joins
//      complete without deadlock (poll-based join never parks a thread)
//   3. drop-detach — ynz_rt_join_handle_free frees the handle Box (proven by a drop-probe
//      counter, not just a "ran" witness) while the detached child still completes
//   4. panic re-raise — a panicking child propagates via resume_unwind to the parent
//   5. pre-init discard — spawn before ynz_rt_init returns null (the documented discard signal)
//
// The Context<'_> is obtained from inside a real Future::poll via `with_cx` — never a
// fabricated waker (the M2-HALT corpse) — matching the runtime contract that waker_ctx
// points to a &mut Context<'_> from the enclosing state machine's poll.
#[cfg(test)]
mod m3d_join_shims {
    use super::*;
    use runtime::{ynz_rt_join_handle_free, ynz_rt_join_poll};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    // The canonical spike-frame layout constants the runtime reads on drop. Tests plant the
    // same discriminator + handle slots codegen emits, so they import the shared constants
    // rather than hardcoding 0x5350 / frame offsets at each spawn site.
    use ynz_abi::{
        FRAME_HEADER_SIZE, SPIKE_FRAME_DISCRIMINATOR_OFFSET, SPIKE_FRAME_TAG,
        SPIKE_HANDLE_BASE_OFFSET, SPIKE_HANDLE_SLOT_BYTES,
    };

    // A trivially-copyable int result: [42, 0]
    extern "C-unwind" fn returns_42(_ctx: *mut u8) -> YnzCpuResult {
        YnzCpuResult([42, 0])
    }

    // Returns saturated values to confirm [i64::MIN, i64::MAX] survives the ABI.
    extern "C-unwind" fn returns_saturated(_ctx: *mut u8) -> YnzCpuResult {
        YnzCpuResult([i64::MIN, i64::MAX])
    }

    // Spawn a blocking task that panics and return the heap-boxed CpuJoinHandle pointer.
    //
    // Bypasses ynz_rt_spawn_blocking_joinable to avoid the extern "C" fn pointer boundary,
    // which in Rust 1.71+ turns panics into aborts (RFC 2945, Rust tracking issue #96300).
    // The test exercises ynz_rt_join_poll's Ready(Err(panic)) branch directly — the
    // mechanism under test is the resume_unwind call in join_poll, not the fn_ptr boundary.
    fn spawn_panicking_handle() -> *mut u8 {
        use crate::runtime::CpuJoinHandle;
        let join_handle = tokio::task::spawn_blocking(|| -> YnzCpuResult {
            panic!("intentional panic from CPU child");
        });
        // Box the handle to match the heap layout produced by ynz_rt_spawn_blocking_joinable.
        // CpuJoinHandle::new is pub(crate) precisely to enable this test path; the inner
        // field is private so external callers cannot directly .abort() or .poll() the handle.
        let boxed = Box::new(CpuJoinHandle::new(join_handle));
        Box::into_raw(boxed) as *mut u8
    }

    // Helper: yields the inner poll result from a closure that receives a real Context<'_>.
    //
    // This is the only correct way to get a real Context<'_> — fabricating a waker would
    // violate the waker-forwarding invariant and is exactly what the M2-HALT corpse did.
    async fn with_cx<F, R>(f: F) -> R
    where
        F: FnOnce(&mut std::task::Context<'_>) -> R,
    {
        // A one-shot future that captures the context and calls f.
        // Unpin: Option<F> and PhantomData are both Unpin when F: Unpin (closure is Unpin).
        struct CaptureCtx<F, R>(Option<F>, std::marker::PhantomData<R>);
        impl<F: Unpin, R> Unpin for CaptureCtx<F, R> {}
        impl<F, R> std::future::Future for CaptureCtx<F, R>
        where
            F: FnOnce(&mut std::task::Context<'_>) -> R,
        {
            type Output = R;
            fn poll(
                self: std::pin::Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<R> {
                // SAFETY: CaptureCtx is Unpin (declared above); get_unchecked_mut is safe here.
                let inner = unsafe { self.get_unchecked_mut() };
                let f = inner.0.take().expect("polled twice");
                std::task::Poll::Ready(f(cx))
            }
        }
        CaptureCtx::<F, R>(Some(f), std::marker::PhantomData).await
    }

    // float result: the f64 is bit-cast (NOT truncated) into the low i64 word.
    extern "C-unwind" fn returns_float(_ctx: *mut u8) -> YnzCpuResult {
        YnzCpuResult([(std::f64::consts::PI).to_bits() as i64, 0])
    }

    // heap-pointer result (string/array/map class): an arbitrary pointer-shaped bit pattern
    // in the low word. The runtime treats it as opaque bits — it does not dereference it.
    extern "C-unwind" fn returns_ptr_bits(_ctx: *mut u8) -> YnzCpuResult {
        YnzCpuResult([0x0000_7FFF_DEAD_C0DE_u64 as i64, 0])
    }

    // number/decimal128 result: a 128-bit value split little-endian into [lo_word, hi_word].
    // Uses a value with non-trivial bits in BOTH words so a lo/hi swap or a dropped high word
    // would fail the reconstruction assertion.
    const DECIMAL128_TEST_VALUE: u128 = 0x1234_5678_9ABC_DEF0_0FED_CBA9_8765_4321_u128;
    extern "C-unwind" fn returns_decimal128(_ctx: *mut u8) -> YnzCpuResult {
        let lo = DECIMAL128_TEST_VALUE as u64;
        let hi = (DECIMAL128_TEST_VALUE >> 64) as u64;
        YnzCpuResult([lo as i64, hi as i64])
    }

    // `T errors` (error-channel pair) result: [err_tag, ok_bits]. err_tag != 0 marks the
    // error variant; the ok word carries whatever the codegen packs alongside.
    extern "C-unwind" fn returns_error_pair(_ctx: *mut u8) -> YnzCpuResult {
        YnzCpuResult([7, 0])
    }

    // Poll a freshly spawned handle to Ready and return the 16 bytes written to result_out.
    // 16-byte aligned result slot via #[repr(align(16))] so the decimal128/i128 read path is
    // exercised under the alignment the frame result slot guarantees.
    #[repr(C, align(16))]
    struct AlignedResultSlot([i64; 2]);

    // Time: O(n) where n = number of Pending polls before the blocking task completes
    // (one yield-to-executor cycle per Pending). Space: O(1) — a single 16-byte result slot.
    async fn spawn_join_collect(
        fn_ptr: extern "C-unwind" fn(*mut u8) -> YnzCpuResult,
    ) -> AlignedResultSlot {
        unsafe {
            let handle_ptr =
                ynz_rt_spawn_blocking_joinable(fn_ptr, std::ptr::null_mut(), 0, None, 0);
            assert!(!handle_ptr.is_null(), "spawn must return a non-null handle");

            let mut slot = AlignedResultSlot([0i64; 2]);
            let result_ptr = slot.0.as_mut_ptr() as *mut u8;

            // Poll until Ready — yield to the executor between Pending cycles so the blocking
            // pool can make progress without a busy loop.
            loop {
                let status = with_cx(|cx| {
                    let waker_ctx = cx as *mut std::task::Context<'_> as *mut u8;
                    ynz_rt_join_poll(handle_ptr, waker_ctx, result_ptr)
                })
                .await;
                if status == 0 {
                    break;
                }
                tokio::task::yield_now().await;
            }
            slot
        }
    }

    /// `join_poll_result_case!(case_name: child_fn => expected_words)`: a joined cpu task's
    /// 16-byte result reaches the caller's result slot as exactly the two words the child
    /// returned, and the 16-aligned slot also reads back as the matching i128 (the decimal128
    /// load); `expected_words` is `[low_word, high_word]` for each result class.
    macro_rules! join_poll_result_case {
        ($($name:ident: $child:ident => $expected_words:expr,)*) => {$(
            // bug: ynz_rt_join_poll writes a wrong or partial word of a joined cpu task's 16-byte result (an int, saturated halves sign-extended, an f64 int-cast instead of bit-cast, clobbered pointer bits, swapped decimal128 lo/hi, a dropped err_tag or ok word), or the slot is not 16-byte aligned for the i128 load | tier: High
            #[tokio::test]
            async fn $name() {
                let slot = spawn_join_collect($child).await;
                assert_eq!(slot.0, $expected_words, "result words must survive the ABI unchanged");
                let slot_address = slot.0.as_ptr() as usize;
                assert_eq!(
                    slot_address % 16,
                    0,
                    "the result slot must be 16-byte aligned (a misaligned i128 load is SIGBUS or silently wrong)"
                );
                // SAFETY: slot_address is 16-byte aligned (asserted above) and points to 16 valid bytes.
                let as_i128 = unsafe { (slot.0.as_ptr() as *const u128).read() };
                let [low_word, high_word] = $expected_words;
                assert_eq!(as_i128, ((high_word as u64 as u128) << 64) | (low_word as u64 as u128));
            }
        )*};
    }
    join_poll_result_case! {
        value_roundtrip_int: returns_42 => [42, 0],
        value_roundtrip_saturation: returns_saturated => [i64::MIN, i64::MAX],
        value_roundtrip_float: returns_float => [std::f64::consts::PI.to_bits() as i64, 0],
        value_roundtrip_ptr: returns_ptr_bits => [0x0000_7FFF_DEAD_C0DE_u64 as i64, 0],
        value_roundtrip_decimal128_aligned: returns_decimal128 => [DECIMAL128_TEST_VALUE as u64 as i64, (DECIMAL128_TEST_VALUE >> 64) as u64 as i64],
        value_roundtrip_error_pair: returns_error_pair => [7, 0],
    }

    // bug: ynz_rt_join_handle_free on a handle mid-flight frees the child's ctx copy or stops the child, so a cancelled parent crashes the child or loses its completion | tier: High
    #[tokio::test]
    async fn drop_detach_no_uaf() {
        // WHY: guards ynz_rt_join_handle_free — dropping a handle mid-flight must not
        // UAF or double-free. An Arc<AtomicBool> witness lets us confirm the child ran to
        // completion AND that the ctx-copy heap buffer reached the child intact despite
        // the parent having freed the join handle.
        //
        // Allocation ledger (the detach path):
        //   ALLOC 1: Arc<AtomicBool> (parent holds ref; clone into ctx = ref 2)
        //   ALLOC 2: ctx heap copy (ynz_rt_spawn_blocking_joinable copies 16 bytes)
        //   ALLOC 3: Box<CpuJoinHandle> (returned as handle_ptr)
        //   FREE  3: ynz_rt_join_handle_free drops Box<CpuJoinHandle> (detaches task)
        //   FREE  2: FrameDropGuard inside child closure frees the ctx heap copy on return
        //   FREE  1: Arc dropped by child (sets flag), outer Arc dropped at test end
        // Expected: no UAF (FREE 2 happens inside the child, after the child runs; the
        // parent's ynz_rt_join_handle_free dropped only the Box — not the ctx copy).
        let completed = Arc::new(AtomicBool::new(false));
        let completed_clone = completed.clone();

        // Capture the Arc pointer as a raw ptr in ctx (16 bytes: pointer + sentinel).
        // The child reads it out, runs to completion, and sets the flag.
        let arc_ptr = Arc::into_raw(completed_clone) as u64;
        // `[u64; 2]` (not `[u8; 16]`) — confirmed live under Miri (M6 Phase 6b): a
        // `[u8; N]` array only guarantees 1-byte alignment; storing as `u64` directly
        // gives the natural alignment `sets_flag_and_returns` below requires when it reads
        // back through `*const u64`.
        let mut ctx_data: [u64; 2] = [arc_ptr, 0xCAFE_BABE];

        extern "C-unwind" fn sets_flag_and_returns(ctx: *mut u8) -> YnzCpuResult {
            // Read the Arc pointer back and signal completion.
            // SAFETY: ctx is valid for 16 bytes (caller guarantee).
            let arc_ptr = unsafe { (ctx as *const u64).read() };
            let arc: Arc<AtomicBool> = unsafe { Arc::from_raw(arc_ptr as *const AtomicBool) };
            arc.store(true, Ordering::Release);
            // Arc drops here — release ref from the child.
            YnzCpuResult([0, 0])
        }

        unsafe {
            let handle_ptr = ynz_rt_spawn_blocking_joinable(
                sets_flag_and_returns,
                ctx_data.as_mut_ptr() as *mut u8,
                std::mem::size_of_val(&ctx_data) as i64,
                None,
                0,
            );
            assert!(!handle_ptr.is_null());

            // Drop the handle immediately — parent is "cancelled mid-join".
            ynz_rt_join_handle_free(handle_ptr);
        }

        // Give the blocking task time to run and set the flag.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        assert!(
            completed.load(Ordering::Acquire),
            "child must have run to completion even after parent dropped the handle"
        );
    }

    // bug: ynz_rt_join_handle_free leaks the handle Box (never dropped), or aborts on a null handle | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn handle_free_detaches_and_frees_box() {
        // WHY: the drop-detach contract has two halves the plan requires PROVEN separately:
        //   (1) the child task runs to completion after the parent frees the handle (detach), and
        //   (2) the handle's heap Box is actually FREED, not leaked.
        // An Arc<bool> "ran" witness only proves (1). Half (2) — the FREE — is proven here with a
        // per-handle drop-probe counter: CpuJoinHandle::Drop increments the counter exactly when
        // THIS Box is dropped. A leak would leave the counter at 0; a detach-only path would still
        // run the child but never increment. The counter is Arc-local so concurrent drops from
        // other parallel tests can never bleed into this assertion window. This is the allocation
        // ledger the plan asks for: free-count == 1 for the one handle allocated.
        use crate::runtime::CpuJoinHandle;
        use std::sync::atomic::AtomicUsize;

        let completed = Arc::new(AtomicBool::new(false));
        let completed_child = completed.clone();

        // Box-free probe: incremented exactly once, when this CpuJoinHandle's Box is dropped.
        let free_count = Arc::new(AtomicUsize::new(0));

        // Build the handle the same way ynz_rt_spawn_blocking_joinable does (Box<CpuJoinHandle>),
        // but with a drop probe injected so the FREE is observable. Going through CpuJoinHandle::new
        // keeps the construction identical to the production path.
        let join_handle = tokio::task::spawn_blocking(move || -> YnzCpuResult {
            completed_child.store(true, Ordering::Release);
            YnzCpuResult([0, 0])
        });
        let mut cpu_handle = CpuJoinHandle::new(join_handle);
        cpu_handle.set_drop_probe(Arc::clone(&free_count));
        let handle_ptr = Box::into_raw(Box::new(cpu_handle)) as *mut u8;

        // Parent cancels mid-join: free the handle before collecting any result.
        unsafe {
            ynz_rt_join_handle_free(handle_ptr);
        }

        // (2) The Box was freed exactly once — proven by the drop-probe counter, not by "ran".
        assert_eq!(
            free_count.load(Ordering::SeqCst),
            1,
            "ynz_rt_join_handle_free must drop (free) the handle Box exactly once — \
             a leak leaves this at 0"
        );

        // (1) The detached child still runs to completion (its ctx copy outlives the handle free).
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            completed.load(Ordering::Acquire),
            "detached child must run to completion after the handle was freed"
        );

        // Idempotence half of the contract: freeing a null handle is a no-op (never aborts).
        unsafe {
            ynz_rt_join_handle_free(std::ptr::null_mut());
        }
    }

    use std::sync::atomic::AtomicI64;

    fn wait_until(mut condition: impl FnMut() -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while !condition() {
            assert!(
                std::time::Instant::now() < deadline,
                "condition not met within 20s"
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    static RUNNING_GATE_OPEN: AtomicBool = AtomicBool::new(false);
    static RUNNING_RELEASE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static RUNNING_RELEASED_WORDS: AtomicI64 = AtomicI64::new(0);

    extern "C" fn release_after_running_detach(low_word: i64, high_word: i64) {
        RUNNING_RELEASED_WORDS.fetch_add(low_word * 1000 + high_word, Ordering::SeqCst);
        RUNNING_RELEASE_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    extern "C-unwind" fn returns_after_gate_opens(_ctx: *mut u8) -> YnzCpuResult {
        wait_until(|| RUNNING_GATE_OPEN.load(Ordering::SeqCst));
        YnzCpuResult([42, 7])
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn high_detached_cpu_child_result_leaks_when_the_handle_is_freed_while_the_child_runs() {
        let handle_ptr = unsafe {
            ynz_rt_spawn_blocking_joinable(
                returns_after_gate_opens,
                std::ptr::null_mut(),
                0,
                Some(release_after_running_detach),
                0,
            )
        };
        assert!(!handle_ptr.is_null());
        unsafe { ynz_rt_join_handle_free(handle_ptr) };
        assert_eq!(RUNNING_RELEASE_COUNT.load(Ordering::SeqCst), 0);

        RUNNING_GATE_OPEN.store(true, Ordering::SeqCst);
        wait_until(|| RUNNING_RELEASE_COUNT.load(Ordering::SeqCst) >= 1);
        std::thread::sleep(std::time::Duration::from_millis(100));

        assert_eq!(RUNNING_RELEASE_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(RUNNING_RELEASED_WORDS.load(Ordering::SeqCst), 42_007);
    }

    static FINISHED_RELEASE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static FINISHED_RELEASED_WORDS: AtomicI64 = AtomicI64::new(0);

    extern "C" fn release_after_finished_detach(low_word: i64, high_word: i64) {
        FINISHED_RELEASED_WORDS.fetch_add(low_word * 1000 + high_word, Ordering::SeqCst);
        FINISHED_RELEASE_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    extern "C-unwind" fn returns_at_once(_ctx: *mut u8) -> YnzCpuResult {
        YnzCpuResult([42, 7])
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn high_unclaimed_cpu_child_result_leaks_when_the_handle_is_freed_after_the_child_finished(
    ) {
        let handle_ptr = unsafe {
            ynz_rt_spawn_blocking_joinable(
                returns_at_once,
                std::ptr::null_mut(),
                0,
                Some(release_after_finished_detach),
                0,
            )
        };
        assert!(!handle_ptr.is_null());
        wait_until(|| unsafe {
            (*(handle_ptr as *mut runtime::CpuJoinHandle)).child_is_finished()
        });
        assert_eq!(FINISHED_RELEASE_COUNT.load(Ordering::SeqCst), 0);

        unsafe { ynz_rt_join_handle_free(handle_ptr) };

        assert_eq!(FINISHED_RELEASE_COUNT.load(Ordering::SeqCst), 1);
        assert_eq!(FINISHED_RELEASED_WORDS.load(Ordering::SeqCst), 42_007);
    }

    static CONSUMED_RELEASE_COUNT: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn release_after_consumed_poll(_low_word: i64, _high_word: i64) {
        CONSUMED_RELEASE_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    #[tokio::test]
    async fn high_cpu_child_result_claimed_by_the_join_poll_is_released_by_the_runtime_too() {
        unsafe {
            let handle_ptr = ynz_rt_spawn_blocking_joinable(
                returns_at_once,
                std::ptr::null_mut(),
                0,
                Some(release_after_consumed_poll),
                0,
            );
            assert!(!handle_ptr.is_null());
            let mut slot = AlignedResultSlot([0i64; 2]);
            let result_ptr = slot.0.as_mut_ptr() as *mut u8;
            loop {
                let status = with_cx(|cx| {
                    let waker_ctx = cx as *mut std::task::Context<'_> as *mut u8;
                    ynz_rt_join_poll(handle_ptr, waker_ctx, result_ptr)
                })
                .await;
                if status == 0 {
                    break;
                }
                tokio::task::yield_now().await;
            }
            assert_eq!(slot.0, [42, 7]);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(CONSUMED_RELEASE_COUNT.load(Ordering::SeqCst), 0);
    }

    static RACED_RELEASE_COUNT: AtomicUsize = AtomicUsize::new(0);

    extern "C" fn release_after_raced_detach(_low_word: i64, _high_word: i64) {
        RACED_RELEASE_COUNT.fetch_add(1, Ordering::SeqCst);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn high_cpu_child_result_is_released_twice_or_never_when_the_handle_is_freed_as_the_child_finishes(
    ) {
        const RACES: usize = 400;
        for round in 0..RACES {
            let handle_ptr = unsafe {
                ynz_rt_spawn_blocking_joinable(
                    returns_at_once,
                    std::ptr::null_mut(),
                    0,
                    Some(release_after_raced_detach),
                    0,
                )
            };
            assert!(!handle_ptr.is_null());
            for _ in 0..(round % 40) * 50 {
                std::hint::spin_loop();
            }
            unsafe { ynz_rt_join_handle_free(handle_ptr) };
        }
        wait_until(|| RACED_RELEASE_COUNT.load(Ordering::SeqCst) >= RACES);
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert_eq!(RACED_RELEASE_COUNT.load(Ordering::SeqCst), RACES);
    }

    // bug: ynz_rt_spawn_blocking_joinable leaks its ctx copy, frees it twice, or hands the child a ctx whose bytes differ from the parent's | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    // Time: O(n) where n = number of Pending polls before the blocking task completes  Space: O(1) — single result slot.
    async fn joinable_spawn_frees_ctx_copy_exactly_once() {
        // WHY: Step 5's ctx-free accounting requires that the FrameDropGuard ctx COPY made by
        // the REAL ynz_rt_spawn_blocking_joinable is freed exactly once (no leak) when the spawn
        // closure completes. Constructing a CpuJoinHandle directly (as handle_free_detaches_and_
        // frees_box does) makes no ctx copy, so it cannot prove this half. This test drives the
        // real FFI entry point with a NON-NULL ctx so the ctx copy actually happens, then asserts
        // the ctx heap buffer's FREE — not merely that the child "ran" — via a per-spawn drop
        // probe on the ctx FrameDropGuard. The process-global ynz_alloc/ynz_free counters can't
        // see this free: the ctx copy uses the Rust allocator and the lib unit-test binary never
        // calls ynz_rt_init. A leak would leave the probe at 0; a double-free would abort.
        use crate::runtime::arm_ctx_free_probe;
        use std::sync::atomic::AtomicUsize;

        // The child reads both words of its 16-byte ctx copy to prove every byte survived the
        // copy, then returns them.
        extern "C-unwind" fn echo_ctx_words(ctx: *mut u8) -> YnzCpuResult {
            assert!(!ctx.is_null(), "ctx copy must be non-null in the child");
            // SAFETY: ynz_rt_spawn_blocking_joinable copied ctx_size (16) bytes into this buffer.
            let first_word = unsafe { (ctx as *const i64).read_unaligned() };
            let second_word = unsafe { (ctx as *const i64).add(1).read_unaligned() };
            YnzCpuResult([first_word, second_word])
        }

        let ctx_free_count = Arc::new(AtomicUsize::new(0));

        let mut ctx_words: [i64; 2] = [0x1234_5678, 0xDEAD_BEEF_i64];
        let ctx_ptr = ctx_words.as_mut_ptr() as *mut u8;

        // Arm the probe on THIS thread, then call the real FFI fn on THIS thread — the probe is
        // read at guard construction (caller's thread) and baked into the guard before it moves
        // into the blocking-pool closure.
        arm_ctx_free_probe(Arc::clone(&ctx_free_count));
        let handle_ptr = unsafe {
            ynz_rt_spawn_blocking_joinable(
                echo_ctx_words,
                ctx_ptr,
                std::mem::size_of_val(&ctx_words) as i64,
                None,
                0,
            )
        };
        assert!(!handle_ptr.is_null(), "spawn must return a non-null handle");

        // Poll to Ready so the child closure runs to completion and its ctx FrameDropGuard drops.
        let mut slot = [0i64; 2];
        let result_ptr = slot.as_mut_ptr() as *mut u8;
        loop {
            let status = with_cx(|cx| {
                let waker_ctx = cx as *mut std::task::Context<'_> as *mut u8;
                unsafe { ynz_rt_join_poll(handle_ptr, waker_ctx, result_ptr) }
            })
            .await;
            if status == 0 {
                break;
            }
            tokio::task::yield_now().await;
        }

        assert_eq!(
            slot,
            [0x1234_5678, 0xDEAD_BEEF_i64],
            "child must observe every copied ctx byte, and both result words must reach the joiner"
        );
        assert_eq!(
            ctx_free_count.load(Ordering::SeqCst),
            1,
            "the ctx heap copy made by ynz_rt_spawn_blocking_joinable must be freed exactly once \
             — a leak leaves this at 0"
        );
    }

    // bug: ynz_rt_spawn_blocking_joinable called before ynz_rt_init panics or aborts instead of returning a null discard handle | tier: High
    #[test]
    fn spawn_before_init_returns_null() {
        // WHY: outside any Tokio context AND with the global RUNTIME uninitialised,
        // ynz_rt_spawn_blocking_joinable must DISCARD (return null) with a warning rather than
        // panic or abort — mirroring ynz_rt_spawn's pre-init/post-shutdown discard contract.
        // The doc names null as the pre-init/post-shutdown signal; this pins that the early-return
        // ladder actually produces null in that state.
        //
        // Determinism note: this is a plain #[test] (NOT #[tokio::test]), so Handle::try_current()
        // returns Err. In the lib crate's unit-test binary no test calls ynz_rt_init (init/shutdown
        // live only in the separate tests/*.rs integration binaries), so the process-global RUNTIME
        // OnceLock is never populated here — RUNTIME.get() is None and the spawn takes the
        // "called before ynz_rt_init" discard branch deterministically.
        extern "C-unwind" fn never_runs(_ctx: *mut u8) -> YnzCpuResult {
            YnzCpuResult([1, 0])
        }
        let handle_ptr =
            unsafe { ynz_rt_spawn_blocking_joinable(never_runs, std::ptr::null_mut(), 0, None, 0) };
        assert!(
            handle_ptr.is_null(),
            "spawn before ynz_rt_init (no Tokio context) must return a null handle (discard), \
             not a live handle"
        );
    }

    // bug: ynz_rt_join_poll panics or frees the handle Box when Tokio cancels a cpu child during shutdown, so the parent's drop ladder frees it again | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn cancelled_child_polls_pending_and_leaves_the_box_to_the_drop_ladder() {
        use crate::runtime::CpuJoinHandle;
        let cancelled_child = tokio::spawn(async {
            std::future::pending::<()>().await;
            YnzCpuResult([0, 0])
        });
        cancelled_child.abort();
        while !cancelled_child.is_finished() {
            tokio::task::yield_now().await;
        }
        let drop_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let mut handle = CpuJoinHandle::new(cancelled_child);
        handle.set_drop_probe(Arc::clone(&drop_count));
        let handle_ptr = Box::into_raw(Box::new(handle)) as *mut u8;

        let mut result_slot = AlignedResultSlot([0i64; 2]);
        let result_ptr = result_slot.0.as_mut_ptr() as *mut u8;
        for poll_number in 0..3 {
            let status = with_cx(|cx| {
                let waker_ctx = cx as *mut std::task::Context<'_> as *mut u8;
                unsafe { ynz_rt_join_poll(handle_ptr, waker_ctx, result_ptr) }
            })
            .await;
            assert_eq!(
                status, 1,
                "poll {poll_number}: a cancelled child must stay Pending (parent suspended until \
                 the runtime drops it), never Ready and never a panic"
            );
        }
        assert_eq!(
            drop_count.load(Ordering::SeqCst),
            0,
            "join_poll must leave the Box to the parent's drop ladder; freeing it here is a double free"
        );
        unsafe { ynz_rt_join_handle_free(handle_ptr) };
        assert_eq!(
            drop_count.load(Ordering::SeqCst),
            1,
            "the drop ladder's free must release the cancelled handle exactly once"
        );
    }

    // bug: ynz_rt_join_poll swallows a panicking cpu child's panic, so the parent carries on with a garbage result | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 1)]
    async fn panic_reraises_in_parent() {
        // WHY: a panicking child must propagate via resume_unwind so the parent's panic
        // handler fires — matching the observable behavior of sequential execution.
        // Without this, a panicking child would be silently swallowed (M3d regression class).
        //
        // The catch is done inside with_cx so the context is a real Tokio waker.
        // catch_unwind wraps the poll call; resume_unwind on the Ready(Err(panic)) path
        // re-raises the original panic payload rather than a JoinError wrapper.
        unsafe {
            // Use spawn_panicking_handle() to bypass the extern "C" fn boundary abort.
            // The handle_ptr points to a Box<CpuJoinHandle> wrapping a JoinHandle whose
            // blocking task panicked — exactly what ynz_rt_join_poll's Ready(Err) branch
            // is designed to handle.
            let handle_ptr = spawn_panicking_handle();
            assert!(!handle_ptr.is_null());

            let mut result_slot = [0i64; 2];
            let result_ptr = result_slot.as_mut_ptr() as *mut u8;

            // catch_unwind must be INSIDE block_in_place: resume_unwind panics while on the
            // blocking OS thread; if catch_unwind were outside, the panic would try to cross
            // the block_in_place boundary (which aborts per tokio::task::block_in_place docs).
            let caught = tokio::task::block_in_place(|| {
                let rt = tokio::runtime::Handle::current();
                // catch_unwind inside block_in_place captures the resume_unwind before it crosses
                // the block_in_place OS-thread boundary.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // Poll to readiness instead of polling ONCE after a fixed wall-clock sleep.
                    // The child is a real blocking-pool task; under the sanitizer lanes
                    // (`-Zsanitizer=thread`, Miri) its panic takes far longer to surface as a
                    // JoinError than any sleep constant can safely guess, so a single poll
                    // returned Pending (`1i32`) and the re-raise never happened — green locally,
                    // intermittently red on CI (observed on `main` itself, same sha green on
                    // other runs). The deadline below is a liveness backstop, NOT a timing
                    // assumption: the loop exits the instant the poll resolves, so a fast run
                    // is just as fast as the old single-poll version.
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                    loop {
                        let code = rt.block_on(with_cx(|cx| {
                            let waker_ctx = cx as *mut std::task::Context<'_> as *mut u8;
                            ynz_rt_join_poll(handle_ptr, waker_ctx, result_ptr)
                        }));
                        // Any non-Pending code means the handle was consumed (and, on the
                        // panic path, this line is never reached — resume_unwind already left).
                        // Never re-poll after that: the Ready(Ok) arm frees the Box.
                        if code != 1 {
                            return Some(code);
                        }
                        if std::time::Instant::now() >= deadline {
                            return None;
                        }
                        // Already on the blocking OS thread via block_in_place, so a thread
                        // sleep is the correct wait here — an async sleep would need the very
                        // runtime this loop is driving with block_on.
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                }))
            });

            assert!(
                caught.is_err(),
                "poll must panic (via resume_unwind) when the child panicked; \
                 poll returned {:?} instead (None = never left Pending before the deadline)",
                caught.as_ref().ok()
            );
            let payload = caught.unwrap_err();
            let msg = payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("<non-string>");
            assert!(
                msg.contains("intentional panic"),
                "panic message must be the child's original message, got: {msg}"
            );
        }
    }

    /// Spawn ≥600 concurrent joinable tasks through the real blocking pool and poll them
    /// all to completion, verifying:
    ///   1. No deadlock: poll-based join never holds a thread, so pool saturation (default
    ///      512 threads) only queues excess tasks — the joiner is suspended, not parked.
    ///   2. All results are correct: each task returns its own sequence number × 2 packed
    ///      into the low i64 word of YnzCpuResult.
    ///   3. The blocking pool runs through the real `ynz_rt_spawn_blocking_joinable` ABI —
    ///      this is the runtime-level proof that Step 3(d)'s "≥600 spawned joins" claim
    ///      holds. (The Yinz-source fixture (d) only exercises 2 joins per entrypoint call;
    ///      this test provides the saturation guarantee that fixture alone cannot.)
    // bug: poll-based joins of 640 concurrent blocking tasks deadlock or lose a result when the blocking pool saturates | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn saturation_600_joins() {
        // WHY: validates that ynz_rt_spawn_blocking_joinable + ynz_rt_join_poll can drive
        // ≥600 concurrent blocking tasks through the Tokio blocking pool without deadlock.
        // Each join is poll-based (no thread parked), so pool exhaustion only queues tasks.
        const JOIN_COUNT: usize = 640; // well above the 512-thread default pool size

        extern "C-unwind" fn double_seq(ctx: *mut u8) -> YnzCpuResult {
            // Read the sequence number from ctx (8 bytes) and return seq × 2.
            let seq = unsafe { (ctx as *const i64).read() };
            YnzCpuResult([seq * 2, 0])
        }

        let mut handles: Vec<*mut u8> = Vec::with_capacity(JOIN_COUNT);
        // `i64` (not `[u8; 8]`) — confirmed live under Miri (M6 Phase 6b): a `[u8; 8]`
        // array only guarantees 1-byte alignment, but the loop below writes/reads it
        // through an `*mut i64` (align 8) — storing the ctx data as `i64` directly gives
        // the natural alignment the pointer cast requires, with no intermediate byte-buffer
        // reinterpretation.
        let mut ctx_data: Vec<i64> = Vec::with_capacity(JOIN_COUNT);

        // Spawn all tasks before polling any of them — maximises pool pressure.
        unsafe {
            for i in 0..JOIN_COUNT {
                ctx_data.push(i as i64);
                let ctx_ptr = ctx_data.as_mut_ptr().add(i) as *mut u8;
                let handle = ynz_rt_spawn_blocking_joinable(double_seq, ctx_ptr, 8, None, 0);
                assert!(
                    !handle.is_null(),
                    "spawn {i}: expected non-null handle from live Tokio context"
                );
                handles.push(handle);
            }
        }

        // Allow time for most tasks to complete before polling to confirm no deadlock.
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;

        let mut completed = 0usize;
        for (i, handle_ptr) in handles.iter().copied().enumerate() {
            let mut result_slot = [0i64; 2];
            let result_ptr = result_slot.as_mut_ptr() as *mut u8;

            // Poll until Ready — most tasks will already be done; a handful still running
            // may need one Pending cycle before the waker fires.
            loop {
                let status = with_cx(|cx| unsafe {
                    let waker_ctx = cx as *mut std::task::Context<'_> as *mut u8;
                    ynz_rt_join_poll(handle_ptr, waker_ctx, result_ptr)
                })
                .await;
                if status == 0 {
                    break;
                }
                // Still pending — yield to the executor so the blocking pool can make progress.
                tokio::task::yield_now().await;
            }

            let expected = (i as i64) * 2;
            assert_eq!(
                result_slot[0], expected,
                "task {i}: expected {expected}, got {}",
                result_slot[0]
            );
            completed += 1;
        }

        assert_eq!(
            completed, JOIN_COUNT,
            "all {JOIN_COUNT} joins must complete without deadlock"
        );
    }

    /// Verify the spike-frame discriminator drop path:
    ///   1. A frame buffer with the packed spike discriminator (tag + handle count 2) and a
    ///      live CpuJoinHandle in slot 0 → handle is freed (child detaches, witness completes).
    ///   2. The second handle slot is null → no spurious free attempted.
    ///   3. A zeroed frame (no tag) → discriminator branch skipped, no free attempted.
    ///
    /// Tests `cleanup_spike_cpu_handles` directly rather than constructing a full
    /// SpawnStateFnFuture (which requires a live resume-fn and frame allocation).
    /// The function is the extracted core of SpawnStateFnFuture::drop's step 1.5.
    // bug: SpawnStateFnFuture drop skips the spike-handle cleanup, so a task cancelled mid-join leaks one CpuJoinHandle Box per live slot | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn discriminator_drop_frees_spike_handles() {
        // WHY: SpawnStateFnFuture::drop's discriminator branch (step 1.5) had zero test
        // coverage before this test. A bug there would silently leak CpuJoinHandle boxes
        // on every parent cancellation mid-join — one per live handle per cancel, unbounded
        // over program lifetime. The test proves both the "magic present, free handles" path
        // and the "no magic, skip" path fire correctly.
        use crate::runtime::{CpuJoinHandle, SpawnStateFnFuture};
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        // --- Case 1: spike frame with magic + live handle in slot 0, null in slot 1 ---
        //
        // Exercises the full SpawnStateFnFuture::drop → cleanup_spike_cpu_handles delegation
        // path. The frame is allocated via ynz_alloc_zeroed (matches the allocator drop uses)
        // and a live CpuJoinHandle is planted in slot 0. Dropping the future triggers the
        // SpawnStateFnFuture::drop path that calls cleanup_spike_cpu_handles. Commenting out
        // that delegation line causes the probe count to stay 0 and this test to FAIL.
        let completed = Arc::new(AtomicBool::new(false));
        let completed_child = completed.clone();

        // Per-handle drop probe: incremented exactly when THIS CpuJoinHandle is dropped.
        // Arc-local — concurrent drops from other tests never race into this assertion window.
        let drop_count = Arc::new(AtomicUsize::new(0));

        // Spawn a real blocking task so CpuJoinHandle wraps a live JoinHandle.
        let join_handle = tokio::task::spawn_blocking(move || -> YnzCpuResult {
            completed_child.store(true, Ordering::Release);
            YnzCpuResult([1, 0])
        });
        let mut cpu_handle = CpuJoinHandle::new(join_handle);
        cpu_handle.set_drop_probe(Arc::clone(&drop_count));
        let handle_ptr = Box::into_raw(Box::new(cpu_handle)) as *mut u8;

        // Allocate via ynz_alloc_zeroed — same allocator SpawnStateFnFuture::drop uses to free.
        let frame_ptr = unsafe { ynz_alloc_zeroed(80) };
        assert!(!frame_ptr.is_null(), "frame alloc must succeed");

        unsafe {
            // Write the packed discriminator at offset 4: tag in the high 16 bits,
            // handle count = 2 in the low 16 bits (two slots to inspect — slot 0 live,
            // slot 1 null).
            (frame_ptr.add(SPIKE_FRAME_DISCRIMINATOR_OFFSET) as *mut u32)
                .write((SPIKE_FRAME_TAG << 16) | 2);
            // Plant the live handle pointer at slot 0 (offset 32). Slot 1 stays null.
            (frame_ptr.add(SPIKE_HANDLE_BASE_OFFSET) as *mut *mut u8).write(handle_ptr);
        }

        // Build a minimal no-op resume function for SpawnStateFnFuture::new.
        unsafe extern "C-unwind" fn noop_resume_c1(_frame: *mut u8, _waker: *mut u8) -> i32 {
            1 // Pending — never polled, so never called.
        }

        // Drop the future immediately: SpawnStateFnFuture::drop calls cleanup_spike_cpu_handles
        // which frees slot 0 → probe increments. If the delegation line is commented out,
        // the probe stays 0 and the assertion below fails.
        {
            let _future = SpawnStateFnFuture::new(
                noop_resume_c1,
                frame_ptr,
                80,
                -1, // recursion_slot_offset — no recursion slot
                std::ptr::null::<runtime::BgArgDropEntry>(),
                0,
            );
        }

        assert_eq!(
            drop_count.load(Ordering::SeqCst),
            1,
            "SpawnStateFnFuture::drop must free exactly 1 CpuJoinHandle (slot 0) via cleanup delegation"
        );

        // Give the child task time to complete after the handle is dropped (detaches).
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            completed.load(Ordering::Acquire),
            "child must have run to completion after handle was dropped (detached)"
        );
    }

    // bug: cleanup_spike_cpu_handles drops a handle slot of a frame that lacks the spike tag, so a non-spike frame's bytes are freed as a handle (a wild free) | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_frame_without_the_spike_tag_leaves_its_handle_slot_untouched() {
        use crate::runtime::{cleanup_spike_cpu_handles, CpuJoinHandle};

        // --- Case 2: zeroed frame (no magic) → discriminator branch skipped ---
        //
        // Write a live handle pointer into the "handle slot 0" position of a NON-spike frame.
        // cleanup_spike_cpu_handles must NOT free it (discriminator is zero, not the spike tag).
        // We verify this by placing a sentinel value there and confirming it is untouched after
        // the call (no Box reconstruction / no drop of a fake pointer).
        let completed2 = Arc::new(AtomicBool::new(false));
        let completed2_child = completed2.clone();
        let join_handle2 = tokio::task::spawn_blocking(move || -> YnzCpuResult {
            completed2_child.store(true, Ordering::Release);
            YnzCpuResult([2, 0])
        });
        let cpu_handle2 = Box::new(CpuJoinHandle::new(join_handle2));
        let handle_ptr2 = Box::into_raw(cpu_handle2) as *mut u8;

        // `ynz_alloc_zeroed` (not `vec![0u8; 80]`) — confirmed live under Miri (M6 Phase
        // 6b): `Vec<u8>` only guarantees 1-byte alignment, but the write below stores a
        // pointer (8-byte-aligned) at `SPIKE_HANDLE_BASE_OFFSET` — an alignment-8 write off
        // an alignment-1 allocation is UB. Matches Case 1's allocator above.
        let frame2_ptr = unsafe { ynz_alloc_zeroed(80) };
        assert!(!frame2_ptr.is_null(), "frame2 alloc must succeed");
        unsafe {
            // No magic at offset 4 — frame looks like a normal (non-spike) SM frame.
            // Write the handle pointer at offset 32 to confirm it is NOT freed.
            (frame2_ptr.add(SPIKE_HANDLE_BASE_OFFSET) as *mut *mut u8).write(handle_ptr2);

            // Call the helper — discriminator is zero, so the if-branch must be skipped.
            cleanup_spike_cpu_handles(frame2_ptr);

            // The handle pointer at offset 32 must still be non-null and valid.
            let still_there = *(frame2_ptr.add(SPIKE_HANDLE_BASE_OFFSET) as *const *mut u8);
            assert_eq!(
                still_there, handle_ptr2,
                "non-spike frame: handle pointer must be untouched by cleanup"
            );

            // Manually free the handle so the test does not leak it.
            ynz_rt_join_handle_free(handle_ptr2);
            // Manually free the frame itself — no SpawnStateFnFuture ever took ownership of
            // it in this branch (cleanup_spike_cpu_handles is called directly).
            ynz_free(frame2_ptr, 80);
        }

        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(
            completed2.load(Ordering::Acquire),
            "non-spike child must still complete after manual free"
        );
    }

    /// Verify the count-driven cleanup frees EVERY live handle of an N=2 group, not just
    /// slot 0. A two-member CPU group cancelled mid-join has both handle slots live; the
    /// discriminator's encoded count (2) must drive the scan over both, freeing each box.
    ///
    /// This is the N=2 cancellation path the layout-driven cleanup must cover: a fixed
    /// "slot 0 only" scan would leak slot 1's handle on every cancellation of a full group.
    /// alloc=free is proven by the two per-handle drop probes both reaching 1.
    // bug: cleanup_spike_cpu_handles scans only slot 0, so a cancelled full two-member cpu group leaks the second handle | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cleanup_frees_both_handles_of_full_n2_group() {
        use crate::runtime::{cleanup_spike_cpu_handles, CpuJoinHandle};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        // Two independent drop probes — one per handle. Both must reach 1 (each box freed once).
        let drop0 = Arc::new(AtomicUsize::new(0));
        let drop1 = Arc::new(AtomicUsize::new(0));

        let plant = |probe: &Arc<AtomicUsize>| -> *mut u8 {
            let jh = tokio::task::spawn_blocking(|| -> YnzCpuResult { YnzCpuResult([7, 0]) });
            let mut h = CpuJoinHandle::new(jh);
            h.set_drop_probe(Arc::clone(probe));
            Box::into_raw(Box::new(h)) as *mut u8
        };
        let handle0 = plant(&drop0);
        let handle1 = plant(&drop1);

        // Allocate via ynz_alloc_zeroed so the layout matches a real spike frame. Both handle
        // slots (base and base+stride) hold a live handle; the discriminator encodes count = 2.
        let slot0 = SPIKE_HANDLE_BASE_OFFSET;
        let slot1 = SPIKE_HANDLE_BASE_OFFSET + SPIKE_HANDLE_SLOT_BYTES;
        let frame_ptr = unsafe { ynz_alloc_zeroed(80) };
        assert!(!frame_ptr.is_null(), "frame alloc must succeed");
        unsafe {
            (frame_ptr.add(SPIKE_FRAME_DISCRIMINATOR_OFFSET) as *mut u32)
                .write((SPIKE_FRAME_TAG << 16) | 2);
            (frame_ptr.add(slot0) as *mut *mut u8).write(handle0);
            (frame_ptr.add(slot1) as *mut *mut u8).write(handle1);
            cleanup_spike_cpu_handles(frame_ptr);
            // Both slots must be nulled after free (double-free guard).
            assert!(
                (*(frame_ptr.add(slot0) as *const *mut u8)).is_null(),
                "slot 0 must be nulled after free"
            );
            assert!(
                (*(frame_ptr.add(slot1) as *const *mut u8)).is_null(),
                "slot 1 must be nulled after free"
            );
            ynz_free(frame_ptr, 80);
        }

        assert_eq!(
            drop0.load(Ordering::SeqCst),
            1,
            "handle 0 (slot 0) must be freed exactly once"
        );
        assert_eq!(
            drop1.load(Ordering::SeqCst),
            1,
            "handle 1 (slot 1) must be freed exactly once — count-driven scan covers it"
        );
    }

    /// Verify the cleanup is correct-by-construction for N>2: a discriminator count of 3
    /// drives the scan over three contiguous handle slots (offsets 32/40/48), freeing the
    /// live ones and skipping a null. A live N>2 group IS now reachable end-to-end since
    /// v0.3-M3g Phase 4's N+M matrix (e.g. `v0_3_m3g_matrix_3cpu_2io.ynz` hosts 3 CPU-class
    /// fused-group members) — this test predates that fixture and stays as the fast, isolated,
    /// runtime-crate-level pin of the SAME count-driven mechanism, independent of any specific
    /// codegen-emitted frame shape.
    // bug: cleanup_spike_cpu_handles stops at the second slot or at a null slot, so a cancelled three-member group leaks the third handle | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cleanup_is_layout_driven_for_n_greater_than_two() {
        use crate::runtime::{cleanup_spike_cpu_handles, CpuJoinHandle};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let drop0 = Arc::new(AtomicUsize::new(0));
        let drop2 = Arc::new(AtomicUsize::new(0));
        let plant = |probe: &Arc<AtomicUsize>| -> *mut u8 {
            let jh = tokio::task::spawn_blocking(|| -> YnzCpuResult { YnzCpuResult([3, 0]) });
            let mut h = CpuJoinHandle::new(jh);
            h.set_drop_probe(Arc::clone(probe));
            Box::into_raw(Box::new(h)) as *mut u8
        };
        let handle0 = plant(&drop0);
        let handle2 = plant(&drop2);

        // Frame large enough for three handle slots (base, base+stride, base+2*stride) + slack.
        // Slot 1 stays null (e.g. a member whose handle was already consumed by a Ready poll).
        let slot0 = SPIKE_HANDLE_BASE_OFFSET;
        let slot2 = SPIKE_HANDLE_BASE_OFFSET + 2 * SPIKE_HANDLE_SLOT_BYTES;
        let frame_ptr = unsafe { ynz_alloc_zeroed(96) };
        assert!(!frame_ptr.is_null(), "frame alloc must succeed");
        unsafe {
            (frame_ptr.add(SPIKE_FRAME_DISCRIMINATOR_OFFSET) as *mut u32)
                .write((SPIKE_FRAME_TAG << 16) | 3);
            (frame_ptr.add(slot0) as *mut *mut u8).write(handle0);
            // slot 1 (base + stride) null
            (frame_ptr.add(slot2) as *mut *mut u8).write(handle2);
            cleanup_spike_cpu_handles(frame_ptr);
            assert!((*(frame_ptr.add(slot0) as *const *mut u8)).is_null());
            assert!((*(frame_ptr.add(slot2) as *const *mut u8)).is_null());
            ynz_free(frame_ptr, 96);
        }

        assert_eq!(drop0.load(Ordering::SeqCst), 1, "slot 0 handle freed once");
        assert_eq!(
            drop2.load(Ordering::SeqCst),
            1,
            "slot 2 handle freed once — third slot reached by the count-driven scan"
        );
    }

    /// v0.3-M3g Phase 4 (Resource cleanup): a FUSED (dual-kind) frame's discriminator count is
    /// the CPU-class member count ONLY (`emit_fused_group_spawn_poll`'s doc comment — I/O
    /// sub-frames carry no separate handle and free with the parent frame, unmodified M3b
    /// behavior). This test proves the count-driven scan is correctly bounded: with 2 live CPU
    /// handles and an ADJACENT byte region standing in for an embedded I/O child sub-frame
    /// (populated with a non-null, non-handle sentinel pattern immediately after the handle
    /// region), `cleanup_spike_cpu_handles` frees exactly the 2 handle slots and leaves the
    /// "child sub-frame" bytes byte-for-byte untouched — proving the scan cannot mistake
    /// adjacent embedded-child bytes for a third handle slot, which would be a double-free /
    /// wild-pointer-drop the instant those bytes happened to look like a live pointer.
    // bug: cleanup_spike_cpu_handles scans past the handle count into the embedded I/O sub-frame and drops its bytes as a handle (a wild free) | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cleanup_on_dual_kind_frame_leaves_io_subframe_region_untouched() {
        use crate::runtime::{cleanup_spike_cpu_handles, CpuJoinHandle};
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        let drop0 = Arc::new(AtomicUsize::new(0));
        let drop1 = Arc::new(AtomicUsize::new(0));
        let plant = |probe: &Arc<AtomicUsize>| -> *mut u8 {
            let jh = tokio::task::spawn_blocking(|| -> YnzCpuResult { YnzCpuResult([9, 0]) });
            let mut h = CpuJoinHandle::new(jh);
            h.set_drop_probe(Arc::clone(probe));
            Box::into_raw(Box::new(h)) as *mut u8
        };
        let handle0 = plant(&drop0);
        let handle1 = plant(&drop1);

        // 2 CPU handle slots (32..48), then an "embedded I/O child sub-frame" region (48..80)
        // sized like a real M3b child (FRAME_HEADER_SIZE bytes — single-homed in `ynz_abi`, never
        // hardcoded here) — filled with a sentinel byte pattern that is emphatically non-null
        // when read as a pointer (0xAB repeating), so an out-of-bounds scan would try to drop a
        // wild `*mut CpuJoinHandle` and crash/corrupt rather than silently succeed.
        let slot0 = SPIKE_HANDLE_BASE_OFFSET;
        let slot1 = SPIKE_HANDLE_BASE_OFFSET + SPIKE_HANDLE_SLOT_BYTES;
        let io_subframe_start = SPIKE_HANDLE_BASE_OFFSET + 2 * SPIKE_HANDLE_SLOT_BYTES;
        let io_subframe_len = FRAME_HEADER_SIZE as usize;
        let total_len = io_subframe_start + io_subframe_len;
        let frame_ptr = unsafe { ynz_alloc_zeroed(total_len) };
        assert!(!frame_ptr.is_null(), "frame alloc must succeed");
        unsafe {
            (frame_ptr.add(SPIKE_FRAME_DISCRIMINATOR_OFFSET) as *mut u32)
                .write((SPIKE_FRAME_TAG << 16) | 2);
            (frame_ptr.add(slot0) as *mut *mut u8).write(handle0);
            (frame_ptr.add(slot1) as *mut *mut u8).write(handle1);
            std::ptr::write_bytes(frame_ptr.add(io_subframe_start), 0xAB, io_subframe_len);

            cleanup_spike_cpu_handles(frame_ptr);

            assert!(
                (*(frame_ptr.add(slot0) as *const *mut u8)).is_null(),
                "CPU handle slot 0 must be freed and nulled"
            );
            assert!(
                (*(frame_ptr.add(slot1) as *const *mut u8)).is_null(),
                "CPU handle slot 1 must be freed and nulled"
            );
            let io_bytes =
                std::slice::from_raw_parts(frame_ptr.add(io_subframe_start), io_subframe_len);
            assert!(
                io_bytes.iter().all(|&b| b == 0xAB),
                "the embedded I/O child sub-frame region must be byte-for-byte untouched by the \
                 count-driven CPU-handle scan (count=2 must not read past the 2nd slot)"
            );
            ynz_free(frame_ptr, total_len);
        }

        assert_eq!(
            drop0.load(Ordering::SeqCst),
            1,
            "handle 0 freed exactly once"
        );
        assert_eq!(
            drop1.load(Ordering::SeqCst),
            1,
            "handle 1 freed exactly once"
        );
    }

    /// Verify the recursion-chain drop walk frees a chain CHILD's spike CPU handles through
    /// the same `cleanup_spike_cpu_handles` choke point the root frame uses (v0.3-M6 P2-5).
    ///
    /// Layout: a non-spike ROOT frame whose recursion slot (offset 48) points at a
    /// heap-boxed chain-child frame; the CHILD is a spike frame (packed discriminator with
    /// handle count 2, live probed `CpuJoinHandle` in slot 0, null slot 1) whose own
    /// recursion slot stays null (chain end). Dropping the `SpawnStateFnFuture` must walk
    /// the chain and free the child's live handle — probe == 1.
    // bug: the recursion-chain drop walk frees a chain child's frame but leaks its spike cpu handles | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn recursion_chain_child_spike_handles_freed_on_drop() {
        // WHY: the chain walk in SpawnStateFnFuture::drop freed each child's sleep handle
        // + frame but NEVER its spike CPU handles (P2-5, confirmed LIVE in M6 Phase 0) —
        // one leaked Box<CpuJoinHandle> per live handle per cancelled chain child,
        // unbounded over program lifetime. This test is the deterministic (no timing
        // window) unit-level twin of the v0_3_m6_recursive_spike_cancel.ynz integration
        // repro: it plants the exact frame shapes the leak needs and asserts the child's
        // handle is freed on drop.
        use crate::runtime::{CpuJoinHandle, SpawnStateFnFuture};

        /// Byte offset of the recursion-slot pointer within both 80-byte test frames —
        /// past the frame header (32) and the two spike handle slots (32, 40).
        const REC_SLOT_OFFSET: usize = 48;

        let completed = Arc::new(AtomicBool::new(false));
        let completed_child = completed.clone();
        // Per-handle drop probe: increments exactly when THIS CpuJoinHandle is dropped.
        let drop_count = Arc::new(AtomicUsize::new(0));

        // Spawn a real blocking task so the CHILD's CpuJoinHandle wraps a live JoinHandle.
        let join_handle = tokio::task::spawn_blocking(move || -> YnzCpuResult {
            completed_child.store(true, Ordering::Release);
            YnzCpuResult([7, 0])
        });
        let mut cpu_handle = CpuJoinHandle::new(join_handle);
        cpu_handle.set_drop_probe(Arc::clone(&drop_count));
        let handle_ptr = Box::into_raw(Box::new(cpu_handle)) as *mut u8;

        // CHILD frame (heap-boxed chain child, same allocator + layout the walk frees):
        // spike discriminator + live handle in slot 0; slot 1 and the recursion slot stay
        // zeroed (null grandchild = chain end).
        let child_ptr = unsafe { ynz_alloc_zeroed(80) };
        assert!(!child_ptr.is_null(), "child frame alloc must succeed");
        unsafe {
            (child_ptr.add(SPIKE_FRAME_DISCRIMINATOR_OFFSET) as *mut u32)
                .write((SPIKE_FRAME_TAG << 16) | 2);
            (child_ptr.add(SPIKE_HANDLE_BASE_OFFSET) as *mut *mut u8).write(handle_ptr);
        }

        // ROOT frame: NON-spike (discriminator stays zero — the root's own step-1.5
        // cleanup must decode None and touch nothing); recursion slot points at the child.
        let frame_ptr = unsafe { ynz_alloc_zeroed(80) };
        assert!(!frame_ptr.is_null(), "root frame alloc must succeed");
        unsafe {
            (frame_ptr.add(REC_SLOT_OFFSET) as *mut *mut u8).write(child_ptr);
        }

        unsafe extern "C-unwind" fn noop_resume_chain(_frame: *mut u8, _waker: *mut u8) -> i32 {
            1 // Pending — never polled.
        }

        // Drop the future without polling: the chain walk must free the child's sleep
        // handle (null → skip), its spike CPU handles (the probed box), and its frame —
        // then the root frame.
        {
            let _future = SpawnStateFnFuture::new(
                noop_resume_chain,
                frame_ptr,
                80,
                REC_SLOT_OFFSET as i64,
                std::ptr::null::<runtime::BgArgDropEntry>(),
                0,
            );
        }

        assert_eq!(
            drop_count.load(Ordering::SeqCst),
            1,
            "the recursion-chain drop walk must free the chain child's CpuJoinHandle via \
             cleanup_spike_cpu_handles — 0 means the walk freed the child's frame but \
             leaked its spike CPU handles (P2-5)"
        );

        // Both frames were freed by the drop; do not touch frame_ptr/child_ptr past here.
        // Give the detached child task time to complete after its handle was dropped.
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(
            completed.load(Ordering::Acquire),
            "chain child's blocking task must run to completion after detach"
        );
    }
}

/// v0.3-M6 Phase 3 — `pending_sends` ABA + orphan-purge repro suite (P3-1 / P2-2), covering
/// BOTH `caller_token` producers:
///
/// - **frame path**: the bare-channel `.send()` token codegen mints from the caller's frame
///   pointer (`emit_conduit_suspend_point`), purged by the drop ladder's kind-2
///   `BgArgDropEntry` arm in `SpawnStateFnFuture::drop`;
/// - **handle path**: the `h.send()` token `ynz_handle_send_poll` mints from the handle
///   pointer, purged by `ynz_handle_free`.
///
/// The ABA attack both tests reproduce: a task/handle cancelled while suspended on `send`
/// leaves its boxed send-future in `pending_sends`; the allocator reuses the freed address
/// for a NEW caller; the new caller's send matches the STALE entry — its value is silently
/// discarded and the DEAD caller's value is delivered under the new caller's identity.
/// Authored RED (pre-fix: stale count 1, dead value delivered) per verification.md;
/// GREEN once the purge + generation-salted token land.
#[cfg(test)]
mod m6_pending_send_aba {
    use crate::channel::{
        pending_send_count, ynz_channel_create, ynz_channel_free, ynz_channel_recv_poll,
        ynz_channel_send_poll, ynz_channel_share,
    };
    use crate::handle::{ynz_handle_free, ynz_handle_send_poll, ynz_rt_spawn_handle};
    use crate::runtime::{BgArgDropEntry, SpawnStateFnFuture};
    use crate::{ynz_alloc_zeroed, ynz_free};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};

    struct CountingWaker(AtomicUsize);
    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn make_waker() -> Waker {
        Waker::from(Arc::new(CountingWaker(AtomicUsize::new(0))))
    }

    /// Fill the (capacity-1) channel through the real send ABI with a distinct token.
    unsafe fn prefill(chan: *mut u8, value: i64, waker: &Waker) {
        let mut cx = Context::from_waker(waker);
        let cx_ptr = &mut cx as *mut Context<'_> as *mut u8;
        assert_eq!(
            ynz_channel_send_poll(chan, value, cx_ptr, 0x1),
            0,
            "prefill send must be Ready"
        );
    }

    unsafe fn recv(chan: *mut u8, waker: &Waker) -> (i32, i64) {
        let mut out: i64 = 0;
        let mut cx = Context::from_waker(waker);
        let cx_ptr = &mut cx as *mut Context<'_> as *mut u8;
        let code = ynz_channel_recv_poll(chan, &mut out, cx_ptr);
        (code, out)
    }

    /// Byte offset of the channel-pointer local slot inside the repro frame (first local).
    const CHAN_SLOT: usize = 32;
    /// Byte offset of the send-value local slot inside the repro frame (second local).
    const VALUE_SLOT: usize = 40;
    const FRAME_SIZE: usize = 64;

    /// Resume fn mirroring codegen's conduit suspend point: read the channel pointer and the
    /// send value from the frame's local slots, send with `caller_token` = this frame — the
    /// exact token shape `emit_conduit_suspend_point` mints.
    unsafe extern "C-unwind" fn send_from_frame_resume(frame: *mut u8, waker_ctx: *mut u8) -> i32 {
        let chan = *(frame.add(CHAN_SLOT) as *const i64) as *mut u8;
        let value = *(frame.add(VALUE_SLOT) as *const i64);
        match ynz_channel_send_poll(chan, value, waker_ctx, frame as u64) {
            1 => 1, // Pending — suspend (the state machine parks here)
            _ => 0, // Ready/Closed — done
        }
    }

    /// Build a repro task: a frame at a chosen (or fresh) address whose resume fn suspends on
    /// `send(value)`, with a kind-2 `BgArgDropEntry` so the drop ladder releases (and, post-fix,
    /// purges) the task's shared-channel reference — the REAL cancellation path end-to-end.
    ///
    /// Returns the descs pointer alongside the future/frame so a caller that deliberately
    /// `mem::forget`s the future (to hold a frame address without triggering its free-list
    /// reuse) can still free the descs array by hand — confirmed via Miri (M6 Phase 6b): an
    /// un-freed `descs` array is a genuine, avoidable leak, not an inherent cost of the
    /// forget-and-hold technique.
    unsafe fn build_send_task(
        chan: *mut u8,
        value: i64,
    ) -> (SpawnStateFnFuture, *mut u8, *mut BgArgDropEntry) {
        let frame = ynz_alloc_zeroed(FRAME_SIZE);
        assert!(!frame.is_null());
        // The task's own refcounted channel reference (what codegen's spawn site emits).
        let chan_ref = ynz_channel_share(chan);
        *(frame.add(CHAN_SLOT) as *mut i64) = chan_ref as i64;
        *(frame.add(VALUE_SLOT) as *mut i64) = value;
        // One kind-2 (SharedChannel) arg-drop descriptor over the CHAN_SLOT.
        let descs = ynz_alloc_zeroed(std::mem::size_of::<BgArgDropEntry>()) as *mut BgArgDropEntry;
        (*descs).byte_offset = CHAN_SLOT as u64;
        (*descs).kind = ynz_abi::BG_ARG_KIND_SHARED_CHANNEL;
        (*descs).size = 0;
        let fut = SpawnStateFnFuture::new(
            send_from_frame_resume,
            frame,
            FRAME_SIZE as i64,
            -1, // recursion_slot_offset — no recursion slot
            descs,
            1,
        );
        (fut, frame, descs)
    }

    /// Every payload the sequence glue below ever freed, in call order, process-wide (the
    /// glue is an `extern "C" fn(i64)` with no closure context). Shared by every test in
    /// the binary, so it is never cleared and never read whole: the one test using it
    /// filters for its own two payload values, which nothing else in the crate mints.
    static GLUE_SEQUENCE: std::sync::Mutex<Vec<i64>> = std::sync::Mutex::new(Vec::new());

    unsafe extern "C" fn sequence_glue(bits: i64) {
        GLUE_SEQUENCE.lock().unwrap().push(bits);
    }

    /// **Drop ladder kind-2 arm ORDER, ladder holding the LAST reference** (M8 Phase 3 fix
    /// round 2 — the deterministic half of the ladder-order proof; the loom half is
    /// `loom_tests::assert_purged_before_released`). Main releases its reference FIRST, so
    /// the cancelled task's ladder performs the channel's last-reference teardown itself:
    /// its purge must run while the channel is still alive, then its `ynz_channel_free`
    /// tears the channel down. The order is witnessed by the glue-call sequence — the purge
    /// glues the parked payload; teardown's buffered-element drain glues the filler — so the
    /// correct order is exactly `[parked, filler]`, each once. With the two calls swapped,
    /// teardown runs first (filler glued, then the parked payload from the `Drop` walk) and
    /// the purge then touches a freed channel: memory-unsafe, which is why this test is the
    /// sanitizer lane's (CI job `sanitizers`, steps Miri / AddressSanitizer — whole-crate
    /// `cargo +nightly miri test -p ynz-runtime` and `-Zsanitizer=address … --lib`) —
    /// there the swap is reported as use-after-free at the purge, before any sequence
    /// assertion could run. The existing sibling below keeps main's reference alive
    /// throughout and so cannot see a swapped order at all.
    // bug: the drop ladder's kind-2 arm releases the channel before purging the parked send, so the purge touches a freed channel (use-after-free) | tier: High
    #[test]
    fn ladder_holding_last_reference_purges_parked_send_before_channel_teardown() {
        /// Payload values unique to this test across the whole crate (see GLUE_SEQUENCE).
        const FILLER: i64 = 0x5EED_F111;
        const PARKED: i64 = 0x5EED_DEAD;
        let waker = make_waker();
        unsafe {
            let chan = ynz_channel_create(1, sequence_glue as *mut u8);
            prefill(chan, FILLER, &waker); // capacity-1 channel is FULL — the filler stays buffered

            let (mut fut, _frame, _descs) = build_send_task(chan, PARKED);
            let mut cx = Context::from_waker(&waker);
            assert_eq!(
                Pin::new(&mut fut).poll(&mut cx),
                Poll::Pending,
                "the task must suspend on the full channel"
            );
            assert_eq!(pending_send_count(chan), 1, "the task's send is parked");

            // Main lets go FIRST: from here the task's frame slot holds the channel's LAST
            // reference, and its ladder is the teardown path.
            ynz_channel_free(chan);

            // Cancel the task: the REAL ladder runs — kind-2 arm: purge, then free (= teardown).
            drop(fut);
        }

        let sequence: Vec<i64> = GLUE_SEQUENCE
            .lock()
            .unwrap()
            .iter()
            .copied()
            .filter(|b| *b == FILLER || *b == PARKED)
            .collect();
        assert_eq!(
            sequence,
            vec![PARKED, FILLER],
            "drop ladder kind-2 arm ORDER (ladder holds the last reference): the parked \
             payload must be glued by the PURGE (first) and the buffered filler by the \
             TEARDOWN that follows the release (second), each exactly once — any other \
             sequence means the arm released before it purged"
        );
    }

    /// **Frame-path ABA + orphan purge** (P3-1 root finding + P2-2), through the REAL drop
    /// ladder: cancel a task suspended on `send` under backpressure, force frame-address
    /// reuse, and assert (a) the cancelled task's `pending_sends` entry is purged (orphan
    /// half), (b) the new task at the reused address delivers ITS OWN value — the dead
    /// task's stale value never resurfaces (ABA half).
    // bug: a task cancelled while suspended on send leaves its pending_sends entry, so a new task at the reused frame address delivers the dead task's value | tier: High
    #[test]
    fn cancelled_frame_sender_is_purged_and_reused_address_cannot_resurrect_it() {
        let waker = make_waker();
        unsafe {
            let chan = ynz_channel_create(1, std::ptr::null_mut());
            prefill(chan, 42, &waker); // capacity-1 channel is now FULL — backpressure

            // Task A suspends on send(111).
            let (mut fut_a, frame_a, _descs_a) = build_send_task(chan, 111);
            let mut cx = Context::from_waker(&waker);
            assert_eq!(
                Pin::new(&mut fut_a).poll(&mut cx),
                Poll::Pending,
                "task A must suspend on the full channel"
            );
            assert_eq!(pending_send_count(chan), 1, "A's send is in flight");

            // Cancel task A: dropping the future runs the FULL drop ladder (kind-2 arm).
            let addr_a = frame_a as usize;
            drop(fut_a);

            // Orphan half (P2-2): the cancelled sender's entry must be purged.
            assert_eq!(
                pending_send_count(chan),
                0,
                "cancelling a suspended sender must purge its pending_sends entry \
                 (orphaned entry = P2-2 leak + the P3-1 ABA precondition)"
            );

            // Force frame-address reuse: same-size allocation right after the free.
            // Best-effort — allocator-dependent (see the graceful-degradation note below;
            // mirrors the handle-path sibling test's identical fallback shape).
            let mut misses: Vec<(*mut u8, *mut BgArgDropEntry)> = Vec::new();
            let mut fut_b = None;
            for _ in 0..64 {
                let (fut, frame, descs) = build_send_task(chan, 222);
                if frame as usize == addr_a {
                    fut_b = Some(fut);
                    break;
                }
                misses.push((frame, descs));
                // Leak-free discard: dropping the future frees its frame + channel ref,
                // but that would put the chunk right back on top of the free list and
                // loop us to the same non-matching address — hold it instead. The descs
                // pointer is captured above and freed by hand in the cleanup loop below
                // (confirmed via Miri, M6 Phase 6b: forgetting it here leaked 24 bytes
                // per miss — a real, cheaply-avoidable leak, not an inherent cost of the
                // forget-and-hold technique).
                std::mem::forget(fut);
            }
            if let Some(mut fut_b) = fut_b {
                // Task B (at A's reused address) suspends on send(222).
                assert_eq!(Pin::new(&mut fut_b).poll(&mut cx), Poll::Pending);

                // Drain the prefill; a slot frees; re-poll B.
                assert_eq!(recv(chan, &waker), (0, 42));
                assert_eq!(
                    Pin::new(&mut fut_b).poll(&mut cx),
                    Poll::Ready(()),
                    "task B's send must complete once a slot freed"
                );

                // ABA half (P3-1): the delivered value must be B's 222 — pre-fix, the
                // stale entry keyed by the reused address delivers DEAD task A's 111 and
                // silently discards B's 222 (silent cross-task data corruption).
                let (code, v) = recv(chan, &waker);
                assert_eq!(code, 0);
                assert_eq!(
                    v, 222,
                    "the NEW task's value must be delivered; a DEAD task's stale \
                     suspended send must never resurface under the new task's identity \
                     (caller_token ABA)"
                );

                drop(fut_b);
                // Repeated-cancel idempotency: B's entry resolved Ready before its drop,
                // so the drop-ladder purge finds no matching entry — must be a safe
                // no-op, never a panic.
                assert_eq!(pending_send_count(chan), 0);
            } else {
                // Allocator never reused the address within bounds (observed under
                // AddressSanitizer: its quarantine deliberately holds freed allocations
                // aside before making them reusable, specifically to widen the
                // use-after-free detection window — confirmed live via
                // `ASAN_OPTIONS=quarantine_size_mb=0`, which restores reuse within the
                // same 64-attempt bound; M6 Phase 6b ASan triage). The ABA half of THIS
                // producer is covered deterministically at the keyed-core seam
                // (channel.rs::tests::same_token_different_generation_never_collides_and_stale_is_swept
                // — the same (caller_token, generation) collision proof, address-independent);
                // the orphan-purge half above stays fully asserted here regardless. This
                // mirrors the handle-path sibling test's identical best-effort/backstop
                // shape.
                eprintln!(
                    "m6 frame ABA repro: no address reuse in 64 attempts — ABA half \
                     covered by the deterministic keyed-core collision test"
                );
                // Drain so the held misses can be cleaned up below without disturbing
                // the channel's remaining state.
                assert_eq!(recv(chan, &waker), (0, 42));
            }

            // Cleanup the held miss-frames (their futures were forgotten deliberately).
            // The descs array is freed by hand here too — the forgotten future's normal
            // drop ladder never ran, so nothing else would free it (confirmed via Miri,
            // M6 Phase 6b — this used to leak 24 bytes per miss).
            for (frame, descs) in misses {
                let chan_ref = *(frame.add(CHAN_SLOT) as *const i64) as *mut u8;
                ynz_channel_free(chan_ref);
                ynz_free(frame, FRAME_SIZE);
                ynz_free(descs as *mut u8, std::mem::size_of::<BgArgDropEntry>());
            }
            ynz_channel_free(chan);
        }
    }

    /// Resume fn for the handle-path child: parks forever (a child suspended mid-run), so
    /// the handle can be freed while the PARENT's `h.send()` is suspended.
    unsafe extern "C-unwind" fn resume_parked(_frame: *mut u8, _waker: *mut u8) -> i32 {
        1
    }

    /// Spawn a handle whose msg conduit is `chan` (the handle takes its own channel ref).
    unsafe fn spawn_test_handle(chan: *mut u8) -> *mut u8 {
        let frame = ynz_alloc_zeroed(FRAME_SIZE);
        ynz_rt_spawn_handle(
            resume_parked,
            frame,
            FRAME_SIZE as i64,
            -1,
            std::ptr::null(),
            0,
            2, // RET_KIND_VALUE_WORD
            chan,
            std::ptr::null(),
            std::ptr::null(),
        )
    }

    /// **Handle-path ABA + orphan purge** (P3-1 ADDENDUM — the second token producer):
    /// `h.send()` suspends under backpressure keyed by the HANDLE pointer; `ynz_handle_free`
    /// must purge that entry (orphan half); a new handle at the reused address must deliver
    /// its own value, never the dead handle's (ABA half, best-effort address forcing).
    // bug: ynz_handle_free leaves the handle-keyed pending_sends entry, so a new handle at the reused address delivers the dead handle's value | tier: High
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn freed_handle_sender_is_purged_and_reused_address_cannot_resurrect_it() {
        let waker = make_waker();
        unsafe {
            let chan = ynz_channel_create(1, std::ptr::null_mut());
            prefill(chan, 42, &waker);

            // Handle A: parent's h.send(111) suspends on the full conduit.
            let h_a = spawn_test_handle(chan);
            let mut cx = Context::from_waker(&waker);
            let cx_ptr = &mut cx as *mut Context<'_> as *mut u8;
            assert_eq!(
                ynz_handle_send_poll(h_a, 111, cx_ptr),
                1,
                "h.send on a full conduit must suspend"
            );
            assert_eq!(
                pending_send_count(chan),
                1,
                "A's handle-keyed send is in flight"
            );

            let addr_a = h_a as usize;
            ynz_handle_free(h_a);
            tokio::task::yield_now().await; // let the aborted child retire

            // Orphan half (P2-2, handle producer): freeing the handle must purge its entry.
            assert_eq!(
                pending_send_count(chan),
                0,
                "ynz_handle_free must purge the handle-keyed pending_sends entry \
                 (the second-producer orphan Fable's P3-1 ADDENDUM flagged)"
            );

            // Repeated-cancel idempotency (handle path): a handle freed with NO in-flight
            // send purges nothing — must be a safe no-op.
            let h_noop = spawn_test_handle(chan);
            ynz_handle_free(h_noop);
            tokio::task::yield_now().await;
            assert_eq!(pending_send_count(chan), 0);

            // ABA half — best-effort address-reuse forcing (Box reuse is allocator-
            // dependent; bounded attempts, misses held so the freed chunk isn't recycled
            // into our own retry loop).
            let mut misses: Vec<*mut u8> = Vec::new();
            let mut h_b: Option<*mut u8> = None;
            for _ in 0..8 {
                let h = spawn_test_handle(chan);
                if h as usize == addr_a {
                    h_b = Some(h);
                    break;
                }
                misses.push(h);
            }
            if let Some(h_b) = h_b {
                assert_eq!(ynz_handle_send_poll(h_b, 222, cx_ptr), 1);
                assert_eq!(recv(chan, &waker), (0, 42));
                assert_eq!(ynz_handle_send_poll(h_b, 222, cx_ptr), 0);
                let (code, v) = recv(chan, &waker);
                assert_eq!(code, 0);
                assert_eq!(
                    v, 222,
                    "a new handle at a reused address must deliver ITS value; the dead \
                     handle's stale suspended send must never resurface (handle-token ABA)"
                );
                ynz_handle_free(h_b);
            } else {
                // Allocator never reused the address within bounds: the ABA half of THIS
                // producer is covered deterministically at the handle seam
                // (handle.rs::tests::handle_send_same_address_different_generation_never_collides
                // — the real ynz_handle_send_poll mint, same token, different generations)
                // and at the keyed-core seam (channel.rs::tests — same token, different
                // generations never collide); the purge half above stays fully asserted here.
                eprintln!(
                    "m6 handle ABA repro: no address reuse in 8 attempts — ABA half \
                     covered by the deterministic handle-seam + keyed-core collision tests"
                );
                // Drain so held misses' children can be cleaned up below.
                assert_eq!(recv(chan, &waker), (0, 42));
            }
            for h in misses {
                ynz_handle_free(h);
            }
            tokio::task::yield_now().await;
            ynz_channel_free(chan);
        }
    }
}

#[cfg(test)]
mod print_text_tests {
    use super::*;
    use core::fmt::Write;

    /// Bug caught: a stack buffer smaller than the longest `{f64}` text would make `print(float)`
    /// abort on a legal value. (High: a fixed bound on untrusted-range numeric text)
    // bug: a stack buffer smaller than the longest f64 text makes print(float) abort on a legal value | tier: Medium
    #[test]
    fn f64_display_text_never_exceeds_the_print_buffer() {
        let extremes = [
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            -f64::MIN_POSITIVE,
            5e-324,
            -5e-324,
            -2.2250738585072014e-308,
            -1.2345678901234567e-308,
        ];
        let mut longest = extremes.iter().map(|x| format!("{x}").len()).max().unwrap();
        // Sweep the exponent range with a full-width mantissa: 17-digit shortest text.
        for exponent_bits in 0u64..0x7ff {
            let bits = (exponent_bits << 52) | 0x000f_edcb_a987_6543 | (1 << 63);
            longest = longest.max(format!("{}", f64::from_bits(bits)).len());
        }
        assert!(
            longest <= F64_DISPLAY_MAX_BYTES,
            "longest f64 text is {longest} bytes, buffer holds {F64_DISPLAY_MAX_BYTES}"
        );
    }

    /// Bug caught: `StackText` accepting text that leaves no room for the NUL, so `puts` reads
    /// past the buffer. (High: memory safety)
    // bug: StackText accepts text that leaves no room for the NUL, so puts reads past the buffer | tier: High
    #[test]
    fn stack_text_rejects_text_that_leaves_no_room_for_the_nul() {
        let mut stack_text = StackText::<4>::new();
        assert!(stack_text.write_str("abc").is_ok());
        assert!(stack_text.write_str("d").is_err());
        let mut stack_text = StackText::<4>::new();
        assert!(stack_text.write_str("abcd").is_err());
    }

    /// Appends one value to a string builder through the entry point under test and returns the
    /// text the builder finalizes to.
    macro_rules! appended_text_cases {
        ($($name:ident: |$builder:ident| $append:expr => $expected:expr,)*) => {$(
            // bug: an append entry writes different bytes than the owned toString of the same value, so an interpolated `${n}` and `n.toString()` disagree, or counts the text's code points wrongly so the finalized string reports a wrong `.count()` | tier: High
            #[test]
            fn $name() {
                unsafe {
                    let $builder = ynz_string_builder_new();
                    $append;
                    let joined = ynz_string_builder_finalize($builder);
                    let text = std::ffi::CStr::from_ptr(joined as *const i8)
                        .to_str()
                        .unwrap();
                    assert_eq!(text, $expected);
                    assert_eq!(string_code_point_count(joined), text.chars().count() as u64);
                    ynz_string_release(joined);
                }
            }
        )*};
    }
    appended_text_cases! {
        an_appended_int_equals_the_owned_to_string_text:
            |builder| ynz_int_append(builder, i64::MIN) => i64::MIN.to_string(),
        an_appended_float_equals_the_owned_to_string_text:
            |builder| ynz_float_append(builder, -1.5) => (-1.5f64).to_string(),
        an_appended_nan_equals_the_owned_to_string_text:
            |builder| ynz_float_append(builder, f64::NAN) => f64::NAN.to_string(),
        an_appended_large_float_equals_the_owned_to_string_text:
            |builder| ynz_float_append(builder, 1e21) => 1e21f64.to_string(),
        an_appended_decimal_equals_the_owned_to_string_text:
            |builder| {
                let mut decimal = [0u8; 16];
                ynz_decimal_from_int(-42, &mut decimal);
                ynz_decimal_append(builder, &decimal);
            } => {
                let mut decimal = [0u8; 16];
                ynz_decimal_from_int(-42, &mut decimal);
                format(u128::from_ne_bytes(decimal))
            },
    }
}

#[cfg(test)]
mod release_walk_tests {
    use super::*;
    use std::sync::Mutex;

    static ARRAY_POINTER_ITEMS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static ARRAY_INLINE_ITEMS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static MAP_KEYS: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static MAP_VALUES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    unsafe extern "C" fn record_array_pointer_item(item: *mut u8) {
        ARRAY_POINTER_ITEMS.lock().unwrap().push(item as usize);
    }
    unsafe extern "C" fn record_array_inline_item(item: *mut u8) {
        ARRAY_INLINE_ITEMS.lock().unwrap().push(item as usize);
    }
    unsafe extern "C" fn record_map_key(key: *mut u8) {
        MAP_KEYS.lock().unwrap().push(key as usize);
    }
    unsafe extern "C" fn record_map_value(value: *mut u8) {
        MAP_VALUES.lock().unwrap().push(value as usize);
    }

    /// The array walk hands the glue the cell's address where the item is a pointer, or skips an
    /// item.
    // bug: ynz_array_release of pointer items hands the glue the cell's address instead of the item pointer, or skips an item, so a string is released from the wrong address (a double free) | tier: High
    #[test]
    fn an_array_release_walks_every_pointer_item_with_the_right_argument() {
        unsafe {
            let pointers = ynz_array_new(8);
            let fake_items: [usize; 3] = [0x1000, 0x2000, 0x3000];
            for item in fake_items {
                ynz_array_push(pointers, &item as *const usize as *const u8);
            }
            ynz_array_release(pointers, Some(record_array_pointer_item), 0);
            assert_eq!(*ARRAY_POINTER_ITEMS.lock().unwrap(), fake_items.to_vec());
        }
    }

    /// The array walk hands the glue the pointer where the item is inline.
    // bug: ynz_array_release of inline items hands the glue the stored pointer instead of the cell address, or skips an item, so a shape is released from the wrong address (a double free) | tier: High
    #[test]
    fn an_array_release_walks_every_inline_item_with_the_right_argument() {
        unsafe {
            let inline = ynz_array_new(16);
            let first_cell = inline_data_address(inline);
            let cell = [1u8; 16];
            for _ in 0..2 {
                ynz_array_push(inline, cell.as_ptr());
            }
            let data = (*inline).data as usize;
            assert_eq!(data, first_cell);
            ynz_array_release(inline, Some(record_array_inline_item), 1);
            assert_eq!(*ARRAY_INLINE_ITEMS.lock().unwrap(), vec![data, data + 16]);
        }
    }

    unsafe fn inline_data_address(array: *mut YnzArray) -> usize {
        (*array).data as usize
    }

    /// Bug: the map walk releases a deleted or empty slot, releases a key twice (the insertion
    /// order buffer repeats every key), or ignores the key glue, so a string key (a raw pointer
    /// the map owns) leaks. High: data integrity.
    // bug: ynz_map_release releases a deleted or empty slot, releases a key twice (the insertion order repeats every key) or ignores the key glue, so a string key leaks or is freed twice | tier: High
    #[test]
    fn a_map_release_walks_each_occupied_slot_once_keys_and_values() {
        unsafe {
            let map = ynz_map_new(8);
            let keys: [usize; 3] = [0x11, 0x22, 0x33];
            for key in keys {
                let value = key * 2;
                ynz_map_set(
                    map,
                    key as i64,
                    &value as *const usize as *const u8,
                    None,
                    0,
                );
            }
            ynz_map_release(map, Some(record_map_key), Some(record_map_value), 0);
            let mut seen_keys = MAP_KEYS.lock().unwrap().clone();
            seen_keys.sort();
            assert_eq!(seen_keys, keys.to_vec());
            assert_eq!(MAP_VALUES.lock().unwrap().len(), 3);
        }
    }

    static DUPLICATE_KEY_RELEASES: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    static REPLACED_VALUE_RELEASES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    unsafe extern "C" fn record_duplicate_key(key: *mut u8) {
        DUPLICATE_KEY_RELEASES.lock().unwrap().push(key as usize);
    }
    unsafe extern "C" fn record_replaced_value(value: *mut u8) {
        REPLACED_VALUE_RELEASES.lock().unwrap().push(value as usize);
    }

    /// Bug: a `set` over a present string key releases the stored key (the map keeps the key it
    /// owns, so the next lookup reads freed bytes), or fails to release the duplicate key it was
    /// handed (a leak per overwrite), or fails to release the value it replaces. The stored key
    /// itself is handed back in (a read of the map's own key) and must be left alone. High: data
    /// integrity.
    // bug: ynz_map_set_str over a present key releases the stored key (a later lookup reads freed bytes), or leaks the duplicate key or the replaced value | tier: High
    #[test]
    fn a_set_over_a_present_key_releases_the_duplicate_key_and_the_replaced_value_only() {
        unsafe {
            let map = ynz_map_new(8);
            let stored_key = heap_string_from_str("key");
            let duplicate_key = heap_string_from_str("key");
            let first_value: usize = 0xAAA0;
            let second_value: usize = 0xBBB0;
            let third_value: usize = 0xCCC0;
            let set = |key: *const u8, value: &usize| {
                ynz_map_set_str(
                    map,
                    key,
                    value as *const usize as *const u8,
                    Some(record_duplicate_key),
                    Some(record_replaced_value),
                    0,
                )
            };
            set(stored_key, &first_value);
            assert!(
                DUPLICATE_KEY_RELEASES.lock().unwrap().is_empty(),
                "an insert replaces nothing"
            );

            set(duplicate_key, &second_value);
            assert_eq!(
                *DUPLICATE_KEY_RELEASES.lock().unwrap(),
                vec![duplicate_key as usize],
                "the key copy the set was handed is released"
            );
            assert_eq!(
                *REPLACED_VALUE_RELEASES.lock().unwrap(),
                vec![first_value],
                "the value the set replaced is released"
            );

            set(stored_key, &third_value);
            assert_eq!(
                DUPLICATE_KEY_RELEASES.lock().unwrap().len(),
                1,
                "the stored key handed back in is the map's own and is not released"
            );
            assert_eq!(
                *REPLACED_VALUE_RELEASES.lock().unwrap(),
                vec![first_value, second_value]
            );
            ynz_string_release(duplicate_key);
            ynz_map_release(map, Some(release_string_glue), None, 0);
        }
    }

    unsafe extern "C" fn release_string_glue(key: *mut u8) {
        ynz_string_release(key as *const u8);
    }

    /// A null container (a moved-out slot) must not be dereferenced.
    // bug: ynz_array_release of a null array (a moved-out slot) dereferences null | tier: High
    #[test]
    fn releasing_a_null_array_is_a_no_op() {
        unsafe {
            ynz_array_release(std::ptr::null_mut(), None, 0);
        }
    }

    // bug: ynz_map_release of a null map (a moved-out slot) dereferences null | tier: High
    #[test]
    fn releasing_a_null_map_is_a_no_op() {
        unsafe {
            ynz_map_release(std::ptr::null_mut(), None, None, 0);
        }
    }

    fn decimal(text: &str) -> [u8; 16] {
        ynz_numerics::parse(text).expect(text).to_ne_bytes()
    }

    unsafe fn decimal_get(map: *const YnzMap, key: &str) -> Option<i64> {
        let mut out = [0u8; 8];
        let found = ynz_map_get_decimal(map, decimal(key).as_ptr(), out.as_mut_ptr());
        (found == 1).then(|| i64::from_ne_bytes(out))
    }

    unsafe fn decimal_set(map: *mut YnzMap, key: &str, value: i64) {
        ynz_map_set_decimal(
            map,
            decimal(key).as_ptr(),
            value.to_ne_bytes().as_ptr(),
            None,
            0,
        );
    }

    /// Bug: a decimal key stored as 8 bytes, or its slot moved by the wrong width, so a key does not
    /// round-trip, an identical key is not found, growth loses keys, iteration reads half a key, or
    /// a copy shares the source's key buffer. A key of another scale is another key: the map holds
    /// the 16 bytes and nothing more. High: data integrity.
    // bug: a decimal map key is stored as 8 bytes or moved by the wrong width, so a key does not round-trip, growth loses keys, iteration reads half a key or a clone shares the source's key buffer | tier: High
    #[test]
    fn decimal_keys_round_trip_overwrite_grow_iterate_and_clone() {
        unsafe {
            let map = ynz_map_new_decimal_keys(8);
            decimal_set(map, "2.5", 1);
            assert_eq!(decimal_get(map, "2.5"), Some(1));
            assert_eq!(decimal_get(map, "2.6"), None);
            assert_eq!(
                decimal_get(map, "2.50"),
                None,
                "2.50 is other bytes than 2.5: the map does not normalize a key"
            );
            decimal_set(map, "2.5", 2);
            assert_eq!(ynz_map_count(map), 1, "an identical key overwrites");
            assert_eq!(decimal_get(map, "2.5"), Some(2));

            // Past several growths of the slot buffers and the order buffer (64 entries).
            for entry in 0..300i64 {
                decimal_set(map, &format!("{entry}.25"), entry);
            }
            assert_eq!(ynz_map_count(map), 301);
            for entry in 0..300i64 {
                assert_eq!(decimal_get(map, &format!("{entry}.25")), Some(entry));
            }
            assert_eq!(decimal_get(map, "2.5"), Some(2));

            let mut key = [0u8; 16];
            let mut value = [0u8; 8];
            assert_eq!(
                ynz_map_iter_get_decimal(map, 0, key.as_mut_ptr(), value.as_mut_ptr()),
                1
            );
            assert_eq!(key, decimal("2.5"), "the key round-trips byte for byte");
            assert_eq!(i64::from_ne_bytes(value), 2);
            assert_eq!(
                ynz_map_iter_get_decimal(map, 1, key.as_mut_ptr(), value.as_mut_ptr()),
                1
            );
            assert_eq!(key, decimal("0.25"));
            assert_eq!(i64::from_ne_bytes(value), 0);
            assert_eq!(
                ynz_map_iter_get_decimal(map, 301, key.as_mut_ptr(), value.as_mut_ptr()),
                0
            );
            assert_eq!(key, [0u8; 16]);

            let copy = ynz_map_clone(map);
            decimal_set(map, "2.5", 99);
            decimal_set(map, "7", 7);
            assert_eq!(decimal_get(copy, "2.5"), Some(2), "a copy is independent");
            assert_eq!(decimal_get(copy, "7"), None);
            assert_eq!(ynz_map_count(copy), 301);
            assert_eq!(
                ynz_map_iter_get_decimal(copy, 300, key.as_mut_ptr(), value.as_mut_ptr()),
                1
            );
            assert_eq!(key, decimal("299.25"));
            ynz_map_release(copy, None, None, 0);
            ynz_map_release(map, None, None, 0);
        }
    }

    /// A key whose bytes are not an ordinary finite number (a NaN, an infinity, a negative zero)
    /// is held as the bytes it is; an identical key is found, never inserted again.
    macro_rules! special_decimal_key_cases {
        ($($name:ident: $key:expr,)*) => {$(
            // bug: a decimal key whose bytes are not an ordinary finite number (NaN, an infinity, a negative zero) is mis-stored or mis-hashed, so an identical key is inserted again by every set or never found | tier: High
            #[test]
            fn $name() {
                unsafe {
                    let map = ynz_map_new_decimal_keys(8);
                    decimal_set(map, $key, 1);
                    decimal_set(map, $key, 2);
                    assert_eq!(ynz_map_count(map), 1, "an identical key overwrites");
                    assert_eq!(decimal_get(map, $key), Some(2));
                    assert_eq!(decimal_get(map, "1"), None);
                    ynz_map_release(map, None, None, 0);
                }
            }
        )*};
    }
    special_decimal_key_cases! {
        a_nan_decimal_key_is_found_by_its_own_bytes: "NaN",
        a_positive_infinity_decimal_key_is_found_by_its_own_bytes: "Infinity",
        a_negative_infinity_decimal_key_is_found_by_its_own_bytes: "-Infinity",
        a_zero_decimal_key_is_found_by_its_own_bytes: "0",
        a_negative_zero_decimal_key_is_found_by_its_own_bytes: "-0",
        a_large_exponent_decimal_key_is_found_by_its_own_bytes: "1E+33",
    }

    // bug: special decimal keys (NaN, the infinities, zero and negative zero) hash or compare as each other, so one overwrites another instead of holding six entries | tier: High
    #[test]
    fn special_decimal_keys_are_distinct_entries() {
        unsafe {
            let map = ynz_map_new_decimal_keys(8);
            for (key, value) in [
                ("NaN", 1),
                ("Infinity", 2),
                ("-Infinity", 3),
                ("0", 4),
                ("-0", 5),
                ("1E+33", 6),
            ] {
                decimal_set(map, key, value);
            }
            assert_eq!(ynz_map_count(map), 6, "one entry per distinct key bytes");
            assert_eq!(decimal_get(map, "0"), Some(4));
            assert_eq!(decimal_get(map, "-0"), Some(5));
            ynz_map_release(map, None, None, 0);
        }
    }

    const GROWN_KEYS: i64 = 300;

    /// The one `map_grow` (shared by int, string and decimal keys) and `order_push` must move an
    /// int or string key by the right width and hash.
    // bug: map_grow or order_push moves an int key by the wrong width or hash, so growth past the first rehash loses or scrambles int-keyed entries | tier: High
    #[test]
    fn int_keys_still_grow_find_and_keep_insertion_order() {
        unsafe {
            let ints = ynz_map_new(8);
            for entry in 0..GROWN_KEYS {
                let value = entry * 3;
                ynz_map_set(ints, entry * 7919, value.to_ne_bytes().as_ptr(), None, 0);
            }
            assert_eq!(ynz_map_count(ints), GROWN_KEYS);
            let mut out = [0u8; 8];
            for entry in 0..GROWN_KEYS {
                assert_eq!(ynz_map_get(ints, entry * 7919, out.as_mut_ptr()), 1);
                assert_eq!(i64::from_ne_bytes(out), entry * 3);
            }
            assert_eq!(ynz_map_get(ints, -1, out.as_mut_ptr()), 0);
            let mut key_bits = 0i64;
            for position in [0, GROWN_KEYS - 1] {
                assert_eq!(
                    ynz_map_iter_get(ints, position, &mut key_bits, out.as_mut_ptr()),
                    1
                );
                assert_eq!(key_bits, position * 7919, "insertion order of int keys");
                assert_eq!(i64::from_ne_bytes(out), position * 3);
            }
            ynz_map_release(ints, None, None, 0);
        }
    }

    // bug: map_grow or order_push moves a string key by the wrong width or hash, so growth past the first rehash loses or scrambles string-keyed entries | tier: High
    #[test]
    fn string_keys_still_grow_find_and_keep_insertion_order() {
        unsafe {
            let strings = ynz_map_new(8);
            for entry in 0..GROWN_KEYS {
                let value = entry * 3;
                let key = heap_string_from_str(&format!("key {entry}"));
                ynz_map_set_str(strings, key, value.to_ne_bytes().as_ptr(), None, None, 0);
            }
            assert_eq!(ynz_map_count(strings), GROWN_KEYS);
            let mut out = [0u8; 8];
            for entry in 0..GROWN_KEYS {
                let probe = heap_string_from_str(&format!("key {entry}"));
                assert_eq!(ynz_map_get_str(strings, probe, out.as_mut_ptr()), 1);
                assert_eq!(i64::from_ne_bytes(out), entry * 3);
                ynz_string_release(probe);
            }
            let mut key_bits = 0i64;
            for position in [0, GROWN_KEYS - 1] {
                assert_eq!(
                    ynz_map_iter_get_str(strings, position, &mut key_bits, out.as_mut_ptr()),
                    1
                );
                assert_eq!(i64::from_ne_bytes(out), position * 3);
            }
            ynz_map_release(strings, Some(release_string_glue), None, 0);
        }
    }
}

/// The drop-entry contract of `SpawnStateFnFuture` (C8 slice 6): a task retired before it returned
/// re-enters its resume function at the complement of its `resume_point`; a task that returned, or
/// whose resume function unwound, does not. Bug each test catches: running the entry on a returned
/// frame frees what the function's own scope exit already freed (a double free); skipping it on a
/// parked frame leaks every heap local. Tier: High (data integrity at the runtime/codegen seam).
#[cfg(test)]
mod drop_entry_contract {
    use super::*;
    use crate::runtime::SpawnStateFnFuture;
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use ynz_abi::FRAME_RESUME_POINT_RETURNED;

    struct NoopWaker;
    impl Wake for NoopWaker {
        fn wake(self: Arc<Self>) {}
    }

    const FRAME_BYTES: usize = 64;

    /// A frame with its `resume_point` set to `resume_point`; a stub resume function records the
    /// `resume_point` it was entered with and how often it ran.
    unsafe fn parked_future(
        resume_fn: unsafe extern "C-unwind" fn(*mut u8, *mut u8) -> i32,
        resume_point: i32,
    ) -> SpawnStateFnFuture {
        let frame = ynz_alloc_zeroed(FRAME_BYTES);
        let future = SpawnStateFnFuture::new(
            resume_fn,
            frame,
            FRAME_BYTES as i64,
            -1,
            std::ptr::null::<runtime::BgArgDropEntry>(),
            0,
        );
        *(frame as *mut i32) = resume_point;
        future
    }

    static PARKED_ENTERED: AtomicUsize = AtomicUsize::new(0);
    static PARKED_RESUME_POINT: AtomicI32 = AtomicI32::new(0);
    unsafe extern "C-unwind" fn record_parked(frame: *mut u8, waker: *mut u8) -> i32 {
        assert!(waker.is_null(), "the drop entry runs with no waker");
        PARKED_ENTERED.fetch_add(1, Ordering::SeqCst);
        PARKED_RESUME_POINT.store(*(frame as *const i32), Ordering::SeqCst);
        0
    }

    // bug: SpawnStateFnFuture drop skips the cleanup entry on a parked frame, so every heap local of a cancelled task leaks | tier: High
    #[test]
    fn a_parked_frame_is_entered_at_the_complement_of_its_resume_point() {
        unsafe {
            let before = PARKED_ENTERED.load(Ordering::SeqCst);
            drop(parked_future(record_parked, 3));
            assert_eq!(PARKED_ENTERED.load(Ordering::SeqCst), before + 1);
            assert_eq!(PARKED_RESUME_POINT.load(Ordering::SeqCst), !3);
        }
    }

    static RETURNED_ENTERED: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C-unwind" fn count_returned(_frame: *mut u8, _waker: *mut u8) -> i32 {
        RETURNED_ENTERED.fetch_add(1, Ordering::SeqCst);
        0
    }

    // bug: SpawnStateFnFuture drop enters a returned frame, freeing what the function's own scope exit already freed (a double free) | tier: High
    #[test]
    fn a_returned_frame_is_not_entered() {
        unsafe {
            drop(parked_future(count_returned, FRAME_RESUME_POINT_RETURNED));
            assert_eq!(RETURNED_ENTERED.load(Ordering::SeqCst), 0);
        }
    }

    static UNWOUND_ENTERED: AtomicUsize = AtomicUsize::new(0);
    unsafe extern "C-unwind" fn unwind_when_polled(_frame: *mut u8, waker: *mut u8) -> i32 {
        if waker.is_null() {
            UNWOUND_ENTERED.fetch_add(1, Ordering::SeqCst);
            return 0;
        }
        panic!("the resume function unwinds mid-statement");
    }

    // bug: SpawnStateFnFuture drop enters a frame whose resume function unwound mid-statement, freeing locals the unwind already dropped (a double free) | tier: High
    #[test]
    fn a_frame_whose_resume_function_unwound_is_not_entered() {
        unsafe {
            let mut future = parked_future(unwind_when_polled, 2);
            let waker = Waker::from(Arc::new(NoopWaker));
            let mut context = Context::from_waker(&waker);
            let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _: Poll<()> = Pin::new(&mut future).poll(&mut context);
            }));
            assert!(polled.is_err(), "the stub must have unwound");
            drop(future);
            assert_eq!(UNWOUND_ENTERED.load(Ordering::SeqCst), 0);
        }
    }
}

#[cfg(test)]
mod release_entry_points {
    use super::*;

    #[test]
    fn high_release_siphash_key_is_refused_instead_of_zero_when_no_entropy() {
        let outcome = draw_siphash_key(|_| Err(std::io::Error::other("permission denied")));

        let message = outcome.expect_err("an unreadable entropy source must not give a key");
        assert!(message.contains("permission denied"), "message: {message}");
        assert!(message.contains("/dev/urandom"), "message: {message}");
    }

    #[test]
    fn high_release_siphash_key_is_what_the_entropy_source_gave() {
        let outcome = draw_siphash_key(|key| {
            key.fill(7);
            Ok(())
        });

        assert_eq!(outcome, Ok([7u8; 16]));
    }
}
