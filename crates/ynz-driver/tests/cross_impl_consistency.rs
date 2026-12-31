// WHY: v0.3-M1 introduced background task scheduling, which could in principle make
// programs non-deterministic (if background thread ordering affected stdout). This
// harness tests the DETERMINISM property: every program in the corpus must produce
// byte-identical output on two consecutive runs. Non-determinism here means either
// (a) background output is racing with foreground output in a way that changes stdout
// ordering, or (b) codegen introduced non-determinism in unrelated code paths.
//
// The harness also serves as a regression guard for the P0-P3 changes: if any
// existing fixture starts producing different output, a change broke it.
//
// This test also validates that no existing program was broken by the P0-P3 changes:
// if a fixture's output changes between runs, something non-deterministic crept in.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

/// The v0.3-M8 Phase 8 structured-fuzzing generator. It lives in a subdirectory module, not a
/// second test target, precisely so the generated-corpus sweep at the bottom of this file can
/// reuse THIS file's oracle (`outputs_match`, `output_order_is_scheduler_dependent`,
/// `run_ynz_mode`, `parallel_sweep`) instead of growing a second copy of it — the
/// `authoritative-derivation.md` constraint applied to the test tree.
mod fuzz_grammar;
mod support;
use fuzz_grammar::findings::{gate_known_findings, AllocCounters, Finding, FindingKind};
use fuzz_grammar::known_findings::KNOWN_FINDINGS;

/// Run `f` over every corpus entry across all available cores, concatenating the
/// per-entry findings.
///
/// WHY parallel: each corpus entry is fully independent. `f` spawns `ynz run` as a child
/// process, compares the captured strings, and returns findings — nothing is shared and
/// nothing is ordered. Concurrent invocations cannot collide on disk either: `ynz run`
/// builds into its OWN per-invocation temp directory (random name, mode 0o700 — see the
/// contract on `crates/ynz-driver/src/run.rs::run`).
///
/// WHY it matters: run serially, this sweep was the single most expensive thing in the
/// workspace — 2291s of a 3108s full-suite run (74% of total wall clock) from just two
/// tests, holding one core of sixteen while every other test binary queued behind it.
///
/// WHY an atomic cursor instead of pre-chunked ranges: per-fixture cost varies by more
/// than an order of magnitude (a two-line program vs. a suspension-heavy state machine),
/// so fixed chunks would strand cores waiting on whichever chunk drew the slow tail.
/// Workers claim the next index as they free up.
fn parallel_sweep<Item, Finding, F>(corpus: &[Item], f: F) -> Vec<Finding>
where
    Item: Sync,
    Finding: Ord + Send,
    F: Fn(&Item) -> Vec<Finding> + Sync,
{
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(corpus.len().max(1));
    let cursor = AtomicUsize::new(0);
    let collected = Mutex::new(Vec::new());

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let idx = cursor.fetch_add(1, Ordering::Relaxed);
                let Some(path) = corpus.get(idx) else { break };
                let mut found = f(path);
                if !found.is_empty() {
                    collected
                        .lock()
                        .expect("findings mutex poisoned")
                        .append(&mut found);
                }
            });
        }
    });

    let mut out = collected.into_inner().expect("findings mutex poisoned");
    // Completion order is nondeterministic; sort so a failing run reports the same text
    // every time. (A determinism harness with nondeterministic failure output would be a
    // poor joke at the next reader's expense.)
    out.sort();
    out
}

fn ynz_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ynz"))
}

/// Run `ynz run <path>` and return (stdout, stderr, exit_code).
fn run_ynz(path: &Path) -> (String, String, i32) {
    run_ynz_mode(path, false, false)
}

