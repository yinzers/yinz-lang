//! THE authoritative answer to one question: **what is an owned, independent copy of a value
//! of this type?**
//!
//! Before this module the question had two independent answers living in
//! `ynz-codegen`'s `emit.rs` — `copy_lowering_arm` (for `.copy()`) and
//! `prepare_bg_arg_for_ctx` (for a `background` argument) — and *both* defaulted to handing
//! back the receiver's own pointer: `copy_lowering_arm`'s `AliasNoOp` variant, and
//! `prepare_bg_arg_for_ctx`'s `array<pointer-elem>` branch plus its `_` arm. The two agreed
//! only by comment (the bg-arg arms cited `.copy()` as their justification), which is exactly
//! the twin-derivation class `.claude/rules/authoritative-derivation.md` bans. One live
//! use-after-free and one live silent-wrong answer came out of the pair.
//!
//! Both call sites now consume [`owned_copy_plan`]. Nothing re-derives it.
//!
//! ## The ruling this table encodes (Patrick, 2026-09-06)
//!
//! `.copy()` returns a genuinely independent value for every type where independence is
//! meaningful, and is a COMPILE ERROR where it is not. Nothing silently aliases, ever. There
//! are exactly two buckets — a real copy, or a [`CopyRefusal`] the user can read.
//!
//! "Independence is meaningful" means *the value has state something could change*. For a
//! type whose contents can never change — `int`, an `options` tag, a `range` — the
//! receiver already IS an independent value in every observable sense, so returning it is a
//! copy rather than an alias. That is [`OwnedCopy::ReceiverIsCopy`] /
//! [`OwnedCopy::FrameLocalImmutable`], not a stub.
//!
//! ## What a copy owns
//!
//! A copy owns a copy of everything the value owns, all the way down: a shape's string, array,
//! map, nested-shape, `maybe` and union fields and its channel reference ([`OwnedCopy::ShapeMemcpy`]),
//! a map's values ([`OwnedCopy::MapClone`]), an array's items ([`ElemCopy::Nested`]). A value a
//! store takes by move (`heap_moves`) keeps its heap and copies nothing, and a `let` view
//! (`non_owned_reads`) owns nothing. `ynz-codegen`'s release table frees exactly what the copy
//! allocates, and a parity test holds the two tables together.

use crate::types::{is_bignum, type_name, Type};

/// How to produce an owned, independent copy of a value of some type — or why one cannot
/// exist. Exhaustive over `Type` via [`owned_copy_plan`], which has no `_` arm, so a new
/// `Type` variant fails to compile until someone says what its `.copy()` does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnedCopy {
    /// The receiver's bits ARE the copy, for every consumer: an immediate (`int`, `float`,
    /// `bool`, an `options` i8 tag). Nothing can change what is behind it, so a second name
    /// for the same bits is indistinguishable from a second value.
    ReceiverIsCopy,
    /// A `string` (and a `sensitive string`, the same pointer): a fresh heap copy of the bytes
    /// (`ynz_string_clone`), so the copy and the receiver own two strings. Nothing changes a
    /// string in place, but the scope-exit release frees a heap string once, so two holders of
    /// one pointer would free it twice. The one copy a store makes of a borrowed string
    /// (`IMP-strings.md` "String Ownership and Release"); `.copy()` and a `background`
    /// argument ask for the same one.
    StringClone,
    /// Immutable contents behind a pointer into the PRODUCING FRAME's storage — a
    /// `decimal128` number today. `.copy()` may hand back the receiver (same frame, nothing
    /// can mutate it); a `background` argument may NOT, because the frame dies while the task
    /// still holds the pointer, so it must be re-homed first. `heap_cell` names the re-homing
    /// mechanism the spawn path has for this type, or [`HeapCell::None`] when it has none and
    /// must refuse.
    FrameLocalImmutable { heap_cell: HeapCell },
    /// A `shape`: copy the struct's own bytes into fresh storage, then a copy of every heap
    /// field (see "What a copy owns" in this module's header).
    ShapeMemcpy,
    /// `fixed<T>`: copy the N inline cells into a fresh slot.
    FixedMemcpy,
    /// `array<T>`: a fresh header and buffer. `elem` says whether the element cells are
    /// finished once byte-copied or must themselves be copied.
    ArrayClone { elem: ElemCopy },
    /// `map<K, V>`: a fresh header and its four buffers, and a copy of every heap value.
    MapClone,
    /// `maybe<T>`: a fresh envelope cell, plus the payload for the inner types whose payload
    /// is itself copied by the shared maybe-ownership core.
    MaybeCellClone,
    /// No independent copy of this type exists. A compile-time refusal with teaching text.
    Refused(CopyRefusal),
}

