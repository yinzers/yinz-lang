//! `pascalcase-codemod`: renames the old lowercase built-in type names (`int`, `map`, `channel`,
//! ...) to PascalCase (`Int`, `Map`, `Channel`), only where the parser reads them as types.
//!
//! Modes (by file extension, or `--mode` when a directory is given):
//! - ynz:      `.ynz` and `.formatted` files
//! - markdown: `.md`, fenced blocks tagged `ynz` / `yinz`
//! - rust:     `.rs`, string literals whose content is a complete Yinz source file
//!
//! Run it on any checkout: `cargo run -p ynz-pascalcase-codemod -- --help`.

use std::path::PathBuf;
use std::process::ExitCode;

use ynz_pascalcase_codemod::run::{run_tool, Mode, Options, Tool};
use ynz_pascalcase_codemod::yinz_source::OldBuiltinNames;

const USAGE: &str = "\
pascalcase-codemod: rename old lowercase built-in type names (int, map, channel, ...) to
PascalCase (Int, Map, Channel), only where the parser reads a type. Safe to run twice.

usage: pascalcase-codemod [--dry-run] [--leftovers] [--lenient] [--mode ynz|markdown|rust] <file-or-directory>...

  A file is processed by its extension (.ynz/.formatted, .md, .rs).
  A directory is searched recursively for files of --mode (default: ynz); .git, .claude,
  target, node_modules, marketing and this tool's own crate are never entered, and two test
  files that hold old spellings on purpose are never rewritten (builtin_type_names.rs,
  old_builtin_type_name_quick_fix.rs).
  --dry-run    count renames, write nothing
  --leftovers  (ynz mode) also list every old built-in spelling that was NOT renamed, with
               the neighbouring tokens, for spot-checking
  --lenient    (ynz mode) also rename files that have parse errors (error fixtures): the type
               positions the parser read before and after each error are renamed and the file is
               marked LENIENT. Limit: a file the parser cannot read at all (a banned `type` or
               `fn` declaration) keeps its old spellings; fix those by hand.
  --mode markdown  rewrite fenced ynz/yinz blocks that parse as a whole file; snippet blocks
               (a bare `let`) are listed as unparseable and left alone
               a block opened as ```ynz error is a deliberate wrong-spelling example and is left alone
  --mode rust  rewrite string literals that parse as a whole Yinz file; fragments, format!
               templates and expected-diagnostic text are skipped, byte strings are never touched

  Files with parse errors are listed and left untouched. Comments and strings in .ynz files
  are never renamed.";

/// `ynz-pascalcase-codemod` is skipped because its tests hold old spellings on purpose.
const DIRECTORIES_NEVER_ENTERED: &[&str] = &[
    ".git",
    ".claude",
    "target",
    "node_modules",
    "marketing",
    "ynz-pascalcase-codemod",
];

/// Repo-relative files never rewritten, for the same reason as `ynz-pascalcase-codemod` above:
/// their tests hold old spellings on purpose.
const FILES_NEVER_REWRITTEN: &[&str] = &[
    "crates/ynz-typeck/tests/builtin_type_names.rs",
    "crates/ynz-lsp/tests/old_builtin_type_name_quick_fix.rs",
];

fn main() -> ExitCode {
    let mut dry_run = false;
    let mut show_leftovers = false;
    let mut lenient = false;
    let mut directory_mode = Mode::Ynz;
    let mut roots: Vec<PathBuf> = Vec::new();

    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--dry-run" => dry_run = true,
            "--leftovers" => show_leftovers = true,
            "--lenient" => lenient = true,
            "--mode" => {
                directory_mode = match arguments.next().as_deref() {
                    Some("ynz") => Mode::Ynz,
                    Some("markdown" | "md") => Mode::Markdown,
                    Some("rust" | "rs") => Mode::Rust,
                    other => {
                        eprintln!("--mode needs ynz, markdown or rust, got {other:?}\n{USAGE}");
                        return ExitCode::from(2);
                    }
                };
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            flag if flag.starts_with("--") => {
                eprintln!("unknown flag {flag}\n{USAGE}");
                return ExitCode::from(2);
            }
            path => roots.push(PathBuf::from(path)),
        }
    }
    if roots.is_empty() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }

    let options = Options {
        dry_run,
        show_leftovers,
        lenient,
    };
    let tool = Tool {
        rewriter: &OldBuiltinNames,
        directories_never_entered: DIRECTORIES_NEVER_ENTERED,
        files_never_rewritten: FILES_NEVER_REWRITTEN,
    };
    run_tool(&tool, &options, directory_mode, &roots)
}
