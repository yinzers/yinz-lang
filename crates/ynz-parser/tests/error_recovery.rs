use std::sync::mpsc;
use std::time::Duration;

/// Generous for a debug build under load: the parses take milliseconds, so exceeding
/// this means a hang, not a slow machine.
const PARSE_DEADLINE: Duration = Duration::from_secs(5);

/// Parse `source` on a fresh thread and fail when it does not finish within
/// `PARSE_DEADLINE`. The thread of a hung parse is left running; the test process
/// ends right after the failed assertion.
fn assert_parse_terminates(file_name: String, source: String) {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let db = ynz_parser::CompilerDb::default();
        let source_file = ynz_parser::SourceFile::new(&db, file_name, source);
        let _ = ynz_parser::parse_query(&db, source_file);
        let _ = sender.send(());
    });
    receiver
        .recv_timeout(PARSE_DEADLINE)
        .expect("the parser hung: it did not finish within the deadline");
}

fn gallery_source(file_name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/primantis-orders")
        .join(file_name);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|read_error| panic!("could not read {}: {read_error}", path.display()))
}

macro_rules! terminating_parse_cases {
    ($($case:ident: $source:expr;)+) => {$(
        #[test]
        fn $case() {
            assert_parse_terminates("test.ynz".to_string(), $source.to_string());
        }
    )+};
}

terminating_parse_cases! {
    high_parse_block_loops_forever_on_a_function_declared_inside_a_function_body:
        "function outer() -> Nothing {\n  function inner() -> Nothing { }\n}";
    high_parse_block_loops_forever_on_options_declared_inside_a_function_body:
        "function test() -> Nothing {\n  options Foo { a, b }\n}";
    high_parse_block_loops_forever_on_a_function_declared_inside_a_nested_block:
        "function test() -> Nothing {\n  if (true) {\n    function nested() -> Nothing { }\n  }\n}";
    high_parse_block_loops_forever_on_the_banned_async_keyword_before_an_inner_function:
        "function asyncExample() -> Nothing {\n  async function inner() -> Nothing { }\n}";
}

terminating_parse_cases! {
    high_parse_block_loops_forever_on_the_m1_errors_gallery_file: gallery_source("m1_errors.ynz");
    high_parse_block_loops_forever_on_the_v0_2_m1_errors_gallery_file: gallery_source("v0_2_m1_errors.ynz");
}

/// Parse `source` on a fresh thread under `PARSE_DEADLINE` and return each diagnostic as
/// its `(what, what_instead, why)` teaching text.
fn parse_diagnostic_texts(source: String) -> Vec<(String, String, String)> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let db = ynz_parser::CompilerDb::default();
        let source_file = ynz_parser::SourceFile::new(&db, "test.ynz".to_string(), source);
        let output = ynz_parser::parse_query(&db, source_file);
        let texts: Vec<(String, String, String)> = output
            .diagnostics
            .iter()
            .map(|diagnostic| {
                (
                    diagnostic.what.clone(),
                    diagnostic.what_instead.clone(),
                    diagnostic.why.clone(),
                )
            })
            .collect();
        let _ = sender.send(texts);
    });
    receiver
        .recv_timeout(PARSE_DEADLINE)
        .expect("the parser hung: it did not finish within the deadline")
}

#[test]
fn high_doubled_open_brace_in_an_array_literal_reparses_one_brace_until_memory_runs_out_instead_of_giving_one_teaching_diagnostic(
) {
    let diagnostics = parse_diagnostic_texts(
        "function main() -> Nothing {\n  let players = [{{ id: 1 }}, { id: 2 }]\n}".to_string(),
    );
    assert_eq!(
        diagnostics,
        vec![(
            "A doubled `{{` is not valid Yinz.".to_string(),
            "Write one pair of braces around the fields: `{ id: 1 }` instead of `{{ id: 1 }}`."
                .to_string(),
            "A shape value is a single pair of braces around `name: value` fields. A second `{` right after the first has no field name in front of it, so it cannot be read as a value."
                .to_string(),
        )]
    );
}

terminating_parse_cases! {
    high_doubled_open_brace_with_an_unclosed_array_loops_the_parser_forever:
        "function main() -> Nothing {\n  let players = [{{ id: 1 }}, { id: 2 }\n}";
    high_run_of_doubled_open_braces_loops_the_parser_forever:
        "function main() -> Nothing {\n  let players = [{{{{{{ id: 1 }}}}}}]\n}";
    high_doubled_open_brace_as_a_call_argument_loops_the_parser_forever:
        "function main() -> Nothing {\n  show({{ id: 1 }})\n}";
}
