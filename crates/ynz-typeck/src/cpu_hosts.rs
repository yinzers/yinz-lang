use ynz_ast::nodes::{Item, Module};

use crate::signatures::{FunctionSig, SignatureTable};

/// The names of the functions that do real work (a loop or recursion, transitively): the
/// worth-it proxy CPU candidacy reads.
///
/// O(F) time and space for F functions.
fn does_real_work_names(sig_table: &SignatureTable) -> std::collections::HashSet<String> {
    sig_table
        .fns
        .iter()
        .filter(|(_, sig)| sig.does_real_work)
        .map(|(name, _)| name.clone())
        .collect()
}

/// The module's functions, sorted by name: the deterministic order candidacy is judged in.
///
/// O(F log F) time.
fn sorted_function_decls(module: &Module) -> Vec<&ynz_ast::nodes::FunctionDecl> {
    let mut fn_decls: Vec<&ynz_ast::nodes::FunctionDecl> = module
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Function(f) => Some(f),
            _ => None,
        })
        .collect();
    fn_decls.sort_by(|a, b| a.name.cmp(&b.name));
    fn_decls
}

/// THE producer of CPU-promotion candidates: the non-cyclic functions whose body holds a
/// CPU-parallelizable group. `compute_cpu_promotions` rolls this set back to the functions whose
/// CPU joins pass the suspension guards; the checker reads the unrolled set through
/// [`possibly_cpu_promoted`] to know which functions may become state machines.
///
/// A function in a call cycle is never a candidate (mutual-suspension prevention: self-recursion
/// is allowed by the spawn ABI, but a self-recursive call is never a CPU group member).
/// `find_mutual_suspension_cycles` over the FULL call graph (not restricted to suspends) gives
/// the mutually-recursive members. A `base_suspends` host (already a state machine for its OWN
/// wait or suspending callee) is a candidate too when it hosts its own CPU group.
///
/// O(F · N · S²) time for F functions of N statements (one `walk_cpu_groups` descent each).
pub(crate) fn cpu_promotion_candidates(
    module: &Module,
    sig_table: &SignatureTable,
    imported_fns: &std::collections::HashMap<String, FunctionSig>,
    base_suspends: &std::collections::HashSet<String>,
    imported_fn_names: &std::collections::HashSet<String>,
) -> std::collections::HashSet<String> {
    use std::collections::HashSet;
    let does_real_work = does_real_work_names(sig_table);
    let all_fn_names: HashSet<String> = module
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Function(f) => Some(f.name.clone()),
            _ => None,
        })
        .collect();
    let cyclic_members: HashSet<String> =
        crate::may_block::find_mutual_suspension_cycles(module, imported_fn_names, &all_fn_names)
            .into_iter()
            .flat_map(|c| c.members)
            .collect();
    let mut candidates: HashSet<String> = HashSet::new();
    for f in sorted_function_decls(module) {
        if cyclic_members.contains(&f.name) {
            continue;
        }
        let cpu_here = crate::independence::CpuCandidacy {
            does_real_work: &does_real_work,
            enclosing_fn: &f.name,
        };
        if function_has_cpu_group(
            &f.body.stmts,
            base_suspends,
            sig_table,
            imported_fns,
            &cpu_here,
        ) {
            candidates.insert(f.name.clone());
        }
    }
    candidates
}

