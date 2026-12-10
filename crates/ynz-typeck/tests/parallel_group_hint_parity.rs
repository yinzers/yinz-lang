// WHY: the `parallel_groups` inlay hint and the codegen spawn set MUST always agree — the
// registry promise on this domain is "the same set that drives codegen routing, so the hint and
// the binary always agree". This suite locks that invariant by asserting the hint set equals the
// admission decision both crates read (`admitted_cpu_group`). If a future edit drives the hint
// from the broad parallelizable set again (instead of the admitted set), the IDE would claim a
// group runs on a separate core that codegen never spawned — these tests catch that immediately.
//
// The codegen binary-side proof (IR-grep `ynz_rt_spawn_blocking_joinable` == 0 on the
// two-CPU-group decline) lives in `crates/ynz-codegen/tests/golden.rs`; here we prove the
// HINT side fires exactly with the shared admission decision, so the two together pin both ends.

use std::collections::HashSet;

use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::cpu_admission::{admitted_cpu_group, admitted_fused_group, SuspendSet};
use ynz_typeck::parallel_group_hints;
use ynz_typeck::queries::{check_query, module_signatures_query};
use ynz_typeck::signatures::build_effective_suspend_set;

fn single_file(src: &str) -> (CompilerDb, SourceFile) {
    let path = format!("/tmp/ynz_pgh_parity_{}.ynz", src.len());
    let mut db = CompilerDb::default();
    let sf = SourceFile::new(&db, path, src.to_string());
    db.register_source(sf);
    (db, sf)
}

/// The set of source lines (1-based) at which a CPU "separate core" hint fires.
fn cpu_hint_lines(db: &CompilerDb, sf: SourceFile) -> HashSet<usize> {
    let text = sf.text(db);
    parallel_group_hints(db, sf)
        .into_iter()
        .filter(|h| h.label.contains("separate core"))
        .map(|h| text[..h.position.min(text.len())].matches('\n').count() + 1)
        .collect()
}

/// The set of source lines (1-based) at which an I/O-overlap hint (no separate core) fires.
fn io_hint_lines(db: &CompilerDb, sf: SourceFile) -> HashSet<usize> {
    let text = sf.text(db);
    parallel_group_hints(db, sf)
        .into_iter()
        .filter(|h| !h.label.contains("separate core"))
        .map(|h| text[..h.position.min(text.len())].matches('\n').count() + 1)
        .collect()
}

/// Rebuild the inputs the admission gate needs (effective suspend set + supported callees) the
/// same way the inlay pass does, so this test reads the exact decision the pass reads.
fn admission_inputs(
    db: &CompilerDb,
    sf: SourceFile,
) -> (
    SuspendSet,
    HashSet<String>,
    ynz_typeck::cpu_admission::ExprTypes,
) {
    let sig_output = module_signatures_query(db, sf);
    let check_out = check_query(db, sf);
    let effective_suspends =
        build_effective_suspend_set(&check_out.suspends_set, &sig_output.imported_fns);
    let supported: HashSet<String> = sig_output
        .sig_table
        .fns
        .iter()
        .filter(|(_, sig)| ynz_typeck::independence::cpu_result_abi_supports(&sig.ret))
        .map(|(name, _)| name.clone())
        .collect();
    let expr_types = check_out.typed_module.expr_types.clone();
    (effective_suspends, supported, expr_types)
}

const FIB: &str = "\
function fib(n: Int) -> Int {
  if (n < 2) {
    return n
  }
  return fib(n - 1) + fib(n - 2)
}
";