/// Whether a container's element cells are finished once the buffer is byte-copied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElemCopy {
    /// The cell holds the whole element (an `int`, a `shape`'s inline bytes). Byte-copying the
    /// buffer finishes the job.
    Inline,
    /// The cell holds a pointer to a separately-allocated value (a `string`'s bytes included).
    /// The buffer copy must be followed by copying each element through this same table, or the
    /// two containers would share their items.
    Nested,
}

/// The re-homing mechanism a `background` spawn has for a [`OwnedCopy::FrameLocalImmutable`]
/// type whose storage dies with the spawner's frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeapCell {
    /// `number_to_heap_cell` — the 16-byte decimal cell the spawn path already mints.
    Number,
    /// No mechanism exists; a spawn of this type must fail loudly rather than pass a pointer
    /// that will dangle.
    None,
}

/// Why a type has no independent copy, in the three slots Golden Rule 3 requires. Rendered
/// through the `CopyNotIndependent` `[[diagnostic_template]]`, which supplies the sentence
/// shell; these are its `{detail}` / `{fix}` / `{why}` fills.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyRefusal {
    /// Trails the WHAT sentence, e.g. `" — a channel is the line two tasks talk over"`.
    /// May be empty.
    pub detail: String,
    /// The WHAT-INSTEAD slot: something the reader can do, with real Yinz in it.
    pub fix: String,
    /// The WHY slot: contextual, non-circular, no internals.
    pub why: String,
}

impl CopyRefusal {
    fn new(detail: impl Into<String>, fix: impl Into<String>, why: impl Into<String>) -> Self {
        Self {
            detail: detail.into(),
            fix: fix.into(),
            why: why.into(),
        }
    }
}

/// A container refuses because its items refuse. One shared rendering so `array`, `fixed`,
/// `maybe` and `sensitive` cannot drift into four different explanations of one rule.
fn items_refuse(container: &Type, item_label: &str, item: &Type) -> CopyRefusal {
    CopyRefusal::new(
        format!(
            ", because its {item_label} are `{}` values and a `{}` cannot be copied",
            type_name(item),
            type_name(item)
        ),
        format!(
            "Build a new `{}` holding new items, or copy the pieces you actually need one at \
             a time.",
            type_name(container)
        ),
        "A copy of a collection is only separate if every item in it is separate too. Copying \
         the collection while sharing its items would leave two collections changing the same \
         items — the surprise this refusal exists to prevent."
            .to_string(),
    )
}

