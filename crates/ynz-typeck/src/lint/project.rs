use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

use ynz_ast::nodes::{
    ConstDecl, FunctionDecl, ImportKind, Item, OptionsDecl, ReExport, ShapeDecl, Type,
};
use ynz_diagnostics::{Diagnostic, SourceSpan};
use ynz_parser::{parse_query, ProjectFiles, SourceFile, SourceFileRegistry};

use super::{
    references::{names_in_type, ReferenceIndex},
    report::rule_diagnostic,
};
use crate::{
    queries::check_query,
    resolve_import::{module_path_has_traversal_segments, resolve_module_path},
};

pub const UNUSED_EXPORTS: &str = "unused-exports";
pub const PROJECT_LINT_RULES: [&str; 1] = [UNUSED_EXPORTS];

const PROGRAM_ENTRY_FUNCTION: &str = "entrypoint";
const EXPORT_KEYWORD: &str = "export";
const BASE_KEYWORD: &str = "base";
const CONSTANT_KIND_WORD: &str = "constant";
const IMPORT_ELSEWHERE_ADVICE: &str = "import it in the file that should use it";
const ONLY_EXPORT_NOTE: &str = " If this is all the file shares, delete the file: a file with no `export` and no `import` builds only if it has its own `entrypoint`.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportFact {
    name: String,
    kind_word: &'static str,
    export_keyword_span: SourceSpan,
    names_in_signature: Vec<String>,
    reachable_without_import: bool,
    used_in_own_file: bool,
}

impl ExportFact {
    fn is_constant_its_own_file_reads(&self) -> bool {
        self.kind_word == CONSTANT_KIND_WORD && self.used_in_own_file
    }