// bug: the parallel-group hint misses a CPU group that admitted_cpu_group admits (codegen spawns it, the IDE shows nothing) | tier: Medium
#[test]
fn clean_cpu_group_hint_fires_and_matches_admission() {
    // WHY: a single clean 2-member CPU group is the admitted case — codegen spawns it. The hint
    // must fire on BOTH members with "separate core", and `admitted_cpu_group` must return Some.
    let src = format!(
        "{FIB}\nfunction entrypoint() -> Nothing {{\n  let a = fib(20)\n  let b = fib(21)\n  print(a)\n  print(b)\n}}\n"
    );
    let (db, sf) = single_file(&src);

    let lines = cpu_hint_lines(&db, sf);
    // fib body is 6 lines; the two member lines are 9 and 10 (`let a`, `let b`).
    assert_eq!(
        lines,
        HashSet::from([9, 10]),
        "clean CPU group must fire a separate-core hint on each member; got {lines:?}"
    );

    // The hint set must equal the admission decision.
    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "entrypoint" => Some(f),
            _ => None,
        })
        .expect("entrypoint present");
    assert!(
        admitted_cpu_group(entry, &suspends, &supported, &expr_types).is_some(),
        "admission gate must admit the clean group (binary spawns it)"
    );
}

// bug: the hint claims a separate core for a two-CPU-group function that admitted_cpu_group declines (codegen spawns nothing) | tier: Medium
#[test]
fn two_cpu_groups_decline_emits_no_hint() {
    // WHY: a function with TWO CPU groups (one top-level pair + one nested-arm pair) is DECLINED
    // by the single-group constraint — codegen emits ZERO spawns. The hint must fire for NEITHER
    // group, or the IDE would claim both run on separate cores when the binary runs them
    // sequentially. This is the load-bearing hint↔binary agreement case.
    let src = format!(
        "{FIB}\nfunction entrypoint() -> Nothing {{\n  let a = fib(10)\n  let b = fib(11)\n  print(a)\n  print(b)\n  if (a > 0) {{\n    let c = fib(12)\n    let d = fib(13)\n    print(c)\n    print(d)\n  }}\n}}\n"
    );
    let (db, sf) = single_file(&src);

    let lines = cpu_hint_lines(&db, sf);
    assert!(
        lines.is_empty(),
        "two-CPU-group function must emit NO separate-core hint (codegen spawns nothing); got {lines:?}"
    );

    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "entrypoint" => Some(f),
            _ => None,
        })
        .expect("entrypoint present");
    assert!(
        admitted_cpu_group(entry, &suspends, &supported, &expr_types).is_none(),
        "admission gate must DECLINE a two-group function (no spawn → no hint)"
    );
}

// bug: the hint claims a separate core for a host that reads its parameter after the join, which admission declines | tier: Medium
#[test]
fn param_read_after_join_declines_emits_no_hint() {
    // WHY: a host whose parameter is READ after the join is declined (the spawn overwrites the
    // param slot). Codegen emits no spawn, so the hint must not fire.
    let src = format!(
        "{FIB}\nfunction host(p: Int) -> Int {{\n  let a = fib(10)\n  let b = fib(11)\n  return a + b + p\n}}\nfunction entrypoint() -> Nothing {{\n  print(host(1))\n}}\n"
    );
    let (db, sf) = single_file(&src);

    let lines = cpu_hint_lines(&db, sf);
    assert!(
        lines.is_empty(),
        "param-read-after-join must emit NO separate-core hint; got {lines:?}"
    );

    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let host = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "host" => Some(f),
            _ => None,
        })
        .expect("host present");
    assert!(
        admitted_cpu_group(host, &suspends, &supported, &expr_types).is_none(),
        "admission gate must DECLINE a post-join param read"
    );
}

// bug: the hint tags a suspending function's independent calls with a separate core instead of the I/O overlap partition | tier: Medium
#[test]
fn suspending_fn_emits_io_hint_without_separate_core() {
    // WHY: a suspending (non-promoted) function never spawns onto a separate core. Two independent
    // suspending calls overlap cooperatively, so the hint must fire WITHOUT "separate core". This
    // proves the suspending-not-promoted path uses the I/O partition, not the CPU partition.
    let src = "\
function ioA() -> Int {
  wait sleep(10)
  return 1
}
function ioB() -> Int {
  wait sleep(10)
  return 2
}
function run() -> Nothing {
  let a = ioA()
  let b = ioB()
  print(a)
  print(b)
}
";
    let (db, sf) = single_file(src);

    let cpu = cpu_hint_lines(&db, sf);
    assert!(
        cpu.is_empty(),
        "a suspending function must emit NO separate-core hint; got {cpu:?}"
    );
    let io = io_hint_lines(&db, sf);
    assert!(
        !io.is_empty(),
        "two independent suspending calls must emit an I/O-overlap hint"
    );
}

