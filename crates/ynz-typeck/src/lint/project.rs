use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use ynz_ast::nodes::{ImportKind, Item};
use ynz_diagnostics::{Diagnostic, SourceSpan};
use ynz_parser::{parse_query, ProjectFiles, SourceFile, SourceFileRegistry};

use super::{references::names_in_signature_of, report::rule_diagnostic};
use crate::resolve_import::{module_path_has_traversal_segments, resolve_module_path};

const UNUSED_EXPORTS: &str = "unused-exports";
const EXPORT_KEYWORD: &str = "export";
const BASE_KEYWORD: &str = "base";
const ENTRYPOINT: &str = "entrypoint";

pub const PROJECT_LINT_RULES: [&str; 1] = [UNUSED_EXPORTS];

struct ExportedItem {
    name: String,
    keyword_span: SourceSpan,
    names_in_signature: Vec<String>,
}

#[derive(Default)]
struct UsesOfFile {
    names_imported: HashSet<String>,
    imported_as_namespace: bool,
}

#[salsa::tracked]
pub fn project_lint_query(
    db: &dyn SourceFileRegistry,
    project: ProjectFiles,
) -> Arc<Vec<Diagnostic>> {
    let files = project.files(db);
    let mut diagnostics = Vec::new();
    if declares_entrypoint(db, &files) {
        diagnostics.extend(unused_exports(db, &files));
    }
    Arc::new(diagnostics)
}

fn declares_entrypoint(db: &dyn SourceFileRegistry, files: &[SourceFile]) -> bool {
    files.iter().any(|file| {
        parse_query(db, *file)
            .module
            .items
            .iter()
            .any(|item| matches!(item, Item::Function(function) if function.name == ENTRYPOINT))
    })
}

fn unused_exports(db: &dyn SourceFileRegistry, files: &[SourceFile]) -> Vec<Diagnostic> {
    let index_of_path: HashMap<PathBuf, usize> = files
        .iter()
        .enumerate()
        .filter_map(|(index, file)| {
            let path = file.path(db);
            let canonical = std::fs::canonicalize(&path).ok()?;
            Some((canonical, index))
        })
        .collect();
    let mut uses: Vec<UsesOfFile> = files.iter().map(|_| UsesOfFile::default()).collect();
    for (importer_index, importer) in files.iter().enumerate() {
        let importer_path = importer.path(db);
        for item in &parse_query(db, *importer).module.items {
            let (source, names, namespace) = match item {
                Item::ImportDecl(import) => match &import.kind {
                    ImportKind::Named(items) => (
                        &import.source,
                        items
                            .iter()
                            .map(|item| item.exported_name.clone())
                            .collect(),
                        false,
                    ),
                    ImportKind::Namespace { .. } => (&import.source, Vec::new(), true),
                },
                Item::ReExport(re_export) => (
                    &re_export.source,
                    re_export
                        .items
                        .iter()
                        .map(|item| item.name.clone())
                        .collect(),
                    false,
                ),
                _ => continue,
            };
            if module_path_has_traversal_segments(source) {
                continue;
            }
            let Some(target_index) = resolve_module_path(&importer_path, source)
                .and_then(|resolved| index_of_path.get(&resolved).copied())
            else {
                continue;
            };
            if target_index == importer_index {
                continue;
            }
            uses[target_index].names_imported.extend(names);
            uses[target_index].imported_as_namespace |= namespace;
        }
    }
    let mut diagnostics = Vec::new();
    for (file_index, file) in files.iter().enumerate() {
        let source_text = file.text(db);
        let exported = exported_items_of(db, *file, &source_text);
        let used = used_exports(&exported, &uses[file_index]);
        for item in exported.iter().filter(|item| !used.contains(&item.name)) {
            let vars = HashMap::from([("name", item.name.as_str())]);
            diagnostics.push(rule_diagnostic(UNUSED_EXPORTS, &item.keyword_span, &vars));
        }
    }
    diagnostics
}

fn exported_items_of(
    db: &dyn SourceFileRegistry,
    file: SourceFile,
    source_text: &str,
) -> Vec<ExportedItem> {
    parse_query(db, file)
        .module
        .items
        .iter()
        .filter_map(|item| {
            let (name, declaration_span) = match item {
                Item::Function(function) if function.is_exported => {
                    (&function.name, &function.span)
                }
                Item::ShapeDecl(shape) if shape.is_exported && shape.alias_ty.is_none() => {
                    (&shape.name, &shape.span)
                }
                Item::OptionsDecl(options) if options.is_exported => (&options.name, &options.span),
                _ => return None,
            };
            if name == ENTRYPOINT {
                return None;
            }
            Some(ExportedItem {
                name: name.clone(),
                keyword_span: export_keyword_span(source_text, declaration_span)?,
                names_in_signature: names_in_signature_of(item),
            })
        })
        .collect()
}

fn export_keyword_span(source_text: &str, declaration_span: &SourceSpan) -> Option<SourceSpan> {
    let before_declaration = source_text.get(..declaration_span.start)?.trim_end();
    let before_base = before_declaration
        .strip_suffix(BASE_KEYWORD)
        .map_or(before_declaration, str::trim_end);
    let keyword_start = before_base.strip_suffix(EXPORT_KEYWORD)?.len();
    Some(SourceSpan {
        start: keyword_start,
        end: keyword_start + EXPORT_KEYWORD.len(),
        ..declaration_span.clone()
    })
}

fn used_exports(exported: &[ExportedItem], uses: &UsesOfFile) -> HashSet<String> {
    let mut used: HashSet<String> = exported
        .iter()
        .filter(|item| uses.imported_as_namespace || uses.names_imported.contains(&item.name))
        .map(|item| item.name.clone())
        .collect();
    loop {
        let named_by_used: Vec<String> = exported
            .iter()
            .filter(|item| used.contains(&item.name))
            .flat_map(|item| item.names_in_signature.iter().cloned())
            .filter(|name| exported.iter().any(|item| &item.name == name))
            .filter(|name| !used.contains(name))
            .collect();
        if named_by_used.is_empty() {
            return used;
        }
        used.extend(named_by_used);
    }
}
