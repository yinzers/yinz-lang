mod support;

use support::{build_source, build_source_no_auto_parallel, run_built};

const DEPTH_PAST_THE_DEFAULT_WORKER_STACK: i64 = 150_000;

#[test]
fn high_tier_deep_recursion_in_a_cpu_member_prints_what_no_auto_parallel_prints() {
    let program = format!(
        "function deep(n: Int) -> Int {{\n    if (n == 0) {{\n        return 0\n    }}\n    return deep(n - 1) + 1\n}}\n\nfunction entrypoint() -> Nothing {{\n    let a = deep({DEPTH_PAST_THE_DEFAULT_WORKER_STACK})\n    let b = deep({})\n    print(a)\n    print(b)\n}}\n",
        DEPTH_PAST_THE_DEFAULT_WORKER_STACK + 1
    );
    let label = "worker_stack_deep_recursion";
    let parallel = build_source(&program, label, true);
    let sequential = build_source_no_auto_parallel(&program, label, true);
    let parallel_ir = std::fs::read_to_string(&parallel.ir).expect("read parallel IR");
    assert!(
        parallel_ir.contains("__ynz_spike_trampoline_"),
        "the pair must run as a CPU group on the blocking pool, or this proves nothing"
    );
    let parallel_run = run_built(&parallel);
    let sequential_run = run_built(&sequential);
    assert_eq!(sequential_run.exit_code, 0, "{}", sequential_run.stderr);
    assert_eq!(
        parallel_run.exit_code, 0,
        "a member died on the worker's stack: {}",
        parallel_run.stderr
    );
    assert_eq!(parallel_run.stdout, sequential_run.stdout);
    assert_eq!(parallel_run.stdout, "150000\n150001\n");
}
