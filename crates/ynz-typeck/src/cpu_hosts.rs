use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{FunctionDecl, Item, Module};

use crate::check::{suspension_guards_fire_for_fn, UnionCoercion};
use crate::cpu_admission::admitted_cpu_group;
use crate::independence::stmt_call_args;
use crate::release_plan::ReleasePlan;
use crate::signatures::{FunctionSig, SignatureTable};
use crate::types::Type;

fn does_real_work_names(sig_table: &SignatureTable) -> std::collections::HashSet<String> {
    sig_table
        .fns
        .iter()
        .filter(|(_, sig)| sig.does_real_work)
        .map(|(name, _)| name.clone())
        .collect()
}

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

pub(crate) fn cpu_promotion_candidates(
    module: &Module,
    sig_table: &SignatureTable,
    imported_fns: &HashMap<String, FunctionSig>,
    base_suspends: &HashSet<String>,
    imported_fn_names: &HashSet<String>,
    cpu_supported_callees: &HashSet<String>,
) -> HashSet<String> {
    use HashSet;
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
            read_only_callees: cpu_supported_callees,
        };
        let scope = CpuGroupScope {
            suspend_set: base_suspends,
            sig_table,
            imported_fns,
            cpu: &cpu_here,
        };
        if function_has_cpu_group(&f.body.stmts, &scope) {
            candidates.insert(f.name.clone());
        }
    }
    candidates
}

