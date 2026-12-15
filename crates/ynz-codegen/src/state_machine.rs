#![allow(clippy::undocumented_unsafe_blocks)]
/// State-machine codegen helpers for `wait`-containing Yinz functions.
///
/// # Why this module exists
///
/// Functions containing suspension points compile to LLVM state machines instead of
/// straight-line code. A state machine has two generated components:
///
/// 1. A **resume function** (`ynz_sm_<name>_resume`) — the actual logic, split at
///    each suspension point. Signature: `extern "C" fn(frame: *mut u8, waker_ctx: *mut u8) -> i32`.
///    Returns 0 = Ready (done), 1 = Pending (suspended; waker registered by sub-future).
///
/// 2. A **wrapper function** (`<name>` — the user-visible Yinz function) — allocates the
///    composed frame on the heap, writes parameters to frame slots, drives the state machine
///    to completion via `RUNTIME.block_on`, reads the typed return slot, frees the frame.
///
/// # Composed frame layout (P7 — inline poll-and-yield, no bridge)
///
/// Each suspending fn has a composed frame: its own header + return_slot + locals +
/// embedded sub-frames for each suspending callee at compile-time-fixed offsets.
/// The entire call tree shares ONE `ynz_alloc` per spawned task.
///
/// Per frame / sub-frame:
///
/// | Offset (relative to frame/sub-frame base) | Size | Field                              |
/// |-------------------------------------------|------|------------------------------------|
/// | 0                                          | 4    | resume_point: i32                  |
/// | 4                                          | 4    | padding                            |
/// | 8                                          | 8    | sleep_handle: ptr (null if no sleep)|
/// | 16                                         | 16   | return_slot: 16 bytes              |
/// | 32                                         | 8×N  | own locals (params in M2)          |
/// | 32+8N                                      | var  | embedded sub-frame of child SM 0   |
/// | …                                          | var  | embedded sub-frame of child SM 1   |
///
/// `resume_point` drives the switch in the resume function. On the terminal transition
/// (function exit), codegen stores the typed return value in the return_slot at offset 16,
/// then returns 0 (Ready). The parent / driver reads the typed value from that slot.
///
/// # Recursion edges
///
/// A recursive/cyclic call can't embed itself (infinite size). The recursion slot at a
/// fixed offset stores an opaque pointer to a heap-allocated child frame (`ynz_alloc`),
/// freed on Ready (normal) and in `SpawnStateFnFuture::Drop` on cancellation.
///
/// # ABI lock
///
/// Waker forwarding: `waker_ctx: *mut u8` is a type-erased `&mut Context<'_>`. The
/// runtime casts it back for `Sleep::poll`. No fabricated wakers are ever created here —
/// that would hang any task awaiting under a quiet runtime (P0 Contract #11).
use inkwell::{
    context::Context,
    module::Module,
    targets::{CodeModel, InitializationConfig, RelocMode, Target, TargetMachine},
    values::{BasicValue, FunctionValue, PointerValue},
    AddressSpace, OptimizationLevel,
};

use crate::runtime_decls::RuntimeDecls;

// The general SM frame-header offsets (resume_point@0, sleep_handle@8, return_slot@16) and
// FRAME_HEADER_SIZE moved to `ynz-abi` (v0.3-M3g Phase 1) — the single home also consumed by
// `ynz-runtime`'s `SpawnStateFnFuture::drop`. Callers outside this module now reference
// `ynz_abi::FRAME_HEADER_SIZE` / `ynz_abi::FRAME_OFFSET_RETURN_SLOT` directly rather than
// `state_machine::`-qualified paths, so there is exactly one importable path to each constant
// (no re-export facade here). `FRAME_OFFSET_RESUME_POINT` has no consumer in this file (offset
// 0 needs no GEP arithmetic) and so is not imported below.
use ynz_abi::{FRAME_HEADER_SIZE, FRAME_OFFSET_RETURN_SLOT, FRAME_OFFSET_SLEEP_HANDLE};

/// Byte offset of the first local-variable slot within each (sub-)frame.
pub const FRAME_OFFSET_LOCALS_START: u64 = 32;
/// Size of each local-variable slot (i64 = 8 bytes).
pub const FRAME_LOCAL_SLOT_SIZE: u64 = 8;

/// Compute the own-locals section size for a frame with `n_locals` local slots.
///
/// Does NOT include child sub-frames; callers add child_frame_sizes separately.
pub const fn own_locals_size(n_locals: usize) -> u64 {
    (n_locals as u64) * FRAME_LOCAL_SLOT_SIZE
}

/// Compute total frame size including own header + locals but NOT child sub-frames.
///
/// For composed frames, the total is FRAME_HEADER_SIZE + own_locals_size(n_locals) + sum(child sizes).
/// This helper covers the flat case; composed callers sum children separately.
pub const fn frame_size_flat(n_locals: usize) -> u64 {
    FRAME_HEADER_SIZE + own_locals_size(n_locals)
}

/// Return the LLVM name for a state-machine resume function given the Yinz function name.
///
/// The name is deterministic — same Yinz source always produces the same LLVM symbol.
pub fn resume_fn_name(yinz_name: &str) -> String {
    format!("ynz_sm_{yinz_name}_resume")
}

/// Declare the LLVM function type for a state-machine resume function.
///
/// Signature: `i32 (ptr, ptr)` — frame pointer + waker_ctx pointer → Ready/Pending flag.
pub fn declare_resume_fn<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    name: &str,
) -> FunctionValue<'ctx> {
    let i32 = ctx.i32_type();
    let ptr = ctx.ptr_type(AddressSpace::default());
    let fn_ty = i32.fn_type(&[ptr.into(), ptr.into()], false);
    module
        .get_function(name)
        .unwrap_or_else(|| module.add_function(name, fn_ty, None))
}

