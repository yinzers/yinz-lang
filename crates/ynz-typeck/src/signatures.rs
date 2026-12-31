use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{Block, Expr, Item, Module, OwnershipModifier, Stmt, Type as AstType};
use ynz_diagnostics::{Diagnostic, DiagnosticBucket, SourceSpan};

use crate::{
    generics::{GenericFnSig, GenericFnTable},
    shapes::ShapeTable,
    types::Type,
};

/// The resolved signature of a user-defined function.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionSig {
    /// (parameter_name, resolved_type) pairs, in declaration order.
    pub params: Vec<(String, Type)>,
    /// Ownership modifier for each parameter (None = share/inferred).
    pub param_ownerships: Vec<Option<OwnershipModifier>>,
    pub ret: Type,
    pub decl_span: SourceSpan,
    /// True when the function body syntactically contains at least one `Expr::Wait` node.
    ///
    /// Kept for the "has a literal `wait` token" check (e.g. the redundant-explicit-`wait`
    /// hint in `wait_on_non_may_block`). NOT used as the "is state machine" predicate —
    /// use `suspends` for that.
    pub contains_wait: bool,
    /// True when this function **transitively** reaches a suspension point (calls a
    /// may-block intrinsic or calls another function that `suspends`).
    ///
    /// This is the v0.3-M2 "is state machine" predicate, computed by
    /// `crate::may_block::analyze`. It is initially `false` in the signature pre-pass
    /// and set to the analysis result before the body-checking pass runs in
    /// `check_query`. Functions whose `suspends == true` are compiled as state machines
    /// by the v0.3-M2 codegen; functions with `suspends == false` compile to straight-line
    /// code with no suspension overhead.
    ///
    /// v0.3-M3 extends this to cross-module call graphs via M8 package metadata.
    pub suspends: bool,
    /// True when this function **transitively** does non-trivial work: its call
    /// graph reaches a loop (`while`/`for`) or a recursion (self or mutual).
    ///
    /// This is the v0.3-M3d auto-parallel "worth-it" proxy, computed by
    /// `crate::may_block::does_real_work_set`. It is initially `false` in the
    /// signature pre-pass and set to the analysis result before the body-checking
    /// pass runs in `check_query`, exactly like `suspends`. The CPU-statement
    /// promotion query (Phase 3) only spawns a parallel group when both callees
    /// `does_real_work` — a trivial/leaf/arithmetic callee runs inline because the
    /// spawn overhead would exceed the win.
    ///
    /// Propagated cross-module through `module_signatures_query` / `exports.rs`
    /// exactly as `suspends` is.
    pub does_real_work: bool,
    /// The places the body writes through each parameter, by parameter position
    /// (`crate::walked_place::analyze_param_places`): for `function reset(lend holder:
    /// Holder) { holder.rows = ... }`, `[[[Field("rows")]]]`. A caller's `for` loop that passes
    /// the list it walks to such a parameter is refused when the callee writes the walked place
    /// or a prefix of it (`WalkedListWrittenInLoop`).
    ///
    /// Empty in the signature pre-pass and set by `check_query` before the bodies are checked,
    /// exactly like `suspends`; carried across modules with the export table.
    pub written_param_places: Vec<Vec<crate::walked_place::WrittenPlace>>,
    pub removed_param_places: Vec<Vec<crate::walked_place::WrittenPlace>>,
    /// The function's exported name in its defining module, when the caller imported it
    /// under an alias (`import { getValue as fetchVal } from "data_ops"`).
    ///
    /// `None` when the local binding name IS the exported name. `Some(original)` when the
    /// import alias differs. Used by codegen to declare the correct LLVM external symbol
    /// so the linker resolves the reference to the exporting module's definition.
    pub original_name: Option<String>,
    pub declaring_module: String,
}

/// All user-defined function signatures collected from a module.
#[derive(Clone, Debug, PartialEq)]
pub struct SignatureTable {
    pub fns: HashMap<String, FunctionSig>,
}

impl SignatureTable {
    pub fn empty() -> Self {
        Self {
            fns: HashMap::new(),
        }
    }