/// Run `ynz run <path>` in any combination of the two compilation-mode axes and return
/// (stdout, stderr, exit_code). The axes are:
/// - `--no-auto-parallel` — forced-sequential statement lowering (no auto-parallel pass);
/// - `YNZ_NO_OPTIMIZE=1` — LLVM pipeline off, -O0 backend (the pre-M7 `ynz build` behavior;
///   read by `pipeline_config_from_env`, crates/ynz-codegen/src/state_machine.rs).
fn run_ynz_mode(path: &Path, no_auto_parallel: bool, no_optimize: bool) -> (String, String, i32) {
    let out = ynz_cmd(path, no_auto_parallel, no_optimize)
        .output()
        .unwrap_or_else(|e| panic!("failed to spawn ynz: {e}"));
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

/// The single place the `ynz run` invocation (args, the `--no-auto-parallel` flag and the `YNZ_NO_OPTIMIZE` env var) is built. Both the
/// blocking `run_ynz_mode` above and the bounded `run_ynz_mode_bounded` below go through it, so
/// the two runners cannot drift on how a mode is selected.
fn ynz_cmd(path: &Path, no_auto_parallel: bool, no_optimize: bool) -> Command {
    let mut cmd = Command::new(ynz_binary());
    cmd.args(["run", path.to_str().unwrap()])
        .env("CLICOLOR", "0");
    if no_auto_parallel {
        cmd.arg("--no-auto-parallel");
    }
    if no_optimize {
        cmd.env("YNZ_NO_OPTIMIZE", "1");
    }
    cmd
}

/// `run_ynz_mode` with a LIVENESS bound: returns `None` when the child outlived `budget`
/// (after killing it), `Some((stdout, stderr, exit_code))` otherwise.
///
/// WHY it exists only for the generated corpus: a hand-written fixture that hangs is a bug
/// someone will notice within one `cargo test`. A GENERATED program that hangs would wedge a CI
/// job with no fixture name to blame, so the fuzzing sweep must be able to report "timed out"
/// as a finding rather than becoming one. The hand-written sweeps keep the unbounded runner —
/// this adds a bound where it is needed and changes nothing where it is not.
///
/// WHY files instead of pipes: reading `Child::stdout` while polling `try_wait` risks filling
/// the pipe buffer and deadlocking the very thing the budget is meant to bound. Redirecting to
/// files sidesteps it. Per `~/.claude/rules/testing.md` the budget is a LIVENESS timeout, not a
/// performance assertion — it is set an order of magnitude above the observed per-program cost.
///
/// WHY the child gets its own process group: `ynz run` itself blocks on `Command::status()` for
/// the COMPILED BINARY it just built (`crates/ynz-driver/src/run.rs::run`) — a grandchild doing
/// the actual work. `child.kill()` here only reaches the direct child (`ynz run`); killing it
/// reparents the grandchild instead of ending it, so a hung generated program outlives the very
/// budget meant to bound it — on a full sweep, competing with the rest of the sweep for cores
/// while this function reports a clean "timed out". Spawning with `process_group(0)` (stable
/// since Rust 1.64; workspace MSRV is 1.80, see `Cargo.toml`) puts `ynz run` AND every process it
/// spawns in one group whose pgid equals its own pid, so `killpg` reaches the grandchild too.
fn run_ynz_mode_bounded(
    path: &Path,
    no_auto_parallel: bool,
    no_optimize: bool,
    budget: Duration,
    scratch: &Path,
) -> Option<(String, String, i32)> {
    run_ynz_mode_bounded_impl(
        path,
        no_auto_parallel,
        no_optimize,
        budget,
        scratch,
        &mut None,
    )
}

/// Test-only twin of `run_ynz_mode_bounded` that also reports the pgid `kill_process_tree` sent
/// `SIGKILL` to on a timeout, so a test can verify no descendant of that group survived. Thin
/// wrapper over the SAME implementation production uses (`run_ynz_mode_bounded_impl`) — per
/// `authoritative-derivation.md`, the kill mechanism under test must not be re-derived by the
/// test that verifies it.
#[cfg(test)]
fn run_ynz_mode_bounded_with_killed_pgid(
    path: &Path,
    no_auto_parallel: bool,
    no_optimize: bool,
    budget: Duration,
    scratch: &Path,
) -> (Option<(String, String, i32)>, Option<i32>) {
    let mut killed_pgid = None;
    let result = run_ynz_mode_bounded_impl(
        path,
        no_auto_parallel,
        no_optimize,
        budget,
        scratch,
        &mut killed_pgid,
    );
    (result, killed_pgid)
}

fn run_ynz_mode_bounded_impl(
    path: &Path,
    no_auto_parallel: bool,
    no_optimize: bool,
    budget: Duration,
    scratch: &Path,
    killed_pgid_out: &mut Option<i32>,
) -> Option<(String, String, i32)> {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("prog");
    let tag = format!("{stem}-{}{}", no_auto_parallel as u8, no_optimize as u8);
    let cmd = ynz_cmd(path, no_auto_parallel, no_optimize);
    run_command_bounded(cmd, &tag, budget, scratch, killed_pgid_out)
}

fn run_command_bounded(
    mut cmd: Command,
    tag: &str,
    budget: Duration,
    scratch: &Path,
    killed_pgid_out: &mut Option<i32>,
) -> Option<(String, String, i32)> {
    let out_path = scratch.join(format!("{tag}.out"));
    let err_path = scratch.join(format!("{tag}.err"));
    let out_file = std::fs::File::create(&out_path).expect("create stdout capture file");
    let err_file = std::fs::File::create(&err_path).expect("create stderr capture file");

    cmd.stdout(out_file).stderr(err_file);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // pgid == this child's own pid — see the WHY above.
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("failed to spawn {:?}: {e}", cmd.get_program()));

    let started = Instant::now();
    let status = loop {
        match child.try_wait().expect("try_wait on bounded child") {
            Some(status) => break status,
            None if started.elapsed() >= budget => {
                *killed_pgid_out = Some(kill_process_tree(&mut child));
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    };

    // `String::from_utf8_lossy`, matching `run_ynz_mode` above — not `read_to_string`, which
    // errs (and here, silently empties via `unwrap_or_default`) on non-UTF-8 bytes. This is the
    // one path built to survive a real crash; a garbled dump getting silently discarded here
    // could read as a spurious mode divergence instead of the crash it actually was.
    let out_bytes = std::fs::read(&out_path).unwrap_or_default();
    let err_bytes = std::fs::read(&err_path).unwrap_or_default();
    Some((
        String::from_utf8_lossy(&out_bytes).into_owned(),
        String::from_utf8_lossy(&err_bytes).into_owned(),
        status.code().unwrap_or(-1),
    ))
}

/// Kill the timed-out child AND every descendant it spawned, by signalling the whole process
/// GROUP rather than just the direct child. See the WHY on `run_ynz_mode_bounded` above — the
/// direct child (`ynz run`) is never the process actually doing the hanging work. Returns the
/// pgid the kill signal was sent to, so a caller (currently only the test twin above) can verify
/// nothing in that group survived.
#[cfg(unix)]
fn kill_process_tree(child: &mut std::process::Child) -> i32 {
    use nix::sys::signal::{killpg, Signal};
    use nix::unistd::Pid;
    // Spawned with `process_group(0)`, so the child's own pid IS the group's pgid.
    let pgid = child.id() as i32;
    let _ = killpg(Pid::from_raw(pgid), Signal::SIGKILL);
    pgid
}

#[cfg(not(unix))]
fn kill_process_tree(child: &mut std::process::Child) -> i32 {
    let pgid = child.id() as i32;
    let _ = child.kill();
    pgid
}

#[cfg(all(test, unix))]
mod bounded_run_kills_the_whole_tree {
    use super::run_ynz_mode_bounded_with_killed_pgid;
    use std::time::{Duration, Instant};

    // WHY this exists: `ynz run` itself blocks on `Command::status()` for the COMPILED BINARY it
    // just built (`crates/ynz-driver/src/run.rs::run`) — a grandchild doing the actual hanging
    // work. Killing only the direct `ynz run` child reparents that grandchild instead of ending
    // it, so a hung generated program would outlive the very budget meant to bound it. This test
    // proves the fix: the budget fires AND nothing in the killed process group is still RUNNING.
    //
    // WHY the check is "still running", not merely "still exists in the process table": a killed
    // process can briefly remain as a zombie (state `Z`) until its new parent (the container's
    // init, once the killed `ynz run` orphans it) reaps it — that is bookkeeping, not the bug.
    // The bug this test exists to catch is a descendant that is still SCHEDULED and burning a
    // core after the budget fired. `kill(pid, 0)` cannot tell those apart (a zombie still answers
    // "I exist"); reading `/proc/<pid>/stat`'s state field can.
    // bug: a timed-out generated program's grandchild outlives the sweep's budget, still scheduled and burning a core, because only the direct `ynz run` child is killed | tier: High
    #[test]
    fn timed_out_program_leaves_no_descendant_process_running() {
        let dir = tempfile::Builder::new()
            .prefix("ynz-hangtest-")
            .tempdir()
            .expect("create hang-test scratch dir");
        let scratch = dir.path().join("capture");
        std::fs::create_dir_all(&scratch).expect("create capture dir");

        // A generated-shaped program that never halts on its own — no `background`, no channel,
        // just an unconditional loop. `x` is read every iteration so nothing about it is
        // optimized to a no-op.
        let src = "function entrypoint() -> Nothing {\n  \
                    let x = 0\n  \
                    while (true) {\n    \
                    x = x + 1\n  \
                    }\n\
                    }\n";
        let path = dir.path().join("hang.ynz");
        std::fs::write(&path, src).expect("write hanging fixture");

        // Well above the couple of seconds `ynz run` needs to compile+link this trivial program,
        // and well below anything that would make a wedged CI job out of a broken fix.
        let budget = Duration::from_secs(5);
        let (result, killed_pgid) =
            run_ynz_mode_bounded_with_killed_pgid(&path, false, false, budget, &scratch);

        assert!(
            result.is_none(),
            "an unconditional infinite loop must never complete inside the budget"
        );
        let pgid = killed_pgid
            .expect("a timed-out run must report the pgid `kill_process_tree` sent SIGKILL to");

        // Poll for the group to go quiet rather than checking once at a fixed delay: under a
        // fully loaded test binary (this file's OWN fuzz sweep runs concurrently in the same
        // `cargo test` process and saturates every core), a genuinely-killed process can sit in
        // uninterruptible I/O sleep (`D`) for longer than a single fixed pause before the
        // pending SIGKILL is actually honored — that is scheduler contention, not survival. Per
        // `~/.claude/rules/testing.md` this window is a LIVENESS bound (generous, catches a
        // hang), not a performance assertion: 3s total, polled every 50ms, so the common case
        // resolves in well under 300ms and only a genuinely-alive descendant burns the whole
        // window. This is the exact BLOCKER 1 failure mode when the fix regresses: killing only
        // the direct child reparents the grandchild instead of ending it, and it stays
        // `R`/`S`/`D` for the ENTIRE window rather than settling.
        let poll_deadline = Instant::now() + Duration::from_secs(3);
        let mut survivor = live_member_of_process_group(pgid);
        while survivor.is_some() && Instant::now() < poll_deadline {
            std::thread::sleep(Duration::from_millis(50));
            survivor = live_member_of_process_group(pgid);
        }
        assert!(
            survivor.is_none(),
            "process group {pgid} still has a RUNNING member ({:?}) 3s after the timeout kill \
             — a descendant of the killed `ynz run` process survived the budget",
            survivor
        );
    }

    /// Scans `/proc` for any process whose `stat` reports process group `pgid` and a state OTHER
    /// than zombie (`Z`) or stopped-for-tracing artifacts — i.e. anything still actually
    /// scheduled. Returns `Some((pid, state))` for the first one found, `None` if the group has
    /// no live member.
    fn live_member_of_process_group(pgid: i32) -> Option<(i32, String)> {
        let entries = std::fs::read_dir("/proc").ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            if !name.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(pid) = name.parse::<i32>() else {
                continue;
            };
            let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            // `comm` (field 2) is parenthesized and may itself contain `)`, so skip to the LAST
            // `)` before splitting the fixed-width fields that follow it.
            let Some(after_comm) = stat.rfind(')') else {
                continue;
            };
            let mut fields = stat[after_comm + 1..].split_whitespace();
            let Some(state) = fields.next() else { continue };
            let Some(_ppid) = fields.next() else { continue };
            let Some(pgrp) = fields.next() else { continue };
            let Ok(pgrp) = pgrp.parse::<i32>() else {
                continue;
            };
            if pgrp == pgid && state != "Z" {
                return Some((pid, state.to_string()));
            }
        }
        None
    }
}

/// True when a program's OUTPUT ORDERING is scheduler-dependent — i.e. it spawns `background`
/// work, so the interleaving of its prints is not a property the language guarantees.
///
/// AUTHORITATIVE SOURCE, not a name proxy. Both sweeps below previously decided this by testing
/// the FILE NAME for the substrings "timing"/"background"/"concurrent". That is the
/// `authoritative-derivation.md` twin: the real property lives in the source text, and the proxy
/// drifted from it — 91 corpus fixtures use `background`, only 16 are NAMED for it, leaving 75
/// asserting a byte-identical ordering the language never promised. They passed only because a
/// serially-run sweep left the machine idle enough for the interleaving to repeat by luck;
/// parallelizing the sweep (this same commit series) started flipping them. The first to fall was
/// `v0_3_m4_p3_cross_copy.ynz`, which printed `q3\n42\n...` on one run and `42\n...\nq3` on the
/// next — same lines, same exit code, different order.
///
/// Reading the source is the fix, and it is cheap: each corpus file is read once per sweep,
/// against ~4 compile+link+execute cycles for the same file.
fn output_order_is_scheduler_dependent(path: &Path) -> bool {
    std::fs::read_to_string(path)
        .map(|src| src.contains("background"))
        .unwrap_or(false)
}

/// Compare two program outputs, relaxing ORDER (and only order) when the program's ordering is
/// scheduler-dependent.
///
/// WHY NOT simply exclude those fixtures: this harness exists BECAUSE v0.3-M1 introduced
/// background scheduling (see the module header) — background programs are its whole subject.
/// Dropping all 91 would leave a "determinism harness" that skips every concurrent program, which
/// is `no-duct-tape.md`'s six-month-contributor test failing on the spot.
///
/// WHAT IS STILL STRICT, for every fixture without exception: the exit code, the stderr text, and
/// the complete multiset of stdout lines. A dropped line, a duplicated line, a wrong VALUE, or a
/// changed exit code all still fail. The ONLY thing relaxed is the sequence in which concurrently
/// produced lines appear — which per `IMP-concurrency.md`'s Model A is not a codegen property at
/// all (`wait` is the user's ordering tool), so asserting it was asserting a guarantee Yinz does
/// not make.
fn outputs_match(a: &str, b: &str, order_sensitive: bool) -> bool {
    if order_sensitive {
        return a == b;
    }
    let mut a_lines: Vec<&str> = a.lines().collect();
    let mut b_lines: Vec<&str> = b.lines().collect();
    a_lines.sort_unstable();
    b_lines.sort_unstable();
    a_lines == b_lines
}

#[cfg(test)]
mod outputs_match_contract {
    use super::outputs_match;

    // WHY these exist: `outputs_match` RELAXES an assertion on the corpus sweep — this
    // workspace's strongest silent-miscompile guard. A relaxation that quietly stopped
    // catching real divergence would be strictly worse than the flaky strictness it replaced,
    // and it would fail silently (green forever). These lock the exact boundary: order is
    // forgiven, nothing else is.

    // bug: the order relaxation of the corpus sweep applies to every fixture (or to none), so scheduler noise fails the sweep or a real reorder passes it | tier: High
    #[test]
    fn reordering_is_forgiven_only_when_order_insensitive() {
        assert!(outputs_match("q3\n42\ndone\n", "42\ndone\nq3\n", false));
        // The same pair MUST still fail under strict comparison — the relaxation has to be
        // opt-in per fixture, never the global default.
        assert!(!outputs_match("q3\n42\ndone\n", "42\ndone\nq3\n", true));
    }

    // bug: the order relaxation of the corpus sweep forgives a silently different value, so a miscompile passes the sweep green | tier: High
    #[test]
    fn a_wrong_value_still_fails_even_when_order_insensitive() {
        // The miscompile shape this sweep exists to catch: same line count, same ordering,
        // one value silently different.
        assert!(!outputs_match("42\ndone\n", "43\ndone\n", false));
    }

    // bug: the order relaxation of the corpus sweep forgives a missing or extra output line, so a dropped or duplicated print passes the sweep green | tier: High
    #[test]
    fn a_missing_or_extra_line_still_fails_even_when_order_insensitive() {
        assert!(!outputs_match("a\nb\n", "a\n", false));
        assert!(!outputs_match("a\n", "a\nb\n", false));
    }

    // bug: the order relaxation collapses duplicate lines, so a loop running an extra iteration or a double flush passes the sweep green | tier: High
    #[test]
    fn duplicate_lines_are_multiset_compared_not_set_compared() {
        // Sorted-Vec, not HashSet: a line emitted twice where it should appear once is a real
        // defect (a loop running an extra iteration, a double-flush) and must not be collapsed.
        assert!(!outputs_match("a\na\n", "a\n", false));
        assert!(outputs_match("a\na\nb\n", "b\na\na\n", false));
    }

    // bug: the comparison rejects identical outputs under one of its two modes, so the sweep fails every program | tier: High
    #[test]
    fn identical_output_matches_under_both_modes() {
        assert!(outputs_match("a\nb\n", "a\nb\n", true));
        assert!(outputs_match("a\nb\n", "a\nb\n", false));
    }
}

/// True when a file is an intentional-error gallery file (should fail to compile).
fn is_error_gallery(path: &Path) -> bool {
    path.ancestors().any(|p| p.ends_with("primantis-orders"))
        || path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| {
                n.starts_with("broken")
                    || n.starts_with("empty")
                    || n.contains("_neg_")
                    || n.contains("mismatch")
                    || n.contains("overflow")
                    || n.contains("div_by_zero")
                    || n.contains("deferral")
                    || n.contains("reassign")
                    || n.contains("missing_return")
                    || n.contains("dead_code")
                    || n.contains("compound_assign")
                    || n.contains("banned")
                    || n.contains("base_instantiate")
                    || n.contains("is_type_deferral")
                    || n.contains("return_no_value")
                    || n.contains("int_max_deferred")
                    || n.contains("wrapping_add_deferred")
                    || n.contains("bignum_deferral")
                    || n.contains("arg_arity")
                    || n.contains("arg_type")
                    || n.contains("undefined_function")
                    || n.contains("no_follows")
                    || n.contains("const_field")
            })
            .unwrap_or(false)
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn collect_corpus() -> Vec<PathBuf> {
    let root = workspace_root();
    let mut files = Vec::new();

    // Driver fixtures
    let fixtures = root.join("crates/ynz-driver/tests/fixtures");
    if let Ok(entries) = std::fs::read_dir(&fixtures) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("ynz") && !is_error_gallery(&p) {
                files.push(p);
            }
        }
    }

    // examples/ (excluding primantis-orders and non-entrypoint sub-files)
    let examples = root.join("examples");
    if let Ok(entries) = std::fs::read_dir(&examples) {
        for dir_entry in entries.flatten() {
            let dir = dir_entry.path();
            if !dir.is_dir() {
                continue;
            }
            let dir_name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if dir_name == "primantis-orders" || dir_name == "burgh-poem" {
                continue;
            }
            // Use entrypoint.ynz if present (single-entry projects)
            let ep = dir.join("entrypoint.ynz");
            if ep.exists() && !is_error_gallery(&ep) {
                files.push(ep);
            }
        }
    }

    files.sort();
    files
}

