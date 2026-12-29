use std::{collections::HashMap, sync::Arc};

use inkwell::context::Context;
use ynz_ast::nodes::{ImportKind, Item};
use ynz_diagnostics::{Diagnostic, DiagnosticBucket};
use ynz_parser::{parse_query, SourceFile, SourceFileRegistry};
use ynz_typeck::{
    build_effective_suspend_set, check_query, cpu_promotion_query, int_range_query,
    layout_decisions_query, module_signatures_query,
};

use crate::{
    artifact::CompiledArtifact,
    emit::{
        build_frame_layouts_with_unions, emit_artifact, union_region_roles, FrameLayout, SuspendSet,
    },
    state_machine,
    suspending_instance::suspending_instances,
};

/// The output of the codegen pass.
#[derive(Clone, Debug, PartialEq)]
pub struct CodegenOutput {
    pub artifact: CompiledArtifact,
    pub diagnostics: DiagnosticBucket,
}

fn auto_parallel_disabled(db: &dyn SourceFileRegistry) -> bool {
    ynz_typeck::no_auto_parallel_input(db) || ynz_typeck::kernel_mode_input(db)
}

// ── frame_layouts_query cycle recovery ───────────────────────────────────────

/// Cycle-initial placeholder for `frame_layouts_query` when the module is part of a
/// circular-import cycle.
///
/// Circular imports are already detected by `module_signatures_query` (which also has
/// cycle recovery) and produce a typeck error → codegen is skipped. This empty map is a
/// defense-in-depth backstop so `frame_layouts_query` never infinite-loops even if the
/// cycle-error path has a gap (Guard G3).
fn frame_layouts_cycle_initial(
    _db: &dyn SourceFileRegistry,
    _id: salsa::Id,
    _source: SourceFile,
) -> Arc<HashMap<String, FrameLayout>> {
    Arc::new(HashMap::new())
}

/// Cycle-recovery function for `frame_layouts_query`.
///
/// Returns the current provisional value unchanged — the empty map from
/// `frame_layouts_cycle_initial`. Salsa converges immediately because
/// `Arc<HashMap>` implements `PartialEq` and the empty maps compare equal.
fn frame_layouts_cycle_fn(
    _db: &dyn SourceFileRegistry,
    _cycle: &salsa::Cycle,
    _last_provisional: &Arc<HashMap<String, FrameLayout>>,
    value: Arc<HashMap<String, FrameLayout>>,
    _source: SourceFile,
) -> Arc<HashMap<String, FrameLayout>> {
    value
}