    /// All function names in the table, for Levenshtein suggestions.
    pub fn all_names(&self) -> Vec<&str> {
        self.fns.keys().map(String::as_str).collect()
    }
}

/// Builds the effective suspend set: `base` (the local may-block fixpoint from
/// `check_query.suspends_set`) UNION every imported function whose `FunctionSig.suspends`
/// flag is true.
///
/// SINGLE SOURCE OF TRUTH for which names the codegen and IDE hint passes treat as
/// suspending.  Consumed by:
///   - `crates/ynz-codegen/src/queries.rs`  — frame-layout query
///   - `crates/ynz-codegen/src/emit.rs`     — routing gate (`is_direct_suspending_call`)
///   - `crates/ynz-typeck/src/inlay_hint_passes.rs` `wait_points_hints`
///   - `crates/ynz-typeck/src/inlay_hint_passes.rs` `background_routing_hints`
///
/// A single call site for this logic guarantees that a change to either half (local or
/// imported) propagates everywhere simultaneously — the Round-1 M3b-P3 drift bug that
/// triggered judge D5 cannot recur.
///
/// Time: O(|base| + |imported_fns|).  Space: O(|base| + |imported_suspending|).
pub fn build_effective_suspend_set(
    base: &HashSet<String>,
    imported_fns: &HashMap<String, FunctionSig>,
) -> HashSet<String> {
    let mut effective = base.clone();
    for (name, sig) in imported_fns {
        if sig.suspends {
            effective.insert(name.clone());
        }
    }
    effective
}

