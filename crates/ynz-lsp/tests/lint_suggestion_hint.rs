mod harness;
use harness::InProcessHarness;

const ERROR_SEVERITY: u64 = 1;
const HINT_SEVERITY: u64 = 4;

fn published_lint(uri: &str, source: &str, rule: &str) -> serde_json::Value {
    let client = InProcessHarness::new().start_server();
    client.initialize();
    client.did_open(uri, source);
    let notification = client
        .try_recv_with_params(std::time::Duration::from_secs(2))
        .expect("didOpen must publish diagnostics");
    let diagnostics = notification["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics array");
    let lint = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == rule)
        .unwrap_or_else(|| panic!("no {rule} diagnostic in {diagnostics:?}"))
        .clone();
    let message = lint["message"].as_str().expect("message text");
    assert!(message.contains("WHAT INSTEAD:") && message.contains("WHY:"));
    lint
}

#[test]
fn medium_lint_suggestion_is_published_as_a_hint_with_the_rule_name() {
    let lint = published_lint(
        "file:///lint_hint.ynz",
        "function describe(a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {\n  return a + b + c + d + e\n}\n\nfunction entrypoint() -> Nothing {\n  print(describe(1, 2, 3, 4, 5))\n}\n",
        "long-parameter-list",
    );
    assert_eq!(lint["severity"].as_u64(), Some(HINT_SEVERITY));
}

#[test]
fn medium_lint_error_is_published_as_an_error_with_the_rule_name() {
    let lint = published_lint(
        "file:///lint_error.ynz",
        "shape player { name: String }\n\nfunction entrypoint() -> Nothing {\n  print(`ok`)\n}\n",
        "type-naming",
    );
    assert_eq!(lint["severity"].as_u64(), Some(ERROR_SEVERITY));
}