/// The functions that MAY be state machines once CPU promotion has run: the candidates and every
/// caller of one (`suspends_with_extra_seeds`), added to the functions that already suspend.
/// The guard-probe rollback in `compute_cpu_promotions` only ever shrinks the candidate set, so
/// the real promoted set and its closure lie inside this one.
///
/// O(F · N · S² + call graph) time.
pub(crate) fn possibly_cpu_promoted(
    module: &Module,
    sig_table: &SignatureTable,
    imported_fn_names: &std::collections::HashSet<String>,
) -> std::collections::HashSet<String> {
    use std::collections::HashSet;
    let base_suspends: HashSet<String> = sig_table
        .fns
        .iter()
        .filter(|(name, sig)| sig.suspends && !imported_fn_names.contains(*name))
        .map(|(name, _)| name.clone())
        .collect();
    let imported_suspending_names: HashSet<String> = imported_fn_names
        .iter()
        .filter(|name| sig_table.fns.get(*name).is_some_and(|sig| sig.suspends))
        .cloned()
        .collect();
    let candidates = cpu_promotion_candidates(
        module,
        sig_table,
        &sig_table.fns,
        &base_suspends,
        imported_fn_names,
    );
    if candidates.is_empty() {
        return candidates;
    }
    crate::may_block::suspends_with_extra_seeds(
        module,
        imported_fn_names,
        &imported_suspending_names,
        &candidates,
    )
}