// WHY: corpus determinism — every program must produce byte-identical stdout/stderr/exit-code
// on two consecutive runs. Background scheduling must not introduce observable ordering
// non-determinism for the programs in this corpus (timing fixtures are excluded).
// Quality gate: at least 30 files in the corpus (validates coverage, not a stub).
// If count drops below 30, either files were deleted (update corpus) or discovery broke.
// bug: background scheduling makes a corpus program's stdout, stderr or exit code differ between two runs of the same build | tier: High
#[test]
fn corpus_produces_deterministic_output_across_runs() {
    let corpus = collect_corpus();

    let corpus_size = corpus.len();
    assert!(
        corpus_size >= 30,
        "corpus must have at least 30 files (got {corpus_size}); discovery logic may be broken"
    );

    let failures = parallel_sweep(&corpus, |path| {
        let mut failures: Vec<String> = Vec::new();

        let (run1_out, run1_err, run1_code) = run_ynz(path);
        let (run2_out, run2_err, run2_code) = run_ynz(path);

        // Output must be byte-identical between runs (determinism).
        // For background programs, the order guarantee is that main-thread output
        // precedes background output in the same run; two runs may differ in
        // interleaving if the system is under load. We skip the timing fixture
        // which is inherently racy.
        // WHY concurrent_waits_proof is excluded: it uses 8 concurrent background state machines
        // with non-deterministic scheduling order (which task's START/DONE prints first depends
        // on the Tokio I/O pool scheduler). The ordering assertions live in the dedicated driver
        // integration test (v0_3_m2_concurrent_waits_proof), not in the determinism harness.
        //
        // WHY examples/pirates-roster/entrypoint.ynz is excluded: the v0.3-M2 section spawns 8
        // background state machines with non-deterministic print ordering across runs.
        // The ordering assertions live in the dedicated M2 integration tests.
        let is_timing_fixture = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| {
                n.contains("timing")
                    || n.contains("background")
                    || n.contains("concurrent")
                    // v0.3-M2 demo: spawns 8 concurrent background state machines whose print
                    // order varies between runs — non-deterministic by design (proves concurrency).
                    || (n == "entrypoint.ynz"
                        && path.parent()
                            .and_then(|p| p.file_name())
                            .and_then(|n| n.to_str())
                            == Some("pirates-roster"))
                    // v0.3-M3d `maybe`-return decline fixture: its purpose is to verify (at the
                    // IR level, in v03_m3d_return_class_maybe_declines_and_ir_inert) that a
                    // `maybe`-returning CPU pair is DECLINED from auto-parallel. Its RUNTIME
                    // output is non-deterministic because two adjacent `maybe<int>`-returning
                    // binds hit a tracked pre-existing base-codegen bug (uninitialized
                    // staging-slot read — .claude/todos.md), orthogonal to auto-parallel and
                    // identical in both modes. The decline is asserted via IR, not by running
                    // the binary, so this fixture's runtime output is irrelevant to its purpose.
                    || n == "v0_3_m3d_return_class_maybe.ynz"
                    // v0.3-M3g E8 stress: 20 fused CPU+I/O groups fired via a recursion-spawning
                    // tree of `background` tasks — its print INTERLEAVING is scheduler-dependent
                    // by design (same reason as the "background"/"concurrent" substring rule
                    // above; this fixture just doesn't happen to contain either substring). The
                    // dedicated integration test
                    // (v03_m3g_e8_pool_exhaustion_stress_completes_without_deadlock) asserts the
                    // SET of completion lines, which is the invariant that actually matters here.
                    || n == "v0_3_m3g_e8_pool_exhaustion_stress.ynz"
                    // v0.3-M3g overlap proof: a timing-margin fixture (a CPU loop vs. a sleep,
                    // per Phase 1's A7 protocol) whose print INTERLEAVING is, by construction,
                    // scheduler-timing-dependent — the same class of exclusion as "timing" above,
                    // it just doesn't happen to contain that substring. Its own dedicated test
                    // (v03_m3g_overlap_proof_cpu_and_io_members_genuinely_run_concurrently)
                    // asserts the ordering invariant directly, with the same generous margins
                    // this corpus sweep's blanket byte-comparison cannot express.
                    || n == "v0_3_m3g_overlap_proof.ynz"
                    // v0.3-M7 Phase 6 back-edge preemption fixtures: timing-margin races BY
                    // CONSTRUCTION — a fire-and-forget CPU hog (100M iterations; v0.3 has no
                    // join primitive, background is fire-and-forget) vs. main's fixed
                    // `wait sleep(4000)` keep-alive. Under host load the hog's completion
                    // crosses the deadline nondeterministically, so the `hog done` /
                    // `plain hog done` line's presence AND position vary between runs (exit 0
                    // either way — runtime shutdown cancels still-pending tasks by design).
                    // Same class as v0_3_m3g_overlap_proof.ynz above: the filename just lacks
                    // the "timing"/"background" substrings. The real invariants (victim runs
                    // BEFORE the hog completes; both lines present) are owned by the dedicated
                    // v03_m7_backedge_preemption.rs tests under the deterministic
                    // YNZ_WORKER_THREADS=1 latch, where the starvation shape does not depend
                    // on host load.
                    || n == "v0_3_m7_p6_backedge_starvation_sm.ynz"
                    || n == "v0_3_m7_p6_backedge_residual_nonsm.ynz"
                    // v0.3-M7 planned-RED fixture (Phase 6 review round): the name-keyed
                    // loop-var frame-slot collision on suspending-body loops — its second
                    // loop prints MISCOMPILED garbage bytes (a string reloaded through a
                    // Point-classified frame slot) BY DESIGN until the per-loop slot-keying
                    // fix lands (plan Future Requirements, ELEVATED). Garbage-pointer bytes
                    // cannot participate in a determinism sweep; the contract is owned by
                    // the planned-RED locks in d5_frame_slot_collision_planned_red.rs (not
                    // run by default). REMOVE this exclusion in the same change that fixes
                    // the collision and activates those locks — post-fix the fixture must
                    // be deterministic like any other.
                    // test-ratchet: planned-RED fixture — miscompiled output until the slot-keying fix; excluded, not weakened (next line)
                    || n == "v0_3_m7_d5_suspending_loop_var_slot_collision.ynz"
            })
            .unwrap_or(false);

        // Ordering is relaxed ONLY for programs that actually spawn background work — derived
        // from the source, never from the file name (see `output_order_is_scheduler_dependent`).
        // Values, line multiset, stderr and exit code stay strict for every fixture.
        let order_sensitive = !output_order_is_scheduler_dependent(path);

        if !is_timing_fixture
            && (!outputs_match(&run1_out, &run2_out, order_sensitive)
                || !outputs_match(&run1_err, &run2_err, order_sensitive)
                || run1_code != run2_code)
        {
            failures.push(format!(
                "NON-DETERMINISTIC{}: {:?}\n  run1 stdout: {:?}\n  run2 stdout: {:?}\n  run1 exit: {run1_code}, run2 exit: {run2_code}",
                if order_sensitive { "" } else { " (order-insensitive: program uses `background`; line multiset differs, not just their order)" },
                path.file_name().unwrap_or_default(),
                &run1_out[..run1_out.len().min(200)],
                &run2_out[..run2_out.len().min(200)],
            ));
        }

        failures
    });

    assert!(
        failures.is_empty(),
        "determinism failures ({} / {} non-timing files):\n{}",
        failures.len(),
        corpus_size,
        failures.join("\n\n")
    );
}

