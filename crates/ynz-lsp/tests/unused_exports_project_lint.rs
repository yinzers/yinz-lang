mod harness;
use harness::InProcessHarness;

const WARNING_SEVERITY: u64 = 2;
const LIBRARY: &str = "export function used() -> Int {\n  return 1\n}\n\nexport function stray() -> Int {\n  return 2\n}\n";
const ENTRYPOINT: &str = "import { used } from `library`\n\nfunction entrypoint() -> Nothing {\n  print(`${used()}`)\n}\n";

#[test]
fn medium_the_opened_file_is_published_first_and_the_exporting_file_gets_its_warning_on_the_right_line(
) {
    let directory = tempfile::tempdir().expect("create project directory");
    let root = std::fs::canonicalize(directory.path()).expect("canonical project directory");
    std::fs::write(
        root.join("yinz.toml"),
        "entry = \"entrypoint.ynz\"\nname = \"lsp_unused_exports\"\nversion = \"0.1.0\"\n",
    )
    .expect("write yinz.toml");
    std::fs::write(root.join("entrypoint.ynz"), ENTRYPOINT).expect("write entrypoint");
    std::fs::write(root.join("library.ynz"), LIBRARY).expect("write library");

    let client = InProcessHarness::new().start_server();
    client.initialize();
    let entrypoint_uri = format!("file://{}", root.join("entrypoint.ynz").display());
    let library_uri = format!("file://{}", root.join("library.ynz").display());
    client.did_open(&entrypoint_uri, ENTRYPOINT);

    let first = client
        .try_recv_with_params(std::time::Duration::from_secs(5))
        .expect("didOpen must publish diagnostics");
    assert_eq!(first["params"]["uri"], entrypoint_uri.as_str());
    assert_eq!(
        first["params"]["diagnostics"].as_array().map(Vec::len),
        Some(0)
    );

    let second = client
        .try_recv_with_params(std::time::Duration::from_secs(5))
        .expect("the exporting file must get its warning too");
    assert_eq!(second["params"]["uri"], library_uri.as_str());
    let diagnostics = second["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics array");
    let unused_exports: Vec<_> = diagnostics
        .iter()
        .filter(|diagnostic| diagnostic["code"] == "unused-exports")
        .collect();
    assert_eq!(unused_exports.len(), 1, "{diagnostics:#?}");
    assert_eq!(
        unused_exports[0]["severity"].as_u64(),
        Some(WARNING_SEVERITY)
    );
    assert_eq!(unused_exports[0]["range"]["start"]["line"], 4);
}