/// THE per-type owned-copy table. Exhaustive over `Type`, no `_` arm.
pub fn owned_copy_plan(ty: &Type) -> OwnedCopy {
    match ty {
        // ── Values whose contents can never change: the receiver is already the copy ──
        Type::Int | Type::Float | Type::Bool => OwnedCopy::ReceiverIsCopy,
        // Nothing changes a string in place, so two names for the same bytes never disagree.
        // What two names cannot do is both own them: the scope-exit release frees a heap
        // string once, so a copy is a fresh string with an owner of its own.
        Type::String => OwnedCopy::StringClone,
        // An `options` value is a small tag with nothing behind it.
        Type::Options { .. } => OwnedCopy::ReceiverIsCopy,

        // A `decimal128` number is immutable, but it lives in storage the producing frame
        // owns — fine to hand back inside one frame, not fine to hand to a task that outlives
        // it. The spawn path already re-homes it (`number_to_heap_cell`).
        Type::Number { precision } if *precision <= 34 => OwnedCopy::FrameLocalImmutable {
            heap_cell: HeapCell::Number,
        },
        // A range only carries its start and end and nothing can change them; same
        // frame-storage caveat, and no spawn-side re-homing exists for it.
        Type::Range { .. } => OwnedCopy::FrameLocalImmutable {
            heap_cell: HeapCell::None,
        },

        // ── Real copies ──────────────────────────────────────────────────────────────
        Type::Shape { .. } => OwnedCopy::ShapeMemcpy,

        Type::BuiltinFixed { elem, .. } => match elem_copy(elem) {
            Some(ElemCopy::Inline) => OwnedCopy::FixedMemcpy,
            // A `fixed<string>` copies its block of cells and then each string in it (the emitter
            // walks the cells), so the two lists own separate strings; a `fixed<Shape>` is the Inline
            // arm above and gets a fresh heap cell per item the same way.
            Some(ElemCopy::Nested) if matches!(owned_copy_plan(elem), OwnedCopy::StringClone) => {
                OwnedCopy::FixedMemcpy
            }
            // A `fixed` list stores its items inline in one block of cells; there is no
            // per-item pointer to follow, so an item that needs following cannot live here.
            Some(ElemCopy::Nested) | None => {
                OwnedCopy::Refused(items_refuse(ty, "items", elem.as_ref()))
            }
        },

        Type::BuiltinArray { elem } => match elem_copy(elem) {
            Some(kind) => OwnedCopy::ArrayClone { elem: kind },
            None => OwnedCopy::Refused(items_refuse(ty, "items", elem.as_ref())),
        },

        Type::BuiltinMap { .. } => OwnedCopy::MapClone,

        Type::Maybe { inner } => match owned_copy_plan(inner) {
            // The shared maybe-ownership core copies the envelope, and the payload for the
            // inner kinds it knows how to follow. An array or map payload is copied by the
            // emitter after the envelope (`MaybePayload::Container`).
            OwnedCopy::ReceiverIsCopy
            | OwnedCopy::StringClone
            | OwnedCopy::FrameLocalImmutable { .. }
            | OwnedCopy::ShapeMemcpy
            | OwnedCopy::ArrayClone { .. }
            | OwnedCopy::MapClone => OwnedCopy::MaybeCellClone,
            _ => OwnedCopy::Refused(items_refuse(ty, "contents", inner.as_ref())),
        },

        // A `sensitive` value is its inner value wearing a label the copy keeps, so the copy
        // is still redacted wherever it is printed. Refusing here would push people toward
        // `.reveal()` just to get a copyable value out — strictly worse for the secret. Only
        // the inner kinds whose copy IS the receiver's own bits qualify: anything needing
        // fresh storage would have to be unwrapped and re-wrapped, and `sensitive` wraps only
        // `string` today, so there is no such case to design for yet.
        Type::Sensitive { inner } => match owned_copy_plan(inner) {
            OwnedCopy::ReceiverIsCopy => OwnedCopy::ReceiverIsCopy,
            OwnedCopy::StringClone => OwnedCopy::StringClone,
            _ => OwnedCopy::Refused(items_refuse(ty, "contents", inner)),
        },

        // ── Refusals ─────────────────────────────────────────────────────────────────
        Type::BuiltinChannel { elem } => OwnedCopy::Refused(CopyRefusal::new(
            " — a channel is the line two tasks talk over, not a value you hold",
            format!(
                "Pass the channel itself to the task and every task holding it reads and \
                 writes the same line. If you want a second, separate line, make one: `let \
                 replies: Channel<{0}> = Channel<{0}>()`.",
                type_name(elem)
            ),
            "A second channel holding the same messages would not help you: the task on the \
             other end is listening on the first one. Anything you sent into the copy would \
             go nowhere, and nothing would tell you.",
        )),

        Type::BackgroundHandle { .. } => OwnedCopy::Refused(CopyRefusal::new(
            " — a handle names one running task",
            "Use the handle you already have; you can pass it along and call `.receive()` on \
             it wherever you need the task's answer. To get a second task, start one: `let \
             second = background worker(orders)`.",
            "There is only one task running. A second handle would still name that same task, \
             so it would not be a copy of anything — and both handles would be waiting for \
             the one answer the task sends back, where only one of them can get it.",
        )),

        Type::Dynamic { contract } => OwnedCopy::Refused(CopyRefusal::new(
            String::new(),
            format!(
                "Copy the value before you store it as a `{contract}`: `const backup = \
                 player.copy()`, then use `backup` where you need the second one."
            ),
            format!(
                "A `dynamic {contract}` value keeps which shape is really inside it until the \
                 program runs. Nothing here can know yet how big that shape is or which \
                 fields it carries, so there is no honest set of bytes to copy."
            ),
        )),

        Type::Union { .. } => OwnedCopy::Refused(CopyRefusal::new(
            String::new(),
            "Check which one it is first, then copy that: `if (order is Delivery) { const \
             backup = order.copy() }`.",
            "A value written with `|` could be either choice at this point in the program, and \
             each choice is a different size and a different set of fields. There is no single \
             set of bytes that copying could mean here.",
        )),

        // Bignum (`precision > 34`): a pointer to heap decimal text, copied and released exactly like a
        // `string` (`is_owned_text`). Immutable text, so a fresh copy of the bytes is a full copy.
        Type::Number { .. } => OwnedCopy::StringClone,

        // The WHAT-INSTEAD here cannot point at "the value you meant" the way the other
        // refusals can — when a function hands back `nothing` there IS no such value to name.
        // So it names the two things the reader can actually do: drop the `.copy()`, or change
        // the function to hand something back.
        Type::Nothing => OwnedCopy::Refused(CopyRefusal::new(
            " — there is no value here to copy",
            "Drop the `.copy()` and call the function on its own: `saveOrder(order)`. If you \
             wanted something back from it, give it a return type and return the value: \
             `function saveOrder(order: Order) -> Int { return order.id }`, then copy that.",
            "`Nothing` means no value was produced at all, so there is nothing here to make a \
             second one of.",
        )),

        Type::MapEntry { .. } => OwnedCopy::Refused(CopyRefusal::new(
            " — an entry is the loop's view of one slot, not a value of its own",
            "Copy the piece you want: `const savedKey = entry.key`, or `const savedValue = \
             entry.value.copy()`.",
            "The loop rewrites that view on its next turn, so a copy of the view would stop \
             being about the slot you were looking at. Copying `entry.key` or `entry.value` \
             keeps the part you actually wanted.",
        )),

        Type::ErrorsCapable { .. } => OwnedCopy::Refused(CopyRefusal::new(
            " — it has not been checked for failure yet",
            "Check it first, then copy what came back: `if (result.failed()) { return }` and \
             then `const backup = result.copy()`.",
            "Until that check runs, this is either the answer or a failure, and those are not \
             the same thing to copy. Once it is checked the value is just the answer, and \
             copying it is ordinary.",
        )),

        // A type parameter is not a type yet. The refusal that matters fires at each call
        // site, where the real type is known — `check_postfix_op` deliberately does not
        // report this one, and codegen substitutes the concrete type before asking.
        Type::TypeParam { name } => OwnedCopy::Refused(CopyRefusal::new(
            format!(" — `{name}` is not a real type until this function is called"),
            "Call `.copy()` where the real type is known, or hand the value over with `give` \
             instead of copying it.",
            "Which type stands in for a type placeholder is decided at each call, so nothing \
             here can say what copying it would have to do.",
        )),

        Type::Generic { name, .. } => OwnedCopy::Refused(CopyRefusal::new(
            String::new(),
            format!(
                "Copy the fields you need out of it into a new `{name}` value instead of \
                 copying the whole thing."
            ),
            "This shape is built fresh for the types you filled in, and copying one is not \
             supported in this version — copying it silently while sharing its contents is \
             the thing this refusal replaces.",
        )),

        // Reached only when an earlier error already produced a diagnostic. `check_postfix_op`
        // returns before consulting this table, so the text below never reaches a user; it is
        // written honestly rather than left as a placeholder.
        Type::Error => OwnedCopy::Refused(CopyRefusal::new(
            " — the type of this value could not be worked out",
            "Fix the error reported above this one; the copy is fine once the value has a \
             type.",
            "Something earlier in this expression did not have a type the compiler could work \
             out, so there is no way to say what copying it would do.",
        )),
    }
}

