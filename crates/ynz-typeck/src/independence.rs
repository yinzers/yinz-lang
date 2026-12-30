//! Dependency-graph independence analysis for auto-parallelization (v0.3-M3b Phase 4).
//!
//! # What this computes
//!
//! A maximal partition of a straight-line statement sequence into groups of mutually
//! independent suspending calls. Two statements are independent ONLY IF the analysis
//! can PROVE all of:
//!
//! 1. **No data dependency** — neither uses a binding the other defines.
//! 2. **No shared-write conflict** — neither writes a resource the other reads or writes.
//!    A call argument is a potential write iff its parameter TYPE is a mutable heap reference
//!    (`shape`/`array`/`map`/...): the conservative floor (see `write_positions_for_sig`).
//!    Trivially-copyable scalars and immutable strings are never write hazards. The analysis
//!    deliberately does NOT consult a per-form ownership classification to narrow this — that
//!    cannot be made sound without a full type+alias-aware borrow checker (see below).
//! 3. **Both are suspending calls** — two members may call the same callee: the composed
//!    frame reserves one sub-frame slot per same-callee member of a group. The enclosing
//!    function's own calls are the exception: a recursive callee has one heap-pointer slot,
//!    so a call of the enclosing function is never a group member.
//!
//! # Conservative-correct
//!
//! When the analysis cannot PROVE independence (e.g., a callee has no known signature,
//! or the call involves method-call syntax rather than a direct ident call), the
//! statements are placed in separate singleton groups — the existing sequential path
//! handles them.
//!
//! # Scope boundary
//!
//! `partition_independent_groups` scans ONE straight-line statement list. A nested compound
//! statement (`if`/`match`/`for`/`while`) is one OPAQUE unit in that scan — this function never
//! flattens a nested block's statements into the current sequence, so a parallel group never
//! spans a control-flow boundary. emit.rs (`lower_sm_block`/`lower_sm_for`) recurses into each
//! nested straight-line block and re-runs this partition there, so parallel groups CAN appear
//! inside an `if`/`match` branch body or a single loop-iteration body — they just never merge
//! across the boundary. Two hard limits hold regardless:
//! - Loop ITERATIONS stay sequential — the loop structure runs one iteration at a time
//!   (`design/concurrency.md` "Loop Iterations — Sequential by Default"); independence only
//!   ever overlaps statements WITHIN a single iteration body, never across iterations.
//! - An explicit `wait` barrier resets the group — a `wait`-prefixed call is a sequencing
//!   point; statements on opposite sides of it never share a parallel group.
//!
//! # One producer per answer (re-deriving a local copy was tried and removed: the copies drift)
//!
//! This module CONSUMES the authoritative producers:
//! - The mutable-heap test reuses `crate::is_trivially_copyable` — never a local
//!   re-implementation of the same `matches!`.
//! - Crossing membership is NOT re-derived here; that is `crossing_local_names`'s job.
//!
//! # Soundness floor (why the write-effect is type-based, not classification-based)
//!
//! `design/scope.md` PROHIBITS mutable module-level/global state — file-level `let` is a
//! compile error; only `const` is allowed at file level. So every mutable resource is either
//! a local binding or a parameter visible at the call site; there is no hidden global state.
//!
//! Write-effect detection uses a CONSERVATIVE FLOOR: a call argument is a potential aliased
//! write iff its parameter TYPE is a mutable heap reference (`shape`/`array`/`map`/maybe/
//! union/dynamic). It does NOT try to classify per-call-site whether the callee actually
//! mutates the argument. A name-based AST classification that attempted that narrowing was
//! built and removed: across three gate rounds it missed five distinct write forms (`share
//! self` receivers, mutating methods, mutation through a field/index of the param, a builtin
//! mutator shadowed by a same-named user function, and a local `let`-alias of the argument),
//! each a silent miscompile. The root cause is structural — proving a heap argument is
//! read-only requires receiver types AND alias tracking, i.e. a full borrow checker, which
//! this AST pass is not. The floor sidesteps the entire class: treating every mutable-heap
//! argument as a potential write is sound regardless of how the callee uses it.
//!
//! Golden Rule 2 (compile-time soundness — never a silent runtime miscompile) outranks Rule
//! 7 (efficiency-first); when they conflict, soundness wins. Trivially-copyable scalars are
//! passed by copy and immutable strings cannot be mutated through a reference, so neither is
//! a write hazard — the I/O-overlap headline (no-arg, primitive-, and string-argument
//! suspending calls) still parallelizes.
//!
//! # Design divergences (documented costs)
//!
//! - **Mutable-heap arguments never parallelize**: any suspending call taking a mutable-heap
//!   argument (`shape`/`array`/`map`/...) is sequenced against every other statement, even
//!   when the callee only reads it. Cost: forfeits the read-only-mutable-heap-argument
//!   overlap (e.g. two suspending reads of distinct shapes). Reversal path: a real
//!   type+alias-aware ownership analysis (M4 borrow-checker completion) that can PROVE a
//!   heap argument read-only AND non-aliased re-enables narrowing the floor. Documented in
//!   `design/concurrency.md` "Design Divergences".

use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{Expr, Stmt, StringPart};

use crate::{is_trivially_copyable, signatures::FunctionSig, SignatureTable};

// ── Public types ──────────────────────────────────────────────────────────────

