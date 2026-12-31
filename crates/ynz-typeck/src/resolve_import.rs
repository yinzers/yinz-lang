/// Cross-file import resolution utilities.
///
/// Resolves `import { X } from "module"` to an actual file path and builds
/// the ExportTable for that file so the importing file's typeck can see its types.
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use ynz_ast::nodes::{ImportDecl, ImportItem, ImportKind};
use ynz_diagnostics::{Diagnostic, DiagnosticBucket, SourceSpan};
use ynz_parser::{parse_query, SourceFileRegistry};

use crate::{
    exports::{collect_exports, ExportTable},
    options_table::{collect_options, OptionsEntry},
    queries::{check_query, module_signatures_query},
    shapes::ShapeDef,
    signatures::FunctionSig,
};

/// Result of resolving a single `import { ... } from "path"` declaration.
pub struct ResolvedImport {
    /// Local name → ShapeDef for imported shapes.
    pub shapes: std::collections::HashMap<String, ShapeDef>,
    /// Shapes the imported shapes need only to be sized (`ShapeTable::layout_only`).
    pub layout_shapes: std::collections::HashMap<String, ShapeDef>,
    /// Local name → OptionsEntry for imported options types.
    pub options: std::collections::HashMap<String, OptionsEntry>,
    /// Local name → FunctionSig for imported functions.
    pub functions: std::collections::HashMap<String, FunctionSig>,
}

impl ResolvedImport {
    pub fn empty() -> Self {
        Self {
            shapes: Default::default(),
            layout_shapes: Default::default(),
            options: Default::default(),
            functions: Default::default(),
        }
    }
}

/// Resolve the file path for a module string like `"services/users"`.
///
/// Strategy:
/// 1. Walk up from `importer_path`'s directory to find `yinz.toml` → project root
/// 2. Resolve: `<project_root>/<module_str>.ynz`
/// 3. Fallback: `<importer_dir>/<module_str>.ynz` (single-file projects)
/// 4. Canonicalize via `std::fs::canonicalize` to detect case collisions on
///    case-insensitive filesystems (macOS, Windows).
///
/// Returns `None` when the module does not exist, when path segments are invalid
/// (caller must have already checked via `module_path_has_traversal_segments`), or
/// when the resolved path escapes the project root after canonicalization.
pub fn resolve_module_path(importer_path: &str, module_str: &str) -> Option<PathBuf> {
    let importer = Path::new(importer_path);
    let importer_dir = importer.parent()?;

    // Walk up to find yinz.toml.
    let project_root = find_project_root(importer_dir);

    let base = project_root.as_deref().unwrap_or(importer_dir);
    let candidate = base.join(format!("{module_str}.ynz"));

    if candidate.exists() {
        // Canonicalize to handle case-insensitive filesystem collisions.
        let canon = std::fs::canonicalize(&candidate).ok()?;

        // Layer 2: boundary check. Catches symlink-based escapes that the
        // segment check (layer 1, in resolve_imports) cannot see.
        let root_canon = std::fs::canonicalize(base).ok()?;
        if !canon.starts_with(&root_canon) {
            return None;
        }

        Some(canon)
    } else if project_root.is_some() {
        // Had a project root but file not found there — no fallback.
        None
    } else {
        // No project root — try relative to importer dir.
        let rel = importer_dir.join(format!("{module_str}.ynz"));
        if rel.exists() {
            let canon = std::fs::canonicalize(&rel).ok()?;
            let root_canon = std::fs::canonicalize(importer_dir).ok()?;
            if !canon.starts_with(&root_canon) {
                return None;
            }
            Some(canon)
        } else {
            None
        }
    }
}

/// Returns `true` when `module_str` contains any path segment that is exactly
/// `..` or `.`. Only exact-segment matches count — a directory named `dir.v2`
/// or `dir..weird` is not blocked because those segments are not literally `..`.
pub fn module_path_has_traversal_segments(module_str: &str) -> bool {
    module_str.split('/').any(|seg| seg == ".." || seg == ".")
}

