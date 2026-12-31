use std::collections::HashSet;

use ynz_ast::nodes::Item;
use ynz_parser::{parse_query, CompilerDb, SourceFile};
use ynz_typeck::release_plan::ReleaseReads;
use ynz_typeck::{check_query, crossing_local_names_with_cpu_spike};

const DECLARATIONS: &str = "shape Holder {
  items: Array<Int>
}

function pause() -> Nothing {
  wait sleep(1)
}

function weigh(n: Int) -> Int {
  wait sleep(1)
  return n
}

function pauseHolder(share holder: Holder) -> Nothing {
  wait sleep(1)
}

function weighHolder(share holder: Holder) -> Int {
  wait sleep(1)
  return 1
}

function fib(n: Int) -> Int {
  if (n < 2) {
    return n
  }
  return fib(n - 1) + fib(n - 2)
}

function fib2(n: Int) -> Int {
  if (n < 2) {
    return n
  }
  return fib2(n - 1) + fib2(n - 2)
}

";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Agreement {
    CrossingMeansCopy,
    CopyWithoutCrossing,
}

fn the_read_is_a_view_and_the_scan_says_it_crosses(
    before: &str,
    form: &str,
    cpu_supported: &[&str],
) -> (bool, bool) {
    let program = format!(
        "{DECLARATIONS}function entrypoint() -> Nothing {{
  {before}
  let holder: Holder = {{ items: [1, 2, 3] }}
  let first = holder.items
  {form}
  print(`first ${{first.count()}}`)
}}
"
    );
    let db = CompilerDb::default();
    let source_file = SourceFile::new(&db, "test.ynz".to_string(), program.clone());
    let checked = (*check_query(&db, source_file)).clone();
    let errors: Vec<String> = checked
        .diagnostics
        .iter()
        .filter(|diagnostic| matches!(diagnostic.severity, ynz_diagnostics::Severity::Error))
        .map(|diagnostic| format!("{diagnostic:?}"))
        .collect();
    assert!(
        errors.is_empty(),
        "must check clean: {errors:#?}\n{program}"
    );
    let read = "holder.items";
    let start = program.find(read).expect("the program reads holder.items");
    let is_view = checked
        .typed_module
        .non_owned_reads
        .views()
        .any(|(from, to)| from == start && to == start + read.len());
    let parsed = parse_query(&db, source_file);
    let entrypoint = parsed
        .module
        .items
        .iter()
        .find_map(|item| match item {
            Item::Function(function) if function.name == "entrypoint" => Some(function),
            _ => None,
        })
        .expect("the program defines entrypoint");
    let suspending: HashSet<&str> = checked.suspends_set.iter().map(String::as_str).collect();
    let cpu_supported: HashSet<&str> = cpu_supported.iter().copied().collect();
    let crossing = crossing_local_names_with_cpu_spike(
        &entrypoint.body.stmts,
        &[],
        &suspending,
        &cpu_supported,
        &checked.typed_module.expr_types,
        checked
            .typed_module
            .back_edge_yield_admitted
            .contains("entrypoint"),
        &ReleaseReads::default(),
    );
    (is_view, crossing.iter().any(|name| name == "first"))
}

macro_rules! suspension_forms_agree {
    ($($case:ident: $before:expr, $form:expr, $cpu_supported:expr, $agreement:expr;)+) => {
        $(
            #[test]
            fn $case() {
                let (is_view, crosses) =
                    the_read_is_a_view_and_the_scan_says_it_crosses($before, $form, $cpu_supported);
                match $agreement {
                    Agreement::CrossingMeansCopy => assert_eq!(
                        is_view, !crosses,
                        "typeck says view={is_view} and the crossing scan says crosses={crosses}: one of them misses this suspension form"
                    ),
                    Agreement::CopyWithoutCrossing => assert!(
                        !is_view && !crosses,
                        "a spawn is no suspension of the task but a view over it is refused: view={is_view} crosses={crosses}"
                    ),
                }
            }
        )+
    };
}

suspension_forms_agree! {
    high_a_form_with_no_suspension_stays_a_view_and_crosses_nothing: "", "let k = 1", &[], Agreement::CrossingMeansCopy;
    high_wait_is_seen_by_typeck_and_the_crossing_scan: "", "wait sleep(1)", &[], Agreement::CrossingMeansCopy;
    high_a_bare_suspending_call_is_seen_by_typeck_and_the_crossing_scan: "", "pause()", &[], Agreement::CrossingMeansCopy;
    high_a_value_returning_suspending_call_is_seen_by_typeck_and_the_crossing_scan: "", "let weight = weigh(3)", &[], Agreement::CrossingMeansCopy;
    high_a_channel_receive_is_seen_by_typeck_and_the_crossing_scan: "let results: Channel<Int> = Channel<Int>(4)", "let got = results.receive()", &[], Agreement::CrossingMeansCopy;
    high_a_channel_send_is_seen_by_typeck_and_the_crossing_scan: "let results: Channel<Int> = Channel<Int>(4)", "results.send(1)", &[], Agreement::CrossingMeansCopy;
    high_a_suspending_call_inside_an_if_is_seen_by_typeck_and_the_crossing_scan: "", "if (first.count() > 1) {\n    pause()\n  }", &[], Agreement::CrossingMeansCopy;
    high_a_suspending_call_inside_a_while_is_seen_by_typeck_and_the_crossing_scan: "", "let turns = 0\n  while (turns < 1) {\n    pause()\n    turns = turns + 1\n  }", &[], Agreement::CrossingMeansCopy;
    high_a_suspending_call_inside_a_for_is_seen_by_typeck_and_the_crossing_scan: "", "for (turn in range(0, 1)) {\n    pause()\n  }", &[], Agreement::CrossingMeansCopy;
    high_a_bare_suspending_dot_call_is_seen_by_typeck_and_the_crossing_scan: "", "holder.pauseHolder()", &[], Agreement::CrossingMeansCopy;
    high_a_value_returning_suspending_dot_call_is_seen_by_typeck_and_the_crossing_scan: "", "let weight = holder.weighHolder()", &[], Agreement::CrossingMeansCopy;
    high_a_suspending_dot_call_inside_an_if_is_seen_by_typeck_and_the_crossing_scan: "", "if (first.count() > 1) {\n    holder.pauseHolder()\n  }", &[], Agreement::CrossingMeansCopy;
    high_a_cpu_pair_join_is_seen_by_typeck_and_the_crossing_scan: "", "let a = fib(20)\n  let b = fib2(21)\n  print(a + b)", &["fib", "fib2"], Agreement::CrossingMeansCopy;
    high_a_loop_back_edge_yield_is_seen_by_typeck_and_the_crossing_scan: "wait sleep(0)", "let turns = 0\n  while (turns < 3) {\n    turns = turns + 1\n  }", &[], Agreement::CrossingMeansCopy;
    high_a_background_spawn_is_a_copy_but_no_crossing: "", "background pause()", &[], Agreement::CopyWithoutCrossing;
}