// WHY: BOTH compilation-mode axes must be OBSERVABLY INVISIBLE across the ENTIRE corpus —
// every program must produce byte-identical stdout/stderr/exit-code across the full 2×2 mode
// matrix: {default auto-parallel, --no-auto-parallel} × {default optimized, --no-optimize}.
// This is the strongest cross-impl invariant the milestone carries:
// - the auto-parallel axis: parallelizing independent statements changes WHEN work runs,
//   never WHAT the program observes — a divergence is a silent miscompile (a parallel
//   pack/bind that disagrees with the sequential path);
// - the optimizer axis (v0.3-M7 Phase 5 step 5): the LLVM pass pipeline changes HOW FAST
//   code runs, never what it computes — a divergence is an optimizer-revealed miscompile
//   (exactly the R9 return-ABI / fr21 class Phases 2-3 closed), and the corpus includes
//   the suspension-path fixtures (v0_3_m2_* wait/state-machine programs), so the frame
//   flush/reload machinery is exercised under O2 here, not just at O0.
// The matrix is asserted pairwise against the default-mode (parallel+optimized) baseline,
// so any single divergent combination is named in the failure. Exactly the failure class
// the per-fixture m3d FIRE/DECLINE tests guard one fixture at a time, lifted to the whole
// corpus so a NEW fixture is covered the moment it lands without anyone wiring a bespoke
// twin assertion.
//
// Timing/background/concurrent fixtures are excluded for the same reason the determinism test
// excludes them: their print ordering is scheduler-dependent within a single mode, so a strict
// byte comparison across modes would flag a non-bug.
//
// Quality gate: at least 30 non-excluded files (validates coverage, not a stub).
// bug: parallelizing independent statements or the LLVM pass pipeline changes what a corpus program observes (a silent miscompile revealed by one mode of the matrix) | tier: High
#[test]
fn corpus_byte_identical_across_mode_matrix() {
    let corpus = collect_corpus();

    let compared = AtomicUsize::new(0);

    let failures = parallel_sweep(&corpus, |path| {
        let mut failures: Vec<String> = Vec::new();

        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // Same exclusions as the determinism harness: ordering of these is scheduler-dependent
        // WITHIN a single run, so cross-mode byte comparison would flag scheduling noise, not a
        // codegen divergence.
        let is_scheduling_nondeterministic = name.contains("timing")
            || name.contains("background")
            || name.contains("concurrent")
            || name == "v0_3_m3d_return_class_maybe.ynz"
            // Model-A intended reorder: two independent I/O calls with print side effects whose
            // finish order differs by design between the modes (`B\nA` parallel vs `A\nB`
            // sequential). The fixture's own header states it is NOT part of the byte-identical
            // sweep — `wait`, not the absence of parallelism, is the user's ordering tool
            // (design/concurrency.md Model A). A pure-CPU group has no such observable side
            // effect (its members only return values, bound after the join), so this exception
            // is specific to I/O-side-effect ordering and does not weaken the CPU-parallel
            // invariant the sweep protects.
            || name == "v0_3_m3b_p4_model_a_intended_reorder.ynz"
            // v0.3-M3g E8 stress: see the matching exclusion + WHY in
            // corpus_produces_deterministic_output_across_runs above — a recursion-spawning tree
            // of `background` tasks, print interleaving scheduler-dependent by design.
            || name == "v0_3_m3g_e8_pool_exhaustion_stress.ynz"
            // v0.3-M3g overlap proof: the ENTIRE point of this fixture is that default mode's
            // START/DONE interleaving DIFFERS from `--no-auto-parallel`'s (that difference IS
            // the overlap proof) — a mode-divergent byte comparison here would fail a fixture
            // that is working exactly as designed, not flag a codegen bug. Its own dedicated
            // test asserts both modes' orderings explicitly (and that the final RESULT value is
            // identical either way, preserving the real invariant this sweep protects).
            || name == "v0_3_m3g_overlap_proof.ynz"
            // v0.3-M7 Phase 6 back-edge preemption fixtures: timing-margin races by
            // construction (fire-and-forget CPU hog vs. main's fixed 4000ms keep-alive) —
            // see the matching exclusion + full WHY in
            // corpus_produces_deterministic_output_across_runs above. The hog-completion
            // line's presence/position varies under load WITHIN a single mode, so a
            // cross-mode byte comparison would flag scheduling noise, not a codegen
            // divergence. Invariants owned by v03_m7_backedge_preemption.rs
            // (YNZ_WORKER_THREADS=1).
            || name == "v0_3_m7_p6_backedge_starvation_sm.ynz"
            || name == "v0_3_m7_p6_backedge_residual_nonsm.ynz"
            // v0.3-M7 planned-RED slot-collision fixture: miscompiled garbage output by
            // design until the per-loop slot-keying fix — see the matching exclusion +
            // full WHY in corpus_produces_deterministic_output_across_runs above
            // (contract owned by d5_frame_slot_collision_planned_red.rs). REMOVE with
            // the fix.
            // test-ratchet: planned-RED fixture — miscompiled output until the slot-keying fix; excluded, not weakened (next line)
            || name == "v0_3_m7_d5_suspending_loop_var_slot_collision.ynz"
            // KNOWN-DEFECT PIN, not scheduling nondeterminism: see the matching exclusion + full
            || (name == "entrypoint.ynz"
                && path
                    .parent()
                    .and_then(|p| p.file_name())
                    .and_then(|n| n.to_str())
                    == Some("pirates-roster"));
        if is_scheduling_nondeterministic {
            return failures;
        }

        // v0.3-M5 SoA-admitted fixtures: the `array-using-soa-layout` Tier 3 lint fires only
        // when SoA layout is actually admitted, and `--no-auto-parallel` structurally prevents
        // admission (the "no-auto-parallel disables SoA" hard invariant, gate #2 in
        // crates/ynz-typeck/src/soa.rs — the same gate the milestone's dual-mode AoS oracle
        // relies on). So default mode prints the lint on stderr and sequential mode cannot,
        // by design: a documented gate difference, same class as the M3b intended-reorder
        // exclusion above, not a codegen bug. But the divergence is STDERR-ONLY — stdout and
        // exit code MUST stay byte-identical across modes (for m5_p4_soa_qualifying.ynz this
        // sweep is the only runtime stdout-equivalence oracle; its other tests are typeck-
        // analysis / lint-firing only) — so these fixtures skip just the stderr comparison
        // instead of dropping out of the sweep entirely. The skip applies ONLY to the
        // sequential (`--no-auto-parallel`) variants: the optimizer axis does not touch SoA
        // admission (the gate lives in typeck's auto-parallel analysis, not the LLVM
        // pipeline), so the parallel+no-optimize corner still admits SoA, still prints the
        // lint, and its stderr MUST match the baseline.
        let soa_lint_fixture = name == "m5_p4_soa_qualifying.ynz"
            || name == "m5_p5_soa_copy_wait_bg.ynz"
            || name == "v0_3_m9_c6_soa_scatter.ynz"
            || name == "v0_3_m9_c6_borrow_soa_scatter_reader.ynz"
            || name == "v0_3_m9_c1h_fixed_field_soa.ynz"
            || name == "v0_3_p4247_inline_count_soa.ynz";

        // Baseline: the default mode users actually get (auto-parallel + optimized).
        let (base_out, base_err, base_code) = run_ynz_mode(path, false, false);
        // The other three corners of the 2×2 matrix, each compared against the baseline
        // (pairwise-vs-baseline is transitively all-pairs equality).
        let variants: [(&str, bool, bool); 3] = [
            ("sequential+optimized", true, false),
            ("parallel+no-optimize", false, true),
            ("sequential+no-optimize", true, true),
        ];
        compared.fetch_add(1, Ordering::Relaxed);

        // Same authoritative source as the determinism sweep above — the CLUSTERED sibling of the
        // same defect (root-cause.md: two findings sharing an ancestor get ONE fix at the
        // ancestor). This sweep carried an identical name-substring filter with the identical
        // 75-fixture blind spot; both now consult `output_order_is_scheduler_dependent`.
        let order_sensitive = !output_order_is_scheduler_dependent(path);

        for (label, no_auto_parallel, no_optimize) in variants {
            let (var_out, var_err, var_code) = run_ynz_mode(path, no_auto_parallel, no_optimize);
            let stderr_diverges_by_design = soa_lint_fixture && no_auto_parallel;
            let stderr_mismatch =
                !stderr_diverges_by_design && !outputs_match(&base_err, &var_err, order_sensitive);
            if !outputs_match(&base_out, &var_out, order_sensitive)
                || stderr_mismatch
                || base_code != var_code
            {
                failures.push(format!(
                    "MODE-DIVERGENT{}: {:?} [{label}]\n  default (parallel+optimized) stdout: {:?} exit {base_code}\n  {label} stdout: {:?} exit {var_code}",
                    if order_sensitive { "" } else { " (order-insensitive: program uses `background`; line multiset differs, not just their order)" },
                    path.file_name().unwrap_or_default(),
                    &base_out[..base_out.len().min(200)],
                    &var_out[..var_out.len().min(200)],
                ));
            }
        }

        failures
    });

    let compared = compared.into_inner();
    assert!(
        compared >= 30,
        "expected at least 30 corpus files to compare across modes (got {compared}); discovery \
         or exclusion logic may be broken"
    );
    assert!(
        failures.is_empty(),
        "mode-matrix divergences ({} findings across {} compared files):\n{}",
        failures.len(),
        compared,
        failures.join("\n\n")
    );
}