/// Pure core of the CPU-promotion analysis (Decision Record item 8b/8c).
///
/// 1. **Candidate identification** (bottom-up, deterministic): a non-cyclic function whose body
///    contains at least one CPU-parallelizable group (a `Parallel` group of ≥2 members with ≥1
///    CPU member) is a promotion candidate — **v0.3-M3g Phase 2:** this now includes hosts that
///    already suspend (`base_suspends`, e.g. a function with its own `wait` or a suspending
///    callee) so a co-resident CPU group can be identified as a candidate too. This ships
///    computed but STRUCTURALLY INERT for the codegen fire site: `admitted_cpu_group`'s Phase-2
///    temporary co-resident-suspension decline (`cpu_admission.rs`) still blocks a
///    `base_suspends` host's top-level (and, pre-existing, nested) group from ever firing until
///    Phase 3's admission flip — this phase only makes the TYPECK-side `promoted` set correctly
///    inclusive (a prerequisite for the Phase 3 fusion and the E6 guard-probe extension below).
/// 2. **Transitive-SM closure**: a promoted function becomes a state machine, so the
///    closure is `base_suspends ∪ closure(promoted)` — every caller of a promoted
///    function becomes SM too.
/// 3. **Guard-probe transitive rollback**: probe EVERY newly-SM function (the closure
///    minus the base suspends) — **plus, v0.3-M3g Phase 2 (E6), every `base_suspends` host that
///    is ITSELF a direct promotion candidate** (its own CPU join is a NEW suspension point the
///    pre-promotion `suspends_set` never accounted for) — against the suspension guards via
///    `suspension_guards_fire_for_fn`. If a guard fires on a function `F`, remove
///    from the candidate set every promotion in `F`'s call-closure (any of them being
///    SM forces `F` to be SM). Recompute and re-probe until no guard fires — monotone
///    downward over a finite set, so it converges.
///
/// Decline (empty result) when `--no-auto-parallel` or kernel mode is set.
///
/// Time: O(C · F² · E) worst case (C = candidates, each rollback iteration re-runs
/// the closure + probe). Space: O(F + E).
#[allow(clippy::too_many_arguments)]
pub(crate) fn compute_cpu_promotions(
    module: &Module,
    sig_table: &SignatureTable,
    imported_fns: &std::collections::HashMap<String, FunctionSig>,
    base_suspends: &std::collections::HashSet<String>,
    imported_fn_names: &std::collections::HashSet<String>,
    imported_suspending_names: &std::collections::HashSet<String>,
    expr_types: &std::collections::HashMap<(usize, usize), crate::types::Type>,
    kernel_mode: bool,
    no_auto_parallel: bool,
    union_coercions: &std::collections::HashMap<(usize, usize), crate::check::UnionCoercion>,
    release_plan: &crate::release_plan::ReleasePlan,
) -> std::collections::HashSet<String> {
    use std::collections::HashSet;

    // Step 6 gating — promotion declines entirely under either flag.
    if no_auto_parallel || kernel_mode {
        return HashSet::new();
    }

    let does_real_work = does_real_work_names(sig_table);
    let fn_decls = sorted_function_decls(module);

    // Step 1 — candidate identification (`cpu_promotion_candidates`, shared with the checker).
    let mut candidates = cpu_promotion_candidates(
        module,
        sig_table,
        imported_fns,
        base_suspends,
        imported_fn_names,
    );

    // Steps 2 + 3 — transitive-SM closure + guard-probe rollback to fixpoint.
    loop {
        if candidates.is_empty() {
            break;
        }

        // Transitive-SM closure of the current candidate set.
        let closure = crate::may_block::suspends_with_extra_seeds(
            module,
            imported_fn_names,
            imported_suspending_names,
            &candidates,
        );

        // The suspension points INSIDE a promoted function are its OWN CPU-group-member
        // calls (the spawn→join is where the SM suspends). The guard probe's crossing-
        // local detection keys off calls to names in `suspending_fns`, so a candidate's
        // CPU callees must be treated as suspending WHEN PROBING THAT CANDIDATE —
        // otherwise a local crossing the CPU join is invisible and a guard that SHOULD
        // fire (e.g. a nested-shape value held across the join) is missed.
        //
        // The seed is PER-CANDIDATE: a non-candidate caller in the SM closure that calls
        // the same CPU callee (e.g. `let x = fib(10) + 1`) is NOT promoted, so that call
        // is an ordinary call in its body, not a suspension point. Seeding it globally
        // would fire a guard on the non-candidate and roll back the sound candidate it
        // transitively calls — a false negative. So we key the callee set by candidate
        // name and only augment the probe's suspending set when probing that candidate.
        let mut cpu_callees_by_candidate: std::collections::HashMap<String, HashSet<String>> =
            std::collections::HashMap::new();
        for f in &fn_decls {
            if !candidates.contains(&f.name) {
                continue;
            }
            let cpu_here = crate::independence::CpuCandidacy {
                does_real_work: &does_real_work,
                enclosing_fn: &f.name,
            };
            let mut callees: HashSet<String> = HashSet::new();
            collect_cpu_callees(
                &f.body.stmts,
                base_suspends,
                sig_table,
                imported_fns,
                &cpu_here,
                &mut callees,
            );
            cpu_callees_by_candidate.insert(f.name.clone(), callees);
        }

        // Probe every NEWLY-SM function (closure minus base suspends) — PLUS (v0.3-M3g Phase 2,
        // E6) every `base_suspends` host that is ITSELF a direct promotion candidate. A guard
        // firing on `F` means `F` cannot be a state machine — roll back every candidate in `F`'s
        // call-closure (which, for a directly-candidate `base_suspends` host, includes `F`
        // itself, since `candidates_reachable_from` starts its DFS at `f.name`).
        //
        // WHY the extension: the standard "newly-SM" loop deliberately EXCLUDES `base_suspends`
        // hosts, because normally they were already state machines for reasons unrelated to CPU
        // promotion (their own `wait`/suspending callee), and nothing new needs re-checking.
        // That reasoning breaks once a `base_suspends` host can itself be a CPU-promotion
        // candidate (the `:761`-era skip lifted above): its OWN CPU join is a suspension point
        // the pre-promotion `suspends_set` never accounted for, so a guard-tripping local
        // crossing THAT join (a nested shape, an unsupported crossing type, …) must still be
        // caught here — the guard-probe is the only mechanism that keeps the TYPECK-side
        // `promoted`/`cpu_promoted` set (and everything that reads it: the `parallel_groups`
        // hint, the eventual Phase-3 fused-continuation admission) honest about which
        // `base_suspends` hosts are actually safe to treat as CPU-promoted.
        let closure_suspending: HashSet<&str> = closure.iter().map(String::as_str).collect();
        let mut to_remove: HashSet<String> = HashSet::new();
        for f in &fn_decls {
            let is_newly_sm = closure.contains(&f.name) && !base_suspends.contains(&f.name);
            let is_base_suspends_direct_candidate =
                base_suspends.contains(&f.name) && candidates.contains(&f.name);
            if !is_newly_sm && !is_base_suspends_direct_candidate {
                let already_suspending_caller_of_a_promotion = closure.contains(&f.name)
                    && !crate::check::suspending_union_diagnostics_in_function(
                        f,
                        union_coercions,
                        expr_types,
                        &|callee| {
                            closure_suspending.contains(callee)
                                && !base_suspends.contains(callee)
                                && !crate::is_base_suspension_intrinsic(callee)
                        },
                    )
                    .is_empty();
                if already_suspending_caller_of_a_promotion {
                    to_remove.extend(candidates_reachable_from(
                        &f.name,
                        module,
                        imported_fn_names,
                        &candidates,
                    ));
                }
                continue;
            }
            // Augment the suspending set with this function's OWN CPU callees only when
            // it is itself a promotion candidate (its CPU joins are its suspension points).
            let mut suspending_fns = closure_suspending.clone();
            if let Some(callees) = cpu_callees_by_candidate.get(&f.name) {
                for name in callees {
                    suspending_fns.insert(name.as_str());
                }
            }
            let ret_ty = sig_table
                .fns
                .get(&f.name)
                .map(|s| s.ret.clone())
                .unwrap_or(crate::types::Type::Nothing);
            if crate::check::suspension_guards_fire_for_fn(
                f,
                &ret_ty,
                &suspending_fns,
                expr_types,
                union_coercions,
                kernel_mode,
                // M3d decline probe: baseline crossing set, never the Phase 6 widening
                // (only back_edge_yield_admission probes with true).
                false,
                // The release owners cross where their release is (a read at its edge).
                &release_plan.reads(&f.name, crate::release_plan::Names::User),
            ) {
                // Every promoted candidate reachable from `f` is a cause; remove all.
                let reachable =
                    candidates_reachable_from(&f.name, module, imported_fn_names, &candidates);
                to_remove.extend(reachable);
            }
        }

        if to_remove.is_empty() {
            break; // fixpoint — no guard fires anywhere
        }
        for name in to_remove {
            candidates.remove(&name);
        }
    }

    candidates
}