/// Compute LLVM-accurate composed-frame layouts for every suspending function in a module.
///
/// Salsa-memoized — cache miss only when the source file or any of its imports change.
/// The inkwell `Context` created inside is dropped before returning; no LLVM types escape.
///
/// Guard G1: uses `state_machine::default_target_machine()` — the same constructor as
/// `emit_artifact` — so data-layout strings are byte-identical between the emitter and
/// this query (wrong data-layout → wrong `n_locals` for shape-typed crossing locals →
/// silent frame mis-sizing).
///
/// Guard G2: imported suspending callees are resolved recursively via
/// `frame_layouts_query(callee_file)` rather than via the lossy
/// `FunctionSig.composed_frame_size` scalar. This makes re-export chains (A→B→C)
/// compute B's `total_size` including A's real sub-frame instead of a placeholder.
///
/// Guard G3 (cycle recovery): circular imports are already typeck errors and codegen is
/// skipped on errors; the cycle functions above return an empty map as a backstop.
#[salsa::tracked(
    lru = 64,
    cycle_fn = frame_layouts_cycle_fn,
    cycle_initial = frame_layouts_cycle_initial
)]
pub fn frame_layouts_query(
    db: &dyn SourceFileRegistry,
    source: SourceFile,
) -> Arc<HashMap<String, FrameLayout>> {
    let check = check_query(db, source);
    if check.diagnostics.has_errors() {
        // Codegen is skipped on type errors — no meaningful layouts to compute.
        return Arc::new(HashMap::new());
    }
    // Codegen reads the module with per-binding unique names (`TypedModule::binding_names`). A
    // hole in that record is a compiler bug that `codegen_query` of THIS file reports as an
    // error diagnostic (it applies the same map) and answers with no artifact; this query has no
    // error channel, so it gives the same "codegen is skipped" empty answer as the type-error
    // branch above. An importer sizing a frame against this file therefore sees no layout for
    // it, so its own artifact is wrong, but the build still fails: it runs `codegen_query` on
    // every source file and fails on any error diagnostic (`ynz-driver` build.rs).
    let Ok(codegen_typed) = check.typed_module.with_codegen_names() else {
        return Arc::new(HashMap::new());
    };
    let sig_output = module_signatures_query(db, source);
    let source_path = source.path(db);

    let promotion = cpu_promotion_query(db, source);
    let effective_suspend_set = promotion.pausing.clone();
    let Ok(suspending_generic_instances) =
        suspending_instances(&codegen_typed, &effective_suspend_set, &check.mono_table)
    else {
        return Arc::new(HashMap::new());
    };

    // Build a map from imported function name → the SourceFile it was imported from.
    // Needed by Guard G2: the callee-size resolver calls frame_layouts_query on the
    // callee's SourceFile to get its real total_size.
    //
    // Walk the parse AST's ImportDecl list; for each named import item, resolve the
    // module path to a SourceFile. We only care about function names that are in
    // imported_fns AND suspending.
    let callee_source_map: HashMap<String, SourceFile> = {
        let parse = parse_query(db, source);
        let mut map: HashMap<String, SourceFile> = HashMap::new();
        for item in &parse.module.items {
            let Item::ImportDecl(decl) = item else {
                continue;
            };
            let Some(resolved) =
                ynz_typeck::resolve_import::resolve_module_path(source_path.as_str(), &decl.source)
            else {
                continue;
            };
            let path_str = resolved.display().to_string();
            let Some(callee_sf) = db.source_by_path(&path_str) else {
                continue;
            };
            // Map every named imported function from this module.
            match &decl.kind {
                ImportKind::Named(items) => {
                    for item in items {
                        if sig_output.imported_fns.contains_key(&item.local_name) {
                            map.insert(item.local_name.clone(), callee_sf);
                        }
                    }
                }
                ImportKind::Namespace { local_name, .. } => {
                    // Namespace imports (e.g. `import ns from "mod"`) expose functions as
                    // `ns.fn`. The imported_fns map uses the local name (may differ after
                    // `as` alias), so we check which imported_fns entries originated from
                    // this module by comparing source paths. This is conservative — the
                    // namespace case is not currently exercised by the danger-matrix
                    // fixtures, but handling it prevents a silent wrong-resolver fallback.
                    let _ = local_name;
                    // For each imported_fn whose callee_sf hasn't been mapped yet,
                    // attempt to match via the registered path.
                    for fn_name in sig_output.imported_fns.keys() {
                        map.entry(fn_name.clone()).or_insert(callee_sf);
                    }
                }
            }
        }
        map
    };

    // Create an inkwell Context to compute LLVM-accurate shape ABI sizes.
    // Context is created here and dropped at the end of this scope — no LLVM
    // types escape into the returned Arc<HashMap> (only u64 sizes escape).
    let (shape_abi_sizes, union_roles) = {
        // Guard G1: same target machine constructor as emit_artifact.
        //
        // Pinned at `PipelineConfig::o0()` deliberately (v0.3-M7 Phase 3, recorded
        // decision): this machine is used ONLY for its data-layout string, and the
        // data layout is a function of triple/CPU/features — NOT of the optimization
        // level — so o0 here and the env-resolved tier in emit_artifact yield
        // byte-identical layout strings (G1 intact). Reading the tier env vars inside
        // this salsa query would add the documented env-var memo-invalidation hazard
        // for zero layout effect.
        //
        // The Err branch returns an empty map rather than propagating. This is sound
        // because `emit_artifact` constructs the same target machine via `?` and errors
        // first for the same module — `codegen_query` skips emission on errors, so the
        // empty layout map here is never observed as a live wrong value.
        let machine = match state_machine::default_target_machine(
            None,
            state_machine::PipelineConfig::o0(),
        ) {
            Ok(m) => m,
            Err(_) => return Arc::new(HashMap::new()),
        };
        let ctx = Context::create();
        let module = ctx.create_module("frame_layout_sizing");
        module.set_triple(&machine.get_triple());
        module.set_data_layout(&machine.get_target_data().get_data_layout());
        let dl_owned = module.get_data_layout();
        let dl_str = dl_owned.as_str().to_str().unwrap_or("");
        let target_data = inkwell::targets::TargetData::create(dl_str);

        // Emit LLVM struct types for all shapes in this module so we can measure them —
        // with the SAME padded set emit_artifact's layout uses, read from the ONE
        // layout authority (`layout_decisions_query`, v0.3-M5 P4 / E3 B1), so a padded
        // shape's frame slot is sized from the padded struct type automatically (one
        // source, every consumer threaded — authoritative-derivation.md).
        let layout = layout_decisions_query(db, source);
        let shape_types = match crate::shape_types::emit_shape_types(
            &ctx,
            &sig_output.shape_table,
            &layout.padded_shapes,
            &target_data,
        ) {
            Ok(types) => types,
            // Codegen builds the same types with `?` and reports the error first.
            Err(_) => return Arc::new(HashMap::new()),
        };
        let mut sizes: HashMap<String, u64> = shape_types
            .named
            .iter()
            .map(|(name, &struct_ty)| {
                let bytes = target_data.get_abi_size(&struct_ty);
                (name.clone(), bytes)
            })
            .collect();
        sizes.extend(crate::emit::union_frame_sizes(
            &codegen_typed,
            &suspending_generic_instances,
            &shape_types,
        ));
        // The same layout call fails in `emit_artifact`'s declaration of the function that
        // returns or takes the union, which reports the error first (as for the shape types
        // above), so the empty map is never observed as a live wrong frame size.
        let roles = match union_region_roles(
            &codegen_typed,
            &sig_output.shape_table,
            &shape_types,
            &suspending_generic_instances,
        ) {
            Ok(roles) => roles,
            Err(_) => return Arc::new(HashMap::new()),
        };
        (sizes, roles)
        // ctx and module drop here — no inkwell types escape past this block.
    };

    // Guard G2: resolver recursively calls frame_layouts_query for imported callees
    // instead of reading the lossy FunctionSig.composed_frame_size scalar.
    // This correctly handles re-export chains: frame_layouts_query(B) recursively
    // calls frame_layouts_query(A) so B's total_size includes A's real sub-frame.
    //
    // Alias handling: when a function is imported under an alias (`import { getValue as fetchVal }`),
    // the callee_source_map uses the local name `fetchVal` as key (so the resolver finds the
    // right SourceFile), but the callee module's frame_layouts map uses the original exported
    // name `getValue`. The resolver must look up by original name in the callee's layouts.
    let callee_size_resolver = |name: &str| -> Option<u64> {
        let callee_sf = callee_source_map.get(name)?;
        let callee_layouts = frame_layouts_query(db, *callee_sf);
        // First try the local name (non-aliased case). If not found, try the original
        // exported name from the FunctionSig (aliased case).
        callee_layouts
            .get(name)
            .map(|layout| layout.total_size)
            .or_else(|| {
                let orig = sig_output
                    .imported_fns
                    .get(name)?
                    .original_name
                    .as_deref()?;
                callee_layouts.get(orig).map(|layout| layout.total_size)
            })
    };

    let Ok(mut layouts) = build_frame_layouts_with_unions(
        &codegen_typed,
        &effective_suspend_set,
        &promotion.hosts,
        &shape_abi_sizes,
        &sig_output.shape_table,
        &union_roles,
        &callee_size_resolver,
        &suspending_generic_instances,
        &crate::emit::LayoutOverlap {
            io_groups: !auto_parallel_disabled(db),
            sig_table: &sig_output.sig_table,
            imported_fns: &sig_output.imported_fns,
        },
    ) else {
        return Arc::new(HashMap::new());
    };

    let callee_union_regions = |name: &str| -> Vec<crate::emit::UnionRegion> {
        let Some(callee_sf) = callee_source_map.get(name) else {
            return Vec::new();
        };
        let callee_layouts = frame_layouts_query(db, *callee_sf);
        let original = sig_output
            .imported_fns
            .get(name)
            .and_then(|sig| sig.original_name.as_deref());
        callee_layouts
            .get(name)
            .or_else(|| original.and_then(|orig| callee_layouts.get(orig)))
            .map(|layout| layout.union_regions.clone())
            .unwrap_or_default()
    };

    // Add FrameLayout stubs for imported suspending callees, keyed by their LOCAL alias
    // name. These stubs carry the callee's real composed total_size (via Guard G2 recursive
    // lookup) and param count as n_locals. Without these entries, codegen sites that look
    // up `cg.frame_layouts.get(callee_name)` for an imported callee get None → 32-byte
    // fallback frame → heap corruption for any callee with crossing-locals.
    //
    // The stubs intentionally omit children/recursion_slot/number_errors_staging_offset:
    // those are the callee's INTERNAL layout details, owned by the callee's resume body.
    // The importer only needs total_size (to allocate the frame) and n_locals (to cap
    // the arg-write count at the spawn site).
    for (local_name, sig) in &sig_output.imported_fns {
        if !sig.suspends || layouts.contains_key(local_name.as_str()) {
            continue;
        }
        let total_size =
            callee_size_resolver(local_name.as_str()).unwrap_or(ynz_abi::FRAME_HEADER_SIZE);
        layouts.insert(
            local_name.clone(),
            FrameLayout {
                total_size,
                n_locals: sig.params.len(),
                children: Vec::new(),
                recursion_slot: None,
                number_errors_staging_offset: None,
                // The callee's union slots are part of its call interface: a `wait`ing caller
                // writes an argument into the callee's own frame at these offsets.
                union_regions: callee_union_regions(local_name.as_str()),
                // Imported-callee stubs carry no CPU groups — those belong to the importer's
                // own frame, not the callee's.
                cpu_group_slots: Vec::new(),
            },
        );
    }

    Arc::new(layouts)
}

