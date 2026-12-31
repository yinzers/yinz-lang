mod support;

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use support::parallel_sweep;

const DOCS_FOLDER_CHECKED: &str = "docs";

const DOCS_FOLDER_SKIPPED_AS_INTERNAL: &str = "docs/internal";

const GUIDES_FOLDER: &str = "docs/guides";

const MINIMUM_BLOCKS_EXPECTED_IN_REAL_DOCS: usize = 400;

const MINIMUM_BLOCKS_EXPECTED_IN_GUIDES: usize = 150;

const DECLARATION_KEYWORDS: [&str; 10] = [
    "function", "export", "shape", "base", "options", "union", "contract", "import", "foreign",
    "follows",
];

const EMPTY_ENTRYPOINT: &str = "\nfunction entrypoint() -> Nothing {\n}\n";

const HOW_TO_FIX: &str =
    "Fix the example so it builds, or fix the compiler if the compiler is what's \
wrong. Do not mark a block ```ynz error or ```ynz excerpt to make this test pass: ```ynz error is \
only for an example that shows a mistake (the test checks it really fails), and ```ynz excerpt is \
only for a block that cannot build alone because it needs files or code the page does not show.";

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum BlockKind {
    MustBuild,
    MustFail,
    Excerpt,
    UnknownMarker(String),
}

struct DocBlock {
    doc_path: PathBuf,
    fence_line: usize,
    kind: BlockKind,
    source: String,
    page_text: String,
}

fn ynz_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ynz"))
}

fn repository_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root exists")
}

fn markdown_files_under(folder: &Path, skipped_folder: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let entries = std::fs::read_dir(folder)
        .unwrap_or_else(|err| panic!("cannot read docs folder {}: {err}", folder.display()));
    for entry in entries {
        let path = entry.expect("readable docs entry").path();
        if path == skipped_folder {
            continue;
        }
        if path.is_dir() {
            files.extend(markdown_files_under(&path, skipped_folder));
        } else if path.extension().is_some_and(|extension| extension == "md") {
            files.push(path);
        }
    }
    files.sort();
    files
}

fn kind_for_info_string(info_string: &str) -> Option<BlockKind> {
    let mut words = info_string.split_whitespace();
    let language = words.next()?;
    if language != "ynz" && language != "yinz" {
        return None;
    }
    let marker: Vec<&str> = words.collect();
    Some(match marker.as_slice() {
        [] => BlockKind::MustBuild,
        ["error"] => BlockKind::MustFail,
        ["excerpt"] => BlockKind::Excerpt,
        other => BlockKind::UnknownMarker(other.join(" ")),
    })
}

fn ynz_blocks_in(doc_path: &Path) -> Vec<DocBlock> {
    let text = std::fs::read_to_string(doc_path)
        .unwrap_or_else(|err| panic!("cannot read {}: {err}", doc_path.display()));
    let mut blocks = Vec::new();
    let mut open_block: Option<(usize, Option<BlockKind>, String)> = None;
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        match open_block.take() {
            None => {
                if let Some(info_string) = line.strip_prefix("```") {
                    open_block = Some((
                        line_number,
                        kind_for_info_string(info_string),
                        String::new(),
                    ));
                }
            }
            Some((fence_line, kind, source)) => {
                if line.starts_with("```") {
                    if let Some(kind) = kind {
                        blocks.push(DocBlock {
                            doc_path: doc_path.to_path_buf(),
                            fence_line,
                            kind,
                            source,
                            page_text: text.clone(),
                        });
                    }
                } else {
                    let mut source = source;
                    source.push_str(line);
                    source.push('\n');
                    open_block = Some((fence_line, kind, source));
                }
            }
        }
    }
    blocks
}

fn first_code_line(source: &str) -> Option<&str> {
    source
        .lines()
        .map(str::trim_start)
        .find(|line| !line.is_empty() && !line.starts_with("//"))
}