/// A group of statements to lower together.
///
/// `Singleton` groups lower via the existing sequential path.
/// `Parallel` groups contain ≥2 independent suspending calls that may be
/// interleaved in a single join poll.
#[derive(Debug)]
pub enum IndependentGroup<'a> {
    /// A single statement — lowered via the existing sequential path.
    Singleton(&'a Stmt),
    /// ≥2 independent suspending `Let` or `Expr` statements with distinct callee names.
    /// All members satisfy the independence criteria in this module.
    Parallel(Vec<&'a Stmt>),
}

// ── Public API ────────────────────────────────────────────────────────────────

/// Partition `stmts` (a straight-line top-level statement list, NOT inside a loop) into
/// independence groups.
///
/// Returns a list of groups in source order. Each `Parallel` group contains ≥2 statements
/// that may be interleaved. Each `Singleton` contains one statement lowered sequentially.
///
/// `suspend_set` is the transitive suspending-function name set (from typeck).
/// `sig_table` is used for `params` (the parameter types, for the mutable-heap test).
/// `imported_fns` covers cross-module callees.
/// `enclosing_fn` is the name of the function whose body `stmts` belongs to: a call of it has
/// no sub-frame slot (only the one recursion slot), so it is never grouped.
///
/// A call argument is a potential aliased write iff its parameter TYPE is a mutable heap
/// reference (`shape`/`array`/`map`/...) — the conservative floor in `write_positions_for_sig`.
/// This is sound by construction without consulting any per-form effective-ownership
/// classification (see that function's doc for why).
///
/// Time: O(S²) where S = statements in `stmts` (each candidate is checked for
/// independence against every pending group member).  Space: O(S) for the pending
/// group + output groups.
pub fn partition_independent_groups<'a>(
    stmts: &'a [Stmt],
    suspend_set: &HashSet<String>,
    sig_table: &SignatureTable,
    imported_fns: &HashMap<String, FunctionSig>,
    enclosing_fn: &str,
) -> Vec<IndependentGroup<'a>> {
    let write_effects = build_write_effect_summary(sig_table, imported_fns);

    let mut groups: Vec<IndependentGroup<'a>> = Vec::new();
    let mut pending: Vec<&Stmt> = Vec::new();

    for stmt in stmts {
        // Explicit `wait` prefix resets the group — `wait` is a sequential ordering barrier.
        if stmt_has_explicit_wait(stmt) {
            flush_pending(&mut pending, &mut groups);
            groups.push(IndependentGroup::Singleton(stmt));
            continue;
        }

        // Only suspending DIRECT ident calls are candidates for parallelization.
        let Some(callee_name) = stmt_direct_suspending_callee(stmt, suspend_set) else {
            flush_pending(&mut pending, &mut groups);
            groups.push(IndependentGroup::Singleton(stmt));
            continue;
        };

        if callee_name == enclosing_fn {
            flush_pending(&mut pending, &mut groups);
            groups.push(IndependentGroup::Singleton(stmt));
            continue;
        }

        // Check independence against every pending group member.
        let independent_of_all = pending
            .iter()
            .all(|&prev| stmts_are_independent(prev, stmt, &write_effects, false));

        if independent_of_all {
            pending.push(stmt);
        } else {
            flush_pending(&mut pending, &mut groups);
            pending.push(stmt);
        }
    }

    flush_pending(&mut pending, &mut groups);
    groups
}

/// Emit the pending group as a `Parallel` (≥2 members) or `Singleton` (1 member).
fn flush_pending<'a>(pending: &mut Vec<&'a Stmt>, groups: &mut Vec<IndependentGroup<'a>>) {
    match pending.len() {
        0 => {}
        1 => {
            groups.push(IndependentGroup::Singleton(pending.remove(0)));
        }
        _ => {
            groups.push(IndependentGroup::Parallel(std::mem::take(pending)));
        }
    }
}

/// The execution class of a parallel-group member.
///
/// A `Parallel` group from [`partition_groups_classified`] may MIX classes
/// (Research Finding / Question 1): an I/O child interleaves via inline-poll, a CPU
/// child spawns onto the blocking pool and join-polls. Both share one continuation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberClass {
    /// A suspending (I/O / `wait`-reachable) call — M3b's interleaved inline-poll class.
    Suspending,
    /// A non-suspending pure-CPU call whose callee `does_real_work` — M3d's
    /// spawn-onto-blocking-pool class.
    Cpu,
}

/// Inputs the CPU-aware candidacy needs beyond the suspending-only path: the
/// worth-it set and the enclosing function name (a callee that IS the enclosing
/// function is a self-recursive call and is never a CPU group member — it would
/// spawn the very frame it runs in).
pub struct CpuCandidacy<'a> {
    /// Functions that transitively do real work (`FunctionSig.does_real_work`).
    pub does_real_work: &'a HashSet<String>,
    /// The name of the function whose body is being partitioned.
    pub enclosing_fn: &'a str,
    pub read_only_callees: &'a HashSet<String>,
}