/// Load the `resume_point` i32 from offset 0 of a frame / sub-frame.
///
/// # Flow
///
/// GEP with byte offset 0 into the opaque frame pointer, then load i32.
pub fn load_resume_point<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
) -> Result<inkwell::values::IntValue<'ctx>, String> {
    let rp = builder
        .build_load(ctx.i32_type(), frame_ptr, "rp")
        .map_err(|e| format!("load_resume_point: {e}"))?
        .into_int_value();
    Ok(rp)
}

/// Store a `resume_point` i32 to offset 0 of a frame / sub-frame.
///
/// # Side effects
///
/// Mutates the frame's `resume_point` field. The resume function will start at the
/// new state on its next invocation.
pub fn store_resume_point<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    state: u64,
) -> Result<(), String> {
    let rp_val = ctx.i32_type().const_int(state, false);
    builder
        .build_store(frame_ptr, rp_val)
        .map_err(|e| format!("store_resume_point: {e}"))?;
    Ok(())
}

/// Store `ynz_abi::FRAME_RESUME_POINT_RETURNED` to the `resume_point` of a frame / sub-frame: the
/// function has returned, so a task dropped later has nothing left to drop.
///
/// # Side effects
///
/// Mutates the frame's `resume_point`; every Ready return of a resume function runs it (C8 slice 6).
pub fn store_resume_point_returned<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
) -> Result<(), String> {
    let returned = ctx
        .i32_type()
        .const_int(ynz_abi::FRAME_RESUME_POINT_RETURNED as u64, false);
    builder
        .build_store(frame_ptr, returned)
        .map_err(|e| format!("store_resume_point_returned: {e}"))?;
    Ok(())
}

/// Return a GEP pointer to the 16-byte return slot at `FRAME_OFFSET_RETURN_SLOT` (offset 16).
///
/// # Side effects
///
/// None — produces a pointer to the slot without reading or writing it.
pub fn return_slot_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, String> {
    // SAFETY: FRAME_OFFSET_RETURN_SLOT=16 is within every valid frame (header is 32 bytes).
    let ptr = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                frame_ptr,
                &[ctx.i64_type().const_int(FRAME_OFFSET_RETURN_SLOT, false)],
                "ret_slot_ptr",
            )
            .map_err(|e| format!("return_slot_ptr gep: {e}"))?
    };
    Ok(ptr)
}

/// Store a typed i64 (int or bool) return value in the return slot at offset 16.
///
/// The i64 occupies the first 8 bytes of the 16-byte slot.
///
/// # Side effects
///
/// Writes 8 bytes at frame offset 16.
pub fn store_return_value_i64<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    value: inkwell::values::IntValue<'ctx>,
) -> Result<(), String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    // Widen to i64 if narrower (e.g., i1 bool or i32).
    let v_i64 = if value.get_type() != ctx.i64_type() {
        builder
            .build_int_z_extend(value, ctx.i64_type(), "ret_widen")
            .map_err(|e| format!("ret widen: {e}"))?
    } else {
        value
    };
    builder
        .build_store(slot, v_i64)
        .map_err(|e| format!("store_return_value_i64: {e}"))?;
    Ok(())
}

/// Store a typed pointer return value in the return slot at offset 16.
///
/// The pointer is stored as an i64 (ptr_to_int) in the first 8 bytes of the slot.
///
/// # Side effects
///
/// Writes 8 bytes at frame offset 16.
pub fn store_return_value_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    value: PointerValue<'ctx>,
) -> Result<(), String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    let as_i64 = builder
        .build_ptr_to_int(value, ctx.i64_type(), "ret_ptr_int")
        .map_err(|e| format!("ret ptr_to_int: {e}"))?;
    builder
        .build_store(slot, as_i64)
        .map_err(|e| format!("store_return_value_ptr: {e}"))?;
    Ok(())
}

/// Store a `{i64, i64}` errors ABI result in the return slot at offset 16.
///
/// Layout: field0 (error_ptr i64) at slot+0, field1 (success_value i64) at slot+8.
/// This matches the `{i64, i64}` errors ABI used throughout M7/M8 codegen.
///
/// # Side effects
///
/// Writes 16 bytes at frame offset 16.
pub fn store_return_value_errors<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    error_ptr_i64: inkwell::values::IntValue<'ctx>,
    success_i64: inkwell::values::IntValue<'ctx>,
) -> Result<(), String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    // field0 = error_ptr at slot+0
    builder
        .build_store(slot, error_ptr_i64)
        .map_err(|e| format!("store_errors_field0: {e}"))?;
    // field1 = success at slot+8
    let slot8 = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                slot,
                &[ctx.i64_type().const_int(8, false)],
                "ret_slot8",
            )
            .map_err(|e| format!("ret_slot8 gep: {e}"))?
    };
    builder
        .build_store(slot8, success_i64)
        .map_err(|e| format!("store_errors_field1: {e}"))?;
    Ok(())
}