pub fn module_symbol_name(file: &str) -> String {
    let path = std::fs::canonicalize(file).unwrap_or_else(|_| PathBuf::from(file));
    let project_root = path
        .parent()
        .and_then(find_project_root)
        .map(|root| std::fs::canonicalize(&root).unwrap_or(root));
    let named_from_root = project_root
        .as_deref()
        .and_then(|root| path.strip_prefix(root).ok())
        .unwrap_or_else(|| path.file_name().map_or(Path::new(file), Path::new));
    named_from_root
        .components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn find_project_root(start: &Path) -> Option<PathBuf> {
    let mut dir = start;
    loop {
        if dir.join("yinz.toml").exists() {
            return Some(dir.to_path_buf());
        }
        dir = dir.parent()?;
    }
}

/// Resolve all `import` declarations in a module, returning merged imported symbols.
///
/// Emits diagnostics for:
/// - Missing module file
/// - Symbol not exported from target
/// - Duplicate local binding
/// - Self-import
/// - Circular import (detected via `visiting` set of canonical paths)
pub fn resolve_imports(
    imports: &[&ImportDecl],
    importer_path: &str,
    db: &dyn SourceFileRegistry,
    visiting: &mut HashSet<PathBuf>,
    diags: &mut DiagnosticBucket,
) -> ResolvedImport {
    let mut result = ResolvedImport::empty();
    let mut bound_names: std::collections::HashSet<String> = Default::default();

    let importer_canonical =
        std::fs::canonicalize(importer_path).unwrap_or_else(|_| PathBuf::from(importer_path));

    for import in imports {
        let module_str = &import.source;
        let span = import.source_span.clone();

        // Layer 1: reject any segment that is exactly `..` or `.` before touching
        // the filesystem. This blocks mid-path traversal like `foo/../../etc/passwd`.
        // Only exact-segment matches are rejected — names like `dir.v2` are fine.
        if module_path_has_traversal_segments(module_str) {
            diags.push(Diagnostic::error(
                span.clone(),
                format!("Import path \"{module_str}\" contains `..` or `.` segments."),
                "Use a project-root-relative path. If you need to import from a sibling \
                 directory, use the full path from the project root (`subdir/module`), \
                 never `../sibling/module`.",
                "Yinz import paths are anchored to the project root (the directory \
                 containing `yinz.toml`). Allowing `..` would let an import escape the \
                 project boundary and could leak source from outside the project to \
                 diagnostic output.",
            ));
            continue;
        }

        // Resolve the import path. Detect the no-yinz.toml case to give a better error.
        let has_project_root = find_project_root(std::path::Path::new(importer_path)).is_some();
        let Some(resolved_path) = resolve_module_path(importer_path, module_str) else {
            if !has_project_root && module_str.contains('/') {
                // Cross-directory import with no project root — the most common cause.
                diags.push(Diagnostic::error(
                    span.clone(),
                    format!("Module \"{module_str}\" not found — no `yinz.toml` in any parent directory."),
                    "Add a `yinz.toml` at your project root so the compiler knows where to look. Single-file imports work without it; cross-directory imports need it.",
                    "Cross-directory imports use paths relative to the `yinz.toml` location. Same-directory imports work without one.",
                ));
            } else {
                diags.push(Diagnostic::error(
                    span.clone(),
                    format!("Module \"{module_str}\" not found."),
                    format!("Check that `{module_str}.ynz` exists at the project root. Paths are project-root-relative without the `.ynz` suffix."),
                    "Import paths point to `.ynz` files relative to the `yinz.toml` location.",
                ));
            }
            continue;
        };

        // Self-import check.
        if resolved_path == importer_canonical {
            diags.push(Diagnostic::error(
                span.clone(),
                "A file cannot import from itself.",
                "Remove this import, or move the shared types to a separate file.",
                "Self-imports create a circular dependency with no resolution.",
            ));
            continue;
        }

        // Circular import detection.
        if visiting.contains(&resolved_path) {
            diags.push(Diagnostic::error(
                span.clone(),
                format!("Circular import detected: \"{module_str}\" is already being imported in this chain."),
                "Restructure the modules so neither imports the other, or move the shared types to a third file that both can import.",
                "Circular imports make compilation order undefined. Extract shared types to break the cycle.",
            ));
            continue;
        }

        // Get or build the ExportTable for the imported file using the same db.
        let export_table =
            load_export_table(db, &resolved_path, module_str, &span, visiting, diags);

        for (name, def) in &export_table.layout_shapes {
            match result.layout_shapes.get(name) {
                Some(earlier) if earlier != def => {
                    diags.push(union_variant_name_clash(name, span.clone()));
                }
                Some(_) => {}
                None => {
                    result.layout_shapes.insert(name.clone(), def.clone());
                }
            }
        }

        // Resolve named vs namespace imports.
        match &import.kind {
            ImportKind::Named(items) => {
                for item in items {
                    bind_named_import(
                        item,
                        &export_table,
                        module_str,
                        &mut bound_names,
                        &mut result,
                        diags,
                    );
                }
            }
            ImportKind::Namespace {
                local_name,
                local_name_span,
            } => {
                let local = local_name;
                if !bound_names.insert(local.clone()) {
                    diags.push(Diagnostic::error(
                        local_name_span.clone(),
                        format!("Import name `{local}` is already bound by a previous import."),
                        "Use a different local name with `import ns as otherName from `...``",
                        "Each imported name must be unique in the local scope.",
                    ));
                }
                // Store namespace imports — all exports are accessible via the namespace.
                // For typechecking purposes, we make all exported types directly available.
                for (name, def) in &export_table.shapes {
                    result.shapes.insert(format!("{local}.{name}"), def.clone());
                }
                for (name, entry) in &export_table.options {
                    result
                        .options
                        .insert(format!("{local}.{name}"), entry.clone());
                }
                for (name, sig) in &export_table.functions {
                    result
                        .functions
                        .insert(format!("{local}.{name}"), sig.clone());
                }
            }
        }
    }

    result
}

fn bind_named_import(
    item: &ImportItem,
    export_table: &ExportTable,
    module_str: &str,
    bound_names: &mut std::collections::HashSet<String>,
    result: &mut ResolvedImport,
    diags: &mut DiagnosticBucket,
) {
    let exported = &item.exported_name;
    let local = &item.local_name;
    let span = item.exported_name_span.clone();

    // Check symbol exists in export table.
    let found_shape = export_table.shapes.get(exported);
    let found_options = export_table.options.get(exported);
    let found_fn = export_table.functions.get(exported);

    if found_shape.is_none() && found_options.is_none() && found_fn.is_none() {
        let mut exported_names: Vec<&str> = export_table
            .shapes
            .keys()
            .chain(export_table.options.keys())
            .chain(export_table.functions.keys())
            .map(|s| s.as_str())
            .collect();
        exported_names.sort();
        let names_list = if exported_names.is_empty() {
            "nothing is exported from this module".to_string()
        } else {
            format!("Exported names: {}", exported_names.join(", "))
        };
        diags.push(Diagnostic::error(
            span,
            format!("`{exported}` is not exported from \"{module_str}\"."),
            format!("Check the name and add `export` before the declaration in {module_str}.ynz. {names_list}."),
            "Only declarations prefixed with `export` are visible to other files.",
        ));
        return;
    }

    // Check duplicate local binding.
    if !bound_names.insert(local.clone()) {
        diags.push(Diagnostic::error(
            span,
            format!("Import name `{local}` is already bound by a previous import."),
            format!(
                "Use a different local name: `import {{ {exported} as otherName }} from `...``"
            ),
            "Each imported name must be unique in the local scope.",
        ));
        return;
    }

    // Bind the symbol.
    if let Some(def) = found_shape {
        result.shapes.insert(local.clone(), def.clone());
    }
    if let Some(entry) = found_options {
        result.options.insert(local.clone(), entry.clone());
    }
    if let Some(sig) = found_fn {
        let mut bound_sig = sig.clone();
        // When the caller renames the import (`import { getValue as fetchVal }`), record
        // the original exported symbol name so codegen can declare the correct LLVM
        // external reference. Without this, the importer module declares `fetchVal` as
        // an external LLVM function, but the exporting module compiled and exported
        // `getValue` — the linker finds no definition for `fetchVal` and fails.
        if local != exported {
            bound_sig.original_name = Some(exported.clone());
        }
        result.functions.insert(local.clone(), bound_sig);
    }
}

/// Load (or build) the ExportTable for a file at `resolved_path`.
///
/// Looks up the SourceFile via `db.source_by_path` so salsa tracks the
/// cross-file dependency and uses the exact in-memory text (not stale disk
/// content). Files not registered in the project (single-file mode) return an
/// error diagnostic — cross-file imports require a `yinz.toml` project.
///
/// Uses the memoized `module_signatures_query` for shapes and signatures so
/// salsa can skip re-running those passes on unchanged imported files.
fn load_export_table(
    db: &dyn SourceFileRegistry,
    resolved_path: &Path,
    module_str: &str,
    span: &SourceSpan,
    visiting: &mut HashSet<PathBuf>,
    diags: &mut DiagnosticBucket,
) -> ExportTable {
    let path_str = resolved_path.display().to_string();

    // Look up the SourceFile from the salsa registry. The driver registers all
    // project files before any query runs, so every valid import is present here.
    // Files missing from the registry were not part of the project load —
    // single-file mode cannot import across files.
    let sf = match db.source_by_path(&path_str) {
        Some(sf) => sf,
        None => {
            diags.push(Diagnostic::error(
                span.clone(),
                format!("Module \"{module_str}\" was not registered in the project."),
                "Check that the file exists under your project root and that `yinz.toml` is present.",
                "Yinz only resolves imports inside projects (a directory with `yinz.toml`). \
                 Compiling a single file with `ynz build foo.ynz` has no project context — \
                 add a `yinz.toml` and put your files under that directory if you need imports.",
            ));
            return ExportTable::empty();
        }
    };

    // Mark as visiting to detect circular imports in recursive calls.
    visiting.insert(resolved_path.to_path_buf());

    // Parse the importee FIRST (before module_signatures_query) so we can detect
    // circular imports before salsa enters a dependency cycle. module_signatures_query
    // recursively resolves imports — if the importee imports back a file already in
    // `visiting`, salsa would panic with an unhandled dependency cycle. Checking the
    // import declarations here lets us emit a clean error and return early.
    let parse = parse_query(db, sf);

    // Propagate parse errors as a summary diagnostic rather than re-emitting
    // every individual error under the importer's path.
    let parse_errors: Vec<_> = parse
        .diagnostics
        .iter()
        .filter(|d| d.severity == ynz_diagnostics::Severity::Error)
        .collect();
    if !parse_errors.is_empty() {
        diags.push(Diagnostic::error(
            span.clone(),
            format!("Module \"{module_str}\" has parse errors — fix those first."),
            format!("Run `ynz build {module_str}.ynz` to see the errors in that file."),
            "The compiler cannot resolve exports from a file with parse errors.",
        ));
        visiting.remove(resolved_path);
        return ExportTable::empty();
    }

    // Scan the importee's import declarations for any path that is already in the
    // visiting set. A match means this import chain would form a cycle: A imports B
    // and B (directly or transitively) imports A. Salsa cannot resolve such a cycle
    // because module_signatures_query is tracked — the second call on an in-progress
    // query panics. Detect it here and emit a clean diagnostic.
    for item in &parse.module.items {
        let ynz_ast::nodes::Item::ImportDecl(decl) = item else {
            continue;
        };
        let resolved_path_str = resolved_path.display().to_string();
        let back_path = match resolve_module_path(&resolved_path_str, &decl.source) {
            Some(p) => p,
            None => continue,
        };
        if visiting.contains(&back_path) {
            diags.push(Diagnostic::error(
                span.clone(),
                format!(
                    "Circular import: \"{module_str}\" imports back into the current module chain."
                ),
                "Move the shared definitions to a third file that both modules can import \
                 without creating a cycle.",
                "Circular imports create an unresolvable dependency order — the compiler \
                 cannot determine which module to compile first. Extract the shared types, \
                 functions, or shapes into a new file and import that file from both modules.",
            ));
            visiting.remove(resolved_path);
            return ExportTable::empty();
        }
    }

    // Use the salsa-memoized signature query — shapes and function signatures
    // are computed once and cached; salsa re-runs only when the source changes.
    let sig_output = module_signatures_query(db, sf);

    // OptionsTable isn't part of SignatureOutput, so we collect it inline here.
    // This pass is uncached; the shape/sig tables above are memoized via the
    // tracked query, so this is the only repeated work for cross-file imports.
    let mut dummy_diags = DiagnosticBucket::new();
    let options_table = collect_options(&parse.module, &mut dummy_diags);

    visiting.remove(resolved_path);

    // Build the export table using the pre-analysis sig_table for shape and options
    // resolution, then overwrite the `suspends` flag on each exported function with
    // the result from check_query. check_query runs the may-block fixpoint and
    // populates `suspends_set` — that is the authoritative per-file suspension
    // analysis. The sig_table from module_signatures_query always has suspends=false
    // (the analysis runs later in check_query), so without this correction every
    // imported function would appear non-suspending regardless of its body.
    //
    // Calling check_query here creates a salsa dependency: the importer's
    // module_signatures_query re-runs whenever the importee's check_query result
    // changes (e.g., the importee gains or loses a sleep call). That is the
    // correct incremental behaviour — if A's slow() gains a sleep, B's
    // module_signatures_query must re-run to see the updated suspends=true.
    let check_out = check_query(db, sf);
    let mut export_table = collect_exports(
        &parse.module,
        &sig_output.shape_table,
        &options_table,
        &sig_output.sig_table,
    );
    // Set the `suspends` flag on each exported function using the authoritative
    // may-block fixpoint result from check_query. The sig_table from
    // module_signatures_query always has suspends=false (the analysis runs later in
    // check_query), so without this correction every imported function would appear
    // non-suspending regardless of its body.
    for (name, sig) in export_table.functions.iter_mut() {
        sig.suspends = check_out.suspends_set.contains(name.as_str());
        // Same correction for the worth-it proxy: the pre-analysis sig_table always
        // has does_real_work=false (the fixpoint runs later in check_query), so set
        // it from the authoritative result. Without this, an imported loop/recursion
        // callee would appear trivial and the importer would never parallelize calls
        // to it (v0.3-M3d cross-module worth-it propagation).
        sig.does_real_work = check_out.does_real_work_set.contains(name.as_str());
        // The places the body writes through its parameters, for the importer's loops
        // (`walked_place`): the pre-analysis sig_table carries none.
        sig.written_param_places = check_out
            .written_param_places
            .get(name.as_str())
            .cloned()
            .unwrap_or_default();
        sig.removed_param_places = check_out
            .removed_param_places
            .get(name.as_str())
            .cloned()
            .unwrap_or_default();
    }
    export_table
}

/// The refusal for a shape name that means two different shapes in one module while one of them
/// sizes an imported shape's union field (`ShapeTable::layout_only`). The field keeps its variants
/// inline, sized by the declaring module's shape of that name; sized here by another shape, the
/// two modules would disagree on the slot and a store would write past it. `span` is where the
/// second meaning comes in (the importer's own shape, or the second import).
pub fn union_variant_name_clash(name: &str, span: SourceSpan) -> Diagnostic {
    Diagnostic::error(
        span,
        format!(
            "Two different shapes are named `{name}` here, and an imported shape keeps one of \
             them inside a union field."
        ),
        format!(
            "Rename one of the `{name}` shapes, or import `{name}` from the module that declares \
             the union field so the name means that one shape."
        ),
        format!(
            "A union field holds its variant inline, sized by the `{name}` of the module that \
             declares the field. If `{name}` meant another shape here, this module would size \
             the same field differently, and a store into it would write past its end."
        ),
    )
}