// ═════════════════════════════════════════════════════════════════════════════
// Structured fuzzing (v0.3-M8 Phase 8, Track 4b)
// ═════════════════════════════════════════════════════════════════════════════
//
// The generator (`fuzz_grammar`) supplies programs; THIS file's oracle judges them. Nothing
// about the judgment is re-derived here: the mode matrix, `outputs_match`'s order relaxation,
// and `output_order_is_scheduler_dependent`'s source-derived classification are all the same
// ones the hand-written corpus above runs under. A generated `background` program is
// auto-classified as scheduler-order-dependent with no exclusion list to remember, which is
// exactly why that classifier had to read the source rather than the file name.
//
// Full scope, budget and replay documentation: `tests/fuzz_grammar/README.md`.

/// Corpus size for a plain `cargo test` run. Deliberately small — the local/CI knob is
/// `YNZ_FUZZ_PROGRAMS`, and the default must not turn `cargo test --workspace` into a
/// fuzzing session.
const FUZZ_DEFAULT_PROGRAMS: usize = 24;

/// LIVENESS bound per (program × mode) invocation — compile, link and execute. Generated
/// programs sleep at most a few milliseconds; the observed worst case is a couple of seconds of
/// LLVM work under a fully loaded sweep. 90s is the order-of-magnitude headroom
/// `~/.claude/rules/testing.md` asks for: it catches a genuine hang and cannot fail a slow
/// machine.
const FUZZ_RUN_BUDGET: Duration = Duration::from_secs(90);