/// Store an f64 (float) return value in the return slot at offset 16.
///
/// The f64 is bitcast to i64 before storing so both the STORE and LOAD sides use the same
/// 8-byte integer representation. The return slot is 16 bytes; only the first 8 are used.
///
/// # Side effects
///
/// Writes 8 bytes at frame offset 16.
pub fn store_return_value_f64<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    value: inkwell::values::FloatValue<'ctx>,
) -> Result<(), String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    // Bitcast f64 → i64 so the slot stores the raw IEEE-754 bits. The matching load
    // does the inverse bitcast. Storing the f64 directly would mismatch the i64-typed
    // slot pointer and produce an LLVM type error.
    let as_i64 = builder
        .build_bit_cast(value, ctx.i64_type(), "ret_f_to_i")
        .map_err(|e| format!("store_return_value_f64 bitcast: {e}"))?
        .into_int_value();
    builder
        .build_store(slot, as_i64)
        .map_err(|e| format!("store_return_value_f64: {e}"))?;
    Ok(())
}

/// Load the f64 (float) return value from the return slot at offset 16.
///
/// Loads the 8-byte i64 and bitcasts back to f64 — the inverse of `store_return_value_f64`.
///
/// # Side effects
///
/// None — read only.
pub fn load_return_value_f64<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    name: &str,
) -> Result<inkwell::values::FloatValue<'ctx>, String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    let as_i64 = builder
        .build_load(ctx.i64_type(), slot, &format!("{name}_i64"))
        .map_err(|e| format!("load_return_value_f64 load: {e}"))?
        .into_int_value();
    let f_val = builder
        .build_bit_cast(as_i64, ctx.f64_type(), name)
        .map_err(|e| format!("load_return_value_f64 bitcast: {e}"))?
        .into_float_value();
    Ok(f_val)
}

/// The strongest alignment ANY frame-interior i128 slot can honestly claim.
///
/// The composed state-machine frame is a raw `ynz_alloc_zeroed` (malloc) block laid
/// out at 8-byte slot granularity (`build_frame_layouts`): the return slot sits at
/// byte offset 16 and the `number errors` staging slot at an arbitrary 8-multiple
/// offset, so a 16-byte i128 slot is guaranteed 8-aligned — and no more. Without an
/// explicit claim, LLVM defaults an i128 load/store to the type's ABI alignment
/// (datalayout `i128:128` → `align 16`); optimized X86 ISel honors that claim,
/// selects `movaps` (alignment-requiring), and faults on an odd-multiple-of-8 slot —
/// the v0.3-M7 Phase-1 root-caused SIGSEGV class (plan
/// `2026-07-04-v0-3-m7-optimizer-pipeline`, audit.md Phase-1 Paper-Trace). Every
/// i128 load/store whose pointer is a frame byte-offset GEP — or an EC ok-word that
/// points at such a slot — MUST claim exactly this alignment. Backend `-O0` happens
/// to lower i128 memory ops alignment-indifferently (movq pairs), which is the only
/// reason the false claim ever looked green.
pub const FRAME_I128_SLOT_ALIGN: u32 = 8;

/// Claim [`FRAME_I128_SLOT_ALIGN`] on a frame-interior i128 load/store instruction.
///
/// # Side effects
///
/// Mutates the instruction's alignment metadata; no IR is added or removed.
pub fn claim_frame_i128_align(inst: inkwell::values::InstructionValue<'_>) -> Result<(), String> {
    inst.set_alignment(FRAME_I128_SLOT_ALIGN)
        .map_err(|e| format!("set i128 frame-slot alignment: {e}"))
}

/// Claim the correct alignment on an i128 memory op whose SOURCE pointer has
/// ARBITRARY provenance (it may or may not be frame-interior).
///
/// Keeps LLVM's ABI `align 16` only when `source` is the direct result of an
/// `alloca` that itself carries alignment >= 16 — the one provenance test that is
/// airtight (an alloca's own alignment IS the address guarantee). Every other
/// provenance (frame byte-offset GEPs, SM staged-param pointers, values laundered
/// through phi/select/calls) downgrades to the [`FRAME_I128_SLOT_ALIGN`] floor via
/// [`claim_frame_i128_align`]. A false negative here only costs an unaligned-tolerant
/// lowering; a false positive would be the v0.3-M7 Phase-1 SIGSEGV class — so the
/// test stays deliberately narrow.
///
/// # Side effects
///
/// May mutate `inst`'s alignment metadata; no IR is added or removed.
pub fn claim_i128_align_by_provenance<'ctx>(
    inst: inkwell::values::InstructionValue<'ctx>,
    source: PointerValue<'ctx>,
) -> Result<(), String> {
    let is_16_aligned_alloca = source
        .as_instruction()
        .filter(|def| def.get_opcode() == inkwell::values::InstructionOpcode::Alloca)
        .and_then(|def| def.get_alignment().ok())
        .is_some_and(|align| align >= 16);
    if is_16_aligned_alloca {
        // ABI `align 16` is provably honest: the address is a >=16-aligned alloca.
        return Ok(());
    }
    claim_frame_i128_align(inst)
}

