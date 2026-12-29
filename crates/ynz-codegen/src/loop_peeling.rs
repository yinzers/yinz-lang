use std::ffi::CString;
use std::os::raw::c_char;
use std::sync::Once;

const PEEL_LIMIT_OPTION: &str = "-unroll-peel-max-count=0";
const PROGRAM_NAME: &str = "ynz";

static PEELING_DISABLED: Once = Once::new();

pub fn disable_loop_peeling() {
    PEELING_DISABLED.call_once(|| {
        let program_name = CString::new(PROGRAM_NAME).expect("program name has no NUL");
        let peel_limit = CString::new(PEEL_LIMIT_OPTION).expect("option has no NUL");
        let arguments: [*const c_char; 2] = [program_name.as_ptr(), peel_limit.as_ptr()];
        let overview: *const c_char = std::ptr::null();
        // SAFETY: both strings outlive the call and LLVM copies what it keeps; the option exists in the pinned LLVM 18.
        unsafe {
            inkwell::llvm_sys::support::LLVMParseCommandLineOptions(
                arguments.len() as i32,
                arguments.as_ptr(),
                overview,
            );
        }
    });
}