// bug: the hint stays silent for a CPU pair the binary spawns in a function that also ends in a wait | tier: Medium
#[test]
fn cpu_group_with_trailing_wait_is_hinted_as_the_spawned_group() {
    let src = format!(
        "{FIB}\nfunction run() -> Nothing {{\n  let a = fib(10)\n  let b = fib(11)\n  wait sleep(0)\n  print(a)\n  print(b)\n}}\n\nfunction entrypoint() -> Nothing {{\n  wait run()\n}}\n"
    );
    let (db, sf) = single_file(&src);

    let cpu = cpu_hint_lines(&db, sf);
    assert_eq!(
        cpu,
        HashSet::from([
            line_of(&src, "let a = fib(10)"),
            line_of(&src, "let b = fib(11)")
        ]),
        "CPU pair + trailing wait is spawned by the binary, so the hint must tag both members"
    );
}

// ── v0.3-M3g Phase 5: mixed (fused) CPU+I/O group parity ─────────────────────────────────────

const CRUNCH_FETCH: &str = "\
function crunch(n: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 30) {
    total = total + i
    i = i + 1
  }
  return total + n
}

function fetchA(n: Int) -> Int {
  wait sleep(0)
  return n + 10
}
";

/// 1-based line number of the first source line containing `needle`.
fn line_of(src: &str, needle: &str) -> usize {
    src.lines()
        .position(|l| l.contains(needle))
        .map(|i| i + 1)
        .unwrap_or_else(|| panic!("no line containing {needle:?} in source"))
}

// bug: the hint pass ignores admitted_fused_group, so a genuinely fused CPU+I/O group shows no hint or the wrong tags | tier: Medium
#[test]
fn mixed_fused_group_hint_tags_cpu_and_io_members_and_matches_admission() {
    // WHY: before this fix, `admitted_fused_group` was invisible to the hint pass entirely (it
    // only ever read `admitted_cpu_group`), so a function whose CPU+I/O group genuinely fuses at
    // codegen (`emit_fused_group_spawn_poll`) rendered NO hint at all — worse than a stale hint,
    // since the teaching surface went silent exactly where the milestone's new behavior fires.
    // This proves the hint now fires on BOTH members, tags the CPU member "separate core" and the
    // Suspending member WITHOUT it, and that the SAME `admitted_fused_group` call the hint reads
    // is the one codegen's `fused_admitted_group` reads too — the E5 hint==binary parity proof,
    // extended over a genuinely mixed shape (the two existing parity fixtures above only ever
    // cover pure-CPU or pure-I/O groups).
    let src = format!(
        "{CRUNCH_FETCH}\nfunction entrypoint() -> Nothing {{\n  let a = crunch(1)\n  let b = fetchA(2)\n  print(a + b)\n}}\n"
    );
    let (db, sf) = single_file(&src);

    let cpu_line = line_of(&src, "let a = crunch(1)");
    let io_line = line_of(&src, "let b = fetchA(2)");

    let cpu = cpu_hint_lines(&db, sf);
    assert_eq!(
        cpu,
        HashSet::from([cpu_line]),
        "the CPU member of a mixed fused group must get a separate-core hint on its own line; got {cpu:?}"
    );
    let io = io_hint_lines(&db, sf);
    assert_eq!(
        io,
        HashSet::from([io_line]),
        "the Suspending member of a mixed fused group must get an overlap hint WITHOUT separate core; got {io:?}"
    );

    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "entrypoint" => Some(f),
            _ => None,
        })
        .expect("entrypoint present");
    let fused = admitted_fused_group(entry, &suspends, &supported, &expr_types)
        .expect("admission gate must admit the mixed group (binary fuses it)");
    assert_eq!(
        fused.members.len(),
        2,
        "the admitted fused group must have exactly 2 members"
    );
}