/// Walk `module.items`, collect every function's signature, validate `main`.
///
/// Diagnostics emitted here:
/// - Duplicate function name
/// - Missing `main`
/// - `main` with non-`() -> nothing` signature
pub fn collect_signatures(
    module: &Module,
    diags: &mut DiagnosticBucket,
    shape_table: &ShapeTable,
) -> SignatureTable {
    let mut table = SignatureTable::empty();
    let mut main_checked = false;
    let mut declaring_module: Option<String> = None;

    for item in &module.items {
        match item {
            // M4 P3a: shapes not yet collected into the signature table.
            Item::ShapeDecl(_) => continue,
            // M6: options declarations — P3a registers them in OptionsTable; not needed here.
            Item::OptionsDecl(_) => continue,
            // M8: import/export/const — not function signatures.
            Item::ImportDecl(_) | Item::ConstDecl(_) | Item::ReExport(_) => continue,
            Item::Function(f) if !f.generics.is_empty() => {
                // Generic functions are collected by collect_generic_signatures.
                continue;
            }
            Item::Function(f) => {
                let mut params: Vec<(String, Type)> = f
                    .params
                    .iter()
                    .map(|p| (p.name.clone(), sig_ast_type_to_type(&p.ty, shape_table)))
                    .collect();
                // A parameter written `fixed<T>` is compiled once per length its callers pass.
                crate::fixed_length::mark_length_parameters(&mut params);
                let param_ownerships: Vec<Option<OwnershipModifier>> =
                    f.params.iter().map(|p| p.ownership.clone()).collect();
                // sig_ast_type_to_type resolves ErrorCapable → ErrorsCapable { inner }
                // via ShapeTable::resolve_ast_type. No additional wrapping needed.
                let ret = sig_ast_type_to_type(&f.return_type, shape_table);

                if let Some(existing) = table.fns.get(&f.name) {
                    diags.push(
                        Diagnostic::error(
                            f.span.clone(),
                            format!("A function named `{}` is already defined in this file.", f.name),
                            "Rename one of the two functions — each function in a file must have a unique name.",
                            "Yinz does not allow two functions with the same name in the same file.",
                        )
                        .with_related(existing.decl_span.clone(), "first definition here"),
                    );
                    continue;
                }

                if f.name == "entrypoint" {
                    main_checked = true;
                    if !f.params.is_empty() {
                        diags.push(Diagnostic::error(
                            f.span.clone(),
                            "`entrypoint` must have no parameters.",
                            "Change the declaration to `function entrypoint() -> Nothing { ... }`",
                            "`entrypoint` is where the program starts. It takes no arguments — use `process.args` to read command-line inputs (arriving in v0.7).",
                        ));
                    }
                    if ret != Type::Nothing && ret != Type::Error {
                        diags.push(Diagnostic::error(
                            f.span.clone(),
                            format!(
                                "`entrypoint` must return `Nothing`, but this declares it returns `{}`.",
                                crate::types::type_name(&ret)
                            ),
                            "Change the return type to `Nothing`: `function entrypoint() -> Nothing`",
                            "`entrypoint` is where the program starts. It runs and exits — it does not return a value to a caller.",
                        ));
                    }
                }

                table.fns.insert(
                    f.name.clone(),
                    FunctionSig {
                        params,
                        param_ownerships,
                        ret,
                        decl_span: f.span.clone(),
                        contains_wait: body_contains_wait(&f.body),
                        // Populated by `check_query` after `may_block::analyze` runs.
                        // False during the signature pre-pass; must not be used there.
                        suspends: false,
                        // Populated by `check_query` after
                        // `may_block::does_real_work_set` runs. False during the
                        // signature pre-pass; must not be used there.
                        does_real_work: false,
                        written_param_places: Vec::new(),
                        removed_param_places: Vec::new(),
                        // Functions from the local module are never aliased from the
                        // module's own perspective — their local name IS their symbol name.
                        original_name: None,
                        declaring_module: declaring_module
                            .get_or_insert_with(|| {
                                crate::resolve_import::module_symbol_name(&f.span.file)
                            })
                            .clone(),
                    },
                );
            }
        }
    }

    // A module file (one with `export` items or `import` declarations) is a library —
    // no `entrypoint` required. Only a standalone file or the project's entry file
    // requires `entrypoint`.
    let is_module_file = module.items.iter().any(|item| match item {
        Item::ImportDecl(_) | Item::ReExport(_) => true,
        Item::Function(f) => f.is_exported,
        Item::ShapeDecl(s) => s.is_exported,
        Item::OptionsDecl(o) => o.is_exported,
        Item::ConstDecl(c) => c.is_exported,
    });

    if !is_module_file && !main_checked && !table.fns.contains_key("entrypoint") {
        diags.push(Diagnostic::error(
            module.span.clone(),
            "This file has no `entrypoint` function.",
            "Add an entrypoint function:\n  function entrypoint() -> Nothing {\n    ...\n  }",
            "Every Yinz program needs an `entrypoint` function — that is where execution starts.",
        ));
    }

    table
}

/// Convert an AST type annotation to a typeck `Type` for signature purposes.
///
/// No diagnostic emission — the parser already caught unknown types.
/// Unknown / error types map to `Type::Error` so the signature table is always complete.
pub fn sig_ast_type_to_type(ast_ty: &AstType, shape_table: &ShapeTable) -> Type {
    shape_table.resolve_ast_type(ast_ty)
}

/// Returns true when the function body contains at least one `Expr::Wait` node.
///
/// Shallow syntactic scan only — does NOT recurse into nested function declarations
/// (inner functions have their own signatures). Used to populate `FunctionSig.contains_wait`
/// at signature-collection time so the v0.3-M2 may-block predicate can identify
/// state-machine functions without a second AST pass.
///
/// NOT transitive: `body_contains_wait` sees only the direct body of this function.
/// If `foo` calls `bar` and `bar` contains `wait`, `foo`'s own `body_contains_wait`
/// returns false unless `foo` itself has a `wait` node. Transitive analysis ships in M3.
pub fn body_contains_wait(block: &Block) -> bool {
    stmts_contain_wait(&block.stmts)
}

fn stmts_contain_wait(stmts: &[Stmt]) -> bool {
    stmts.iter().any(stmt_contains_wait)
}