fn declares_entrypoint(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.strip_prefix("export ").unwrap_or(line);
        line.starts_with("function entrypoint(")
    })
}

fn starts_with_declaration(source: &str) -> bool {
    first_code_line(source).is_some_and(|line| {
        line.split_whitespace()
            .next()
            .is_some_and(|word| DECLARATION_KEYWORDS.contains(&word))
    })
}

fn buildable_source(block_source: &str) -> String {
    if declares_entrypoint(block_source) {
        return block_source.to_string();
    }
    if starts_with_declaration(block_source) {
        return format!("{block_source}{EMPTY_ENTRYPOINT}");
    }
    format!("function entrypoint() -> Nothing {{ {block_source}\n}}\n")
}

struct BuildOutcome {
    succeeded: bool,
    exit_code: i32,
    compiler_output: String,
}

fn build_source(source: &str) -> BuildOutcome {
    let scratch = tempfile::tempdir().expect("create scratch folder");
    let source_path = scratch.path().join("main.ynz");
    std::fs::write(&source_path, source).expect("write block source");
    let output = Command::new(ynz_binary())
        .arg("build")
        .arg(&source_path)
        .env("CLICOLOR", "0")
        .output()
        .unwrap_or_else(|err| panic!("failed to spawn ynz: {err}"));
    BuildOutcome {
        succeeded: output.status.success(),
        exit_code: output.status.code().unwrap_or(-1),
        compiler_output: format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ),
    }
}

fn location(block: &DocBlock, repository_root: &Path) -> String {
    let relative = block
        .doc_path
        .strip_prefix(repository_root)
        .unwrap_or(&block.doc_path);
    format!("{}:{}", relative.display(), block.fence_line)
}

fn problems_with(block: &DocBlock, repository_root: &Path) -> Vec<String> {
    let location = location(block, repository_root);
    let source = buildable_source(&block.source);
    match &block.kind {
        BlockKind::Excerpt => Vec::new(),
        BlockKind::UnknownMarker(marker) => vec![format!(
            "{location}: unknown marker `{marker}` after ```ynz. The only markers are `error` and `excerpt`."
        )],
        BlockKind::MustBuild => {
            let outcome = build_source(&source);
            if outcome.succeeded {
                Vec::new()
            } else {
                vec![format!(
                    "{location}: this ```ynz example does not build (exit {}). Compiler line N is file line {}+N.\n{}",
                    outcome.exit_code,
                    block.fence_line,
                    outcome.compiler_output.trim_end()
                )]
            }
        }
        BlockKind::MustFail => {
            let outcome = build_source(&source);
            if outcome.exit_code != 1 {
                return vec![format!(
                    "{location}: this ```ynz error example is meant to fail with a source error (exit 1), but the build exited {}.\n{}",
                    outcome.exit_code,
                    outcome.compiler_output.trim_end()
                )];
            }
            let page_shows_a_compiler_headline = compiler_headlines(&outcome.compiler_output)
                .iter()
                .any(|headline| block.page_text.contains(headline));
            if page_shows_a_compiler_headline {
                Vec::new()
            } else {
                vec![format!(
                    "{location}: this ```ynz error example fails, but the page never shows an error or warning the compiler gives for it. Show the compiler's headline on the page.\n{}",
                    outcome.compiler_output.trim_end()
                )]
            }
        }
    }
}

fn compiler_headlines(compiler_output: &str) -> Vec<&str> {
    compiler_output
        .lines()
        .filter_map(|line| {
            line.strip_prefix("Error: ")
                .or_else(|| line.strip_prefix("Warning: "))
        })
        .map(str::trim_end)
        .collect()
}

struct DocsCheck {
    blocks_checked: usize,
    blocks_checked_in_guides: usize,
    problems: Vec<String>,
}

