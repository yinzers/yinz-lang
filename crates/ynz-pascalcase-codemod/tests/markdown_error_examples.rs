use std::process::Command;

const WRONG_SPELLING_BLOCK_BODY: &str =
    "function entrypoint() -> Nothing {\n  let health: int = 100\n}\n";

fn run_markdown_codemod_on(document: &str, test_name: &str) -> String {
    let directory = std::env::temp_dir().join(format!(
        "pascalcase-codemod-{}-{test_name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).expect("create temp dir");
    let file = directory.join("REF-example.md");
    std::fs::write(&file, document).expect("write markdown file");
    let output = Command::new(env!("CARGO_BIN_EXE_pascalcase-codemod"))
        .args(["--mode", "markdown"])
        .arg(&file)
        .output()
        .expect("run the codemod");
    assert!(output.status.success(), "{output:?}");
    let rewritten = std::fs::read_to_string(&file).expect("read markdown file");
    let _ = std::fs::remove_dir_all(&directory);
    rewritten
}

#[test]
fn medium_codemod_rewrites_deliberate_lowercase_type_error_example_unless_fence_is_marked_error() {
    let document = format!(
        "```ynz error\n{WRONG_SPELLING_BLOCK_BODY}```\n\n```ynz\n{WRONG_SPELLING_BLOCK_BODY}```\n"
    );
    let rewritten = run_markdown_codemod_on(&document, "error_marked_block");
    let corrected_body = WRONG_SPELLING_BLOCK_BODY.replace("health: int", "health: Int");
    let expected =
        format!("```ynz error\n{WRONG_SPELLING_BLOCK_BODY}```\n\n```ynz\n{corrected_body}```\n");
    assert_eq!(rewritten, expected);
}