/// The alignment every frame-embedded SHAPE region is rounded up to at runtime.
///
/// A shape crossing local lives INLINE in the composed frame's 8-byte slot region
/// (`shape_frame_slots` sizes it; `shape_frame_region_ptr` wires it), but the pointer
/// to that region escapes: field GEPs, whole-struct load/store copies (the
/// `background` spawn heap copy, `.copy()`), and every callee the shape is passed to
/// all read through it at the shape struct's LLVM ABI alignment — `align 16` the
/// moment the shape carries a `number` (i128) field. i128 slots at fixed frame offsets
/// downgrade to [`FRAME_I128_SLOT_ALIGN`] via `claim_i128_align_by_provenance` once the
/// pointer is known to be frame-interior. But shape consumers are type-generic field
/// loads shared with heap callers, which have no provenance proof and must respect the
/// ABI claim globally. The return slot at fixed ABI offset 16 and the staging slot
/// cannot move. So the frame honors the ABI claim instead of downgrading it: the region
/// pointer is rounded up to this alignment at wire time and the layout reserves
/// [`FRAME_SHAPE_REGION_SLACK_SLOTS`] of slack so the rounded region still fits. Optimized X86 ISel selects `movaps` for an `align 16` i128
/// field load; at a frame offset that is 8 mod 16 (`region = base + 40`, field at
/// `+192`) that is the hotfix `bgarg-number` SIGSEGV (a shape with a `number` field,
/// copied for a `background` spawn from the spawner's frame; `--no-optimize` hid it
/// because `-O0` lowers i128 ops alignment-indifferently — the same tell as the
/// v0.3-M7 Phase-1 class above).
///
/// 16 is the ceiling: every field payload is ≤ 16 bytes (the widest, i128, has ABI
/// alignment 16) and the false-sharing pad wrapper `{ T, [pad x i8] }` inherits `T`'s
/// alignment, so no shape struct can demand more. `build_module` refuses to lower a
/// shape whose measured ABI alignment exceeds this (the compile-time link between this
/// constant and the TargetData truth).
pub const FRAME_SHAPE_REGION_ALIGN: u32 = 16;

/// Extra 8-byte slots reserved per frame-embedded shape so a region rounded up to
/// [`FRAME_SHAPE_REGION_ALIGN`] still fits: rounding moves the start by at most
/// `FRAME_SHAPE_REGION_ALIGN - FRAME_LOCAL_SLOT_SIZE` bytes.
pub const FRAME_SHAPE_REGION_SLACK_SLOTS: usize =
    ((FRAME_SHAPE_REGION_ALIGN as u64 - FRAME_LOCAL_SLOT_SIZE) / FRAME_LOCAL_SLOT_SIZE) as usize;

/// [`FRAME_SHAPE_REGION_SLACK_SLOTS`] in bytes: what a union region of a frame layout reserves beyond
/// its slot so that [`frame_region_ptr`] can round the region up to [`FRAME_SHAPE_REGION_ALIGN`].
pub const FRAME_SHAPE_REGION_SLACK_BYTES: u64 =
    FRAME_SHAPE_REGION_SLACK_SLOTS as u64 * FRAME_LOCAL_SLOT_SIZE;

/// The ONE producer of a frame-embedded shape's region pointer: `frame_ptr + byte_offset`
/// rounded up to [`FRAME_SHAPE_REGION_ALIGN`].
///
/// Every consumer (field GEPs, embed memcpys, the `background` heap copy, callee
/// arguments) reads the pointer this returns from the crossing local's ptr alloca — no
/// site recomputes the region from the slot index. The rounding is done on the address
/// at runtime rather than statically in the layout because a composed child sub-frame
/// is embedded at an arbitrary 8-multiple offset inside its parent, so only the final
/// address knows its own alignment; the result is stable across resumes because the
/// frame allocation never moves for a task's lifetime.
///
/// # Side effects
///
/// Emits a GEP, a ptr→int, an add, an and-mask, and an int→ptr; no memory access.
pub fn shape_frame_region_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    byte_offset: u64,
    name: &str,
) -> Result<PointerValue<'ctx>, String> {
    debug_assert_eq!(byte_offset % FRAME_LOCAL_SLOT_SIZE, 0, "shape frame region offset must be slot-aligned; the slack slot covers a round-up of at most one slot");
    let i64t = ctx.i64_type();
    let raw = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                frame_ptr,
                &[i64t.const_int(byte_offset, false)],
                &format!("{name}_frame_region"),
            )
            .map_err(|e| format!("sm shape frame GEP {name}: {e}"))?
    };
    let bits = builder
        .build_ptr_to_int(raw, i64t, &format!("{name}_frame_region_bits"))
        .map_err(|e| format!("sm shape frame region ptr_to_int {name}: {e}"))?;
    let bumped = builder
        .build_int_add(
            bits,
            i64t.const_int(u64::from(FRAME_SHAPE_REGION_ALIGN) - 1, false),
            &format!("{name}_frame_region_bump"),
        )
        .map_err(|e| format!("sm shape frame region bump {name}: {e}"))?;
    let aligned_bits = builder
        .build_and(
            bumped,
            i64t.const_int(!(u64::from(FRAME_SHAPE_REGION_ALIGN) - 1), false),
            &format!("{name}_frame_region_mask"),
        )
        .map_err(|e| format!("sm shape frame region mask {name}: {e}"))?;
    builder
        .build_int_to_ptr(
            aligned_bits,
            ctx.ptr_type(AddressSpace::default()),
            &format!("{name}_frame_region_aligned"),
        )
        .map_err(|e| format!("sm shape frame region int_to_ptr {name}: {e}"))
}

/// Store a decimal128 (i128) return value in the 16-byte return slot at offset 16.
///
/// The i128 exactly fills the 16-byte slot. It is stored as a single i128 load rather
/// than as two i64 halves so that the return slot doubles as a stable heap-resident
/// value the wrapper can load directly — no intermediate alloca required.
///
/// # Side effects
///
/// Writes 16 bytes at frame offset 16.
pub fn store_return_value_i128<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    value: inkwell::values::IntValue<'ctx>,
) -> Result<(), String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    let st = builder
        .build_store(slot, value)
        .map_err(|e| format!("store_return_value_i128: {e}"))?;
    // The return slot is only 8-aligned (frame-interior) — claim that, not ABI 16.
    claim_frame_i128_align(st)?;
    Ok(())
}

