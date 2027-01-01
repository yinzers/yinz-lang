use std::process::ExitCode;

use ynz_pascalcase_codemod::run::{run_command_line, Tool};

mod union_pipes;

const USAGE: &str = "\
union-codemod: rewrite `|` between the variants of a union type, and in `is A | B` lists, to
`or`, only where the parser reads a union. `|` between numbers stays. Safe to run twice.

usage: union-codemod [--dry-run] [--lenient] [--mode ynz|markdown|rust] <file-or-directory>...

  A file is processed by its extension (.ynz/.formatted, .md, .rs).
  A directory is searched recursively for files of --mode (default: ynz); .git, .claude,
  target, node_modules, marketing and this tool's own crate are never entered.
  --dry-run    count rewrites, write nothing
  --lenient    (ynz mode) also rewrite files that have other parse errors (error fixtures)
  --mode markdown  rewrite fenced ynz/yinz blocks that parse as a whole file; a block opened as
               ```ynz error is left alone
  --mode rust  rewrite string literals that parse as a whole Yinz file

  Files with parse errors are listed and left untouched.";

const DIRECTORIES_NEVER_ENTERED: &[&str] = &[
    ".git",
    ".claude",
    "target",
    "node_modules",
    "marketing",
    "ynz-pascalcase-codemod",
];

const FILES_NEVER_REWRITTEN: &[&str] = &[
    "crates/ynz-lsp/tests/union_pipe_quick_fix.rs",
    "crates/ynz-parser/tests/union_or_syntax.rs",
];

fn main() -> ExitCode {
    let tool = Tool {
        rewriter: &union_pipes::UnionPipes,
        directories_never_entered: DIRECTORIES_NEVER_ENTERED,
        files_never_rewritten: FILES_NEVER_REWRITTEN,
    };
    run_command_line(USAGE, &tool, false)
}