/// Classify a statement as a CPU-parallel candidate, returning the callee name when
/// it qualifies.
///
/// A CPU candidate is a direct ident call `f(args)` (bare or `let x = f(args)`,
/// never `wait`-prefixed) where the callee `f`:
/// - is NOT suspending (suspending calls take the existing I/O candidacy path),
/// - `does_real_work` (the worth-it proxy — trivial/leaf callees run inline),
/// - returns a class representable in the 16-byte `YnzCpuResult` ABI (NOT a bare
///   `Shape` or `Shape errors`: a shape does not fit the 16-byte slot),
/// - is not the enclosing function itself (a self-recursive spawn).
fn stmt_cpu_callee(
    stmt: &Stmt,
    suspend_set: &HashSet<String>,
    sig_table: &SignatureTable,
    imported_fns: &HashMap<String, FunctionSig>,
    cpu: &CpuCandidacy,
) -> Option<String> {
    if stmt_has_explicit_wait(stmt) {
        return None;
    }
    let (callee_name, _args) = stmt_call_args(stmt)?;
    if suspend_set.contains(callee_name) {
        return None; // suspending — not a CPU member
    }
    if !cpu.does_real_work.contains(callee_name) {
        return None; // worth-it proxy: trivial/leaf callee runs inline
    }
    if callee_name == cpu.enclosing_fn {
        return None; // self-recursive spawn — never a CPU group member
    }
    // The callee's return class must fit the YnzCpuResult ABI.
    let sig = sig_table
        .fns
        .get(callee_name)
        .or_else(|| imported_fns.get(callee_name))?;
    if !cpu_result_abi_supports(&sig.ret) {
        return None; // class the CPU result ABI cannot safely carry — sequential
    }
    Some(callee_name.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CpuArgClass {
    Bits,
    NumberCell,
    Borrowed,
}

pub fn cpu_arg_class(ty: &crate::types::Type) -> Option<CpuArgClass> {
    use crate::types::Type;
    match ty {
        Type::Int | Type::Float | Type::Bool => Some(CpuArgClass::Bits),
        Type::Number { precision } if *precision <= 34 => Some(CpuArgClass::NumberCell),
        Type::String => Some(CpuArgClass::Borrowed),
        Type::BuiltinArray { elem }
            if matches!(**elem, Type::Int | Type::Float | Type::Bool | Type::String) =>
        {
            Some(CpuArgClass::Borrowed)
        }
        _ => None,
    }
}

fn cpu_member_params_are_carried(
    function_name: &str,
    signature: &FunctionSig,
    ownership: &crate::effective_ownership::EffectiveOwnershipReport,
) -> bool {
    use crate::effective_ownership::EffectiveOwnership;
    use ynz_ast::nodes::OwnershipModifier;
    signature
        .params
        .iter()
        .enumerate()
        .all(|(position, (_, ty))| match cpu_arg_class(ty) {
            None => false,
            Some(CpuArgClass::Borrowed) => {
                matches!(
                    signature.param_ownerships.get(position),
                    Some(None | Some(OwnershipModifier::Share))
                ) && ownership.ownership_of(function_name, position) == EffectiveOwnership::Reads
            }
            Some(CpuArgClass::Bits | CpuArgClass::NumberCell) => true,
        })
}

pub fn cpu_supported_callees(
    module: &ynz_ast::nodes::Module,
    sig_table: &SignatureTable,
    ownership: &crate::effective_ownership::EffectiveOwnershipReport,
) -> HashSet<String> {
    module
        .items
        .iter()
        .filter_map(|item| match item {
            ynz_ast::nodes::Item::Function(function) => Some(function),
            _ => None,
        })
        .filter(|function| {
            sig_table.fns.get(&function.name).is_some_and(|signature| {
                cpu_result_abi_supports(&signature.ret)
                    && cpu_member_params_are_carried(&function.name, signature, ownership)
            })
        })
        .map(|function| function.name.clone())
        .collect()
}

/// THE single source of truth for which return classes a CPU-parallel group member may
/// have. Typeck's promotion path, the codegen spike gates (through
/// [`cpu_supported_callees`]) and the `parallel_groups` hint pass all read this one verdict, so
/// the IDE hint and the emitted binary never disagree on which calls overlap.
///
/// **ADMITS**: `int` / `bool` / `float`, `number`, `string`, `array<_>`, `map<_,_>`, a bare
/// `shape` (a counted cell the join frees), and `T errors` for those `T`, for a `shape` and for
/// `fixed<T, N>` of scalars (a counted cell the join frees).
///
/// **DECLINES**: everything else; sequential lowering is always correct.
pub fn cpu_result_abi_supports(ret: &crate::types::Type) -> bool {
    use crate::types::Type;
    match ret {
        Type::Int | Type::Float | Type::Bool | Type::Number { .. } | Type::String => true,
        Type::BuiltinArray { .. } | Type::BuiltinMap { .. } => true,
        Type::Shape { name } => !name.is_empty(),
        Type::ErrorsCapable { inner } => cpu_result_ec_inner_is_safe(inner),
        _ => false,
    }
}

/// True when `T` in a `T errors` return is safe to carry in the 8-byte ok-word of the
/// `{i64, i64}` errors ABI within the 16-byte `YnzCpuResult` slot: scalars whose value fits a
/// word, and heap classes whose owning pointer is stable across the worker boundary.
///
/// A `number` or `shape` ok word is a counted heap cell the callee's `return` made, stable across
/// the worker boundary. A `fixed` list of scalars rides a counted cell the trampoline makes.
fn cpu_result_ec_inner_is_safe(inner: &crate::types::Type) -> bool {
    use crate::types::{FixedLength, Type};
    if let Type::BuiltinFixed { elem, size } = inner {
        return matches!(size, FixedLength::Known(count) if *count > 0)
            && matches!(**elem, Type::Int | Type::Float | Type::Bool);
    }
    // The resolver lowers `array<_>`/`map<_,_>` to `BuiltinArray`/`BuiltinMap` (never to
    // `Generic`), so those are the only heap-collection inners that can arrive here.
    matches!(
        inner,
        Type::Int
            | Type::Float
            | Type::Bool
            | Type::Number { .. }
            | Type::String
            | Type::Shape { .. }
            | Type::BuiltinArray { .. }
            | Type::BuiltinMap { .. }
    )
}

/// Class-aware partition: a member may be a suspending (I/O) call OR a CPU call.
///
/// Shares ALL independence machinery with [`partition_independent_groups`]
/// (`stmts_are_independent`, `build_write_effect_summary`, the wait-barrier reset) —
/// the only addition is class-aware candidacy and same-callee rules:
/// - **Suspending members** keep the distinct-callee restriction: this partition feeds the CPU
///   host and fused-group admission, whose I/O sub-frames are one per callee (the pure-I/O
///   [`partition_independent_groups`] lifts it).
/// - **CPU members** lift it (per-invocation ctx + member-index slot keying, Research
///   Finding 6) — two calls to the same CPU callee CAN share a group.
/// - **Mixed groups** (a CPU member next to a suspending member) are permitted; the
///   join loop polls each child by its own class.
///
/// Returns each `Parallel` group alongside the per-member class vector (same order as
/// the group's statements). `Singleton` groups carry no class (they lower
/// sequentially regardless).
///
/// This is the typeck-side producer the v0.3-M3d promotion query consumes. Codegen's
/// existing M3b path stays on [`partition_independent_groups`] (suspending-only) until
/// Phase 3 wires the CPU lowering — so this function ships in Phase 2 with no default
/// codegen consumer (zero behavior change).
///
/// Time: O(S²) where S = statements in `stmts` (each candidate is checked for
/// independence against every pending group member).  Space: O(S) for the pending
/// group + output groups.
pub fn partition_groups_classified<'a>(
    stmts: &'a [Stmt],
    suspend_set: &HashSet<String>,
    sig_table: &SignatureTable,
    imported_fns: &HashMap<String, FunctionSig>,
    cpu: &CpuCandidacy,
) -> Vec<ClassifiedGroup<'a>> {
    let write_effects = build_write_effect_summary(sig_table, imported_fns);

    let mut groups: Vec<ClassifiedGroup<'a>> = Vec::new();
    let mut pending: Vec<(&Stmt, MemberClass)> = Vec::new();

    for stmt in stmts {
        // Explicit `wait` prefix resets the group — `wait` is a sequential barrier.
        if stmt_has_explicit_wait(stmt) {
            flush_classified(&mut pending, &mut groups);
            groups.push(ClassifiedGroup::Singleton(stmt));
            continue;
        }

        // Determine the member class: suspending (I/O) takes priority — a suspending
        // callee is never a CPU member even if it also did real work.
        let class = if stmt_direct_suspending_callee(stmt, suspend_set).is_some() {
            Some(MemberClass::Suspending)
        } else if stmt_cpu_callee(stmt, suspend_set, sig_table, imported_fns, cpu).is_some() {
            Some(MemberClass::Cpu)
        } else {
            None
        };

        let calls_enclosing_function =
            stmt_direct_suspending_callee(stmt, suspend_set).as_deref() == Some(cpu.enclosing_fn);
        let Some(class) = class.filter(|_| !calls_enclosing_function) else {
            flush_classified(&mut pending, &mut groups);
            groups.push(ClassifiedGroup::Singleton(stmt));
            continue;
        };

        // Same-callee constraint applies to SUSPENDING members only (one sub-frame
        // slot per unique callee name). CPU members get per-invocation ctx + member-
        // index slots, so two calls to the same CPU callee may share a group.
        if class == MemberClass::Suspending {
            let callee = stmt_direct_suspending_callee(stmt, suspend_set);
            let callee_already_in_group = pending.iter().any(|(s, c)| {
                *c == MemberClass::Suspending
                    && stmt_direct_suspending_callee(s, suspend_set) == callee
            });
            if callee_already_in_group {
                flush_classified(&mut pending, &mut groups);
                pending.push((stmt, class));
                continue;
            }
        }

        // Independence against every pending member (class-agnostic data-dep +
        // write-effect floor — identical to the suspending-only path).
        let independent_of_all = pending.iter().all(|&(prev, prev_class)| {
            let both_only_read_heap = prev_class == MemberClass::Cpu
                && class == MemberClass::Cpu
                && calls_one_of(prev, cpu.read_only_callees)
                && calls_one_of(stmt, cpu.read_only_callees);
            stmts_are_independent(prev, stmt, &write_effects, both_only_read_heap)
        });

        if independent_of_all {
            pending.push((stmt, class));
        } else {
            flush_classified(&mut pending, &mut groups);
            pending.push((stmt, class));
        }
    }

    flush_classified(&mut pending, &mut groups);
    groups
}