/// How a container's cells behave for `ty` as its ELEMENT type: `None` when an element of
/// this type has no independent copy at all, so the container has none either.
fn elem_copy(ty: &Type) -> Option<ElemCopy> {
    match owned_copy_plan(ty) {
        // The cell holds the element outright (an int, a shape's inline bytes, an options
        // tag).
        OwnedCopy::ReceiverIsCopy | OwnedCopy::ShapeMemcpy => Some(ElemCopy::Inline),
        // A string cell is a pointer to bytes the cell owns: copy each one.
        OwnedCopy::StringClone => Some(ElemCopy::Nested),
        // A decimal128 `number` sits in the cell itself (16 bytes, `Cg::array_elem_size`), so
        // copying the cell copies the value and nothing points into the producing frame. (A
        // `range` is the other type with this copy plan; codegen cannot lower a range element yet,
        // so no array, map or `fixed` of ranges builds.)
        OwnedCopy::FrameLocalImmutable { .. } => Some(ElemCopy::Inline),
        // The cell is a pointer to a separate allocation — follow it.
        OwnedCopy::ArrayClone { .. } | OwnedCopy::MapClone | OwnedCopy::MaybeCellClone => {
            Some(ElemCopy::Nested)
        }
        // A `fixed` list is a block of cells with no header of its own; a cell holding one
        // would be holding a pointer into somebody's frame, which no copy can rescue.
        OwnedCopy::FixedMemcpy => None,
        OwnedCopy::Refused(_) => None,
    }
}

