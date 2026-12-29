mod harness;
use harness::InProcessHarness;

const HINT_SEVERITY: u64 = 4;

// bug: a lint suggestion reaches the editor as a warning or error squiggle, or without its rule name as the code, so it cannot be told apart from a real problem | tier: Medium
#[test]
fn lint_suggestion_is_published_as_a_hint_with_the_rule_name() {
    let client = InProcessHarness::new().start_server();
    client.initialize();
    client.did_open(
        "file:///lint_hint.ynz",
        "function describe(a: Int, b: Int, c: Int, d: Int, e: Int) -> Int {\n  return a + b + c + d + e\n}\n\nfunction entrypoint() -> Nothing {\n  print(describe(1, 2, 3, 4, 5))\n}\n",
    );
    let notification = client
        .try_recv_with_params(std::time::Duration::from_secs(2))
        .expect("didOpen must publish diagnostics");
    let diagnostics = notification["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics array");
    let lint = diagnostics
        .iter()
        .find(|diagnostic| diagnostic["code"] == "long-parameter-list")
        .unwrap_or_else(|| panic!("no long-parameter-list diagnostic in {diagnostics:?}"));
    assert_eq!(lint["severity"].as_u64(), Some(HINT_SEVERITY));
    let message = lint["message"].as_str().expect("message text");
    assert!(message.contains("WHAT INSTEAD:") && message.contains("WHY:"));
}