/// A classified independence group: a `Singleton` (lowered sequentially) or a
/// `Parallel` group carrying its members and their per-member execution classes.
#[derive(Debug)]
pub enum ClassifiedGroup<'a> {
    Singleton(&'a Stmt),
    Parallel {
        stmts: Vec<&'a Stmt>,
        classes: Vec<MemberClass>,
    },
}

/// Drain `pending` into `groups`: a single pending member becomes a `Singleton`, two
/// or more become a `Parallel` group carrying their classes.
///
/// Time: O(P) where P = pending members.  Space: O(P) for the moved-out group.
fn flush_classified<'a>(
    pending: &mut Vec<(&'a Stmt, MemberClass)>,
    groups: &mut Vec<ClassifiedGroup<'a>>,
) {
    match pending.len() {
        0 => {}
        1 => {
            let (stmt, _) = pending.remove(0);
            groups.push(ClassifiedGroup::Singleton(stmt));
        }
        _ => {
            let taken = std::mem::take(pending);
            let mut stmts = Vec::with_capacity(taken.len());
            let mut classes = Vec::with_capacity(taken.len());
            for (s, c) in taken {
                stmts.push(s);
                classes.push(c);
            }
            groups.push(ClassifiedGroup::Parallel { stmts, classes });
        }
    }
}

// ── Independence predicate ────────────────────────────────────────────────────

fn calls_one_of(stmt: &Stmt, callees: &HashSet<String>) -> bool {
    stmt_call_args(stmt).is_some_and(|(callee, _)| callees.contains(callee))
}

/// Returns `true` ONLY when the analysis can PROVE `a` and `b` are independent:
/// no data dependency AND no shared-write conflict.
///
/// Conservative: when in doubt, returns `false` (sequential, never silent-wrong).
///
/// Time: O(A²) where A = identifiers referenced across `a` and `b` (read/define set
/// construction plus the read∩write conflict checks).  Space: O(A) for the name sets.
fn stmts_are_independent(
    a: &Stmt,
    b: &Stmt,
    write_effects: &WriteEffectMap,
    both_only_read_heap: bool,
) -> bool {
    let defs_a = stmt_defines(a);
    let reads_a = stmt_reads(a);
    let defs_b = stmt_defines(b);
    let reads_b = stmt_reads(b);

    // Data dependency: a defines something b reads, or vice versa.
    if defs_a.iter().any(|d| reads_b.contains(d.as_str())) {
        return false;
    }
    if defs_b.iter().any(|d| reads_a.contains(d.as_str())) {
        return false;
    }
    // Define-define: both define the same name — conflict (shadowing would break the join).
    if defs_a.iter().any(|d| defs_b.contains(d)) {
        return false;
    }

    // Write-effect conflict: must not write to a resource the other reads or writes.
    let call_a = stmt_call_args(a);
    let call_b = stmt_call_args(b);
    if let (Some((callee_a, args_a)), Some((callee_b, args_b))) = (call_a, call_b) {
        let write_positions_of = |callee: &str| -> &[usize] {
            if both_only_read_heap {
                return &[];
            }
            write_effects
                .get(callee)
                .map(|v| v.as_slice())
                .unwrap_or(&[])
        };
        let write_a = write_positions_of(callee_a);
        let write_b = write_positions_of(callee_b);

        // Aliasing-soundness guard (conservative floor): a write-capable argument is any
        // argument whose TYPE is mutable-heap (`shape`/`array`/`map`/...), per
        // `write_positions_for_sig`. A mutable-heap argument can alias ANY other heap binding
        // (`let b = a` copies the pointer — heap references share the object), and the callee
        // may mutate through it in a way this AST pass cannot disprove without a full
        // type+alias-aware borrow checker. A concurrent read or write of an alias while the
        // callee mutates reads the post-mutation object, producing a wrong value. So we
        // sequence any pair where EITHER statement carries a mutable-heap argument. Only pairs
        // where NEITHER does — every argument a copied scalar or an immutable string — are
        // eligible for parallelization. See the module-level "Soundness floor" doc and the
        // unit tests in this module.
        let a_has_write_arg = args_a.iter().enumerate().any(|(i, _)| write_a.contains(&i));
        let b_has_write_arg = args_b.iter().enumerate().any(|(i, _)| write_b.contains(&i));
        if a_has_write_arg || b_has_write_arg {
            return false;
        }

        let writes_a = call_site_write_set(args_a, write_a);
        let writes_b = call_site_write_set(args_b, write_b);

        // Collect all names read or written by each call for the conflict check.
        let mut all_a: HashSet<String> = writes_a.clone();
        let mut arg_reads_a: HashSet<String> = HashSet::new();
        for (i, arg) in args_a.iter().enumerate() {
            if !write_a.contains(&i) {
                collect_ident_names(arg, &mut arg_reads_a);
            }
        }
        all_a.extend(arg_reads_a.iter().cloned());

        let mut all_b: HashSet<String> = writes_b.clone();
        let mut arg_reads_b: HashSet<String> = HashSet::new();
        for (i, arg) in args_b.iter().enumerate() {
            if !write_b.contains(&i) {
                collect_ident_names(arg, &mut arg_reads_b);
            }
        }
        all_b.extend(arg_reads_b.iter().cloned());

        // Write(A) ∩ (Read(B) ∪ Write(B)) or Write(B) ∩ (Read(A) ∪ Write(A)) — conflict.
        if writes_a.iter().any(|w| all_b.contains(w)) {
            return false;
        }
        if writes_b.iter().any(|w| all_a.contains(w)) {
            return false;
        }
    } else {
        // Cannot extract call args — conservative: not independent.
        return false;
    }

    true
}