/// Load the decimal128 (i128) return value from the 16-byte return slot at offset 16.
///
/// The inverse of `store_return_value_i128`. The slot is 16 bytes = exactly the size
/// of an i128, so this is a direct load with no GEP arithmetic — but only 8-aligned
/// (see [`FRAME_I128_SLOT_ALIGN`]), which the load claims explicitly.
///
/// # Side effects
///
/// None — read only.
pub fn load_return_value_i128<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    name: &str,
) -> Result<inkwell::values::IntValue<'ctx>, String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    let v = builder
        .build_load(ctx.i128_type(), slot, name)
        .map_err(|e| format!("load_return_value_i128: {e}"))?
        .into_int_value();
    // The return slot is only 8-aligned (frame-interior) — claim that, not ABI 16.
    let inst = v
        .as_instruction_value()
        .ok_or("load_return_value_i128: load has no instruction value")?;
    claim_frame_i128_align(inst)?;
    Ok(v)
}

/// Load the i64 return value from the return slot at offset 16.
///
/// Used by the parent frame or top-level driver after a child returns Ready.
///
/// # Side effects
///
/// None — read only.
pub fn load_return_value_i64<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    name: &str,
) -> Result<inkwell::values::IntValue<'ctx>, String> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    let v = builder
        .build_load(ctx.i64_type(), slot, name)
        .map_err(|e| format!("load_return_value_i64: {e}"))?
        .into_int_value();
    Ok(v)
}

/// Load the `{i64, i64}` errors ABI result from the return slot at offset 16.
///
/// Returns `(error_ptr_i64, success_i64)` — field0 and field1.
///
/// # Side effects
///
/// None — read only.
pub fn load_return_value_errors<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
) -> Result<
    (
        inkwell::values::IntValue<'ctx>,
        inkwell::values::IntValue<'ctx>,
    ),
    String,
> {
    let slot = return_slot_ptr(ctx, builder, frame_ptr)?;
    let error_ptr = builder
        .build_load(ctx.i64_type(), slot, "ret_err")
        .map_err(|e| format!("load_errors_field0: {e}"))?
        .into_int_value();
    let slot8 = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                slot,
                &[ctx.i64_type().const_int(8, false)],
                "ret_slot8_r",
            )
            .map_err(|e| format!("ret_slot8_r gep: {e}"))?
    };
    let success = builder
        .build_load(ctx.i64_type(), slot8, "ret_ok")
        .map_err(|e| format!("load_errors_field1: {e}"))?
        .into_int_value();
    Ok((error_ptr, success))
}

/// Load the `sleep_handle` pointer from the frame (offset 8).
///
/// Returns `null` if no handle is stored (the slot is zeroed on frame allocation).
///
/// # Side effects
///
/// None — read only.
pub fn load_sleep_handle<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
) -> Result<PointerValue<'ctx>, String> {
    let ptr_ty = ctx.ptr_type(AddressSpace::default());
    // SAFETY: FRAME_OFFSET_SLEEP_HANDLE=8 is within every valid frame (header is 32 bytes).
    let slot = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                frame_ptr,
                &[ctx.i64_type().const_int(FRAME_OFFSET_SLEEP_HANDLE, false)],
                "h_slot",
            )
            .map_err(|e| format!("sleep_handle gep: {e}"))?
    };
    let handle = builder
        .build_load(ptr_ty, slot, "sleep_handle")
        .map_err(|e| format!("load_sleep_handle: {e}"))?
        .into_pointer_value();
    Ok(handle)
}

/// Store a `sleep_handle` pointer in the frame (offset 8).
///
/// Called after `ynz_rt_async_sleep_create` to persist the handle across suspension.
/// Store `null` when the handle has been consumed (poll returned Ready).
///
/// # Side effects
///
/// Mutates frame offset 8. The handle must remain valid until the next poll returns Ready.
pub fn store_sleep_handle<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    handle: PointerValue<'ctx>,
) -> Result<(), String> {
    // SAFETY: same offset guarantee as load_sleep_handle.
    let slot = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                frame_ptr,
                &[ctx.i64_type().const_int(FRAME_OFFSET_SLEEP_HANDLE, false)],
                "h_slot_wr",
            )
            .map_err(|e| format!("sleep_handle store gep: {e}"))?
    };
    builder
        .build_store(slot, handle)
        .map_err(|e| format!("store_sleep_handle: {e}"))?;
    Ok(())
}

/// Load an i64 local from the frame at slot index `idx` (0-based, after the header).
///
/// Slot `idx` is at byte offset `FRAME_OFFSET_LOCALS_START + idx * FRAME_LOCAL_SLOT_SIZE`.
///
/// # Flow
///
/// GEP into the frame at the slot's byte offset, load i64.
pub fn load_local_slot<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    idx: usize,
    name: &str,
) -> Result<inkwell::values::IntValue<'ctx>, String> {
    let byte_offset = FRAME_OFFSET_LOCALS_START + (idx as u64) * FRAME_LOCAL_SLOT_SIZE;
    let slot = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                frame_ptr,
                &[ctx.i64_type().const_int(byte_offset, false)],
                &format!("{name}_slot"),
            )
            .map_err(|e| format!("local gep [{idx}]: {e}"))?
    };
    let val = builder
        .build_load(ctx.i64_type(), slot, name)
        .map_err(|e| format!("local load [{idx}]: {e}"))?
        .into_int_value();
    Ok(val)
}