pub(crate) fn may_pause_after_promotion(
    module: &Module,
    sig_table: &SignatureTable,
    imported_fn_names: &HashSet<String>,
    cpu_supported_callees: &HashSet<String>,
) -> HashSet<String> {
    use HashSet;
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
        cpu_supported_callees,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CpuHosts {
    names: HashSet<String>,
    pausing_when_auto_parallel_is_on: HashSet<String>,
}

impl CpuHosts {
    pub fn contains(&self, name: &str) -> bool {
        self.names.contains(name)
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.names.iter()
    }

    pub fn names(&self) -> &HashSet<String> {
        &self.names
    }

    pub fn pauses_when_auto_parallel_is_on(&self, name: &str) -> bool {
        self.pausing_when_auto_parallel_is_on.contains(name)
    }

    pub fn pausing_when_auto_parallel_is_on(&self) -> &HashSet<String> {
        &self.pausing_when_auto_parallel_is_on
    }
}

impl FromIterator<String> for CpuHosts {
    fn from_iter<Names: IntoIterator<Item = String>>(names: Names) -> Self {
        CpuHosts {
            names: names.into_iter().collect(),
            pausing_when_auto_parallel_is_on: HashSet::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CpuHostDecision {
    pub hosts: CpuHosts,
    pub pausing: HashSet<String>,
}

pub(crate) struct HostDecisionInputs<'a> {
    pub module: &'a Module,
    pub sig_table: &'a SignatureTable,
    pub imported_fns: &'a HashMap<String, FunctionSig>,
    pub local_suspends: &'a HashSet<String>,
    pub imported_fn_names: &'a HashSet<String>,
    pub imported_suspending_names: &'a HashSet<String>,
    pub expr_types: &'a HashMap<(usize, usize), Type>,
    pub union_coercions: &'a HashMap<(usize, usize), UnionCoercion>,
    pub release_plan: &'a ReleasePlan,
    pub cpu_supported_callees: &'a HashSet<String>,
    pub kernel_mode: bool,
    pub no_auto_parallel: bool,
}

pub(crate) fn decide_cpu_hosts(inputs: &HostDecisionInputs) -> CpuHostDecision {
    if inputs.kernel_mode {
        return decision_without_hosts(inputs);
    }
    if inputs.no_auto_parallel {
        let mut decision = decision_without_hosts(inputs);
        decision.hosts.pausing_when_auto_parallel_is_on = decide_hosts_with_auto_parallel(inputs)
            .pausing
            .into_iter()
            .collect();
        return decision;
    }
    decide_hosts_with_auto_parallel(inputs)
}

fn decision_without_hosts(inputs: &HostDecisionInputs) -> CpuHostDecision {
    let pausing: HashSet<String> = inputs
        .local_suspends
        .union(inputs.imported_suspending_names)
        .cloned()
        .collect();
    CpuHostDecision {
        hosts: CpuHosts {
            names: HashSet::new(),
            pausing_when_auto_parallel_is_on: pausing.clone(),
        },
        pausing,
    }
}

fn decide_hosts_with_auto_parallel(inputs: &HostDecisionInputs) -> CpuHostDecision {
    let base: HashSet<String> = inputs
        .local_suspends
        .union(inputs.imported_suspending_names)
        .cloned()
        .collect();
    let declarations = sorted_function_decls(inputs.module);
    let candidates = cpu_promotion_candidates(
        inputs.module,
        inputs.sig_table,
        inputs.imported_fns,
        inputs.local_suspends,
        inputs.imported_fn_names,
        inputs.cpu_supported_callees,
    );
    let mut hosts = hosts_admitted_against(inputs, &declarations, &base, candidates);

    loop {
        let hosts_before_admission = hosts.len();
        let pausing = pausing_with_callers_of_hosts(inputs, &base, &hosts);
        hosts = hosts_admitted_against(inputs, &declarations, &pausing, hosts);
        if hosts.is_empty() {
            break;
        }
        let failing_hosts = hosts_failing_a_guard(inputs, &declarations, &base, &hosts);
        if failing_hosts.is_empty() && hosts.len() == hosts_before_admission {
            break;
        }
        for failing in failing_hosts {
            hosts.remove(&failing);
        }
    }

    let pausing = pausing_with_callers_of_hosts(inputs, &base, &hosts);
    CpuHostDecision {
        hosts: CpuHosts {
            names: hosts,
            pausing_when_auto_parallel_is_on: pausing.clone(),
        },
        pausing,
    }
}

fn pausing_with_callers_of_hosts(
    inputs: &HostDecisionInputs,
    base: &HashSet<String>,
    hosts: &HashSet<String>,
) -> HashSet<String> {
    let mut pausing = base.clone();
    pausing.extend(crate::may_block::suspends_with_extra_seeds(
        inputs.module,
        inputs.imported_fn_names,
        inputs.imported_suspending_names,
        hosts,
    ));
    pausing
}

fn hosts_admitted_against(
    inputs: &HostDecisionInputs,
    declarations: &[&FunctionDecl],
    pausing: &HashSet<String>,
    hosts: HashSet<String>,
) -> HashSet<String> {
    declarations
        .iter()
        .filter(|function| hosts.contains(&function.name))
        .filter(|function| {
            admitted_cpu_group(
                function,
                pausing,
                inputs.cpu_supported_callees,
                inputs.expr_types,
            )
            .is_some()
        })
        .map(|function| function.name.clone())
        .collect()
}

fn admitted_group_callees(
    inputs: &HostDecisionInputs,
    function: &FunctionDecl,
    pausing: &HashSet<String>,
) -> HashSet<String> {
    let Some(group) = admitted_cpu_group(
        function,
        pausing,
        inputs.cpu_supported_callees,
        inputs.expr_types,
    ) else {
        return HashSet::new();
    };
    let Some(block) = group.block(&function.body.stmts) else {
        return HashSet::new();
    };
    group
        .member_indices
        .iter()
        .filter_map(|&index| stmt_call_args(block.get(index)?))
        .map(|(callee, _)| callee.to_string())
        .collect()
}

fn hosts_failing_a_guard(
    inputs: &HostDecisionInputs,
    declarations: &[&FunctionDecl],
    base: &HashSet<String>,
    hosts: &HashSet<String>,
) -> HashSet<String> {
    let closure = crate::may_block::suspends_with_extra_seeds(
        inputs.module,
        inputs.imported_fn_names,
        inputs.imported_suspending_names,
        hosts,
    );
    let mut pausing = base.clone();
    pausing.extend(closure.iter().cloned());
    let callees =
        crate::may_block::direct_callee_adjacency(inputs.module, inputs.imported_fn_names);
    let newly_pausing =
        |name: &str| closure.contains(name) && !inputs.local_suspends.contains(name);
    let closure_names: HashSet<&str> = closure.iter().map(String::as_str).collect();

    let mut failing = HashSet::new();
    for function in declarations {
        let is_host = hosts.contains(&function.name);
        let calls_a_newly_pausing_function = callees
            .get(&function.name)
            .is_some_and(|called| called.iter().any(|callee| newly_pausing(callee)));
        let gains_a_pause = newly_pausing(&function.name)
            || is_host
            || (closure.contains(&function.name) && calls_a_newly_pausing_function);
        if !gains_a_pause {
            continue;
        }
        let mut pausing_for_function = closure_names.clone();
        let own_group_callees = if is_host {
            admitted_group_callees(inputs, function, &pausing)
        } else {
            HashSet::new()
        };
        pausing_for_function.extend(own_group_callees.iter().map(String::as_str));
        let returns_checked = is_host || newly_pausing(&function.name);
        let return_type = match inputs.sig_table.fns.get(&function.name) {
            Some(signature) if returns_checked => signature.ret.clone(),
            _ => Type::Nothing,
        };
        if suspension_guards_fire_for_fn(
            function,
            &return_type,
            &pausing_for_function,
            inputs.expr_types,
            inputs.union_coercions,
            inputs.kernel_mode,
            false,
            &inputs
                .release_plan
                .reads(&function.name, crate::release_plan::Names::User),
        ) {
            failing.extend(candidates_reachable_from(
                &function.name,
                inputs.module,
                inputs.imported_fn_names,
                hosts,
            ));
        }
    }
    failing
}

struct CpuGroupScope<'a> {
    suspend_set: &'a HashSet<String>,
    sig_table: &'a SignatureTable,
    imported_fns: &'a HashMap<String, FunctionSig>,
    cpu: &'a crate::independence::CpuCandidacy<'a>,
}

fn walk_cpu_groups(
    stmts: &[ynz_ast::nodes::Stmt],
    scope: &CpuGroupScope,
    visit: &mut dyn FnMut(&[&ynz_ast::nodes::Stmt], &[crate::independence::MemberClass]),
) {
    use crate::independence::ClassifiedGroup;
    use ynz_ast::nodes::Stmt;

    let groups = crate::independence::partition_groups_classified(
        stmts,
        scope.suspend_set,
        scope.sig_table,
        scope.imported_fns,
        scope.cpu,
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
            walk_cpu_groups(block, scope, visit);
        }
    }
}

fn function_has_cpu_group(stmts: &[ynz_ast::nodes::Stmt], scope: &CpuGroupScope) -> bool {
    let mut found = false;
    walk_cpu_groups(stmts, scope, &mut |_, _| {
        found = true;
    });
    found
}

fn candidates_reachable_from(
    start: &str,
    module: &Module,
    imported_fn_names: &std::collections::HashSet<String>,
    candidates: &std::collections::HashSet<String>,
) -> std::collections::HashSet<String> {
    use std::collections::HashSet;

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

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use ynz_parser::{BuildModeFlags, CompilerDb, SourceFile};

    use super::may_pause_after_promotion;
    use crate::queries::{cpu_promotion_query, module_signatures_query};

    macro_rules! proof_fixture {
        ($name:literal) => {
            (
                $name,
                include_str!(concat!(
                    "../../ynz-driver/tests/fixtures/v0_3_c1_host_decision_",
                    $name,
                    ".ynz"
                )),
            )
        };
    }

    const DECLINING_PROGRAMS: [(&str, &str); 14] = [
        proof_fixture!("union_slot_value_union"),
        proof_fixture!("union_slot_mixed"),
        proof_fixture!("union_return_mixed"),
        proof_fixture!("union_member_inside_host"),
        proof_fixture!("range_across_host_call"),
        proof_fixture!("print_host_call_in_pausing_caller"),
        proof_fixture!("host_call_in_binop_in_pausing_caller"),
        proof_fixture!("print_host_call_in_new_pauser"),
        proof_fixture!("host_returns_shape"),
        proof_fixture!("new_pauser_returns_shape"),
        proof_fixture!("stored_range_across_join"),
        proof_fixture!("shadow_in_host"),
        proof_fixture!("parameter_shadow_in_host"),
        proof_fixture!("map_entry_field_after_host_call"),
    ];

    const HOSTING_PROGRAMS: [(&str, &str); 4] = [
        proof_fixture!("control_host_spawns_in_pausing_caller"),
        proof_fixture!("control_host_spawns_in_new_pauser"),
        proof_fixture!("host_calls_host"),
        proof_fixture!("fused_group_beside_crossing_local"),
    ];

    fn database_with(source: &str) -> (CompilerDb, SourceFile) {
        let mut db = CompilerDb::default();
        let file = SourceFile::new(&db, "proof.ynz".to_string(), source.to_string());
        db.register_source(file);
        (db, file)
    }

    fn all_proof_programs() -> impl Iterator<Item = (&'static str, &'static str)> {
        DECLINING_PROGRAMS.into_iter().chain(HOSTING_PROGRAMS)
    }

    fn what_check_assumes_may_pause(db: &CompilerDb, file: SourceFile) -> HashSet<String> {
        let parse = ynz_parser::parse_query(db, file);
        let sig_output = module_signatures_query(db, file);
        let imported_fn_names: HashSet<String> = sig_output.imported_fns.keys().cloned().collect();
        let check_output = crate::queries::check_query(db, file);
        let merged_sig_table =
            crate::queries::merged_sig_table_with_analysis(&sig_output, &check_output);
        may_pause_after_promotion(
            &parse.module,
            &merged_sig_table,
            &imported_fn_names,
            &check_output.typed_module.cpu_supported_callees,
        )
    }

    #[test]
    fn high_tier_the_pausing_set_never_exceeds_what_check_assumes_may_pause() {
        for (name, source) in all_proof_programs() {
            let (db, file) = database_with(source);
            let decision = cpu_promotion_query(&db, file);
            let upper_bound = what_check_assumes_may_pause(&db, file);
            let promoted_beyond_the_bound: Vec<&String> = decision
                .pausing
                .iter()
                .filter(|function| !upper_bound.contains(*function))
                .collect();
            assert!(
                promoted_beyond_the_bound.is_empty(),
                "{name}: pausing holds {promoted_beyond_the_bound:?}, which check's ownership facts do not treat as possibly pausing"
            );
            for host in decision.hosts.iter() {
                assert!(
                    decision.pausing.contains(host),
                    "{name}: host {host} must pause"
                );
            }
        }
    }

    #[test]
    fn high_tier_a_declining_program_publishes_no_host() {
        for (name, source) in DECLINING_PROGRAMS {
            let (db, file) = database_with(source);
            let decision = cpu_promotion_query(&db, file);
            assert!(
                !decision.hosts.contains("host") && !decision.hosts.contains("build"),
                "{name}: the host must decline; hosts: {:?}",
                decision.hosts
            );
        }
    }

    #[test]
    fn high_tier_a_hosting_program_publishes_its_host() {
        for (name, source, expected_hosts) in [
            (
                "control in a pausing caller",
                HOSTING_PROGRAMS[0].1,
                vec!["host"],
            ),
            (
                "control in a new pauser",
                HOSTING_PROGRAMS[1].1,
                vec!["host"],
            ),
            ("host calls host", HOSTING_PROGRAMS[2].1, vec!["inner"]),
        ] {
            let (db, file) = database_with(source);
            let decision = cpu_promotion_query(&db, file);
            let mut hosts: Vec<&str> = decision.hosts.iter().map(String::as_str).collect();
            hosts.sort_unstable();
            assert_eq!(hosts, expected_hosts, "{name}");
        }
    }

    #[test]
    fn high_tier_an_outer_group_of_functions_that_cannot_host_keeps_its_own_host() {
        let source =
            include_str!("../../ynz-driver/tests/fixtures/v0_3_m3d_spike_r_nested_groups.ynz");
        let (db, file) = database_with(source);
        let decision = cpu_promotion_query(&db, file);
        assert_eq!(
            decision.hosts.names(),
            &HashSet::from(["entrypoint".to_string()])
        );
        assert!(!decision.pausing.contains("work"));
    }

    #[test]
    fn high_tier_a_caller_of_a_host_pauses_without_hosting() {
        let (db, file) = database_with(HOSTING_PROGRAMS[2].1);
        let decision = cpu_promotion_query(&db, file);
        assert!(!decision.hosts.contains("outer"));
        for caller in ["outer", "entrypoint", "inner"] {
            assert!(
                decision.pausing.contains(caller),
                "{caller} calls or is a host, so codegen must lower it as a state machine; pausing: {:?}",
                decision.pausing
            );
        }
    }

    #[test]
    fn high_tier_a_fused_group_function_is_not_a_host() {
        let (db, file) = database_with(HOSTING_PROGRAMS[3].1);
        let decision = cpu_promotion_query(&db, file);
        assert!(
            !decision.hosts.contains("fused"),
            "a mixed CPU+I/O group is decided by admitted_fused_group; hosts: {:?}",
            decision.hosts
        );
        assert!(decision.pausing.contains("fused"));
    }

    #[test]
    fn high_tier_a_build_mode_switch_empties_the_hosts_but_keeps_what_already_paused() {
        let (mut db, file) = database_with(HOSTING_PROGRAMS[0].1);
        let default_decision = cpu_promotion_query(&db, file).as_ref().clone();
        assert!(default_decision.hosts.contains("host"));
        for mode in [
            BuildModeFlags {
                no_auto_parallel: true,
                kernel: false,
                ..Default::default()
            },
            BuildModeFlags {
                no_auto_parallel: false,
                kernel: true,
                ..Default::default()
            },
        ] {
            db.set_build_mode(mode);
            let switched = cpu_promotion_query(&db, file);
            assert!(switched.hosts.is_empty(), "{mode:?}");
            assert!(!switched.pausing.contains("host"), "{mode:?}");
            assert!(switched.pausing.contains("entrypoint"), "{mode:?}");
        }
    }
}