// ── Define/Read sets ──────────────────────────────────────────────────────────

/// Collect the set of binding NAMES defined (introduced) by a statement at the top level.
fn stmt_defines(stmt: &Stmt) -> HashSet<String> {
    match stmt {
        Stmt::Let { name, .. } => {
            let mut s = HashSet::new();
            s.insert(name.clone());
            s
        }
        _ => HashSet::new(),
    }
}

/// Collect the set of identifier names READ by a statement's expression.
fn stmt_reads(stmt: &Stmt) -> HashSet<String> {
    let mut refs: HashSet<&str> = HashSet::new();
    match stmt {
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
            collect_ident_refs(value, &mut refs)
        }
        Stmt::Expr(e) => collect_ident_refs(e, &mut refs),
        Stmt::Return { value: Some(v), .. } => collect_ident_refs(v, &mut refs),
        Stmt::Return { value: None, .. } => {}
        Stmt::FieldAssign { target, value, .. } => {
            collect_ident_refs(target, &mut refs);
            collect_ident_refs(value, &mut refs);
        }
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => {
            collect_ident_refs(receiver, &mut refs);
            collect_ident_refs(index, &mut refs);
            collect_ident_refs(value, &mut refs);
        }
        _ => {}
    }
    refs.into_iter().map(|s| s.to_string()).collect()
}

/// Collect ident name references from an expression (conservative — includes all reads).
///
/// Time: O(N) where N = expression nodes under `expr`.  Space: O(N) for the recursion
/// stack and the accumulated name set.
fn collect_ident_refs<'a>(expr: &'a Expr, out: &mut HashSet<&'a str>) {
    match expr {
        Expr::Ident(name, _) => {
            out.insert(name.as_str());
        }
        Expr::Call(c) => {
            // Skip the callee ident itself (it's a function name, not a data binding).
            if !matches!(&c.callee, Expr::Ident(..)) {
                collect_ident_refs(&c.callee, out);
            }
            for arg in &c.args {
                collect_ident_refs(arg, out);
            }
        }
        Expr::Wait(inner, _) | Expr::Background(inner, _) => collect_ident_refs(inner, out),
        Expr::BinOp { lhs, rhs, .. } => {
            collect_ident_refs(lhs, out);
            collect_ident_refs(rhs, out);
        }
        Expr::UnaryOp { operand, .. } => collect_ident_refs(operand, out),
        Expr::FieldAccess { receiver, .. } => collect_ident_refs(receiver, out),
        Expr::MethodCall { receiver, args, .. } => {
            collect_ident_refs(receiver, out);
            for arg in args {
                collect_ident_refs(arg, out);
            }
        }
        Expr::IndexAccess {
            receiver, index, ..
        } => {
            collect_ident_refs(receiver, out);
            collect_ident_refs(index, out);
        }
        Expr::StructLit { fields, .. } => {
            for f in fields {
                collect_ident_refs(&f.value, out);
            }
        }
        Expr::ArrayLit { elements, .. } => {
            for e in elements {
                collect_ident_refs(e, out);
            }
        }
        Expr::MapLit { entries, .. } => {
            for (k, v) in entries {
                collect_ident_refs(k, out);
                collect_ident_refs(v, out);
            }
        }
        Expr::InterpolatedString(parts, _) => {
            for part in parts {
                if let StringPart::Expr(e, _) = part {
                    collect_ident_refs(e, out);
                }
            }
        }
        Expr::PostfixOp { receiver, .. } => collect_ident_refs(receiver, out),
        Expr::Is { expr, .. } => collect_ident_refs(expr, out),
        // Literals and SelfValue don't reference data bindings.
        Expr::IntLit(..)
        | Expr::NumberLit(..)
        | Expr::BoolLit(..)
        | Expr::StringLit(..)
        | Expr::NoneLit { .. }
        | Expr::SelfValue { .. }
        | Expr::Error(..) => {} // TypeAttachedConst does not appear in ynz-ast Expr; covered by the catch-all.
    }
}

/// Collect all ident names in an expression into an owned HashSet.
///
/// Time: O(N) where N = expression sub-nodes (one `collect_ident_refs` descent).
/// Space: O(N) — the worst case (every node an ident) owns N copied name strings.
pub fn collect_ident_names(expr: &Expr, out: &mut HashSet<String>) {
    let mut tmp = HashSet::new();
    collect_ident_refs(expr, &mut tmp);
    out.extend(tmp.into_iter().map(|s| s.to_string()));
}

// ── Write-effect summary ──────────────────────────────────────────────────────

/// Per-function name: indices of write-capable (non-`share` heap) parameters.
type WriteEffectMap = HashMap<String, Vec<usize>>;

/// Compute the write-capable parameter positions for one function (the conservative floor).
///
/// A position is a potential aliased write iff its parameter TYPE is a mutable heap reference
/// (`shape`/`array`/`map`/maybe/union/`dynamic`). A trivially-copyable scalar
/// (`int`/`float`/`boolean`/`number`) is passed by value and an immutable `string` cannot be
/// mutated through a reference, so neither is ever a write-effect. See the function body and
/// the module-level "Soundness floor" doc for why this is type-based rather than a per-form
/// ownership classification.
fn write_positions_for_sig(sig: &FunctionSig) -> Vec<usize> {
    // CONSERVATIVE FLOOR (sound by construction): a position is a potential aliased write
    // iff its parameter TYPE is a mutable heap reference (`shape`/`array`/`map`/...). The
    // per-form effective-ownership classification is deliberately NOT consulted to narrow
    // this. A name-based AST analysis cannot prove a callee only reads a heap argument
    // without receiver types AND alias tracking — i.e., without being a full borrow checker.
    // Treating EVERY mutable-heap argument as a potential write makes auto-parallelization
    // sound regardless of how the callee uses the value (direct mutation, mutation through a
    // field/index, a mutating method, a `self`-receiver, a same-named user function, or a
    // local alias of the argument). The cost is that a genuinely read-only mutable-heap
    // argument does not parallelize — a forfeited perf capability documented in
    // `design/concurrency.md` "Design Divergences" with its reversal path (a real
    // type+alias-aware ownership analysis re-enables it). Golden Rule 2 (compile-time
    // soundness — no silent runtime miscompile) outranks Golden Rule 7 (efficiency-first):
    // when they conflict, soundness wins. Primitives are passed by copy and immutable strings
    // cannot be mutated through a reference, so neither is ever a write hazard (see
    // `is_mutable_heap_type`) — that preserves the I/O-overlap headline (no-arg, primitive-,
    // and string-argument suspending calls still parallelize).
    (0..sig.params.len())
        .filter(|&i| {
            sig.params
                .get(i)
                .map(|(_, ty)| ty)
                .is_some_and(is_mutable_heap_type)
        })
        .collect()
}

