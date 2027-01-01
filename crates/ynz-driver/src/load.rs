use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use ynz_diagnostics::{Diagnostic, DiagnosticBucket, SourceSpan};

/// Read a source file from disk, verify it is valid UTF-8, and return the text.
///
/// On invalid UTF-8, pushes a diagnostic and returns `None`.
pub fn load_source(path: &Path, diags: &mut DiagnosticBucket) -> Option<String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            diags.push(Diagnostic::error(
                SourceSpan::new(path.display().to_string(), 0, 0),
                format!("Could not read `{}`: {e}", path.display()),
                "Check that the file exists and you have permission to read it.",
                "The compiler needs to read your source file before it can compile it.",
            ));
            return None;
        }
    };

    match String::from_utf8(bytes.clone()) {
        Ok(s) => Some(s),
        Err(e) => {
            // Point to the first invalid byte.
            let offset = e.utf8_error().valid_up_to();
            diags.push(Diagnostic::error(
                SourceSpan::new(path.display().to_string(), offset, offset + 1),
                format!("`{}` contains bytes that are not valid UTF-8.", path.display()),
                "Save the file with UTF-8 encoding (most editors use this by default).",
                "Yinz source files must be UTF-8. \
                 Other encodings (Latin-1, Windows-1252, etc.) may look similar but will cause this error.",
            ));
            None
        }
    }
}

/// Minimal `yinz.toml` config — three fields, everything else warns.
#[allow(dead_code)]
pub struct ProjectConfig {
    pub entry: String,
    pub name: String,
    pub version: String,
}

/// Try to find the nearest `yinz.toml` by walking up the directory tree.
pub fn find_project_root(start: &Path) -> Option<PathBuf> {
    let mut dir = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        if dir.join("yinz.toml").exists() {
            return Some(dir);
        }
        if !dir.pop() {
            return None;
        }
    }
}

pub fn resolve_project_root(path: &Path) -> Option<PathBuf> {
    if path.is_dir() {
        Some(path.to_path_buf())
    } else {
        find_project_root(path)
    }
}

/// Parse `yinz.toml` (minimal subset: `entry`, `name`, `version`).
pub fn load_project_config(root: &Path, diags: &mut DiagnosticBucket) -> ProjectConfig {
    let toml_path = root.join("yinz.toml");
    let text = match std::fs::read_to_string(&toml_path) {
        Ok(t) => t,
        Err(_) => return default_config(root),
    };

    let mut entry = "entrypoint.ynz".to_string();
    let mut name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "project".to_string());
    let mut version = "0.0.0".to_string();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        // Split on `=` and match the trimmed KEY exactly, rather than
        // `strip_prefix`-ing the whole line — `line.strip_prefix("entry")` would match
        // `entrypoint_foo = "x"` and `line.strip_prefix("version")` would match
        // `versionabc = ...` as if they were the real key, silently mis-parsing any key
        // that merely starts with one of ours.
        let Some((key_part, value_part)) = line.split_once('=') else {
            // A line with no `=` at all (garbage text, a malformed entry, a typo
            // missing the `=`) used to be silently skipped here with zero signal —
            // surface it instead of dropping it on the floor, mirroring the
            // "Unknown field" warning below for the sibling malformed-input case.
            diags.push(Diagnostic::warning(
                SourceSpan::new(toml_path.display().to_string(), 0, 0),
                format!("Unrecognized line in yinz.toml: `{line}` — ignored."),
                "Fields use `key = \"value\"` — for example `entry = \"entrypoint.ynz\"`.",
                "This line has no `=`, so it isn't a recognizable `key = value` field. \
                 It's ignored rather than treated as an error, since a future Yinz version \
                 may use a different line shape here.",
            ));
            continue;
        };
        let key = key_part.trim();
        match key {
            "entry" => {
                if let Some(val) = parse_toml_string(value_part) {
                    entry = val;
                }
            }
            "name" => {
                if let Some(val) = parse_toml_string(value_part) {
                    name = val;
                }
            }
            "version" => {
                if let Some(val) = parse_toml_string(value_part) {
                    version = val;
                }
            }
            _ => {
                if !key.is_empty() {
                    diags.push(Diagnostic::warning(
                        SourceSpan::new(toml_path.display().to_string(), 0, 0),
                        format!("Unknown field `{key}` in yinz.toml — ignored."),
                        "Supported fields: `entry`, `name`, `version`.",
                        "Unknown fields are ignored for forward-compatibility with future Yinz versions.",
                    ));
                }
            }
        }
    }

    ProjectConfig {
        entry,
        name,
        version,
    }
}