/// Walk every CPU-parallelizable group in `stmts` (and the nested straight-line
/// blocks within them), invoking `visit` with each group's member statements and
/// their per-member classes.
///
/// A CPU-parallelizable group is a `Parallel` group of ≥2 members with ≥1 CPU member.
/// Recurses into nested control-flow blocks (`if`/`while`/`for`/`match` bodies) the
/// same way `lower_sm_block` does, re-running the partition per straight-line block —
/// a nested CPU group still makes the function a state machine. The single producer
/// for both candidacy (`function_has_cpu_group`) and CPU-callee collection.
///
/// Time: O(N · S²) where N = AST nodes visited (the full recursive descent) and
/// S = statements per straight-line block — `partition_groups_classified` is O(S²)
/// (pairwise data-dependency comparison) and runs once per block.
/// Space: O(D) where D = control-flow nesting depth (recursion stack only; `visit`
/// borrows, it does not accumulate).
fn walk_cpu_groups(
    stmts: &[ynz_ast::nodes::Stmt],
    suspend_set: &std::collections::HashSet<String>,
    sig_table: &SignatureTable,
    imported_fns: &std::collections::HashMap<String, FunctionSig>,
    cpu: &crate::independence::CpuCandidacy,
    visit: &mut dyn FnMut(&[&ynz_ast::nodes::Stmt], &[crate::independence::MemberClass]),
) {
    use crate::independence::ClassifiedGroup;
    use ynz_ast::nodes::Stmt;

    let groups = crate::independence::partition_groups_classified(
        stmts,
        suspend_set,
        sig_table,
        imported_fns,
        cpu,
    );
    for group in &groups {
        if let ClassifiedGroup::Parallel {
            stmts: members,
            classes,
        } = group
        {
            if members.len() >= 2 && classes.contains(&crate::independence::MemberClass::Cpu) {
                visit(members, classes);
            }
        }
    }

    for stmt in stmts {
        let nested: Vec<&[Stmt]> = match stmt {
            Stmt::If { body, .. } => vec![body.stmts.as_slice()],
            Stmt::While { body, .. } | Stmt::For { body, .. } => vec![body.stmts.as_slice()],
            Stmt::Match { arms, else_arm, .. } => {
                let mut v: Vec<&[Stmt]> = arms.iter().map(|a| a.body.stmts.as_slice()).collect();
                if let Some(eb) = else_arm {
                    v.push(eb.stmts.as_slice());
                }
                v
            }
            _ => Vec::new(),
        };
        for block in nested {
            walk_cpu_groups(block, suspend_set, sig_table, imported_fns, cpu, visit);
        }
    }
}