/// True when a value of this type is a MUTABLE heap reference — the only kind of argument
/// that can be a potential aliased write.
///
/// Excluded (never a write hazard regardless of effective ownership):
/// - Trivially-copyable scalars (`int`/`float`/`boolean`/`number`): passed by copy, so a
///   write to the copy cannot alias the caller's value (`is_trivially_copyable`).
/// - `string`: immutable (`spec/strings.md` line 99). A string reference cannot be used to
///   mutate the string, so passing one is never a write hazard even at a `Writes` position.
///
/// Everything else (`shape`, `array`, `map`, `maybe`, union, `dynamic`, and generics/maybe/
/// union OF mutable types) is a mutable-heap reference: passing it shares the underlying
/// object, so a write through it IS observable at the call site. maybe/union/dynamic are
/// treated as mutable-heap conservatively (they may wrap a mutable shape).
fn is_mutable_heap_type(ty: &crate::types::Type) -> bool {
    use crate::types::Type;
    if is_trivially_copyable(ty) {
        return false;
    }
    // Strings are immutable — never a write hazard.
    !matches!(ty, Type::String)
}

/// Build the write-effect summary from `sig_table` and `imported_fns`.
///
/// Per-position write-capability is the conservative floor: a position is write-capable iff
/// its parameter TYPE is a mutable heap reference (see `write_positions_for_sig`). Local
/// definitions take priority over imported ones of the same name.
///
/// Time: O(F · P) where F = local + imported functions, P = params per function
/// (treated as O(F) for bounded arities).  Space: O(F) for the summary map.
fn build_write_effect_summary(
    sig_table: &SignatureTable,
    imported_fns: &HashMap<String, FunctionSig>,
) -> WriteEffectMap {
    let mut map: WriteEffectMap = HashMap::new();

    for (name, sig) in &sig_table.fns {
        map.insert(name.clone(), write_positions_for_sig(sig));
    }

    for (name, sig) in imported_fns {
        if map.contains_key(name) {
            continue; // Local definition takes priority.
        }
        map.insert(name.clone(), write_positions_for_sig(sig));
    }

    map
}

/// Names of arguments passed at write-capable positions in a call.
///
/// Time: O(A · N) where A = arguments and N = sub-nodes per argument expression
/// (`collect_ident_names` descends each write-capable argument; `write_positions` is a
/// small bounded slice, so its `contains` is treated as O(1)).
/// Space: O(W · N) where W = write-capable arguments collected (the others are skipped).
fn call_site_write_set(args: &[Expr], write_positions: &[usize]) -> HashSet<String> {
    let mut writes = HashSet::new();
    for (i, arg) in args.iter().enumerate() {
        if write_positions.contains(&i) {
            collect_ident_names(arg, &mut writes);
        }
    }
    writes
}

// ── Helpers ───────────────────────────────────────────────────────────────────

/// Returns `(callee_name, args)` when `stmt` is a direct suspending call to a known callee.
/// Returns `None` for anything else (method calls, wait-prefixed, non-suspending, etc.).
pub fn stmt_call_args<'a>(stmt: &'a Stmt) -> Option<(&'a str, &'a [Expr])> {
    let call_expr: &'a Expr = match stmt {
        Stmt::Let { value, .. } | Stmt::Expr(value) => value,
        _ => return None,
    };
    // Unwrap Wait prefix if present — but wait-prefixed stmts are filtered upstream.
    let call = match call_expr {
        Expr::Call(c) => c,
        Expr::Wait(inner, _) => match inner.as_ref() {
            Expr::Call(c) => c,
            _ => return None,
        },
        _ => return None,
    };
    let callee_name = match &call.callee {
        Expr::Ident(name, _) => name.as_str(),
        _ => return None,
    };
    Some((callee_name, call.args.as_slice()))
}

/// Returns the callee name if `stmt` is a direct suspending call (no `wait` prefix),
/// `None` otherwise.
///
/// Candidates are:
/// - `let name = calleeF(args)` where `calleeF` is in `suspend_set`
/// - `calleeF(args)` (bare expression) where `calleeF` is in `suspend_set`
///
/// Explicitly `wait`-prefixed calls are excluded — those are ordering barriers.
pub fn stmt_direct_suspending_callee(stmt: &Stmt, suspend_set: &HashSet<String>) -> Option<String> {
    if stmt_has_explicit_wait(stmt) {
        return None;
    }
    let (name, _args) = stmt_call_args(stmt)?;
    suspend_set.contains(name).then(|| name.to_string())
}

/// Returns the direct ident callee name of a `let x = f(args)` or bare `f(args)`
/// statement, regardless of class or `wait` prefix. `None` for method calls, nested
/// calls, and non-call statements. Used to collect a CPU group's spawned callees.
pub fn stmt_direct_callee_name(stmt: &Stmt) -> Option<String> {
    stmt_call_args(stmt).map(|(name, _)| name.to_string())
}

/// Returns `true` if the statement has an explicit `wait` prefix.
pub fn stmt_has_explicit_wait(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::Expr(Expr::Wait(..))
            | Stmt::Let {
                value: Expr::Wait(..),
                ..
            }
    )
}