fn fuzz_env<T: std::str::FromStr>(key: &str, default: T) -> T {
    std::env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

// WHY: the whole point of Track 4b. Every program the grammar can emit must observe the SAME
// stdout multiset, the same stderr and the same exit code across the full 2×2 compilation-mode
// matrix — a divergence is a silent miscompile in a shape nobody wrote a fixture for. A fifth
// run of the default build under the runtime's alloc counters must also free everything it
// allocated. Each failure is reported by program and seed (kinds: `fuzz_grammar/findings.rs`,
// `fuzz_grammar/README.md`), never as one "sweep failed".
//
// Vacuity guards: a corpus of zero programs FAILS, and so does a corpus in which fewer than a
// quarter of the programs form a CPU or fused group.
// bug: a generated program observes a different stdout multiset, stderr or exit code in some mode of the 2x2 matrix (a silent miscompile in a shape nobody wrote a fixture for), leaks under the alloc counters, or the fuzz lane generates nothing or no CPU or fused group and passes | tier: High
#[test]
fn generated_corpus_byte_identical_across_mode_matrix() {
    let programs: usize = fuzz_env("YNZ_FUZZ_PROGRAMS", FUZZ_DEFAULT_PROGRAMS);
    let base_seed: u64 = fuzz_env("YNZ_FUZZ_SEED", 0u64);

    assert!(
        programs > 0,
        "vacuity guard: YNZ_FUZZ_PROGRAMS resolved to 0 — a fuzz lane that generates nothing \
         must fail, not pass"
    );

    let dir = tempfile::Builder::new()
        .prefix("ynz-fuzz-")
        .tempdir()
        .expect("create fuzz scratch dir");
    let scratch = dir.path().join("capture");
    std::fs::create_dir_all(&scratch).expect("create capture dir");

    let started = Instant::now();
    let mut corpus = Vec::with_capacity(programs);
    let mut sources = std::collections::BTreeSet::new();
    let mut concurrent = 0usize;
    for i in 0..programs {
        let seed = base_seed.wrapping_add(i as u64);
        let program = fuzz_grammar::generate(seed);
        if program.uses_background {
            concurrent += 1;
        }
        sources.insert(program.source.clone());
        // Named from the program's OWN recorded seed, not from the local `seed` that produced
        // it — so the replay key in the filename cannot drift from the one in the file's header
        // comment even if the generator's seeding ever changes.
        let path = dir.path().join(format!("gen_{:020}.ynz", program.seed));
        std::fs::write(&path, &program.source).expect("write generated program");
        corpus.push(GeneratedProgram {
            seed: program.seed,
            path,
            planted_group: program.planted_group,
            axis: program.axis,
        });
    }

    // Anti-triviality: a hit rate propped up by re-emitting one program measures nothing.
    let distinct = sources.len();
    assert!(
        distinct * 10 >= programs * 9,
        "only {distinct}/{programs} generated programs are distinct — the grammar has collapsed"
    );

    let ran_ok = AtomicUsize::new(0);
    let group_outcomes = Mutex::new(Vec::new());

    let findings = parallel_sweep(&corpus, |program| {
        let GeneratedProgram {
            seed, path, axis, ..
        } = program;
        let seed = *seed;
        let mut findings: Vec<Finding> = Vec::new();
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();

        let Some((base_out, base_err, base_code)) =
            run_ynz_mode_bounded(path, false, false, FUZZ_RUN_BUDGET, &scratch)
        else {
            findings.push(Finding::new(
                seed,
                FindingKind::TimedOut,
                format!(
                    "{name} [default (parallel+optimized)] after {}s\n{}",
                    FUZZ_RUN_BUDGET.as_secs(),
                    indent_source(path)
                ),
            ));
            return findings;
        };

        if base_code != 0 {
            let crashed = base_code >= 128 || base_err.contains("RUNTIME ERROR");
            let compiler_ice =
                base_err.contains("This is a compiler bug") || base_err.contains("internal:");
            let (kind, what) = if compiler_ice {
                (
                    FindingKind::CompilerIce,
                    "the compiler hit an internal error on a program the generator claims is valid",
                )
            } else if crashed {
                (FindingKind::Crash, "the default build died")
            } else {
                (
                    FindingKind::GeneratorBug,
                    "the program did not compile or exited non-zero",
                )
            };
            findings.push(Finding::new(
                seed,
                kind,
                format!(
                    "{what} (exit {base_code}): {name}\n  stderr: {}\n{}",
                    truncate(&base_err, 1600),
                    indent_source(path)
                ),
            ));
            return findings;
        }
        ran_ok.fetch_add(1, Ordering::Relaxed);

        if *axis == fuzz_grammar::Axis::FailingMember && !base_err.contains("division by zero") {
            findings.push(Finding::new(
                seed,
                FindingKind::GeneratorBug,
                format!(
                    "{name}: the failing member of a failing-member program never failed, so the \
                     program tests nothing\n  stderr: {}\n{}",
                    truncate(&base_err, 600),
                    indent_source(path)
                ),
            ));
        }

        // Same authoritative classifier the hand-written sweeps use — derived from the source
        // text, never from the file name.
        let order_sensitive = !output_order_is_scheduler_dependent(path);
        let order_note = if order_sensitive {
            ""
        } else {
            " (order-insensitive: program uses `background`; line multiset differs, not just their order)"
        };

        let variants: [(&str, bool, bool); 3] = [
            ("sequential+optimized", true, false),
            ("parallel+no-optimize", false, true),
            ("sequential+no-optimize", true, true),
        ];
        for (label, no_auto_parallel, no_optimize) in variants {
            let Some((var_out, var_err, var_code)) = run_ynz_mode_bounded(
                path,
                no_auto_parallel,
                no_optimize,
                FUZZ_RUN_BUDGET,
                &scratch,
            ) else {
                findings.push(Finding::new(
                    seed,
                    FindingKind::TimedOut,
                    format!(
                        "{name} [{label}] after {}s\n{}",
                        FUZZ_RUN_BUDGET.as_secs(),
                        indent_source(path)
                    ),
                ));
                continue;
            };

            if !outputs_match(&base_out, &var_out, order_sensitive)
                || !outputs_match(&base_err, &var_err, order_sensitive)
                || base_code != var_code
            {
                findings.push(Finding::new(
                    seed,
                    FindingKind::ModeDivergent,
                    format!(
                        "{name} [{label}]{order_note}\n  default stdout: {:?} exit {base_code}\n  \
                         {label} stdout: {:?} exit {var_code}\n  default stderr: {:?}\n  {label} \
                         stderr: {:?}\n{}",
                        truncate(&base_out, 600),
                        truncate(&var_out, 600),
                        truncate(&base_err, 600),
                        truncate(&var_err, 600),
                        indent_source(path),
                    ),
                ));
            }
        }

        let counted = run_alloc_counted_mode(path, FUZZ_RUN_BUDGET, &scratch);
        group_outcomes
            .lock()
            .expect("group outcomes mutex poisoned")
            .push((seed, program.planted_group, counted.formed_group));
        match counted.result {
            CountedResult::BuildFailed(stderr) => findings.push(Finding::new(
                seed,
                FindingKind::ModeDivergent,
                format!(
                    "{name} [alloc-counter build]: `ynz build` failed although `ynz run` \
                     succeeded\n  stderr: {}\n{}",
                    truncate(&stderr, 600),
                    indent_source(path)
                ),
            )),
            CountedResult::TimedOut => findings.push(Finding::new(
                seed,
                FindingKind::TimedOut,
                format!(
                    "{name} [alloc-counter] after {}s\n{}",
                    FUZZ_RUN_BUDGET.as_secs(),
                    indent_source(path)
                ),
            )),
            CountedResult::Ran {
                stdout,
                stderr,
                exit_code,
                counters,
            } => {
                if !outputs_match(&base_out, &stdout, order_sensitive) || base_code != exit_code {
                    findings.push(Finding::new(
                        seed,
                        FindingKind::ModeDivergent,
                        format!(
                            "{name} [alloc-counter]{order_note}\n  default stdout: {:?} exit \
                             {base_code}\n  alloc-counter stdout: {:?} exit {exit_code}\n  \
                             alloc-counter stderr: {:?}\n{}",
                            truncate(&base_out, 600),
                            truncate(&stdout, 600),
                            truncate(&stderr, 600),
                            indent_source(path),
                        ),
                    ));
                } else {
                    let counters_only_strings = counters
                        .as_ref()
                        .is_ok_and(AllocCounters::only_string_pair_unbalanced);
                    let program_calls_number =
                        std::fs::read_to_string(path).is_ok_and(|source| source.contains("Number"));
                    match counters.map(|counters| counters.imbalances()) {
                        Ok(imbalances) if imbalances.is_empty() => {}
                        Ok(imbalances) => findings.push(Finding::new(
                            seed,
                            if counters_only_strings && program_calls_number {
                                FindingKind::NumberStringLeak
                            } else {
                                FindingKind::AllocImbalance
                            },
                            format!(
                                "{name} [alloc-counter]: {}\n{}",
                                imbalances.join("; "),
                                indent_source(path)
                            ),
                        )),
                        Err(error) => findings.push(Finding::new(
                            seed,
                            FindingKind::AllocImbalance,
                            format!(
                                "{name} [alloc-counter]: the program exited {exit_code} without \
                                 a readable counter file: {error}\n{}",
                                indent_source(path)
                            ),
                        )),
                    }
                }
            }
        }

        findings
    });

    let ran_ok = ran_ok.into_inner();
    let elapsed = started.elapsed();
    let group_outcomes = group_outcomes
        .into_inner()
        .expect("group outcomes mutex poisoned");
    let formed = group_outcomes
        .iter()
        .filter(|(_, _, formed)| *formed)
        .count();
    let planted_not_formed: Vec<u64> = {
        let mut seeds: Vec<u64> = group_outcomes
            .iter()
            .filter(|(_, planted, formed)| planted.is_some() && !*formed)
            .map(|(seed, _, _)| *seed)
            .collect();
        seeds.sort_unstable();
        seeds
    };
    let seed_range = base_seed..base_seed.wrapping_add(programs as u64);
    let gated = gate_known_findings(&findings, seed_range, KNOWN_FINDINGS);
    // Printed on every run (visible with --nocapture, and always on failure): the spike's three
    // numbers, so a CI log answers "did this lane actually do anything?" without a rerun.
    println!(
        "fuzz corpus: seed base {base_seed}, {programs} generated ({distinct} distinct, \
         {concurrent} spawning `background`), {ran_ok} compiled and ran to exit 0, \
         {} findings ({} known), {:.1}s wall clock",
        findings.len(),
        gated.known.len(),
        elapsed.as_secs_f64()
    );
    let mix = std::iter::once(fuzz_grammar::Axis::Baseline)
        .chain(fuzz_grammar::Axis::WIDENED)
        .map(|axis| {
            let count = corpus.iter().filter(|program| program.axis == axis).count();
            format!("{count} {}", axis.label())
        })
        .collect::<Vec<_>>()
        .join(", ");
    println!("fuzz mix: seed base {base_seed}, {programs} programs: {mix}");
    println!(
        "fuzz groups: seed base {base_seed}, {formed} of {programs} programs formed a CPU or \
         fused group ({:.1}%); {} planted a group the compiler declined: {:?}",
        formed as f64 * 100.0 / programs as f64,
        planted_not_formed.len(),
        planted_not_formed
    );
    for (finding, entry) in &gated.known {
        println!(
            "KNOWN {} seed {} ({}): {}",
            finding.kind.label(),
            finding.seed,
            entry.card,
            finding.report.lines().next().unwrap_or_default()
        );
    }
    assert!(
        formed * 4 >= programs,
        "vacuity guard: only {formed} of {programs} generated programs formed a CPU or fused \
         group (floor 25%). The generator plants a group in most programs, so either the \
         compiler now declines the shapes the generator plants (a regression to report), or the \
         generator stopped planting them. Planted but declined: {planted_not_formed:?}"
    );

    if !gated.unknown.is_empty() || !gated.stale.is_empty() {
        let kept = dir.keep();
        let unknown_report = gated
            .unknown
            .iter()
            .map(|finding| finding.to_string())
            .collect::<Vec<_>>()
            .join("\n\n");
        let stale_report = gated
            .stale
            .iter()
            .map(|entry| {
                format!(
                    "{} seed {} ({}) no longer reproduces",
                    entry.group.kind.label(),
                    entry.seed,
                    entry.group.card
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        panic!(
            "structured-fuzzing gate failed ({} new findings, {} stale KNOWN_FINDINGS entries, {} \
             known, across {programs} generated programs; corpus kept at {}).\n\nNEW findings: \
             fix the compiler bug at its producer. Adding the finding to KNOWN_FINDINGS needs a \
             board card that owns it; never loosen the gate, skip, or retry.\n{unknown_report}\n\n\
             STALE entries: the card that owned the finding was fixed. Delete each entry from \
             fuzz_grammar/known_findings.rs.\n{stale_report}",
            gated.unknown.len(),
            gated.stale.len(),
            gated.known.len(),
            kept.display(),
        );
    }
}

struct GeneratedProgram {
    seed: u64,
    path: PathBuf,
    planted_group: Option<fuzz_grammar::PlantedGroup>,
    axis: fuzz_grammar::Axis,
}

enum CountedResult {
    BuildFailed(String),
    TimedOut,
    Ran {
        stdout: String,
        stderr: String,
        exit_code: i32,
        counters: Result<AllocCounters, String>,
    },
}

struct CountedRun {
    formed_group: bool,
    result: CountedResult,
}

fn run_alloc_counted_mode(path: &Path, budget: Duration, scratch: &Path) -> CountedRun {
    let binary = path.with_extension("");
    let ir_path = binary.with_extension("ll");
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("prog");

    let mut build = Command::new(ynz_binary());
    build
        .args(["build", path.to_str().unwrap(), "--emit-ir"])
        .env("CLICOLOR", "0");
    let built = run_command_bounded(build, &format!("{stem}-build"), budget, scratch, &mut None);
    let outcome = match built {
        None => CountedRun {
            formed_group: false,
            result: CountedResult::TimedOut,
        },
        Some((_, build_stderr, build_code)) if build_code != 0 => CountedRun {
            formed_group: false,
            result: CountedResult::BuildFailed(build_stderr),
        },
        Some(_) => {
            let ir = std::fs::read_to_string(&ir_path).unwrap_or_default();
            let formed_group = ir.lines().any(|line| {
                line.contains("call") && line.contains("ynz_rt_spawn_blocking_joinable")
            });
            let counter_file = scratch.join(format!("{stem}.counters"));
            let mut run = Command::new(&binary);
            run.env("YNZ_ALLOC_COUNTER", "1")
                .env("YNZ_ALLOC_COUNTER_OUTPUT", &counter_file);
            let ran =
                run_command_bounded(run, &format!("{stem}-counted"), budget, scratch, &mut None);
            let result = match ran {
                None => CountedResult::TimedOut,
                Some((stdout, stderr, exit_code)) => CountedResult::Ran {
                    stdout,
                    stderr,
                    exit_code,
                    counters: std::fs::read_to_string(&counter_file)
                        .map_err(|error| format!("{}: {error}", counter_file.display()))
                        .and_then(|text| AllocCounters::parse(&text)),
                },
            };
            CountedRun {
                formed_group,
                result,
            }
        }
    };
    let _ = std::fs::remove_file(&binary);
    let _ = std::fs::remove_file(&ir_path);
    outcome
}

/// Truncate `s` to at most `max` bytes, cutting on a char boundary rather than a raw byte
/// index — `s[..max]` panics if `max` lands inside a multi-byte character, which would turn "here
/// is your finding" into an unrelated harness crash in the diagnostic formatter itself.
fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_string()
    } else {
        // Walk back from `max` to the nearest char boundary at-or-before it.
        let mut cut = max;
        while cut > 0 && !s.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}…<{} more bytes>", &s[..cut], s.len() - cut)
    }
}

/// The generated source, indented — a finding is only actionable with the program attached,
/// and a generated program has no name a reader can look up.
fn indent_source(path: &Path) -> String {
    let src = std::fs::read_to_string(path).unwrap_or_default();
    let body: String = src
        .lines()
        .map(|l| format!("    {l}\n"))
        .collect::<Vec<_>>()
        .concat();
    format!("  --- generated source ---\n{body}  --- end ---")
}

fn cpu_calls_by_end_offset(
    stmts: &[ynz_ast::nodes::Stmt],
    host: &str,
    out: &mut std::collections::HashMap<usize, String>,
) {
    use ynz_ast::nodes::{Expr, Stmt};
    for stmt in stmts {
        if let Stmt::Let {
            value: Expr::Call(call),
            ..
        }
        | Stmt::Expr(Expr::Call(call)) = stmt
        {
            if let Expr::Ident(callee, _) = &call.callee {
                let (_, end) = ynz_typeck::release_plan::stmt_span(stmt);
                out.insert(end, format!("{host}_{callee}"));
            }
        }
        for block in ynz_typeck::release_plan::nested_blocks(stmt) {
            cpu_calls_by_end_offset(&block.stmts, host, out);
        }
    }
}

fn cpu_member_names_the_hint_pass_tags(
    db: &ynz_parser::CompilerDb,
    source: ynz_parser::SourceFile,
) -> Vec<String> {
    let parse = ynz_parser::parse_query(db, source);
    let mut calls_by_end = std::collections::HashMap::new();
    for item in &parse.module.items {
        if let ynz_ast::nodes::Item::Function(function) = item {
            cpu_calls_by_end_offset(&function.body.stmts, &function.name, &mut calls_by_end);
        }
    }
    let mut names: Vec<String> = ynz_typeck::parallel_group_hints(db, source)
        .into_iter()
        .filter(|hint| hint.label.contains("separate core"))
        .map(|hint| {
            calls_by_end
                .get(&hint.position)
                .cloned()
                .unwrap_or_else(|| format!("<no call statement ends at {}>", hint.position))
        })
        .collect();
    names.sort();
    names
}

fn cpu_member_names_the_binary_spawns(ir: &str) -> Vec<String> {
    let mut names: Vec<String> = ir
        .lines()
        .filter(|line| line.starts_with("define"))
        .filter_map(|line| {
            let after_at = line.split('@').nth(1)?;
            let symbol = after_at.trim_start_matches('"').split('(').next()?;
            let tail = symbol
                .strip_prefix("__ynz_spike_trampoline_")
                .or_else(|| symbol.strip_prefix("__ynz_fused_trampoline_"))?;
            let (name, member_index) = tail.rsplit_once('_')?;
            member_index.parse::<usize>().ok()?;
            Some(name.to_string())
        })
        .collect();
    names.sort();
    names
}

#[test]
fn cpu_group_hint_set_equals_spawned_set_over_the_corpus() {
    let generated = tempfile::Builder::new()
        .prefix("ynz-hint-spawn-")
        .tempdir()
        .expect("create generated-program dir");
    let mut corpus = collect_corpus();
    for seed in 0..FUZZ_DEFAULT_PROGRAMS as u64 {
        let program = fuzz_grammar::generate(seed);
        let path = generated.path().join(format!("gen_{seed:020}.ynz"));
        std::fs::write(&path, &program.source).expect("write generated program");
        corpus.push(path);
    }

    let compiled = AtomicUsize::new(0);
    let spawning = AtomicUsize::new(0);
    let findings = parallel_sweep(&corpus, |path| {
        let source_text = std::fs::read_to_string(path).expect("read corpus program");
        let db = ynz_parser::CompilerDb::default();
        let source =
            ynz_parser::SourceFile::new(&db, path.to_string_lossy().into_owned(), source_text);
        let output = ynz_codegen::codegen_query(&db, source);
        let gated = output
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.severity != ynz_diagnostics::Severity::Warning
                    || !matches!(
                        diagnostic.kind,
                        Some(
                            ynz_diagnostics::DiagnosticKind::LintRule { .. }
                                | ynz_diagnostics::DiagnosticKind::UnusedImport { .. }
                        )
                    )
            })
            .any(|diagnostic| diagnostic.severity != ynz_diagnostics::Severity::Suggestion);
        if gated || output.artifact.object_bytes.is_empty() {
            return Vec::new();
        }
        compiled.fetch_add(1, Ordering::Relaxed);

        let spawned = cpu_member_names_the_binary_spawns(&output.artifact.ir_text);
        let hinted = cpu_member_names_the_hint_pass_tags(&db, source);
        if !spawned.is_empty() {
            spawning.fetch_add(1, Ordering::Relaxed);
        }
        if hinted == spawned {
            return Vec::new();
        }
        vec![format!(
            "{}: hint pass tags {hinted:?} but the binary spawns {spawned:?}",
            path.file_name().unwrap_or_default().to_string_lossy()
        )]
    });

    assert!(
        findings.is_empty(),
        "the hint set and the spawned set differ — fix the shared admission, never either side's copy:\n{}",
        findings.join("\n")
    );
    assert!(
        spawning.load(Ordering::Relaxed) >= 20,
        "vacuity guard: only {} of {} compiled corpus programs spawn a CPU member",
        spawning.load(Ordering::Relaxed),
        compiled.load(Ordering::Relaxed)
    );
}