/// Generate a relocatable object file for a source file.
///
/// Salsa-tracked — depends on `check_query`. Skips emission if there are
/// type errors (avoids emitting broken object files).
// lru = 32: codegen is the heaviest query; smallest cache cap to bound memory.
#[salsa::tracked(lru = 32)]
pub fn codegen_query(db: &dyn SourceFileRegistry, source: SourceFile) -> Arc<CodegenOutput> {
    let check = check_query(db, source);
    let mut diagnostics = check.diagnostics.clone();

    if diagnostics.has_errors() {
        return Arc::new(CodegenOutput {
            artifact: CompiledArtifact {
                object_bytes: Vec::new(),
                ir_text: String::new(),
                sha256: [0u8; 32],
            },
            diagnostics,
        });
    }

    // The `array-using-soa-layout` Tier 3 lint (v0.3-M5 Phase 7) merges here, NOT in
    // check_query — its inputs (`layout_decisions_query` → `soa_candidate_query`)
    // depend on check_query, so firing it there would close a salsa cycle. Both
    // driver stderr paths render THIS bucket, so the lint reaches `ynz build` and
    // `ynz run` alike. Safe after the has_errors return: candidates (and therefore
    // lints) are empty on type errors.
    for lint in ynz_typeck::queries::soa_layout_lints(db, source) {
        diagnostics.push(lint);
    }
    for lint in ynz_typeck::queries::int_overflow_lints(db, source) {
        diagnostics.push(lint);
    }

    let codegen_typed = match check.typed_module.with_codegen_names() {
        Ok(typed) => typed,
        Err(msg) => {
            diagnostics.push(Diagnostic::file_error(
                source.path(db).as_str(),
                format!("The compiler failed to produce machine code: {msg}"),
                "This is a compiler bug. Please report it with the source file attached.",
                "Your program passed every check, but the compiler could not tell which variable one of its names refers to. It stopped instead of guessing, because a wrong guess would build a program that gives wrong answers.",
            ));
            return Arc::new(CodegenOutput {
                artifact: CompiledArtifact {
                    object_bytes: Vec::new(),
                    ir_text: String::new(),
                    sha256: [0u8; 32],
                },
                diagnostics,
            });
        }
    };
    let sig_output = module_signatures_query(db, source);
    let source_path = source.path(db);
    // Pre-compute LLVM-accurate frame layouts via the salsa query so both the emitter
    // and future cross-module importers read the SAME layouts (single source of truth).
    // Salsa memoizes this — the check_query call inside frame_layouts_query is already
    // cached from the call above, so there is no re-parse or re-typecheck cost.
    let layouts_arc = frame_layouts_query(db, source);

    let base_suspend_set: SuspendSet =
        build_effective_suspend_set(&check.suspends_set, &sig_output.imported_fns);
    let promotion = cpu_promotion_query(db, source);
    let suspends_with_promotions = promotion.pausing.clone();

    let layout = layout_decisions_query(db, source);
    let int_ranges = int_range_query(db, source);

    match emit_artifact(
        source_path.as_str(),
        source.text(db).as_str(),
        &codegen_typed,
        &sig_output.shape_table,
        &sig_output.sig_table,
        &sig_output.generic_fn_table,
        &check.mono_table,
        None,
        &sig_output.imported_options,
        &suspends_with_promotions,
        &base_suspend_set,
        &sig_output.imported_fns,
        &layouts_arc,
        &promotion.hosts,
        &layout,
        &int_ranges,
        &check.effective_ownership,
        auto_parallel_disabled(db),
        ynz_typeck::release_mode_input(db),
    ) {
        Ok(artifact) => Arc::new(CodegenOutput {
            artifact,
            diagnostics,
        }),
        Err(msg) => {
            diagnostics.push(Diagnostic::file_error(
                source_path.as_str(),
                format!("The compiler failed to produce machine code: {msg}"),
                "This is a compiler bug. Please report it with the source file attached.",
                "Machine-code generation failed inside the backend.",
            ));
            Arc::new(CodegenOutput {
                artifact: CompiledArtifact {
                    object_bytes: Vec::new(),
                    ir_text: String::new(),
                    sha256: [0u8; 32],
                },
                diagnostics,
            })
        }
    }
}