// bug: the hint fires for a mixed group that admitted_fused_group declines (a member with two arguments) | tier: Medium
#[test]
fn mixed_fused_group_declines_on_non_scalar_arg_emits_no_hint() {
    // WHY: a call with 2 arguments is not a fused-group-eligible member (`admitted_fused_group`
    // requires exactly one `IntLit`/`Ident` argument per member, mirroring the pure-CPU path's
    // existing restriction). The group must NOT admit — and, per the same reasoning the pure-CPU
    // decline parity tests above already lock, NO hint of any kind should fire: codegen falls
    // back to fully sequential lowering for a declined group, so any hint here would lie about a
    // spawn/poll that never happens.
    let src = "\
function crunch2(n: Int, m: Int) -> Int {
  return n + m
}
function fetchA(n: Int) -> Int {
  wait sleep(0)
  return n + 10
}
function entrypoint() -> Nothing {
  let a = crunch2(1, 2)
  let b = fetchA(3)
  print(a + b)
}
";
    let (db, sf) = single_file(src);

    let cpu = cpu_hint_lines(&db, sf);
    assert!(
        cpu.is_empty(),
        "a non-scalar-arg member must never fire a separate-core hint; got {cpu:?}"
    );
    let io = io_hint_lines(&db, sf);
    assert!(
        io.is_empty(),
        "a declined fused group must emit NO overlap hint at all (codegen spawns/polls nothing); got {io:?}"
    );

    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "entrypoint" => Some(f),
            _ => None,
        })
        .expect("entrypoint present");
    assert!(
        admitted_fused_group(entry, &suspends, &supported, &expr_types).is_none(),
        "admission gate must decline a member with a non-scalar argument"
    );
}

// bug: a nested independent-suspend group gets its hint emitted twice, so the hint set differs from the codegen set | tier: Medium
#[test]
fn nested_suspending_group_in_ordinary_host_emits_hint_exactly_once_per_member() {
    // WHY: blocker fix (code-reviewer). The Phase 5 refactor split `collect_io_overlap_hints` into
    // a top-level pass that STILL internally recurses nested blocks (it calls
    // `collect_io_overlap_hints_in_nested_blocks` itself), while the suspending-function branch's
    // `else` (ordinary, non-fused) arm ALSO hoisted a second, unconditional call to that same
    // nested-blocks helper after the if/else. A suspending host with NO top-level fused group but
    // an independent-suspend group nested inside `if`/`while`/`for`/`match` got that nested
    // group's hints emitted TWICE — breaking the E5 "hint set == codegen spawn set" promise
    // (duplicate hints ≠ what codegen actually does; codegen inline-polls each member once). This
    // proves each member gets exactly ONE hint, not two.
    let src = "\
function ioA() -> Int {
  wait sleep(10)
  return 1
}
function ioB() -> Int {
  wait sleep(10)
  return 2
}
function run(flag: Boolean) -> Nothing {
  if (flag) {
    let a = ioA()
    let b = ioB()
    print(a)
    print(b)
  }
}
";
    let (db, sf) = single_file(src);

    // No top-level fused (or CPU) group exists — both suspending calls are nested inside `if`, so
    // this exercises the ordinary `else` arm of the suspending-function branch, not the fused arm.
    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "run" => Some(f),
            _ => None,
        })
        .expect("run present");
    assert!(
        admitted_fused_group(entry, &suspends, &supported, &expr_types).is_none(),
        "the two suspending calls are nested inside `if`, not top-level — no fused group should admit"
    );

    let a_line = line_of(src, "let a = ioA()");
    let b_line = line_of(src, "let b = ioB()");

    let hints = parallel_group_hints(&db, sf);
    let text = sf.text(&db);
    let count_at = |line: usize| {
        hints
            .iter()
            .filter(|h| text[..h.position.min(text.len())].matches('\n').count() + 1 == line)
            .count()
    };
    assert_eq!(
        count_at(a_line),
        1,
        "member `a` (nested independent-suspend group) must get exactly ONE hint, not a \
         double-emitted duplicate"
    );
    assert_eq!(
        count_at(b_line),
        1,
        "member `b` (nested independent-suspend group) must get exactly ONE hint, not a \
         double-emitted duplicate"
    );
}

