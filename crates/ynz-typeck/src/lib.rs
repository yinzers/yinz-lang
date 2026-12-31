//! Yinz type checker.
//!
//! # Pipeline
//!
//! Parsed [`ynz_ast::nodes::Module`] → [`module_signatures_query`] (pre-pass) →
//! [`check_query`] (full check) → [`CheckOutput`] with a [`TypedModule`] and diagnostics.
//!
//! # Entry points
//!
//! - [`module_signatures_query`] — Salsa-tracked; collects shapes, function signatures,
//!   and imported symbols.  Cross-file import resolution runs here so that shape field
//!   type annotations can reference imported shapes and options types.  Returns a
//!   [`SignatureOutput`] — the input to the body-checking pass.
//! - [`check_query`] — Salsa-tracked; depends on `module_signatures_query` and
//!   `parse_query`.  Runs the full type-checking pass over all function bodies.
//!   Returns a [`CheckOutput`] with the typed module, monomorphization table, and
//!   combined diagnostics.
//! - [`check`] — the direct (non-Salsa) entry point used in unit tests; takes the
//!   pre-built tables as arguments.
//! - [`type_attached_const_type`] — resolves `int.max`, `number.epsilon`, etc. to their
//!   types; also used by the codegen to decide which constant to emit.
//!
//! # Module layout
//!
//! - `check` — the main [`Checker`] type; hosts `check_expr`, `infer_expr`, `check_stmt`
//!   and all specialised sub-checkers.  Flow-sensitive sets (`maybe_non_none`,
//!   `errors_success_narrowed`, etc.) live here.
//! - `shapes` — `collect_shapes`: builds [`ShapeTable`] from shape declarations.
//! - `signatures` — `collect_signatures`: builds [`SignatureTable`] from function items.
//! - `generics` — generic function / shape tables; monomorphization engine.
//! - `resolve_import` — cross-file import resolution; path validation + cycle detection.
//! - `scope` — the scoped name-resolution table used during body checking.
//! - `intrinsics` — primitive method dispatch table (`int.toString()`, `string.count()`, …).
//! - `options_table` — `collect_options`: maps `options` declarations to tag integers.
//! - `exports` — [`ExportTable`] used by the Salsa incremental build to detect
//!   cross-file signature changes.
//! - `return_paths` — control-flow analysis to verify all non-nothing functions return.
//! - `builtins` — built-in shape type helper (`Frame`, `SourceLoc`).
//! - `types` — the [`Type`] enum: all types the type checker knows.

pub mod array_promotion;
pub mod ast_offset;
pub mod binding_names;
pub mod binding_scopes;
pub mod builtins;
pub mod check;
pub mod cpu_admission;
pub mod cpu_hosts;
mod duplicate_import_name;
pub mod dynamic_use;
pub mod effective_ownership;
pub mod errors_fields;
pub mod exports;
pub mod false_sharing;
pub mod fixed_length;
pub mod fixed_length_use;
pub mod frame_home;
pub mod generics;
pub mod heap_moves;
pub mod independence;
pub mod inlay_hint_passes;
pub mod int_loop_batching;
pub mod int_ranges;
pub mod intrinsics;
mod large_background_copy;
pub mod lint;
pub mod lints;
pub mod loop_row_handover;
pub mod loop_unroll;
pub mod may_block;
pub mod narrow;
pub mod non_owned_reads;
pub mod options_table;
mod out_of_bounds_literal;
pub mod owned_copy;
pub mod queries;
pub mod release_plan;
pub mod resolve_import;
pub mod return_paths;
pub mod returned_containers;
pub mod scope;
pub mod shapes;
pub mod signatures;
pub mod soa;
pub mod static_key_map;
pub mod static_key_map_rewrite;
pub mod string_append;
pub mod string_ownership;
pub mod suspension_source;
pub mod symbol_lookup;
pub mod temporaries;
pub mod transfer_record;
pub mod type_at_offset;
pub mod type_variant_sampler;
pub mod types;
pub mod unbuilt_collection_methods;
pub mod walked_place;

pub use check::{
    block_contains_back_edge_yield, check, check_with_kernel_mode, crossing_local_names,
    crossing_local_names_with_cpu_spike, crossing_local_names_with_provenance,
    expr_is_conduit_send, expr_is_conduit_suspend, expr_is_ufcs_suspending_call,
    find_let_annotation_type_in_stmts, loop_stmt_back_edge_yields, stmt_contains_back_edge_yield,
    stmt_contains_conduit_suspend, stmt_is_conduit_suspend, type_attached_const_type,
    CrossingNames, LocalCrossesWait, TypedModule, DEFAULT_CHANNEL_CAPACITY,
};
pub use cpu_hosts::{CpuHostDecision, CpuHosts};
pub use effective_ownership::{EffectiveOwnership, EffectiveOwnershipReport};
pub use exports::ExportTable;
pub use false_sharing::{
    collect_shape_type_names, finalize_false_sharing, FalseSharingOutcome,
    CROSS_THREAD_FIELDS_NOT_PADDED,
};
pub use generics::{
    GenericCallInstances, GenericFnTable, GenericShapeTable, MonomorphizationTable,
};
pub use inlay_hint_passes::{
    array_to_fixed_promotion_hints, auto_arc_hints, background_routing_hints,
    channel_capacity_hints, copy_point_hints, element_taken_out_hints,
    let_to_const_promotion_hints, map_to_shape_promotion_hints, ownership_call_site_hints,
    parallel_group_hints, variable_type_hints, wait_points_hints, AutoArcHint,
    BackgroundRoutingHint, ChannelCapacityHint, CopyHint, ElementTakenOutHint, OwnershipHint,
    ParallelGroupHint, PromotionHint, PromotionKind, TypeHint, WaitPointHint,
};
pub use intrinsics::PrimitiveIntrinsicTable;
pub use lint::{builtin_dispatch, lint_query, project_lint_query, PROJECT_LINT_RULES};
pub use lints::{effective_severity, lint_diagnostic, severity_for_registry_value};
pub use may_block::suspends_set_for_test as may_block_suspends_set;
pub use queries::{
    check_query, cpu_promotion_query, exports_query, int_range_query,
    keep_all_overflow_checks_input, kernel_mode_input, layout_decisions_query,
    module_signatures_query, no_auto_parallel_input, release_mode_input, soa_candidate_query,
    soa_force_env, soa_layout_lints, CheckOutput, SignatureOutput,
};
pub use shapes::{ShapeDef, ShapeTable};
pub use signatures::{build_effective_suspend_set, SignatureTable};
pub use soa::{
    layout_lints, resolve_layout, FieldSegment, LayoutDecision, LayoutDecisions, LayoutKind,
    SoaCandidate, SoaDeclineReason, SoaForce, SoaVerdict, ARRAY_USING_SOA_LAYOUT,
    SOA_SIZE_THRESHOLD,
};
pub use suspension_source::{
    channel_method_suspends, is_base_suspension_intrinsic, BASE_SUSPENSION_INTRINSICS,
    CHANNEL_SUSPENDING_METHODS,
};
pub use symbol_lookup::{
    cross_file_reference_count_estimate, def_site_for_offset, references_for_offset,
    rename_locations, resolve_symbol_at, RenameError, ResolvedSymbol, SymbolKind,
};
pub use type_at_offset::type_of_expression_at_offset;
pub use types::{
    fixed_length_fits, is_trivially_copyable, type_name_with_length, type_names_for_mismatch,
    FixedLength, Type,
};