fn stmt_contains_wait(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Expr(e) => expr_contains_wait(e),
        Stmt::Let { value, .. } => expr_contains_wait(value),
        Stmt::Assign { value, .. } => expr_contains_wait(value),
        Stmt::Return { value, .. } => value.as_ref().map(expr_contains_wait).unwrap_or(false),
        Stmt::FieldAssign { target, value, .. } => {
            expr_contains_wait(target) || expr_contains_wait(value)
        }
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => expr_contains_wait(receiver) || expr_contains_wait(index) || expr_contains_wait(value),
        Stmt::If { cond, body, .. } => expr_contains_wait(cond) || stmts_contain_wait(&body.stmts),
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            expr_contains_wait(scrutinee)
                || arms.iter().any(|arm| stmts_contain_wait(&arm.body.stmts))
                || else_arm
                    .as_ref()
                    .map(|b| stmts_contain_wait(&b.stmts))
                    .unwrap_or(false)
        }
        Stmt::While { cond, body, .. } => {
            expr_contains_wait(cond) || stmts_contain_wait(&body.stmts)
        }
        Stmt::For { iter, body, .. } => expr_contains_wait(iter) || stmts_contain_wait(&body.stmts),
    }
}

fn expr_contains_wait(expr: &Expr) -> bool {
    match expr {
        Expr::Wait(..) => true,
        Expr::BinOp { lhs, rhs, .. } => expr_contains_wait(lhs) || expr_contains_wait(rhs),
        Expr::UnaryOp { operand, .. } => expr_contains_wait(operand),
        Expr::Call(call) => {
            expr_contains_wait(&call.callee) || call.args.iter().any(expr_contains_wait)
        }
        Expr::MethodCall { receiver, args, .. } => {
            expr_contains_wait(receiver) || args.iter().any(expr_contains_wait)
        }
        Expr::IndexAccess {
            receiver, index, ..
        } => expr_contains_wait(receiver) || expr_contains_wait(index),
        Expr::FieldAccess { receiver, .. } => expr_contains_wait(receiver),
        Expr::StructLit { fields, .. } => fields.iter().any(|f| expr_contains_wait(&f.value)),
        Expr::ArrayLit { elements, .. } => elements.iter().any(expr_contains_wait),
        Expr::MapLit { entries, .. } => entries
            .iter()
            .any(|(k, v)| expr_contains_wait(k) || expr_contains_wait(v)),
        Expr::Is { expr: inner, .. } => expr_contains_wait(inner),
        Expr::InterpolatedString(parts, _) => parts.iter().any(|p| {
            if let ynz_ast::nodes::StringPart::Expr(e, _) = p {
                expr_contains_wait(e)
            } else {
                false
            }
        }),
        Expr::PostfixOp { receiver, .. } => expr_contains_wait(receiver),
        Expr::Background(inner, _) => expr_contains_wait(inner),
        // Leaf nodes — cannot contain Wait
        Expr::Ident(..)
        | Expr::IntLit(..)
        | Expr::NumberLit(..)
        | Expr::BoolLit(..)
        | Expr::StringLit(..)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. }
        | Expr::Error(..) => false,
    }
}

// ── Generic function signature collection (M5 P3a) ────────────────────────────