/// The `background` path's OWN re-homing mechanisms — the ones it applies before it ever asks
/// the owned-copy table, because for these types "give the task its own value" is not a copy
/// question at all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnRehoming {
    /// A `channel` is SHARED with the task on purpose — both ends must be the same bounded
    /// buffer, so neither a copy nor a hand-over is right. The spawn takes a counted reference.
    ShareChannel,
    /// A map-entry loop view points at storage the loop rewrites on its next turn, so it is
    /// stabilized into its own cell regardless of what the ownership record says.
    StabilizeLoopView,
    /// A `decimal128` number lives in frame-owned storage, so it is copied into a heap cell.
    DecimalCell,
    /// An ENVELOPE union (`check::is_envelope_union`: the one question codegen asks too before it
    /// makes a slot) is given a slot of its own in the task, a copy of what the variant owns,
    /// whether the argument is a name, a field of a live value or a field of a fresh call result:
    /// the state-machine spawn persists it into the callee frame (`stage_union_arg`) and the CPU
    /// spawn into `bg_union_arg_cell`. Neither path reads the owned-copy table, which refuses
    /// every union. A union that is not an envelope (`int | float`, `string | nothing`) is the
    /// variant's raw bits or pointer, has no slot to copy into, and is NOT listed here: it stays
    /// on the owned-copy table's answer.
    UnionSlot,
}

/// Does the `background` path re-home this type with a mechanism of its own?
///
/// ONE list, two readers: `prepare_bg_arg_for_ctx` dispatches its unconditional pre-gates off
/// this function, and [`spawn_arg_can_be_independent`] reads it to decide whether a spawn that
/// needs an independent value can get one. Before this existed the two facts were a match in
/// codegen and nothing at all in typeck, which is how a shipped-and-working `MapEntry` spawn
/// argument got refused by a rule that only knew about copying.
pub fn spawn_rehoming(ty: &Type) -> Option<SpawnRehoming> {
    match ty {
        Type::BuiltinChannel { .. } => Some(SpawnRehoming::ShareChannel),
        Type::MapEntry { .. } => Some(SpawnRehoming::StabilizeLoopView),
        Type::Number { precision } if *precision <= 34 => Some(SpawnRehoming::DecimalCell),
        union @ Type::Union { .. } if crate::check::is_envelope_union(union) => {
            Some(SpawnRehoming::UnionSlot)
        }
        _ => None,
    }
}

/// Why a `background` task cannot be handed a value of this type that the spawner does not
/// share. Two different failures with two different explanations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpawnRefusalCause {
    /// No independent copy of this type exists at all — the same refusal `.copy()` gives.
    NoIndependentCopy,
    /// A copy exists, but it is the receiver's own storage and that storage belongs to the
    /// spawning function's frame. The task outlives the frame, so the pointer would dangle.
    StorageDiesWithTheFrame,
}

