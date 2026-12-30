use std::collections::BTreeSet;

use ynz_ast::nodes::Item;
use ynz_codegen::queries::codegen_query;
use ynz_parser::{CompilerDb, SourceFile};
use ynz_typeck::cpu_promotion_query;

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

const PROOF_PROGRAMS: [(&str, &str); 14] = [
    proof_fixture!("union_slot_mixed"),
    proof_fixture!("union_return_mixed"),
    proof_fixture!("union_member_inside_host"),
    proof_fixture!("range_across_host_call"),
    proof_fixture!("print_host_call_in_pausing_caller"),
    proof_fixture!("host_call_in_binop_in_pausing_caller"),
    proof_fixture!("host_returns_shape"),
    proof_fixture!("new_pauser_returns_shape"),
    proof_fixture!("stored_range_across_join"),
    proof_fixture!("shadow_in_host"),
    proof_fixture!("control_host_spawns_in_pausing_caller"),
    proof_fixture!("control_host_spawns_in_new_pauser"),
    proof_fixture!("host_calls_host"),
    proof_fixture!("fused_group_beside_crossing_local"),
];

fn functions_whose_group_codegen_spawns(ir: &str, functions: &[String]) -> BTreeSet<String> {
    functions
        .iter()
        .filter(|function| {
            let trampoline = format!("@\"__ynz_spike_trampoline_{function}_");
            ir.lines()
                .any(|line| line.starts_with("define") && line.contains(&trampoline))
        })
        .cloned()
        .collect()
}

#[test]
fn high_tier_codegen_spawns_exactly_the_hosts_the_one_decision_published() {
    for (name, source) in PROOF_PROGRAMS {
        let db = CompilerDb::default();
        let file = SourceFile::new(
            &db,
            format!("/tmp/ynz_host_agreement_{name}.ynz"),
            source.to_string(),
        );
        let decision = cpu_promotion_query(&db, file);
        let output = codegen_query(&db, file);
        let parse = ynz_parser::parse_query(&db, file);
        let functions: Vec<String> = parse
            .module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Function(function) => Some(function.name.clone()),
                _ => None,
            })
            .collect();
        let spawned = functions_whose_group_codegen_spawns(&output.artifact.ir_text, &functions);
        let published: BTreeSet<String> = decision.hosts.iter().cloned().collect();
        assert!(
            !output.artifact.object_bytes.is_empty(),
            "{name}: empty object"
        );
        assert_eq!(
            spawned, published,
            "{name}: codegen spawned the group of {spawned:?} but cpu_promotion_query published {published:?}"
        );
    }
}
