#[path = "build_support/runtime_stamp.rs"]
mod runtime_stamp;

fn main() {
    runtime_stamp::emit_runtime_stamp_directives();
    println!("cargo:rustc-check-cfg=cfg(ynz_tsan)");
    println!("cargo:rerun-if-env-changed=CARGO_ENCODED_RUSTFLAGS");
    let rustflags = std::env::var("CARGO_ENCODED_RUSTFLAGS").unwrap_or_default();
    let builds_under_thread_sanitizer = rustflags
        .split('\x1f')
        .any(|flag| flag == "-Zsanitizer=thread" || flag == "sanitizer=thread");
    if builds_under_thread_sanitizer {
        println!("cargo:rustc-cfg=ynz_tsan");
    }
}