/// Parse the value portion of a TOML key = "value" line.
///
/// `rest` is everything AFTER the key name — i.e. it starts with optional
/// whitespace, then `=`, then the value.  The function strips the `=` itself
/// and any surrounding whitespace before unquoting.
///
/// Returns `None` when the value is empty or the key was not present.
fn parse_toml_string(rest: &str) -> Option<String> {
    let rest = rest
        .trim_start_matches(|c: char| c.is_whitespace() || c == '=')
        .trim();

    // A lone quote character is an unterminated/malformed value (`entry = "` trims
    // down to a single `"` byte) — treat it as invalid rather than falling through to
    // the quote-strip below, where that single byte satisfies BOTH `starts_with('"')`
    // and `ends_with('"')` and `&rest[1..rest.len() - 1]` becomes the invalid byte
    // range `1..0` — a panic that presents a user's yinz.toml typo as a compiler-bug
    // ICE banner.
    if rest == "\"" || rest == "'" {
        return None;
    }

    // Strip surrounding quotes (single or double) — `rest.len() >= 2` is guaranteed
    // here (the lone-quote case above already returned), so this slice is always valid.
    let inner = if (rest.starts_with('"') && rest.ends_with('"'))
        || (rest.starts_with('\'') && rest.ends_with('\''))
    {
        &rest[1..rest.len() - 1]
    } else {
        rest
    };
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

fn default_config(root: &Path) -> ProjectConfig {
    ProjectConfig {
        entry: "entrypoint.ynz".to_string(),
        name: root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "project".to_string()),
        version: "0.0.0".to_string(),
    }
}

/// Loaded source file: path + text.
pub struct SourceEntry {
    /// Canonical file path (for diagnostics).
    pub path: PathBuf,
    /// Module path relative to project root (no `.ynz` suffix) — used for mangling.
    #[allow(dead_code)]
    pub module_path: String,
    /// Source text.
    pub text: String,
}