/// Collect all generic function declarations into a `GenericFnTable`.
///
/// Generic functions (`function identity<T>(...)`) are kept separate from
/// `SignatureTable` because their parameter/return types contain `TypeParam`
/// placeholders. `collect_signatures` skips them; this function picks them up.
pub fn collect_generic_signatures(
    module: &Module,
    diags: &mut DiagnosticBucket,
    shape_table: &ShapeTable,
) -> GenericFnTable {
    let mut table = GenericFnTable::empty();

    for item in &module.items {
        let Item::Function(f) = item else { continue };
        if f.generics.is_empty() {
            continue; // non-generic — handled by collect_signatures
        }

        if table.fns.contains_key(&f.name) {
            diags.push(Diagnostic::error(
                f.span.clone(),
                format!("A generic function named `{}` is already defined.", f.name),
                "Rename one of the two functions.",
                "Yinz does not allow two functions with the same name in the same file.",
            ));
            continue;
        }

        let type_params: Vec<String> = f.generics.iter().map(|gp| gp.name.clone()).collect();

        // Build constraint map: (type_param_name, [contract_names]).
        let constraints: Vec<(String, Vec<String>)> = f
            .generics
            .iter()
            .map(|gp| {
                let contracts: Vec<String> =
                    gp.constraints.iter().map(|(c, _)| c.clone()).collect();
                (gp.name.clone(), contracts)
            })
            .filter(|(_, contracts)| !contracts.is_empty())
            .collect();

        let params: Vec<(String, Type)> = f
            .params
            .iter()
            .map(|p| {
                (
                    p.name.clone(),
                    resolve_sig_type_with_params(&p.ty, &type_params, shape_table),
                )
            })
            .collect();

        let param_ownerships: Vec<Option<OwnershipModifier>> =
            f.params.iter().map(|p| p.ownership.clone()).collect();

        let ret = resolve_sig_type_with_params(&f.return_type, &type_params, shape_table);

        table.fns.insert(
            f.name.clone(),
            GenericFnSig {
                type_params,
                constraints,
                params,
                param_ownerships,
                ret,
                decl_span: f.span.clone(),
                suspends: false,
                written_param_places: Vec::new(),
                removed_param_places: Vec::new(),
            },
        );
    }

    table
}

/// Resolve an AST type in the context of a generic function signature.
///
/// Names that appear in `type_params` become `Type::TypeParam`; others go through
/// normal shape-table resolution.
fn resolve_sig_type_with_params(
    ast_ty: &AstType,
    type_params: &[String],
    shape_table: &ShapeTable,
) -> Type {
    let resolve = |inner: &AstType| resolve_sig_type_with_params(inner, type_params, shape_table);
    match ast_ty {
        AstType::Named(n, _) if type_params.contains(n) => Type::TypeParam { name: n.clone() },
        // A type parameter nested in a container keeps its place (`maybe<T>`, `T | nothing`,
        // `array<T>`). Resolved through the shape table alone it became `Error`, and a call's
        // substituted parameter type could never equal its argument's type (C1g, #424).
        AstType::Maybe { inner, .. } => Type::Maybe {
            inner: Box::new(resolve(inner)),
        },
        AstType::Union { variants, .. } => {
            let resolved: Vec<Type> = variants.iter().map(resolve).collect();
            if resolved.len() < 2 {
                Type::Error
            } else {
                Type::Union { variants: resolved }
            }
        }
        AstType::ErrorCapable { inner, .. } => Type::ErrorsCapable {
            inner: Box::new(resolve(inner)),
        },
        AstType::Sensitive(inner) => Type::Sensitive {
            inner: Box::new(resolve(inner)),
        },
        AstType::Generic { name, args, .. } => {
            if name == "Fixed" {
                let written = crate::fixed_length::read_fixed_arguments(args);
                let element = written.element.map(resolve).unwrap_or(Type::Error);
                return crate::fixed_length::fixed_type(element, &written.length);
            }
            let mut resolved_args: Vec<Type> = args.iter().map(resolve).collect();
            // The built-in containers are their own types; `Generic` is a user-declared
            // generic shape. The arguments of a call have the built-in types.
            match (name.as_str(), resolved_args.len()) {
                ("Array", 1) => Type::BuiltinArray {
                    elem: Box::new(resolved_args.remove(0)),
                },
                ("Channel", 1) => Type::BuiltinChannel {
                    elem: Box::new(resolved_args.remove(0)),
                },
                ("Map", 2) => {
                    let val = Box::new(resolved_args.remove(1));
                    let key = Box::new(resolved_args.remove(0));
                    Type::BuiltinMap { key, val }
                }
                ("MapEntry", 2) => {
                    let val = Box::new(resolved_args.remove(1));
                    let key = Box::new(resolved_args.remove(0));
                    Type::MapEntry { key, val }
                }
                _ => Type::Generic {
                    name: name.clone(),
                    args: resolved_args,
                },
            }
        }
        other => shape_table.resolve_ast_type(other),
    }
}
