use std::collections::BTreeSet;
use std::path::PathBuf;

const DECLARATION_CONTEXTS: &[&str] =
    &["declare_fn(", "add_function(", "get_function(", "name_for("];

fn crates_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_files_in(directory: PathBuf) -> Vec<(PathBuf, String)> {
    let entries = std::fs::read_dir(&directory)
        .unwrap_or_else(|error| panic!("cannot list {}: {error}", directory.display()));
    let mut files: Vec<(PathBuf, String)> = entries
        .map(|entry| entry.expect("directory entry is readable").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "rs"))
        .map(|path| {
            let text = std::fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("cannot read {}: {error}", path.display()));
            (path, text)
        })
        .collect();
    files.sort();
    files
}

fn quoted_symbol_names(source: &str) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut search_from = 0;
    while let Some(offset) = source[search_from..].find("\"ynz_") {
        let name_start = search_from + offset + 1;
        let Some(name_length) = source[name_start..].find('"') else {
            break;
        };
        let name = &source[name_start..name_start + name_length];
        if name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            found.push((name_start, name.to_string()));
        }
        search_from = name_start + name_length + 1;
    }
    found
}

fn text_before_name_without_whitespace(source: &str, name_start: usize) -> String {
    let characters_before: Vec<char> = source[..name_start - 1].chars().collect();
    let window_start = characters_before.len().saturating_sub(80);
    characters_before[window_start..]
        .iter()
        .filter(|character| !character.is_whitespace())
        .collect()
}

fn is_declaration_site(source: &str, name_start: usize) -> bool {
    let before = text_before_name_without_whitespace(source, name_start);
    let Some((context_end, _)) = DECLARATION_CONTEXTS
        .iter()
        .filter_map(|context| {
            before
                .rfind(context)
                .map(|position| (position + context.len(), context))
        })
        .max_by_key(|(context_end, _)| *context_end)
    else {
        return false;
    };
    let after_context = &before[context_end..];
    let module_argument_only = after_context.ends_with(',')
        && after_context.matches(',').count() == 1
        && !after_context.contains('"');
    let release_name_after_development_name = after_context.starts_with('"')
        && after_context.ends_with("\",")
        && after_context.matches('"').count() == 2;
    after_context.is_empty() || module_argument_only || release_name_after_development_name
}

fn symbols_codegen_declares() -> BTreeSet<String> {
    rust_files_in(crates_dir().join("ynz-codegen/src"))
        .iter()
        .flat_map(|(_, source)| {
            quoted_symbol_names(source)
                .into_iter()
                .filter(|(name_start, _)| is_declaration_site(source, *name_start))
                .map(|(_, name)| name)
        })
        .collect()
}

fn symbols_runtime_defines() -> BTreeSet<String> {
    let mut defined = BTreeSet::new();
    for (_, source) in rust_files_in(crates_dir().join("ynz-runtime/src")) {
        let lines: Vec<&str> = source.lines().collect();
        for (line_number, line) in lines.iter().enumerate() {
            let Some(after_fn) = line.split("fn ynz_").nth(1) else {
                continue;
            };
            if !line.contains("extern \"C") {
                continue;
            }
            let attributes_above = lines[..line_number]
                .iter()
                .rev()
                .take_while(|above| {
                    let trimmed = above.trim_start();
                    trimmed.starts_with("#[") || trimmed.starts_with("///")
                })
                .any(|above| above.contains("no_mangle"));
            if attributes_above {
                let name_end = after_fn
                    .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
                    .unwrap_or(after_fn.len());
                defined.insert(format!("ynz_{}", &after_fn[..name_end]));
            }
        }
    }
    defined
}

#[test]
fn medium_codegen_declares_a_runtime_symbol_ynz_runtime_never_defines_so_the_program_fails_to_link()
{
    let declared = symbols_codegen_declares();
    let defined = symbols_runtime_defines();

    for sentinel in [
        "ynz_alloc",
        "ynz_decimal_from_float",
        "ynz_array_release_contents",
    ] {
        assert!(
            declared.contains(sentinel) && defined.contains(sentinel),
            "the symbol scan no longer sees `{sentinel}` (declared: {}, defined: {}). Fix the \
             scan in this file so it reads codegen's declarations and the runtime's \
             `#[no_mangle] extern \"C\"` definitions again; an empty scan passes every symbol.",
            declared.contains(sentinel),
            defined.contains(sentinel),
        );
    }

    let missing: Vec<&String> = declared.difference(&defined).collect();
    assert!(
        missing.is_empty(),
        "codegen declares runtime function(s) that ynz-runtime never defines, so any program that \
         calls one fails to link: {missing:?}. Fix the root cause: define each symbol in \
         crates/ynz-runtime as a `#[no_mangle] extern \"C\"` function with the signature codegen \
         declares, or, if codegen no longer needs it, remove its declaration from \
         crates/ynz-codegen. Do not add an exception list, skip this test, or rename the symbol \
         in the scan to make it pass.",
    );
}