/// Store an i64 value into the frame's local slot at index `idx` (0-based, after the header).
///
/// # Side effects
///
/// Mutates one i64 slot in the frame. The stored value persists across suspension.
pub fn store_local_slot<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    idx: usize,
    value: inkwell::values::IntValue<'ctx>,
) -> Result<(), String> {
    let byte_offset = FRAME_OFFSET_LOCALS_START + (idx as u64) * FRAME_LOCAL_SLOT_SIZE;
    let slot = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                frame_ptr,
                &[ctx.i64_type().const_int(byte_offset, false)],
                &format!("ls_{idx}"),
            )
            .map_err(|e| format!("local store gep [{idx}]: {e}"))?
    };
    // Widen to i64 if the value is narrower (e.g., i32 resume_point, i1 bool).
    let val_i64 = if value.get_type() != ctx.i64_type() {
        builder
            .build_int_z_extend(value, ctx.i64_type(), "widen")
            .map_err(|e| format!("local widen [{idx}]: {e}"))?
    } else {
        value
    };
    builder
        .build_store(slot, val_i64)
        .map_err(|e| format!("local store [{idx}]: {e}"))?;
    Ok(())
}

/// Return a GEP pointer to the 16-byte `number errors` staging slot at `staging_byte_offset`.
///
/// The staging slot stores the raw i128 decimal128 value between the point where the resume
/// function writes the success value and the point where the wrapper reads the EC ok-pointer.
/// The slot lives inside the composed frame (after own-local slots, before child sub-frames)
/// so it is freed automatically when the frame drops — no extra `ynz_free` needed.
///
/// `staging_byte_offset` is the absolute byte offset within the composed frame, computed by
/// `build_frame_layouts` and stored in `FrameLayout::number_errors_staging_offset`.
///
/// # Side effects
///
/// None — produces a pointer without reading or writing it.
pub fn number_errors_staging_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    staging_byte_offset: u64,
) -> Result<PointerValue<'ctx>, String> {
    // SAFETY: staging_byte_offset is within the composed frame (build_frame_layouts guarantees it).
    let ptr = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                frame_ptr,
                &[ctx.i64_type().const_int(staging_byte_offset, false)],
                "num_err_staging_ptr",
            )
            .map_err(|e| format!("number_errors_staging_ptr gep: {e}"))?
    };
    Ok(ptr)
}

/// Return a GEP pointer to the embedded child sub-frame at `child_byte_offset` within `parent_frame`.
///
/// The child's resume function receives this pointer as its `frame_ptr` argument.
/// The child's frame header is initialised by the parent before the first child-resume call.
///
/// # Side effects
///
/// None — produces a pointer without reading or writing.
pub fn child_frame_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    parent_frame: PointerValue<'ctx>,
    child_byte_offset: u64,
    name: &str,
) -> Result<PointerValue<'ctx>, String> {
    // SAFETY: child_byte_offset is within the parent frame (caller's FrameLayout guarantee).
    let ptr = unsafe {
        builder
            .build_gep(
                ctx.i8_type(),
                parent_frame,
                &[ctx.i64_type().const_int(child_byte_offset, false)],
                name,
            )
            .map_err(|e| format!("child_frame_ptr gep: {e}"))?
    };
    Ok(ptr)
}

/// Allocate a state-machine frame on the heap using `ynz_alloc`.
///
/// # Flow
///
/// 1. Call `ynz_alloc(total_frame_size)` to get a heap pointer.
/// 2. Zero the sleep_handle slot (offset 8) to mark "no in-flight sleep".
/// 3. Set resume_point = 0 (initial state).
///
/// The caller is responsible for writing parameter values to local slots (offset 32+).
/// Child sub-frame headers are initialised by the parent on first call to each child.
///
/// # Failure modes
///
/// Propagates `ynz_alloc` failures as `Err(String)`.
///
/// # Side effects
///
/// Heap-allocates `total_frame_size` bytes. Caller MUST free via `ynz_free` after the
/// state machine completes (or via the frame's drop guard on cancellation).
pub fn alloc_frame<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    rt: &RuntimeDecls<'ctx>,
    total_frame_size: u64,
) -> Result<PointerValue<'ctx>, String> {
    let size_val = ctx.i64_type().const_int(total_frame_size, false);
    // Use ynz_alloc_zeroed so ALL frame fields (including the recursion_slot pointer) start
    // as null. ynz_alloc gives uninitialized memory; a non-null garbage value in the
    // recursion_slot would cause SpawnStateFnFuture::Drop to chase the garbage pointer on
    // cancellation before the codegen writes the real recursion-child pointer there.
    let frame_ptr = builder
        .build_call(rt.ynz_alloc_zeroed, &[size_val.into()], "sm_frame")
        .map_err(|e| format!("alloc_frame: {e}"))?
        .try_as_basic_value()
        .basic()
        .ok_or("ynz_alloc_zeroed returned void")?
        .into_pointer_value();

    // sleep_handle and resume_point are already zero from ynz_alloc_zeroed.
    // Explicit stores are kept for clarity and SSA value correctness.
    let null_ptr = ctx.ptr_type(AddressSpace::default()).const_null();
    store_sleep_handle(ctx, builder, frame_ptr, null_ptr)?;

    // Set initial resume_point = 0.
    store_resume_point(ctx, builder, frame_ptr, 0)?;

    Ok(frame_ptr)
}

/// Free a state-machine frame allocated by `alloc_frame`.
///
/// Must be called after the top-level driver completes (state machine done normally).
/// The RAII drop guard in `SpawnStateFnFuture` handles the spawn path.
///
/// # Side effects
///
/// Frees the heap memory. `frame_ptr` is invalid after this call.
pub fn free_frame<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    rt: &RuntimeDecls<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    total_frame_size: u64,
) -> Result<(), String> {
    let size_val = ctx.i64_type().const_int(total_frame_size, false);
    builder
        .build_call(rt.ynz_free, &[frame_ptr.into(), size_val.into()], "sm_free")
        .map_err(|e| format!("free_frame: {e}"))?;
    Ok(())
}