    fn advice(&self) -> String {
        let name = &self.name;
        if self.kind_word == CONSTANT_KIND_WORD {
            format!(
                "Delete `{name}`. Removing `export` instead would not build: a constant at the top of a file must be written with `export`, and another file cannot import a constant yet."
            )
        } else if self.used_in_own_file {
            format!(
                "Remove the word `export` before `{name}` so only this file can use it, or {IMPORT_ELSEWHERE_ADVICE}."
            )
        } else {
            format!(
                "Delete `{name}`, or {IMPORT_ELSEWHERE_ADVICE}. Removing `export` instead would only trade this warning for another, because nothing in this file uses `{name}` either."
            )
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ModuleUse {
    Names(Vec<String>),
    Namespace,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ModuleReference {
    source: String,
    usage: ModuleUse,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectFacts {
    path: String,
    has_errors: bool,
    declares_entrypoint: bool,
    has_imports: bool,
    exports: Vec<ExportFact>,
    module_references: Vec<ModuleReference>,
}

#[salsa::tracked(lru = 64)]
pub fn project_facts_query(db: &dyn SourceFileRegistry, source: SourceFile) -> Arc<ProjectFacts> {
    let path = source.path(db);
    let check = check_query(db, source);
    if check.diagnostics.has_errors() {
        return Arc::new(ProjectFacts {
            path,
            has_errors: true,
            declares_entrypoint: false,
            has_imports: false,
            exports: Vec::new(),
            module_references: Vec::new(),
        });
    }
    let parse = parse_query(db, source);
    let source_text = source.text(db);
    let own_file_references = ReferenceIndex::build(&parse.module);
    let contract_method_names: HashSet<&str> = check
        .contract_methods
        .values()
        .flatten()
        .map(String::as_str)
        .collect();

    let mut exports = Vec::new();
    let mut module_references = Vec::new();
    let mut declares_entrypoint = false;
    for item in &parse.module.items {
        match item {
            Item::Function(function) => {
                declares_entrypoint |= function.name == PROGRAM_ENTRY_FUNCTION;
                if function.is_exported {
                    exports.push(function_export(
                        function,
                        &source_text,
                        contract_method_names.contains(function.name.as_str()),
                        &own_file_references,
                    ));
                }
            }
            Item::ShapeDecl(shape) if shape.is_exported => {
                exports.push(shape_export(shape, &source_text, &own_file_references));
            }
            Item::OptionsDecl(options) if options.is_exported => {
                exports.push(options_export(options, &source_text, &own_file_references));
            }
            Item::ConstDecl(constant) if constant.is_exported => {
                exports.push(constant_export(
                    constant,
                    &source_text,
                    &own_file_references,
                ));
            }
            Item::ImportDecl(import) => {
                let usage = match &import.kind {
                    ImportKind::Named(imported) => ModuleUse::Names(
                        imported
                            .iter()
                            .map(|name| name.exported_name.clone())
                            .collect(),
                    ),
                    ImportKind::Namespace { .. } => ModuleUse::Namespace,
                };
                module_references.push(ModuleReference {
                    source: import.source.clone(),
                    usage,
                });
            }
            Item::ReExport(re_export) => {
                module_references.push(re_export_reference(re_export));
            }
            Item::ShapeDecl(_) | Item::OptionsDecl(_) | Item::ConstDecl(_) => {}
        }
    }
    Arc::new(ProjectFacts {
        path,
        has_errors: false,
        declares_entrypoint,
        has_imports: !module_references.is_empty(),
        exports,
        module_references,
    })
}

fn re_export_reference(re_export: &ReExport) -> ModuleReference {
    ModuleReference {
        source: re_export.source.clone(),
        usage: ModuleUse::Names(
            re_export
                .items
                .iter()
                .map(|item| item.name.clone())
                .collect(),
        ),
    }
}

fn export_keyword_span(source_text: &str, declaration_span: &SourceSpan) -> SourceSpan {
    let before_declaration = source_text[..declaration_span.start].trim_end();
    let before_base = before_declaration
        .strip_suffix(BASE_KEYWORD)
        .map_or(before_declaration, str::trim_end);
    let start = before_base
        .strip_suffix(EXPORT_KEYWORD)
        .map_or(declaration_span.start, |before_export| before_export.len());
    SourceSpan::new(
        declaration_span.file.clone(),
        start,
        start + EXPORT_KEYWORD.len(),
    )
}

fn type_names<'a>(types: impl IntoIterator<Item = &'a Type>) -> Vec<String> {
    types.into_iter().flat_map(names_in_type).collect()
}

fn function_export(
    function: &FunctionDecl,
    source_text: &str,
    is_contract_method: bool,
    own_file_references: &ReferenceIndex,
) -> ExportFact {
    let constraint_names = function
        .generics
        .iter()
        .flat_map(|generic| generic.constraints.iter().map(|(name, _)| name.clone()));
    let names_in_signature = type_names(
        function
            .params
            .iter()
            .map(|param| &param.ty)
            .chain([&function.return_type]),
    )
    .into_iter()
    .chain(constraint_names)
    .collect();
    ExportFact {
        name: function.name.clone(),
        kind_word: "function",
        export_keyword_span: export_keyword_span(source_text, &function.span),
        names_in_signature,
        reachable_without_import: is_contract_method || function.name == PROGRAM_ENTRY_FUNCTION,
        used_in_own_file: own_file_references.is_value_used(&function.name),
    }
}

fn shape_export(
    shape: &ShapeDecl,
    source_text: &str,
    own_file_references: &ReferenceIndex,
) -> ExportFact {
    let signature_types = shape
        .fields
        .iter()
        .map(|field| &field.ty)
        .chain(shape.alias_ty.iter())
        .chain(shape.contract_sigs.iter().flat_map(|contract_sig| {
            contract_sig
                .params
                .iter()
                .map(|param| &param.ty)
                .chain([&contract_sig.return_type])
        }));
    let names_in_signature = type_names(signature_types)
        .into_iter()
        .chain(shape.extends.iter().map(|(name, _)| name.clone()))
        .chain(shape.follows.iter().map(|(name, _)| name.clone()))
        .collect();
    ExportFact {
        name: shape.name.clone(),
        kind_word: "shape",
        export_keyword_span: export_keyword_span(source_text, &shape.span),
        names_in_signature,
        reachable_without_import: false,
        used_in_own_file: own_file_references.is_name_used(&shape.name),
    }
}

fn options_export(
    options: &OptionsDecl,
    source_text: &str,
    own_file_references: &ReferenceIndex,
) -> ExportFact {
    ExportFact {
        name: options.name.clone(),
        kind_word: "options",
        export_keyword_span: export_keyword_span(source_text, &options.span),
        names_in_signature: Vec::new(),
        reachable_without_import: false,
        used_in_own_file: own_file_references.is_name_used(&options.name),
    }
}

fn constant_export(
    constant: &ConstDecl,
    source_text: &str,
    own_file_references: &ReferenceIndex,
) -> ExportFact {
    ExportFact {
        name: constant.name.clone(),
        kind_word: CONSTANT_KIND_WORD,
        export_keyword_span: export_keyword_span(source_text, &constant.span),
        names_in_signature: type_names(constant.ty.iter()),
        reachable_without_import: false,
        used_in_own_file: own_file_references.is_value_used(&constant.name),
    }
}

#[salsa::tracked]
pub fn project_lint_query(
    db: &dyn SourceFileRegistry,
    project: ProjectFiles,
) -> Arc<Vec<Diagnostic>> {
    Arc::new(unused_exports(db, &project.files(db)))
}

fn unused_exports(db: &dyn SourceFileRegistry, project_files: &[SourceFile]) -> Vec<Diagnostic> {
    let facts: Vec<Arc<ProjectFacts>> = project_files
        .iter()
        .map(|&file| project_facts_query(db, file))
        .collect();
    let project_is_a_program = facts.iter().any(|file| file.declares_entrypoint);
    let any_file_has_errors = facts.iter().any(|file| file.has_errors);
    if !project_is_a_program || any_file_has_errors {
        return Vec::new();
    }

    let file_index_by_canonical_path: HashMap<PathBuf, usize> = facts
        .iter()
        .enumerate()
        .map(|(index, file)| {
            let canonical =
                std::fs::canonicalize(&file.path).unwrap_or_else(|_| PathBuf::from(&file.path));
            (canonical, index)
        })
        .collect();
    let mut names_imported: HashSet<(usize, &str)> = HashSet::new();
    let mut files_imported_as_namespace: HashSet<usize> = HashSet::new();
    for (importer_index, importer) in facts.iter().enumerate() {
        for reference in &importer.module_references {
            if module_path_has_traversal_segments(&reference.source) {
                continue;
            }
            let Some(&target) = resolve_module_path(&importer.path, &reference.source)
                .and_then(|resolved| file_index_by_canonical_path.get(&resolved))
            else {
                continue;
            };
            if target == importer_index {
                continue;
            }
            match &reference.usage {
                ModuleUse::Names(names) => {
                    names_imported.extend(names.iter().map(|name| (target, name.as_str())));
                }
                ModuleUse::Namespace => {
                    files_imported_as_namespace.insert(target);
                }
            }
        }
    }

    let mut diagnostics = Vec::new();
    for (file_index, file) in facts.iter().enumerate() {
        let mut used: HashSet<&str> = file
            .exports
            .iter()
            .filter(|export| {
                export.reachable_without_import
                    || export.is_constant_its_own_file_reads()
                    || files_imported_as_namespace.contains(&file_index)
                    || names_imported.contains(&(file_index, export.name.as_str()))
            })
            .map(|export| export.name.as_str())
            .collect();
        loop {
            let named_by_used: Vec<&str> = file
                .exports
                .iter()
                .filter(|export| used.contains(export.name.as_str()))
                .flat_map(|export| export.names_in_signature.iter().map(String::as_str))
                .filter(|name| file.exports.iter().any(|export| export.name == *name))
                .filter(|name| !used.contains(name))
                .collect();
            if named_by_used.is_empty() {
                break;
            }
            used.extend(named_by_used);
        }
        for export in file
            .exports
            .iter()
            .filter(|export| !used.contains(export.name.as_str()))
        {
            let file_needs_entrypoint_without_it = file.exports.len() == 1 && !file.has_imports;
            let fix = export.advice();
            let vars = HashMap::from([
                ("name", export.name.as_str()),
                ("kind", export.kind_word),
                ("fix", fix.as_str()),
                (
                    "if_only_export",
                    if file_needs_entrypoint_without_it {
                        ONLY_EXPORT_NOTE
                    } else {
                        ""
                    },
                ),
            ]);
            diagnostics.push(rule_diagnostic(
                UNUSED_EXPORTS,
                &export.export_keyword_span,
                &vars,
            ));
        }
    }
    diagnostics
}
