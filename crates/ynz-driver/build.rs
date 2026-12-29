#[path = "../ynz-runtime/build_support/runtime_stamp.rs"]
mod runtime_stamp;

fn main() {
    runtime_stamp::emit_runtime_stamp_directives();
}