/// Emit the poll-and-yield sequence for a `wait sleep(ms)` call inside a state machine.
///
/// # Flow
///
/// This is called at state N (the continuation state after a `wait`):
///
/// 1. Load the sleep handle from `frame[FRAME_OFFSET_SLEEP_HANDLE]`.
/// 2. Call `ynz_rt_async_sleep_poll(handle, waker_ctx)`.
/// 3. If Ready (0): clear handle slot to null, branch to `continue_bb` (post-wait code).
/// 4. If Pending (1): set `resume_point = continuation_state` (already set before suspension),
///    branch to `pending_bb` (caller returns 1).
///
/// # Side effects
///
/// - On Ready: frees the `Pin<Box<Sleep>>` via the runtime (poll returns 0 = box is dropped).
/// - Mutates `frame[FRAME_OFFSET_SLEEP_HANDLE]` (clears to null on Ready).
pub fn emit_sleep_poll_branch<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    rt: &RuntimeDecls<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    waker_ctx: PointerValue<'ctx>,
    continue_bb: inkwell::basic_block::BasicBlock<'ctx>,
    pending_bb: inkwell::basic_block::BasicBlock<'ctx>,
) -> Result<(), String> {
    let handle = load_sleep_handle(ctx, builder, frame_ptr)?;

    let poll_result = builder
        .build_call(
            rt.ynz_rt_async_sleep_poll,
            &[handle.into(), waker_ctx.into()],
            "poll",
        )
        .map_err(|e| format!("sleep_poll call: {e}"))?
        .try_as_basic_value()
        .basic()
        .ok_or("ynz_rt_async_sleep_poll returned void")?
        .into_int_value();

    let is_ready = builder
        .build_int_compare(
            inkwell::IntPredicate::EQ,
            poll_result,
            ctx.i32_type().const_int(0, false),
            "is_ready",
        )
        .map_err(|e| format!("poll cmp: {e}"))?;

    builder
        .build_conditional_branch(is_ready, continue_bb, pending_bb)
        .map_err(|e| format!("poll branch: {e}"))?;

    Ok(())
}

/// Pipeline configuration for [`default_target_machine`] and
/// [`run_mid_end_pipeline`] (v0.3-M7 Phases 2–3).
///
/// One config drives BOTH optimization stages so they can never disagree on tier:
/// the backend level passed to `create_target_machine` (ISel / regalloc /
/// scheduling) and the mid-end new-PM pipeline string derived by
/// [`PipelineConfig::mid_end_pipeline`] (mem2reg / SROA / DCE / inlining via
/// `Module::run_passes`). It is threaded through the ONE authoritative constructor;
/// it never grows a second, independently-configured `TargetMachine` construction
/// (risk R4 — the authoritative-derivation twin-drift class the single constructor
/// eliminates).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PipelineConfig {
    /// Backend (ISel / regalloc / scheduling) optimization level for the machine.
    /// The mid-end IR pipeline rides this same field via
    /// [`PipelineConfig::mid_end_pipeline`] — one tier knob, two stages.
    pub opt_level: OptimizationLevel,
}

impl PipelineConfig {
    /// The escape-hatch tier: no backend optimization, no mid-end pipeline —
    /// byte-for-byte the pre-v0.3-M7 `ynz build` behavior. Selected by
    /// `ynz build --no-optimize` (via `YNZ_NO_OPTIMIZE=1`).
    pub fn o0() -> Self {
        PipelineConfig {
            opt_level: OptimizationLevel::None,
        }
    }

    /// The shipped default tier (v0.3-M7 Phase 3): backend `-O2`
    /// (`OptimizationLevel::Default`) + mid-end `default<O2>`.
    ///
    /// Recorded tier choice: `default<O2>` over `Os`/`O1`. NO tier met the
    /// roadmap's original <10% wall-clock budget on `examples/pirates-roster/`
    /// (O2 +137%, Os +126%, O1 +122% over the 320ms O0 baseline); the budget was
    /// renegotiated to an absolute ~+400ms / ~2.2x frame (Patrick-signed FRAGO 008,
    /// plan 2026-07-04-v0-3-m7-optimizer-pipeline audit.md). O2 ships within that
    /// frame because Os saves only ~5% compile time and O1's inlining masks the
    /// R9 UB class.
    pub fn optimized() -> Self {
        PipelineConfig {
            opt_level: OptimizationLevel::Default,
        }
    }

    /// The new-PM pipeline string for the mid-end stage, in `opt -passes=` syntax
    /// (the exact API shape the Phase 0 spike proved against inkwell 0.9.0 —
    /// `scratch/opt-pipeline-spike/api-shape.md`). `None` means "skip `run_passes`
    /// entirely" — the O0 escape hatch must reproduce the pre-M7 artifact
    /// byte-for-byte, and even `default<O0>` is not a guaranteed no-op.
    pub fn mid_end_pipeline(&self) -> Option<&'static str> {
        match self.opt_level {
            OptimizationLevel::None => None,
            _ => Some("default<O2>"),
        }
    }
}