// bug: the hint classifies a promoted CPU host against the narrow suspend set, so it tags a call separate core for a fused group codegen declines | tier: Medium
#[test]
fn fused_member_that_is_itself_a_promoted_cpu_host_matches_codegen_real_suspend_set() {
    // WHY: should-fix (code-reviewer). Before this fix, the hint pass classified a fused group's
    // members against `effective_suspends` (the narrow, pre-CPU-promotion suspend set) while
    // codegen's real call site classifies against `suspends_with_promotions`
    // (`base_suspend_set ∪ spike_hosts`, `queries.rs`'s `codegen_query`/`frame_layouts_query`).
    // `pureHelper` is itself a promoted CPU-group host (its own `crunch(3)`/`crunch(4)` pair
    // admits) — under codegen's real set it is classified `Suspending` (it is in `spike_hosts`),
    // so `entrypoint`'s group (`pureHelper`, `ioWork`) has TWO `Suspending` members, is NOT
    // mixed, and `admitted_fused_group` correctly returns `None`. Under the pre-fix narrow set,
    // `pureHelper` was NOT in `effective_suspends`, so it classified `Cpu` instead — the group
    // looked mixed and admitted, and the hint would have falsely tagged `pureHelper`'s call
    // "separate core" for a group codegen never fuses. This test proves BOTH ends now agree:
    // `admitted_fused_group` under the real unioned set (constructed here the same way
    // `ynz_codegen::emit::spike_host_subset` does) returns `None`, and the actual hint pass's
    // output carries NO "separate core" tag anywhere in `entrypoint`.
    let src = "\
function crunch(seed: Int) -> Int {
  let total = 0
  let i = 0
  while (i < 50) {
    total = total + i
    i = i + 1
  }
  return total + seed
}

function pureHelper(seed: Int) -> Int {
  let a = crunch(3)
  let b = crunch(4)
  return a + b
}

function ioWork(n: Int) -> Int {
  wait sleep(0)
  return n
}

function entrypoint() -> Nothing {
  let x = pureHelper(1)
  let y = ioWork(4)
  print(x + y)
}
";
    let (db, sf) = single_file(src);

    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let pure_helper = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "pureHelper" => Some(f),
            _ => None,
        })
        .expect("pureHelper present");
    assert!(
        admitted_cpu_group(pure_helper, &suspends, &supported, &expr_types).is_some(),
        "sanity: pureHelper must be a genuine, self-admitting CPU-group host for this test to \
         actually exercise the spike_hosts union"
    );

    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "entrypoint" => Some(f),
            _ => None,
        })
        .expect("entrypoint present");

    // Codegen's real suspend set: `effective_suspends` unioned with every promoted candidate
    // whose own group `admitted_cpu_group` admits — the exact shape
    // `ynz_codegen::emit::spike_host_subset` computes (re-derived here rather than called
    // directly, since `ynz-typeck` cannot depend on `ynz-codegen`).
    let mut suspends_with_promotions = suspends.clone();
    suspends_with_promotions.insert("pureHelper".to_string());
    assert!(
        admitted_fused_group(entry, &suspends_with_promotions, &supported, &expr_types).is_none(),
        "codegen's real (unioned) suspend set must classify BOTH `pureHelper` and `ioWork` as \
         Suspending (pureHelper is a spike host) — not mixed, so the fused group must decline"
    );

    // The narrow, pre-fix set would have wrongly admitted a mixed group here — confirm that
    // divergence is real (documents WHY the fix is needed, doesn't re-test the fix itself).
    assert!(
        admitted_fused_group(entry, &suspends, &supported, &expr_types).is_some(),
        "sanity: the narrow effective-suspends set must (wrongly) classify pureHelper as Cpu, \
         admitting a mixed group — this is the exact divergence the fix closes"
    );

    // The actual hint pass output must match codegen's real decision on `entrypoint`'s call to
    // `pureHelper`: NO "separate core" tag there — codegen's real (unioned) suspend set declines
    // the fused group entirely, so `pureHelper` is never spawned from `entrypoint`. (`pureHelper`
    // legitimately DOES get its own "separate core" hints on ITS OWN `crunch(3)`/`crunch(4)`
    // lines — that is a separate, correct admission of pureHelper's OWN group and is untouched by
    // this fix; this assertion is scoped to entrypoint's call site, not the whole file.)
    let call_line = line_of(src, "let x = pureHelper(1)");
    let cpu = cpu_hint_lines(&db, sf);
    assert!(
        !cpu.contains(&call_line),
        "the hint pass must NOT tag entrypoint's `pureHelper(1)` call \"separate core\" — \
         codegen's real (unioned) suspend set declines the fused group entirely; got {cpu:?}"
    );
}