fn check_docs_tree(docs_folder: &Path, repository_root: &Path) -> DocsCheck {
    let skipped_folder = repository_root.join(DOCS_FOLDER_SKIPPED_AS_INTERNAL);
    let guides_folder = repository_root.join(GUIDES_FOLDER);
    let blocks: Vec<DocBlock> = markdown_files_under(docs_folder, &skipped_folder)
        .iter()
        .flat_map(|doc_path| ynz_blocks_in(doc_path))
        .collect();
    let mut problems = parallel_sweep(&blocks, |block| problems_with(block, repository_root));
    problems.sort();
    DocsCheck {
        blocks_checked: blocks.len(),
        blocks_checked_in_guides: blocks
            .iter()
            .filter(|block| block.doc_path.starts_with(&guides_folder))
            .count(),
        problems,
    }
}

fn failure_report(check: &DocsCheck) -> String {
    format!(
        "{} of {} doc examples are wrong:\n\n{}\n\n{HOW_TO_FIX}",
        check.problems.len(),
        check.blocks_checked,
        check.problems.join("\n\n")
    )
}

#[test]
fn medium_doc_example_that_stopped_building_is_caught_before_users_copy_it() {
    let root = repository_root();
    let check = check_docs_tree(&root.join(DOCS_FOLDER_CHECKED), &root);
    assert!(
        check.blocks_checked >= MINIMUM_BLOCKS_EXPECTED_IN_REAL_DOCS,
        "found only {} ynz blocks under {}; the block finder is broken",
        check.blocks_checked,
        DOCS_FOLDER_CHECKED
    );
    assert!(
        check.blocks_checked_in_guides >= MINIMUM_BLOCKS_EXPECTED_IN_GUIDES,
        "found only {} ynz blocks under {GUIDES_FOLDER}; the guides' examples are untagged or skipped",
        check.blocks_checked_in_guides
    );
    assert!(check.problems.is_empty(), "{}", failure_report(&check));
}

#[test]
fn medium_checker_names_file_line_and_compiler_error_of_each_wrong_example() {
    let scratch = tempfile::tempdir().expect("create scratch docs folder");
    let docs_folder = scratch.path().join("docs");
    std::fs::create_dir_all(&docs_folder).expect("create docs folder");
    let page = "# Page\n\
\n\
```ynz\n\
function entrypoint() -> Nothing {\n\
  let health: Int = `full`\n\
}\n\
```\n\
\n\
```ynz error\n\
function entrypoint() -> Nothing {\n\
  let health: Int = 100\n\
}\n\
```\n\
\n\
```ynz\n\
let health = 100\n\
print(health)\n\
```\n\
\n\
```ynz excerpt\n\
import { Player } from `models/player`\n\
```\n\
\n\
```ynz sketch\n\
let health = 100\n\
```\n\
\n\
```ynz error\n\
print(missingName)\n\
```\n";
    std::fs::write(docs_folder.join("REF-sample.md"), page).expect("write page");
    let internal_folder = docs_folder.join("internal");
    std::fs::create_dir_all(&internal_folder).expect("create internal folder");
    std::fs::write(
        internal_folder.join("IMP-sketch.md"),
        "```ynz\nthis is not Yinz\n```\n",
    )
    .expect("write internal page");

    let check = check_docs_tree(&docs_folder, scratch.path());
    let report = failure_report(&check);

    assert_eq!(check.blocks_checked, 6, "{report}");
    assert_eq!(check.problems.len(), 4, "{report}");
    assert!(
        report.contains("docs/REF-sample.md:3: this ```ynz example does not build"),
        "{report}"
    );
    assert!(
        report.contains("`full`"),
        "compiler error text missing:\n{report}"
    );
    assert!(
        report.contains("docs/REF-sample.md:9: this ```ynz error example is meant to fail"),
        "{report}"
    );
    assert!(
        report.contains("docs/REF-sample.md:24: unknown marker `sketch`"),
        "{report}"
    );
    assert!(
        report.contains("docs/REF-sample.md:28: this ```ynz error example fails, but the page never shows an error or warning"),
        "{report}"
    );
    assert!(report.contains("Do not mark a block"), "{report}");
}