// ── Unit tests ────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use ynz_ast::nodes::CallExpr;
    use ynz_diagnostics::SourceSpan;

    fn src_span() -> SourceSpan {
        SourceSpan {
            file: String::new(),
            start: 0,
            end: 0,
        }
    }

    fn ident(name: &str) -> Expr {
        Expr::Ident(name.to_string(), src_span())
    }

    fn call_stmt(callee: &str, args: Vec<Expr>) -> Stmt {
        Stmt::Expr(Expr::Call(Box::new(CallExpr {
            callee: ident(callee),
            type_args: None,
            args,
            span: src_span(),
        })))
    }

    fn let_stmt(name: &str, callee: &str, args: Vec<Expr>) -> Stmt {
        Stmt::Let {
            name: name.to_string(),
            name_span: src_span(),
            ty: None,
            value: Expr::Call(Box::new(CallExpr {
                callee: ident(callee),
                type_args: None,
                args,
                span: src_span(),
            })),
            is_const: false,
            span: src_span(),
        }
    }

    /// A heap (non-trivially-copyable) parameter type for write-effect tests.
    fn heap_ty() -> crate::types::Type {
        crate::types::Type::Shape {
            name: "Box".to_string(),
        }
    }

    /// Build a `FunctionSig` whose `params` carry the given per-position types.
    ///
    /// The conservative-floor write-effect (`write_positions_for_sig`) reads ONLY the
    /// parameter TYPES (mutable-heap vs scalar/string) — never the declared modifier and
    /// never an effective-ownership classification. `param_ownerships` is filled with `None`.
    fn sig_typed(tys: Vec<crate::types::Type>) -> FunctionSig {
        use crate::types::Type;
        let params: Vec<(String, Type)> = tys
            .iter()
            .enumerate()
            .map(|(i, ty)| (format!("p{i}"), ty.clone()))
            .collect();
        FunctionSig {
            params,
            param_ownerships: vec![None; tys.len()],
            ret: Type::Nothing,
            decl_span: SourceSpan {
                file: String::new(),
                start: 0,
                end: 0,
            },
            contains_wait: false,
            suspends: true,
            does_real_work: false,
            written_param_places: Vec::new(),
            removed_param_places: Vec::new(),
            original_name: None,
            declaring_module: String::new(),
        }
    }

    /// Build a `SignatureTable` from a per-function declaration of `(name, [Type])`. The sig
    /// supplies parameter types for the mutable-heap test — the only input the conservative
    /// floor consumes. This is the single builder for the partition tests.
    fn table_only(defs: &[(&str, Vec<crate::types::Type>)]) -> SignatureTable {
        let mut table = SignatureTable {
            fns: HashMap::new(),
        };
        for (name, tys) in defs {
            table
                .fns
                .insert((*name).to_string(), sig_typed(tys.clone()));
        }
        table
    }

    fn suspend_set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// One named test per case so the runner names the failing case. `group_sizes` is the member
    /// count of each group in source order: a `Singleton` is 1, a `Parallel` is its length.
    /// Every statement calls a function in `suspends`; `table` gives their parameter types.
    macro_rules! partition_case {
        ($test_name:ident, table: $table:expr, suspends: $suspends:expr, stmts: $stmts:expr, group_sizes: $group_sizes:expr) => {
            // bug: partition_independent_groups puts conflicting suspending calls (a shared definition, a data dependency, an aliasable heap argument) in one Parallel group (wrong value or data race), or sequences calls that cannot conflict | tier: High
            #[test]
            fn $test_name() {
                let table = table_only(&$table);
                let stmts: Vec<Stmt> = $stmts;
                let groups = partition_independent_groups(
                    &stmts,
                    &suspend_set(&$suspends),
                    &table,
                    &HashMap::new(),
                    "entrypoint",
                );
                let group_sizes: Vec<usize> = groups
                    .iter()
                    .map(|group| match group {
                        IndependentGroup::Singleton(_) => 1,
                        IndependentGroup::Parallel(members) => members.len(),
                    })
                    .collect();
                assert_eq!(group_sizes, $group_sizes);
            }
        };
    }

    // Case bug: a statement that reads the binding another defines is grouped with it (it reads a
    // value its partner has not produced yet).
    partition_case!(
        a_pair_reading_what_the_other_defines_is_sequenced,
        table: [],
        suspends: ["fa", "fb"],
        stmts: vec![let_stmt("x", "fa", vec![]), call_stmt("fb", vec![ident("x")])],
        group_sizes: [1, 1]
    );
    // Case bug: two statements that define the same name are grouped (shadowing breaks the join).
    partition_case!(
        a_pair_defining_the_same_name_is_sequenced,
        table: [],
        suspends: ["fa", "fb"],
        stmts: vec![let_stmt("x", "fa", vec![]), let_stmt("x", "fb", vec![])],
        group_sizes: [1, 1]
    );
    // Case bug: calls with no shared names and no arguments are sequenced (the I/O-overlap headline).
    partition_case!(
        a_pair_with_no_shared_names_runs_in_parallel,
        table: [],
        suspends: ["fa", "fb"],
        stmts: vec![let_stmt("x", "fa", vec![]), let_stmt("y", "fb", vec![])],
        group_sizes: [2]
    );
    // Case bug: `let b = a; let r = slowRead(b); fastBump(a)` — a heap argument aliases any other
    // heap binding, so the read may sample the object after the write commits (live-reproduced:
    // r:110 where r:10 was expected). Under the conservative floor ANY heap-typed argument is a
    // potential write, so the pair is sequenced whichever callee mutates.
    partition_case!(
        a_pair_with_a_heap_argument_is_sequenced,
        table: [("slowRead", vec![heap_ty()]), ("fastBump", vec![heap_ty()])],
        suspends: ["slowRead", "fastBump"],
        stmts: vec![
            let_stmt("r", "slowRead", vec![ident("b")]),
            call_stmt("fastBump", vec![ident("a")]),
        ],
        group_sizes: [1, 1]
    );
    partition_case!(
        two_independent_calls_of_one_callee_run_in_one_group,
        table: [("slowBump", vec![crate::types::Type::Int])],
        suspends: ["slowBump"],
        stmts: vec![
            call_stmt("slowBump", vec![ident("a")]),
            call_stmt("slowBump", vec![ident("b")]),
        ],
        group_sizes: [2]
    );
    partition_case!(
        two_calls_of_the_enclosing_function_share_one_recursion_slot_and_are_sequenced,
        table: [("entrypoint", vec![crate::types::Type::Int])],
        suspends: ["entrypoint"],
        stmts: vec![
            call_stmt("entrypoint", vec![ident("a")]),
            call_stmt("entrypoint", vec![ident("b")]),
        ],
        group_sizes: [1, 1]
    );
    partition_case!(
        a_call_of_the_enclosing_function_is_never_grouped_with_another_callee,
        table: [
            ("entrypoint", vec![crate::types::Type::Int]),
            ("fetch", vec![crate::types::Type::Int]),
        ],
        suspends: ["entrypoint", "fetch"],
        stmts: vec![
            call_stmt("entrypoint", vec![ident("a")]),
            call_stmt("fetch", vec![ident("b")]),
        ],
        group_sizes: [1, 1]
    );
    partition_case!(
        a_call_of_the_enclosing_function_after_another_callee_stays_sequential,
        table: [
            ("entrypoint", vec![crate::types::Type::Int]),
            ("fetch", vec![crate::types::Type::Int]),
        ],
        suspends: ["entrypoint", "fetch"],
        stmts: vec![
            call_stmt("fetch", vec![ident("b")]),
            call_stmt("entrypoint", vec![ident("a")]),
        ],
        group_sizes: [1, 1]
    );
    partition_case!(
        two_calls_of_the_enclosing_function_before_another_callee_leave_no_group,
        table: [
            ("entrypoint", vec![crate::types::Type::Int]),
            ("fetch", vec![crate::types::Type::Int]),
        ],
        suspends: ["entrypoint", "fetch"],
        stmts: vec![
            call_stmt("entrypoint", vec![ident("a")]),
            call_stmt("entrypoint", vec![ident("b")]),
            call_stmt("fetch", vec![ident("c")]),
        ],
        group_sizes: [1, 1, 1]
    );
    #[test]
    fn high_a_call_of_the_enclosing_function_is_never_grouped_with_a_cpu_member() {
        let mut table = table_only(&[
            ("entrypoint", vec![crate::types::Type::Int]),
            ("crunch", vec![crate::types::Type::Int]),
        ]);
        let crunch = table.fns.get_mut("crunch").expect("crunch is in the table");
        crunch.suspends = false;
        crunch.does_real_work = true;
        crunch.ret = crate::types::Type::Int;
        let does_real_work = suspend_set(&["crunch"]);
        let read_only_callees = HashSet::new();
        let cpu = CpuCandidacy {
            does_real_work: &does_real_work,
            enclosing_fn: "entrypoint",
            read_only_callees: &read_only_callees,
        };
        let stmts = vec![
            let_stmt("a", "entrypoint", vec![ident("n")]),
            let_stmt("b", "crunch", vec![ident("m")]),
        ];
        let groups = partition_groups_classified(
            &stmts,
            &suspend_set(&["entrypoint"]),
            &table,
            &HashMap::new(),
            &cpu,
        );
        let group_sizes: Vec<usize> = groups
            .iter()
            .map(|group| match group {
                ClassifiedGroup::Singleton(_) => 1,
                ClassifiedGroup::Parallel { stmts, .. } => stmts.len(),
            })
            .collect();
        assert_eq!(group_sizes, [1, 1]);
    }
    // Case bug: scalar arguments (passed by copy, no aliasing) are treated as writes and sequenced.
    partition_case!(
        trivially_copyable_args_can_parallelize,
        table: [
            ("addA", vec![crate::types::Type::Int]),
            ("addB", vec![crate::types::Type::Int]),
        ],
        suspends: ["addA", "addB"],
        stmts: vec![
            let_stmt("x", "addA", vec![ident("n")]),
            let_stmt("y", "addB", vec![ident("m")]),
        ],
        group_sizes: [2]
    );
    // Case bug: string arguments (immutable, never a write hazard) are treated as writes.
    partition_case!(
        string_args_parallelize,
        table: [
            ("emitA", vec![crate::types::Type::String]),
            ("emitB", vec![crate::types::Type::String]),
        ],
        suspends: ["emitA", "emitB"],
        stmts: vec![
            let_stmt("x", "emitA", vec![ident("s")]),
            let_stmt("y", "emitB", vec![ident("t")]),
        ],
        group_sizes: [2]
    );

    fn fixed_of(elem: crate::types::Type, size: crate::types::FixedLength) -> crate::types::Type {
        crate::types::Type::BuiltinFixed {
            elem: Box::new(elem),
            size,
        }
    }

    fn errors_of(inner: crate::types::Type) -> crate::types::Type {
        crate::types::Type::ErrorsCapable {
            inner: Box::new(inner),
        }
    }

    fn named_shape(name: &str) -> crate::types::Type {
        crate::types::Type::Shape {
            name: name.to_string(),
        }
    }

    #[test]
    fn high_cpu_argument_classes_carry_exactly_the_types_the_context_words_deliver() {
        use crate::types::Type;
        let array_of = |elem: Type| Type::BuiltinArray {
            elem: Box::new(elem),
        };
        assert_eq!(cpu_arg_class(&Type::Int), Some(CpuArgClass::Bits));
        assert_eq!(cpu_arg_class(&Type::Float), Some(CpuArgClass::Bits));
        assert_eq!(cpu_arg_class(&Type::Bool), Some(CpuArgClass::Bits));
        assert_eq!(
            cpu_arg_class(&Type::Number { precision: 34 }),
            Some(CpuArgClass::NumberCell)
        );
        assert_eq!(cpu_arg_class(&Type::Number { precision: 35 }), None);
        assert_eq!(cpu_arg_class(&Type::String), Some(CpuArgClass::Borrowed));
        for elem in [Type::Int, Type::Float, Type::Bool, Type::String] {
            assert_eq!(
                cpu_arg_class(&array_of(elem.clone())),
                Some(CpuArgClass::Borrowed),
                "{elem:?}"
            );
        }
        assert_eq!(cpu_arg_class(&array_of(array_of(Type::Int))), None);
        assert_eq!(cpu_arg_class(&array_of(named_shape("Row"))), None);
        assert_eq!(cpu_arg_class(&named_shape("Row")), None);
        assert_eq!(
            cpu_arg_class(&Type::BuiltinMap {
                key: Box::new(Type::String),
                val: Box::new(Type::Int),
            }),
            None
        );
    }

    #[test]
    fn high_cpu_result_classes_admit_the_wide_set_and_decline_the_rest() {
        use crate::types::{FixedLength, Type};
        let admitted = [
            Type::Int,
            Type::Float,
            Type::Bool,
            Type::String,
            Type::Number { precision: 34 },
            named_shape("Tally"),
            errors_of(Type::Int),
            errors_of(named_shape("Tally")),
            errors_of(fixed_of(Type::Int, FixedLength::Known(3))),
            errors_of(fixed_of(Type::Float, FixedLength::Known(1))),
            errors_of(fixed_of(Type::Bool, FixedLength::Known(2))),
        ];
        for ret in &admitted {
            assert!(cpu_result_abi_supports(ret), "{ret:?} must be admitted");
        }
        let declined = [
            Type::Nothing,
            named_shape(""),
            fixed_of(Type::Int, FixedLength::Known(3)),
            errors_of(fixed_of(Type::Int, FixedLength::Known(0))),
            errors_of(fixed_of(Type::Int, FixedLength::Unknown)),
            errors_of(fixed_of(Type::String, FixedLength::Known(3))),
            errors_of(Type::Nothing),
            Type::Maybe {
                inner: Box::new(Type::Int),
            },
        ];
        for ret in &declined {
            assert!(!cpu_result_abi_supports(ret), "{ret:?} must be declined");
        }
    }
}