/// True when the function body contains at least one CPU-parallelizable group.
///
/// Time: O(N · S²) — a single `walk_cpu_groups` descent (same order as the walk).
/// Space: O(D) — the walk's recursion stack; the `found` flag is O(1).
fn function_has_cpu_group(
    stmts: &[ynz_ast::nodes::Stmt],
    suspend_set: &std::collections::HashSet<String>,
    sig_table: &SignatureTable,
    imported_fns: &std::collections::HashMap<String, FunctionSig>,
    cpu: &crate::independence::CpuCandidacy,
) -> bool {
    let mut found = false;
    walk_cpu_groups(
        stmts,
        suspend_set,
        sig_table,
        imported_fns,
        cpu,
        &mut |_, _| {
            found = true;
        },
    );
    found
}

/// Collect the callee names of every CPU member of every CPU-parallelizable group in
/// the function body. These are the function's suspension points once it is promoted —
/// the guard probe must treat them as suspending for crossing-local detection.
///
/// Time: O(N · S²) — a single `walk_cpu_groups` descent (same order as the walk).
/// Space: O(D + K) where D = nesting depth (the walk's recursion stack) and K = the
/// number of distinct CPU callee names accumulated into `out`.
fn collect_cpu_callees(
    stmts: &[ynz_ast::nodes::Stmt],
    suspend_set: &std::collections::HashSet<String>,
    sig_table: &SignatureTable,
    imported_fns: &std::collections::HashMap<String, FunctionSig>,
    cpu: &crate::independence::CpuCandidacy,
    out: &mut std::collections::HashSet<String>,
) {
    use crate::independence::MemberClass;
    walk_cpu_groups(
        stmts,
        suspend_set,
        sig_table,
        imported_fns,
        cpu,
        &mut |members, classes| {
            for (stmt, class) in members.iter().zip(classes.iter()) {
                if *class == MemberClass::Cpu {
                    if let Some(name) = crate::independence::stmt_direct_callee_name(stmt) {
                        out.insert(name);
                    }
                }
            }
        },
    );
}

/// The subset of `candidates` reachable from `start` through the (non-`background`)
/// call graph, including `start` itself if it is a candidate. Used by the rollback to
/// remove every promotion whose state-machine propagation reaches a guard-violating
/// function.
///
/// Time: O(V + E) — an explicit DFS over the call graph (V = functions reachable from
/// `start`, E = call edges between them); each node and edge is visited once via the
/// `seen` set.  Space: O(V) for the `seen`/`reachable` sets and the worklist stack.
fn candidates_reachable_from(
    start: &str,
    module: &Module,
    imported_fn_names: &std::collections::HashSet<String>,
    candidates: &std::collections::HashSet<String>,
) -> std::collections::HashSet<String> {
    use std::collections::HashSet;

    // Direct-callee adjacency from the call graph (background edges already cut).
    let adjacency = crate::may_block::direct_callee_adjacency(module, imported_fn_names);

    let mut reachable: HashSet<String> = HashSet::new();
    let mut stack: Vec<String> = vec![start.to_string()];
    let mut seen: HashSet<String> = HashSet::new();
    while let Some(node) = stack.pop() {
        if !seen.insert(node.clone()) {
            continue;
        }
        if candidates.contains(&node) {
            reachable.insert(node.clone());
        }
        if let Some(callees) = adjacency.get(&node) {
            for callee in callees {
                if !seen.contains(callee) {
                    stack.push(callee.clone());
                }
            }
        }
    }
    reachable
}