/// THE spawn-side refusal: why (if at all) a `background` argument of this type cannot be made
/// the task's own, plus the teaching text for saying so.
///
/// This exists because the refusal used to be computed TWICE and the two did not agree:
/// typeck admitted anything the copy table did not refuse, while the emitter had a THIRD
/// refusal of its own — `(CopyMode::SpawnArg, HeapCell::None)`, a backend error string with no
/// teaching slots, reachable by `range`. That is the twin-derivation class
/// `.claude/rules/authoritative-derivation.md` bans; both facts now come from here, and
/// `spawn_refusal_matches_the_emitters_own_refusals` in `ynz-codegen` fails the build if the
/// emitter ever refuses something this function admits.
pub fn spawn_arg_refusal(ty: &Type) -> Option<(SpawnRefusalCause, CopyRefusal)> {
    if spawn_rehoming(ty).is_some() {
        return None;
    }
    if let Type::Maybe { inner } = ty {
        if maybe_payload(inner) == MaybePayload::Container
            && matches!(owned_copy_plan(ty), OwnedCopy::MaybeCellClone)
        {
            return Some((
                SpawnRefusalCause::NoIndependentCopy,
                CopyRefusal::new(
                    format!(
                        ", because a task's copy of a `Maybe` does not include the `{}` inside it",
                        type_name(inner)
                    ),
                    format!(
                        "Or give the task the `{0}` itself, copied out of the `Maybe` with a \
                         stand-in for `none`: `let items = found.or(stand_in).copy()`, then \
                         `background work(items)`.",
                        type_name(inner)
                    ),
                    "The task would hold the `Maybe` and the original would hold it too, and \
                     the `Maybe` points at an array or map that only one of them may free. A \
                     task handed the array or map on its own gets a complete copy of it.",
                ),
            ));
        }
    }
    match owned_copy_plan(ty) {
        OwnedCopy::Refused(r) => Some((SpawnRefusalCause::NoIndependentCopy, r)),
        OwnedCopy::FrameLocalImmutable {
            heap_cell: HeapCell::None,
        } => Some((
            SpawnRefusalCause::StorageDiesWithTheFrame,
            CopyRefusal::new(
                format!(
                    " — a `{}` value is kept with the function that made it",
                    type_name(ty)
                ),
                "Hand the task the pieces it needs as values of their own — for a `Range`, its \
                 start and end as two `Int` values — or work the value out again inside the \
                 task.",
                "A background task keeps running after the function that started it has \
                 finished. This value is kept with that function, so by the time the task \
                 looked at it there would be nothing left there to read.",
            ),
        )),
        OwnedCopy::ReceiverIsCopy
        | OwnedCopy::StringClone
        | OwnedCopy::FrameLocalImmutable { .. }
        | OwnedCopy::ShapeMemcpy
        | OwnedCopy::FixedMemcpy
        | OwnedCopy::ArrayClone { .. }
        | OwnedCopy::MapClone
        | OwnedCopy::MaybeCellClone => None,
    }
}

/// Can a `background` task be given a value of this type that the spawner does NOT share?
///
/// DERIVED from [`spawn_arg_refusal`], never a second predicate.
pub fn spawn_arg_can_be_independent(ty: &Type) -> bool {
    spawn_arg_refusal(ty).is_none()
}

/// Is `.copy()` on a value of this type a genuinely INDEPENDENT copy — a value nobody else
/// reaches — so provenance may classify the result `Fresh`?
///
/// DERIVED from [`owned_copy_plan`], never a second predicate. TWO plans are not independent
/// values, and for opposite reasons:
///
/// - [`OwnedCopy::Refused`] never produces a value at all (the program does not build).
/// - [`OwnedCopy::FrameLocalImmutable`] hands back the RECEIVER's own pointer in body mode
///   (`emit_owned_copy`'s `(CopyMode::Body, _)` arm). The receiver still reaches it, so
///   `r.copy()` on a `range` is not a second value however immutable it is — calling it
///   `Fresh` would let a transfer sink hand away something the source still names. Ordinary
///   `int` copies are unaffected: those are [`OwnedCopy::ReceiverIsCopy`], where the
///   bits are the value and there is no storage for anyone to still reach.
pub fn copy_is_independent(ty: &Type) -> bool {
    !matches!(
        owned_copy_plan(ty),
        OwnedCopy::Refused(_) | OwnedCopy::FrameLocalImmutable { .. }
    )
}

/// What a `maybe`'s payload is, for the questions about a `maybe` that must agree: what a `return`
/// of one hands its caller (`copied_at_return`) and what `.copy()` of one makes
/// (`owned_copy_plan`'s `Type::Maybe` arm). ONE table, read by both, by the typeck record of
/// returned containers (`returned_containers`) and by codegen's return seam, so a new payload
/// kind is decided in one place (`authoritative-derivation.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaybePayload {
    /// Bits with nothing behind them (an `int`, a `float`, a `bool`, an `options` tag).
    Plain,
    /// A `string`: the return clones it.
    String,
    /// A shape: the return copies its bytes into a cell and deepens the fields.
    Shape,
    /// A `decimal128` number: the return puts it in a heap cell.
    Number,
    /// A channel: the return takes a counted reference.
    Channel,
    /// An envelope union: the return persists a deep copy of its slot.
    EnvelopeUnion,
    /// An `array` or `map`: a return of a value that is not already the caller's copies the
    /// container (`ContainerReturn::CopyAtReturn`) or hands it over (`ContainerReturn::HandOver`).
    Container,
    /// Anything else: the return gives back what it names.
    Other,
}