fn assert_type_checks(db: &CompilerDb, sf: SourceFile, src: &str) {
    let errors: Vec<_> = check_query(db, sf)
        .diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == ynz_diagnostics::Severity::Error)
        .map(|diagnostic| format!("{diagnostic:?}"))
        .collect();
    assert!(
        errors.is_empty(),
        "the case source must type-check: {errors:?}\n{src}"
    );
}

fn entrypoint_cpu_group_size(src: &str) -> (Option<usize>, HashSet<usize>) {
    let (db, sf) = single_file(src);
    assert_type_checks(&db, sf, src);
    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "entrypoint" => Some(f),
            _ => None,
        })
        .expect("entrypoint present");
    let admitted = admitted_cpu_group(entry, &suspends, &supported, &expr_types)
        .map(|group| group.member_indices.len());
    (admitted, cpu_hint_lines(&db, sf))
}

fn two_member_group_source(param_type: &str, local_binding: &str, argument: &str) -> String {
    format!(
        "function first(x: {param_type}) -> Int {{\n  let total = 0\n  let i = 0\n  while (i < 30) {{\n    total = total + i\n    i = i + 1\n  }}\n  return total\n}}\n\nfunction second(x: {param_type}) -> Int {{\n  let total = 0\n  let i = 0\n  while (i < 30) {{\n    total = total + i\n    i = i + 1\n  }}\n  return total\n}}\n\nfunction entrypoint() -> Nothing {{\n  {local_binding}\n  let a = first({argument})\n  let b = second({argument})\n  print(a)\n  print(b)\n}}\n"
    )
}

macro_rules! member_argument_type_case {
    ($test_name:ident, param: $param:expr, binding: $binding:expr, argument: $argument:expr, admitted: $admitted:expr) => {
        // bug: a CPU group member whose argument type the 8-byte spawn ctx cannot carry (Float, Boolean, String, a collection, a shape, a literal typed to another param type) is admitted, so codegen hands the callee an i64 where it expects another LLVM type (a verifier crash or a wrong value), and the hint claims a separate core for it | tier: High
        #[test]
        fn $test_name() {
            let src = two_member_group_source($param, $binding, $argument);
            let (admitted, hint_lines) = entrypoint_cpu_group_size(&src);
            let expected: Option<usize> = $admitted;
            assert_eq!(
                admitted, expected,
                "admitted member count for argument type `{}`",
                $param
            );
            let expected_hint_lines: HashSet<usize> = if expected.is_some() {
                HashSet::from([
                    line_of(&src, "let a = first"),
                    line_of(&src, "let b = second"),
                ])
            } else {
                HashSet::new()
            };
            assert_eq!(
                hint_lines, expected_hint_lines,
                "the separate-core hint set must equal the admitted group for `{}`",
                $param
            );
        }
    };
}

member_argument_type_case!(int_local_argument_is_carried, param: "Int", binding: "let v = 7", argument: "v", admitted: Some(2));
member_argument_type_case!(int_literal_argument_is_carried, param: "Int", binding: "let v = 7", argument: "5", admitted: Some(2));
member_argument_type_case!(number_local_argument_is_carried, param: "Number", binding: "let v: Number = 1.5", argument: "v", admitted: Some(2));
member_argument_type_case!(float_local_argument_is_declined, param: "Float", binding: "let v: Float = 3.5.toFloat()", argument: "v", admitted: None);
member_argument_type_case!(int_literal_to_float_param_is_declined, param: "Float", binding: "let v = 7", argument: "2", admitted: None);
member_argument_type_case!(boolean_local_argument_is_declined, param: "Boolean", binding: "let v = true", argument: "v", admitted: None);
member_argument_type_case!(string_local_argument_is_declined, param: "String", binding: "let v = `hello`", argument: "v", admitted: None);
member_argument_type_case!(array_local_argument_is_declined, param: "Array<Int>", binding: "let v: Array<Int> = [1, 2, 3]", argument: "v", admitted: None);
member_argument_type_case!(map_local_argument_is_declined, param: "Map<String, Int>", binding: "let v: Map<String, Int> = {`a`: 1}", argument: "v", admitted: None);

