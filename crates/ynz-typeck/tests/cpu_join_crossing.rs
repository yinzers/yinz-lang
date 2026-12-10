use std::collections::HashSet;
use ynz_ast::nodes::Item;
use ynz_parser::{parse_query, CompilerDb, SourceFile};
use ynz_typeck::release_plan::ReleaseReads;
use ynz_typeck::{check_query, crossing_local_names_with_cpu_spike};

const HOST_WITH_RECEIVE_BEFORE_THE_GROUP: &str = "function fetch0(n: Int) -> Int {
  wait sleep(1)
  return n + 3
}

function spin1(n: Int) -> Int {
  return n + 1
}

function host0() -> Nothing {
  let tail = 7
  let handle = background fetch0(4)
  let received = handle.receive()
  let first = spin1(3)
  let second = spin1(tail)
  print(first.toString())
  print(second.toString())
  print(received.or(0).toString())
}

function entrypoint() -> Nothing {
  host0()
}
";

fn crossing_names_of_host(source: &str, cpu_supported: &[&str]) -> Vec<String> {
    let db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "test.ynz".to_string(), source.to_string());
    let checked = (*check_query(&db, source_file)).clone();
    let parsed = parse_query(&db, source_file);
    let host = parsed
        .module
        .items
        .iter()
        .find_map(|item| match item {
            Item::Function(function) if function.name == "host0" => Some(function),
            _ => None,
        })
        .expect("the program defines host0");
    let suspending: HashSet<&str> = ["fetch0"].into_iter().collect();
    let cpu_supported: HashSet<&str> = cpu_supported.iter().copied().collect();
    crossing_local_names_with_cpu_spike(
        &host.body.stmts,
        &[],
        &suspending,
        &cpu_supported,
        &checked.typed_module.expr_types,
        false,
        &ReleaseReads::default(),
    )
}

// bug: a local bound by an earlier suspension and read after a later CPU-group join gets no frame slot, so the drop entry cannot release it (ICE) or reads a dead stack slot | tier: High
#[test]
fn high_local_bound_before_a_cpu_group_join_crosses_it_even_after_an_earlier_suspension() {
    let crossing = crossing_names_of_host(HOST_WITH_RECEIVE_BEFORE_THE_GROUP, &["spin1"]);
    assert!(
        crossing.iter().any(|name| name == "received"),
        "`received` is bound before the group and read after its join: {crossing:?}"
    );
    assert!(
        crossing.iter().any(|name| name == "tail"),
        "`tail` is read by a member after the earlier suspension: {crossing:?}"
    );
}