/// Resolve the pipeline tier from the process environment — the single authoritative
/// reader every emission path consults (mirrors `ynz_typeck::no_auto_parallel_env` /
/// `soa_force_env`: main.rs sets the vars BEFORE the first salsa call, this helper is
/// the one predicate).
///
/// Precedence (highest first):
/// 1. `YNZ_NO_OPTIMIZE=1` — set by the user-facing `ynz build --no-optimize` flag;
///    explicit user intent outranks the harness hint (the same subordination
///    `YNZ_SOA_FORCE` documents against `--no-auto-parallel`).
/// 2. `YNZ_OPT_FORCE` — dev/bench-only harness override (v0.3-M7 Phase 7's A/B
///    benchmark rides it), never a shipped user surface. Accepted values:
///    `0`/`o0`/`none` force the O0 tier; `2`/`o2`/`default` force the optimized
///    tier; anything else is ignored (dev-only surface — fail open to the default).
/// 3. Default: [`PipelineConfig::optimized`] — `ynz build` optimizes by default.
///
/// Latent hazard (same class as the documented `YNZ_NO_AUTO_PARALLEL` note in
/// `emit.rs`): long-lived `ynz watch` / LSP processes would not invalidate memoized
/// codegen when these vars change between rebuilds — salsa has no env visibility.
/// Same deferral, same trigger (`ynz watch --no-optimize` or LSP codegen).
pub fn pipeline_config_from_env() -> PipelineConfig {
    if std::env::var("YNZ_NO_OPTIMIZE").is_ok_and(|v| v == "1") {
        return PipelineConfig::o0();
    }
    match std::env::var("YNZ_OPT_FORCE").as_deref() {
        Ok("0") | Ok("o0") | Ok("none") => PipelineConfig::o0(),
        Ok("2") | Ok("o2") | Ok("default") => PipelineConfig::optimized(),
        _ => PipelineConfig::optimized(),
    }
}

/// Run the mid-end LLVM pass pipeline over `module` per `config` — the sibling of
/// [`default_target_machine`] (v0.3-M7 Phase 3), consuming the API shape the Phase 0
/// spike recorded (`scratch/opt-pipeline-spike/api-shape.md`): inkwell 0.9.0's
/// `Module::run_passes(passes, &TargetMachine, PassBuilderOptions)`.
///
/// Call AFTER IR emission + `module.verify()` and BEFORE object emission
/// (`write_to_memory_buffer`). A no-op at the O0 tier (`mid_end_pipeline() == None`)
/// so the `--no-optimize` escape hatch reproduces the pre-M7 pipeline exactly.
pub fn run_mid_end_pipeline(
    module: &Module,
    machine: &TargetMachine,
    config: PipelineConfig,
) -> Result<(), String> {
    let Some(passes) = config.mid_end_pipeline() else {
        return Ok(());
    };
    module
        .run_passes(
            passes,
            machine,
            inkwell::passes::PassBuilderOptions::create(),
        )
        .map_err(|e| {
            format!(
                "LLVM: mid-end pass pipeline `{passes}` failed: {}",
                e.to_string()
            )
        })
}

/// Construct THE LLVM `TargetMachine` — the single authoritative constructor for the
/// whole crate (v0.3-M7 Phase 2 closes risk R4: exactly ONE `create_target_machine`
/// call site exists, here).
///
/// `target_triple` is `None` for the host default triple (the normal `ynz build`
/// path and the frame-layout sizing query) or `Some(triple)` for an explicit
/// cross-compilation/test override — the former `emit_artifact` inline override
/// branch now routes through here too, so the two paths can never drift on
/// CPU/features/reloc/code-model/opt-level.
///
/// Both `emit_artifact` and `frame_layouts_query` must use this single constructor so their
/// data-layout strings are byte-identical. A divergent data-layout string between the emitter
/// and the query would produce wrong `n_locals` counts for shape-typed crossing locals, causing
/// silent frame mis-sizing (Guard G1 — see docs/internal/implementation/IMP-no-function-coloring.md "Cross-Module Frame Layouts").
///
/// Always initializes x86 targets before creating the machine. Callers that already initialize
/// x86 may call it redundantly — double-init is a no-op per LLVM.
pub fn default_target_machine(
    target_triple: Option<&str>,
    config: PipelineConfig,
) -> Result<TargetMachine, String> {
    Target::initialize_x86(&InitializationConfig::default());
    let triple = match target_triple {
        None => TargetMachine::get_default_triple(),
        Some(t) => inkwell::targets::TargetTriple::create(t),
    };
    let target = Target::from_triple(&triple)
        .map_err(|e| format!("LLVM: no target for triple {:?}: {e}", triple.as_str()))?;
    target
        .create_target_machine(
            &triple,
            "generic",
            "",
            config.opt_level,
            RelocMode::Default,
            CodeModel::Default,
        )
        .ok_or_else(|| "LLVM: failed to create target machine".to_string())
}

/// Return a pointer to the frame region at `region_byte_offset` within `frame_ptr` (a union slot a
/// `UnionRegion` reserves), rounded up to [`FRAME_SHAPE_REGION_ALIGN`] by [`shape_frame_region_ptr`]:
/// a union slot holds shape variants whose `number` fields are `align 16` i128 loads, and the
/// region's frame offset is only 8-aligned (a child sub-frame sits at any 8-multiple of its parent).
/// `UnionRegion::size` includes the slack. Produces a pointer without reading or writing it.
///
/// Time: O(1)  Space: O(1)
pub fn frame_region_ptr<'ctx>(
    ctx: &'ctx Context,
    builder: &inkwell::builder::Builder<'ctx>,
    frame_ptr: PointerValue<'ctx>,
    region_byte_offset: u64,
    name: &str,
) -> Result<PointerValue<'ctx>, String> {
    // The offset comes from `FrameLayout::union_regions`, which reserved the slack the rounding uses.
    shape_frame_region_ptr(ctx, builder, frame_ptr, region_byte_offset, name)
}