fn admitted_placement(entry_body: &str) -> Option<(usize, usize)> {
    let src = format!(
        "function first(x: Int) -> Int {{\n  let total = 0\n  let i = 0\n  while (i < 30) {{\n    total = total + i\n    i = i + 1\n  }}\n  return total\n}}\n\nfunction second(x: Int) -> Int {{\n  let total = 0\n  let i = 0\n  while (i < 30) {{\n    total = total + i\n    i = i + 1\n  }}\n  return total\n}}\n\nfunction entrypoint() -> Nothing {{\n{entry_body}}}\n"
    );
    let (db, sf) = single_file(&src);
    assert_type_checks(&db, sf, &src);
    let parse = ynz_parser::parse_query(&db, sf);
    let (suspends, supported, expr_types) = admission_inputs(&db, sf);
    let entry = parse
        .module
        .items
        .iter()
        .find_map(|it| match it {
            ynz_ast::nodes::Item::Function(f) if f.name == "entrypoint" => Some(f),
            _ => None,
        })
        .expect("entrypoint present");
    let admitted = admitted_cpu_group(entry, &suspends, &supported, &expr_types)
        .map(|group| (group.block_path.len(), group.member_indices.len()));
    let hinted = cpu_hint_lines(&db, sf).len();
    assert_eq!(
        hinted,
        admitted.map_or(0, |(_, members)| members),
        "hint count must equal the admitted member count\n{src}"
    );
    admitted
}

macro_rules! group_placement_case {
    ($test_name:ident, body: $body:expr, admitted: $admitted:expr) => {
        // bug: the admitted CPU group is found at the wrong depth, missed in a branch, counted twice across depths (two groups aliasing one slot region), or found in a loop body that reserves no iteration index | tier: High
        #[test]
        fn $test_name() {
            let expected: Option<(usize, usize)> = $admitted;
            assert_eq!(admitted_placement($body), expected);
        }
    };
}

group_placement_case!(a_single_call_is_no_group, body: "  let a = first(1)\n  print(a)\n", admitted: None);
group_placement_case!(a_top_level_pair_is_one_group, body: "  let a = first(1)\n  let b = second(2)\n  print(a)\n  print(b)\n", admitted: Some((0, 2)));
group_placement_case!(
    a_pair_in_an_if_arm_is_one_group_one_level_down,
    body: "  let v = 3\n  if (v > 1) {\n    let a = first(1)\n    let b = second(2)\n    print(a)\n    print(b)\n  }\n",
    admitted: Some((1, 2))
);
group_placement_case!(
    a_pair_in_a_match_arm_is_one_group_one_level_down,
    body: "  let v = 3\n  if (v) {\n    3 => {\n      let a = first(1)\n      let b = second(2)\n      print(a)\n      print(b)\n    }\n    else => {\n      print(`other`)\n    }\n  }\n",
    admitted: Some((1, 2))
);
group_placement_case!(
    a_top_level_group_then_a_nested_group_declines_both,
    body: "  let a = first(1)\n  let b = second(2)\n  print(a)\n  print(b)\n  if (a > 0) {\n    let c = first(3)\n    let d = second(4)\n    print(c)\n    print(d)\n  }\n",
    admitted: None
);
group_placement_case!(
    a_nested_group_then_a_top_level_group_declines_both,
    body: "  let v = 3\n  if (v > 1) {\n    let c = first(3)\n    let d = second(4)\n    print(c)\n    print(d)\n  }\n  let a = first(1)\n  let b = second(2)\n  print(a)\n  print(b)\n",
    admitted: None
);
group_placement_case!(
    a_pair_in_a_for_body_is_no_group,
    body: "  let items = [1, 2]\n  for (item in items) {\n    let a = first(item)\n    let b = second(item)\n    print(a)\n    print(b)\n  }\n",
    admitted: None
);