/// THE classification of a `maybe`'s payload type.
pub fn maybe_payload(inner: &Type) -> MaybePayload {
    match inner {
        Type::BuiltinChannel { .. } => MaybePayload::Channel,
        Type::String => MaybePayload::String,
        Type::Shape { name } if !name.is_empty() => MaybePayload::Shape,
        Type::Number { precision } if *precision <= crate::types::DECIMAL128_MAX_PRECISION => {
            MaybePayload::Number
        }
        union @ Type::Union { .. } if crate::check::is_envelope_union(union) => {
            MaybePayload::EnvelopeUnion
        }
        Type::BuiltinArray { .. } | Type::BuiltinMap { .. } => MaybePayload::Container,
        Type::Int
        | Type::Float
        | Type::Bool
        | Type::Options { .. }
        | Type::Number { .. }
        | Type::Sensitive { .. }
        | Type::Range { .. } => MaybePayload::Plain,
        _ => MaybePayload::Other,
    }
}

impl MaybePayload {
    /// True when a `return` of a `maybe` with this payload hands its caller a payload of its own
    /// (a clone, a cell, a reference, a copy, or a container the caller takes).
    pub fn returned_owned(self) -> bool {
        match self {
            MaybePayload::String
            | MaybePayload::Shape
            | MaybePayload::Number
            | MaybePayload::Channel
            | MaybePayload::EnvelopeUnion
            | MaybePayload::Container => true,
            MaybePayload::Plain | MaybePayload::Other => false,
        }
    }
}