/// Load all `.ynz` files under the project root for a project build.
///
/// Walks from the project root (where `yinz.toml` lives). All `.ynz` files
/// are included regardless of directory structure — the spec says paths are
/// project-root-relative, no `src/` convention required.
/// Returns entries sorted by path for deterministic ordering.
pub fn load_project(root: &Path, diags: &mut DiagnosticBucket) -> Vec<SourceEntry> {
    let mut entries: Vec<SourceEntry> = Vec::new();
    for walked in walk_ynz_files(root, SymlinkPolicy::SkipSymlinks) {
        match walked {
            WalkedEntry::YnzFile(path) => {
                let module_path = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .with_extension("")
                    .to_string_lossy()
                    .replace(std::path::MAIN_SEPARATOR, "/");

                match std::fs::read_to_string(&path) {
                    Ok(text) => entries.push(SourceEntry {
                        path,
                        module_path,
                        text,
                    }),
                    Err(e) => {
                        diags.push(Diagnostic::error(
                            SourceSpan::new(path.display().to_string(), 0, 0),
                            format!("Could not read `{}`: {e}", path.display()),
                            "Check that the file exists and you have read permission.",
                            "All `.ynz` files under the project root are compiled.",
                        ));
                    }
                }
            }
            WalkedEntry::UnreadableDirectory { directory, error } => {
                diags.push(Diagnostic::error(
                    SourceSpan::new(directory.display().to_string(), 0, 0),
                    format!("Cannot read directory `{}`: {error}", directory.display()),
                    "Check that the directory exists and you have read permission.",
                    "`ynz build` walks all `.ynz` files from the project root.",
                ));
            }
            WalkedEntry::SymlinkCycle(path) => {
                diags.push(Diagnostic::error(
                    SourceSpan::new(path.display().to_string(), 0, 0),
                    format!(
                        "Symbolic-link cycle detected in project tree at `{}`.",
                        path.display()
                    ),
                    "Remove the cycle, or replace the symlink with a real directory.",
                    "Yinz walks the project tree to find `.ynz` source files. \
                     A cycle of symlinks would loop forever. \
                     The walk skips symlinks that lead back into the project.",
                ));
            }
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}

#[derive(Clone, Copy)]
pub enum SymlinkPolicy {
    SkipSymlinks,
    FollowSymlinks,
}

pub enum WalkedEntry {
    YnzFile(PathBuf),
    UnreadableDirectory {
        directory: PathBuf,
        error: std::io::Error,
    },
    SymlinkCycle(PathBuf),
}

/// Time: O(n) where n = total files in project tree. Space: O(d) where d = max directory depth.
pub fn walk_ynz_files(root: &Path, symlinks: SymlinkPolicy) -> Vec<WalkedEntry> {
    let mut found = Vec::new();
    let mut visited: HashSet<PathBuf> = HashSet::new();
    walk_directory(root, symlinks, &mut visited, &mut found);
    found
}

fn walk_directory(
    directory: &Path,
    symlinks: SymlinkPolicy,
    visited: &mut HashSet<PathBuf>,
    found: &mut Vec<WalkedEntry>,
) {
    let read_dir = match std::fs::read_dir(directory) {
        Ok(read_dir) => read_dir,
        Err(error) => {
            found.push(WalkedEntry::UnreadableDirectory {
                directory: directory.to_path_buf(),
                error,
            });
            return;
        }
    };

    for entry in read_dir.flatten() {
        let path = entry.path();
        let is_directory = match symlinks {
            SymlinkPolicy::FollowSymlinks => path.is_dir(),
            SymlinkPolicy::SkipSymlinks => {
                let Ok(meta) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if meta.file_type().is_symlink() {
                    if let Ok(canon) = std::fs::canonicalize(&path) {
                        if canon.is_dir() && !visited.insert(canon) {
                            found.push(WalkedEntry::SymlinkCycle(path));
                        }
                    }
                    continue;
                }
                if meta.is_dir() {
                    let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if !visited.insert(canon) {
                        continue;
                    }
                    true
                } else {
                    false
                }
            }
        };

        if is_directory {
            walk_directory(&path, symlinks, visited, found);
        } else if path.extension().is_some_and(|e| e == "ynz") {
            found.push(WalkedEntry::YnzFile(path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_toml(dir: &Path, contents: &str) {
        std::fs::write(dir.join("yinz.toml"), contents).expect("write yinz.toml");
    }

    // bug: a valid `yinz.toml` is not read, so `ynz` builds a project with the wrong entry, name or version | tier: Medium
    #[test]
    fn exact_keys_in_yinz_toml_are_read() {
        let dir = tempfile::tempdir().expect("tempdir");
        write_toml(
            dir.path(),
            "entry = \"main.ynz\"\nname = \"demo\"\nversion = \"1.2.3\"\n",
        );
        let mut diags = DiagnosticBucket::new();
        let cfg = load_project_config(dir.path(), &mut diags);
        assert_eq!(cfg.entry, "main.ynz");
        assert_eq!(cfg.name, "demo");
        assert_eq!(cfg.version, "1.2.3");
    }

    /// One named test per malformed-input class: the config must fall back to the defaults
    /// (and never panic) instead of mis-reading the line. `$expected_warning` is the warning
    /// the class must surface, or `None` when the fallback is silent.
    macro_rules! malformed_config_case {
        ($test_name:ident, $contents:literal, $expected_warning:expr) => {
            // bug: a malformed `yinz.toml` line panics `ynz`, or is read as a real key, instead of falling back to the defaults | tier: Medium
            #[test]
            fn $test_name() {
                let dir = tempfile::tempdir().expect("tempdir");
                write_toml(dir.path(), $contents);
                let mut diags = DiagnosticBucket::new();
                let cfg = load_project_config(dir.path(), &mut diags);
                assert_eq!(cfg.entry, "entrypoint.ynz", "entry must be the default");
                assert_eq!(cfg.version, "0.0.0", "version must be the default");
                let expected_warning: Option<&str> = $expected_warning;
                if let Some(warning_text) = expected_warning {
                    assert!(
                        diags.iter().any(|d| d.what.contains(warning_text)),
                        "expected a warning containing {warning_text:?}, got: {:?}",
                        diags.iter().map(|d| &d.what).collect::<Vec<_>>()
                    );
                }
            }
        };
    }

    // F4: an unterminated quoted value must be treated as an invalid value, not panic.
    malformed_config_case!(unterminated_double_quote_falls_back, "entry = \"\n", None);
    malformed_config_case!(unterminated_single_quote_falls_back, "entry = '\n", None);
    // F5: a key that merely starts with a real key name is not that key.
    malformed_config_case!(
        entry_prefix_key_is_not_the_entry_key,
        "entrypoint_foo = \"should-not-become-entry.ynz\"\n",
        None
    );
    malformed_config_case!(
        version_prefix_key_is_not_the_version_key,
        "versionabc = \"9.9.9\"\n",
        None
    );
    // A line with no `=` must surface a warning rather than be skipped silently.
    malformed_config_case!(
        a_line_with_no_equals_sign_warns_and_falls_back,
        "this is not a valid toml line\n",
        Some("Unrecognized line in yinz.toml")
    );
}