/// True when a `return` of a value of type `ty` hands its caller an OWNED value: the types a
/// function copies at its `return` unless the value moves (a fresh one, an owned local at its last
/// use). A call to a function whose declared return type is one of these is `Fresh`
/// (`effective_ownership`'s `returns_fresh`), so the caller's binding takes it without a second
/// copy. THE one answer for typeck's call-result classification and codegen's return seam
/// (`authoritative-derivation.md`): a `string`, an `array`, a `map`, a shape, a `channel` and a
/// `maybe` of one, a `maybe` of a string, shape, number or union with a shape variant, a union with a shape variant, and a union with no tag whose one variant is one of these. A channel's copy is a counted reference (`ynz_channel_share`,
/// the count channels already have), so a returned channel is one reference the caller owns and
/// gives back once. Any other type returns what it names (a task handle has no copy, and a type
/// parameter is only known per instance).
///
/// Time: O(1)  Space: O(1)
pub fn copied_at_return(ty: &Type) -> bool {
    match ty {
        Type::String | Type::BuiltinArray { .. } | Type::BuiltinMap { .. } => true,
        Type::Number { .. } => is_bignum(ty),
        Type::Shape { name } => !name.is_empty(),
        Type::Sensitive { inner } => matches!(inner.as_ref(), Type::String),
        // An `errors` result owns what its `return` allocated: the inner value's copy, and for a
        // `maybe` the envelope cell the return always makes (`maybe_to_heap_cell`), whatever its
        // payload, so the caller's binding owns the cell and releases it.
        Type::ErrorsCapable { inner } => {
            copied_at_return(inner) || matches!(inner.as_ref(), Type::Maybe { .. })
        }
        Type::BuiltinChannel { .. } => true,
        // A `maybe` return hands the caller a payload of its own, by `maybe_payload`'s table.
        Type::Maybe { inner } => maybe_payload(inner).returned_owned(),
        // An envelope union is returned by value with its payload inline; its `return` persists a
        // deep copy unless the value moves, so the caller owns what it gets. Any other union is
        // its one variant's raw pointer (`raw_union_variant`) and is returned as that variant is:
        // the caller releases what a call hands back (`heap_class_of`), so a shared parameter
        // returned as it is must be copied here, or both sides free it.
        Type::Union { variants } => {
            crate::check::is_envelope_union(ty)
                || crate::check::raw_union_variant(variants).is_some_and(copied_at_return)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::type_variant_sampler::all_type_variants;

    // The sweep runs over `all_type_variants()`, a runtime list in `ynz-typeck`, where
    // `parallel_sweep` (ynz-driver tests) is unreachable; it stays a loop (rubric 11.9), and apart
    // from the named-case table below because its harness is a sweep, not a fixed input.
    // bug: `.copy()` hands back the receiver while claiming to copy a type whose contents can change, so two owners alias one value | tier: High
    #[test]
    fn every_type_variant_is_a_copy_or_a_refusal_and_never_a_silent_alias() {
        // WHY: the ruling this module encodes has exactly two buckets. A third — "hands back
        // the receiver while claiming to copy" — is the defect it replaced. `ReceiverIsCopy`
        // is NOT that third bucket: it is reserved for contents nothing can change, which
        // this test states by re-deriving the allowed set by hand.
        for ty in all_type_variants() {
            let plan = owned_copy_plan(&ty);
            let receiver_is_the_copy_is_sound = matches!(
                ty,
                Type::Int
                    | Type::Float
                    | Type::Bool
                    | Type::Options { .. }
                    | Type::Number { .. }
                    | Type::Range { .. }
                    | Type::Sensitive { .. }
            );
            if matches!(
                plan,
                OwnedCopy::ReceiverIsCopy | OwnedCopy::FrameLocalImmutable { .. }
            ) {
                assert!(
                    receiver_is_the_copy_is_sound,
                    "{ty:?}: handing back the receiver is only a copy for contents nothing \
                     can change — this type is not one of those"
                );
            }
        }
    }

    // bug: a `maybe` payload kind that a `return` hands over owned (`copied_at_return`) has no copy plan (or the reverse), so `.copy()` is refused for a value a function may return, or a return gives the caller a payload nothing can free | tier: High
    #[test]
    fn a_maybe_payload_returned_owned_is_copyable_and_the_reverse_holds_for_containers() {
        for inner in all_type_variants() {
            let maybe = Type::Maybe {
                inner: Box::new(inner.clone()),
            };
            let payload = maybe_payload(&inner);
            assert_eq!(
                copied_at_return(&maybe),
                payload.returned_owned(),
                "{inner:?}: copied_at_return and maybe_payload disagree"
            );
            let copyable = matches!(owned_copy_plan(&maybe), OwnedCopy::MaybeCellClone);
            if matches!(
                payload,
                MaybePayload::String
                    | MaybePayload::Shape
                    | MaybePayload::Number
                    | MaybePayload::Container
            ) {
                assert!(
                    copyable,
                    "{inner:?}: a payload a return hands over owned must have a `.copy()` plan"
                );
            }
            if copyable && matches!(inner, Type::BuiltinArray { .. } | Type::BuiltinMap { .. }) {
                assert_eq!(payload, MaybePayload::Container, "{inner:?}");
            }
        }
    }

    /// One named test per case so the runner names the failing case.
    macro_rules! owned_copy_plan_case {
        ($test_name:ident, $ty:expr, $expected:pat) => {
            // bug: owned_copy_plan picks the wrong copy for a type (a shallow clone that shares inner allocations, or a copy of a handle that cannot be copied) | tier: High
            #[test]
            fn $test_name() {
                let plan = owned_copy_plan(&$ty);
                assert!(matches!(plan, $expected), "{plan:?}");
            }
        };
    }

    // Case bug: a channel is copied (two owners of one conduit) instead of refused.
    owned_copy_plan_case!(
        a_conduit_is_a_refusal_not_a_copy,
        Type::BuiltinChannel {
            elem: Box::new(Type::Int)
        },
        OwnedCopy::Refused(_)
    );
    // Case bug: a task handle is copied instead of refused.
    owned_copy_plan_case!(
        a_task_handle_is_a_refusal_not_a_copy,
        Type::BackgroundHandle {
            result: Box::new(Type::Int),
            msg_elem: None,
        },
        OwnedCopy::Refused(_)
    );
    // Case bug (FR #9's own type): a one-level clone leaves two containers sharing their inner arrays.
    owned_copy_plan_case!(
        an_array_of_arrays_copies_its_items_too,
        Type::BuiltinArray {
            elem: Box::new(Type::BuiltinArray {
                elem: Box::new(Type::Int)
            })
        },
        OwnedCopy::ArrayClone {
            elem: ElemCopy::Nested
        }
    );
    // Case bug: an array of plain values is copied element by element through a nested clone.
    owned_copy_plan_case!(
        an_array_of_ints_copies_inline,
        Type::BuiltinArray {
            elem: Box::new(Type::Int)
        },
        OwnedCopy::ArrayClone {
            elem: ElemCopy::Inline
        }
    );
    // Case bug: a fixed list of ints is copied through the heap path, or refused.
    owned_copy_plan_case!(
        a_fixed_list_of_ints_copies_by_memcpy,
        Type::BuiltinFixed {
            elem: Box::new(Type::Int),
            size: crate::types::FixedLength::Known(3),
        },
        OwnedCopy::FixedMemcpy
    );
}
