/// How many items a `fixed` list holds, as far as the compiler knows.
///
/// `fixed<T, N>` costs what Rust's `[T; N]` costs: the length is a compile-time constant, never a
/// runtime field and never a pointer-and-length pair. A function whose parameter is written
/// `fixed<T>` (no length) gets one specialised version per length its callers pass
/// ([`FixedLength::OfParam`]).
///
/// `Ord` for the same reason as [`Type`]: it keys ordered containers.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum FixedLength {
    /// The compiler does not know it: the result of an
    /// operation that builds a list of runtime length (`filter`, `unique`, `limit`, `freeze`).
    Unknown,
    /// Known at compile time: a literal's item count, or the `N` of `fixed<T, N>`.
    Known(usize),
    /// The length of the `fixed<T>` parameter named `parameter` of the function being
    /// checked. The body is checked once with this placeholder; each specialised version
    /// replaces it with the length of the list its callers pass.
    OfParam { parameter: String },
}

impl FixedLength {
    /// The length when it is known now, `None` for [`Unknown`](FixedLength::Unknown) and for a
    /// parameter's placeholder. O(1).
    pub fn known(&self) -> Option<usize> {
        match self {
            FixedLength::Known(count) => Some(*count),
            FixedLength::Unknown | FixedLength::OfParam { .. } => None,
        }
    }
}

/// The types known to the M7 type checker.
///
/// Variant count is pinned by `m4_type_variant_count_locked` in tests.
/// Current count: 22 (v0.3-M4 adds BuiltinChannel + BackgroundHandle; total 22 across M1–v0.3-M4)
///
/// `Ord` exists so `Type` can key ordered containers (`MonoKey` → `BTreeMap` in the
/// monomorphization table) — iteration order there reaches LLVM emission order, and an
/// unordered container made multi-file builds nondeterministic (v0.3-M7 R10). The derived
/// order is arbitrary but stable; nothing may attach semantic meaning to it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Type {
    /// Functions that don't return a value.
    Nothing,
    /// String literal type (full Unicode strings land in M7).
    String,
    /// Placeholder when the type is unknown due to an earlier error.
    /// The type checker does not cascade errors through Error-typed expressions.
    Error,

    /// Signed 64-bit integer — the default inferred type for integer literals.
    Int,
    /// IEEE 754 binary64 floating-point.
    Float,
    /// IEEE 754 decimal128 with `precision` significant decimal digits.
    ///
    /// `precision: 34` is the default (plain `number`). Values > 34 are
    /// deferred to M8. The parser already emits the deferral diagnostic; typeck
    /// treats any `Number { precision != 34 }` as `Error`.
    Number { precision: u32 },
    /// Boolean: `true` or `false`.
    Bool,
    /// The type produced by `range(...)` calls — an integer range value.
    ///
    /// First-class from M7 onward: can be stored in bindings, passed to functions,
    /// and returned. Iterating over a `Range` in a `for` loop yields integers.
    Range {
        /// Always `Int` in M3.
        element: Box<Type>,
        /// Always `false` in M3 (range end is exclusive).
        end_inclusive: bool,
    },

    // ── M4 ───────────────────────────────────────────────────────────────────

    // test-ratchet: M4 adds Shape and Dynamic for user-defined types.
    /// A user-defined shape type, identified by name.
    ///
    /// Field layout and method resolution use the `ShapeTable`.
    Shape { name: String },

    /// Runtime-dispatch type: `dynamic Foo` where Foo is a contract shape.
    ///
    /// Values of this type are fat pointers `{ data_ptr, vtable_ptr }`.
    /// Method dispatch costs ~3× a static call — opt-in only.
    Dynamic { contract: String },

    // ── M5 ───────────────────────────────────────────────────────────────────

    // test-ratchet: M5 P3a adds TypeParam and Generic for the generics engine.
    /// A type parameter placeholder inside a generic function or shape body.
    ///
    /// `function identity<T>(give value: T) -> T` — the two `T` references in the
    /// signature produce `TypeParam { name: "T" }`. Resolved to a concrete type
    /// by the generics engine at each call site.
    TypeParam { name: String },

    /// A concrete generic instantiation: `Pair<int, string>`, `array<Player>`, etc.
    ///
    /// `name` is the type constructor (user-defined generic shape or built-in).
    /// `args` are the concrete type arguments, already resolved.
    ///
    /// P3a uses this for user-defined generic shapes only.
    /// P3b extends it to built-in collections (`array`, `fixed`, `map`, `maybe`).
    Generic { name: String, args: Vec<Type> },

    // test-ratchet: M5 P3b adds BuiltinArray, BuiltinFixed, Maybe for collection types.
    /// Heap-allocated growable list: `array<T>` in source.
    /// Element type is concrete at typeck time.
    BuiltinArray { elem: Box<Type> },

    /// Stack-allocated fixed-size list: `fixed<T>` in source, `fixed<T, N>` in a signature.
    /// `size` says how many items the list holds, as far as the compiler knows (`FixedLength`).
    BuiltinFixed { elem: Box<Type>, size: FixedLength },

    /// Built-in optional type: `maybe<T>` in source.
    /// Distinct from `Type::Generic` because `.value` has special flow-sensitive
    /// enforcement rules that built-in generic shapes do not have.
    Maybe { inner: Box<Type> },

    // test-ratchet: M5 P3c adds BuiltinMap and MapEntry for map<K,V> support.
    /// Built-in hash map: `map<K, V>` in source.
    /// Uses Swiss Tables + SipHash-2-4 at runtime (M5 P4b codegen).
    BuiltinMap { key: Box<Type>, val: Box<Type> },

    /// Synthetic MapEntry<K, V> type produced during `for (entry in m)` iteration.
    /// Not user-constructable directly — only produced by map iteration.
    /// `entry.key: K`, `entry.value: V` field access is valid.
    MapEntry { key: Box<Type>, val: Box<Type> },

    // ── v0.3-M4 ────────────────────────────────────────────────────────────────

    // test-ratchet: v0.3-M4 adds BuiltinChannel for bounded task-communication channels.
    /// Bounded task-communication channel: `channel<T>` in source.
    ///
    /// A `channel<T>` value is a heap-owned bounded `tokio::sync::mpsc` channel — an opaque
    /// pointer at the ABI (like `array`/`map`). Constructed with `channel<T>()` (default
    /// capacity 64) or `channel<T>(N)`; bounded by construction, no unbounded constructor
    /// (stdlib-design Rule 4). Phase 1 ships construction + typeck only; the suspending
    /// `.send()`/`.receive()` method surface is Phase 2 (they route through the state-machine
    /// suspension protocol, which is why they are gated to the phase whose two-task composed
    /// fixture can end-to-end-verify the suspend→resume codegen — FRAGO 004).
    BuiltinChannel { elem: Box<Type> },

    // test-ratchet: v0.3-M4 Phase 2 adds BackgroundHandle for `let h = background fn()`.
    /// A background task handle: the value of `let h = background fn(...)`.
    ///
    /// Inferred-only in v0.3 — there is no typeable source annotation for it (the binding's
    /// type comes from the spawn expression). An opaque pointer at the ABI (like `channel`).
    ///
    /// - `result` is the spawned function's SUCCESS type (the `T` of `-> T errors`, or the
    ///   plain return type). `h.receive()` returns `T errors` — "the next thing from the
    ///   task": a message reply from a long-running task, or the task's own completion value
    ///   as its final delivery (one surface, not two APIs).
    /// - `msg_elem` is the element type of the spawned function's FIRST `channel<T>`
    ///   parameter, when it has one — the conduit `h.send(v)` feeds. `None` when the spawned
    ///   function takes no channel (then `h.send()` is a compile error: the task has no way
    ///   to receive messages).
    BackgroundHandle {
        result: Box<Type>,
        msg_elem: Option<Box<Type>>,
    },

    // ── M6 ───────────────────────────────────────────────────────────────────

    // test-ratchet: M6 adds Options and Union.
    /// A named options type: `options Status { active, inactive, banned }`.
    ///
    /// Values carry an `i8` tag; comparison is `icmp eq i8` at codegen time.
    /// `.toString()` returns the variant name as a string.
    Options { name: String },

    /// A union type: `Circle | Square | Triangle`.
    ///
    /// LLVM layout chosen per variant set at codegen time (pointer-niche or
    /// tagged-struct — see `design/unions.md`). Type narrowing via `is` arms
    /// and `if (x is Foo)` conditions.
    Union { variants: Vec<Type> },

    // ── M7 ───────────────────────────────────────────────────────────────────

    // test-ratchet: M7 P3a adds ErrorsCapable for errors-keyword fallible types.
    /// Return type of a function marked `errors`: carries the success value on success,
    /// or an error value on failure. Flow-sensitive: the type narrows to `inner` after
    /// the caller checks `.failed()` or auto-propagation fires at first use.
    ErrorsCapable { inner: Box<Type> },

    // ── M8 ───────────────────────────────────────────────────────────────────

    // test-ratchet: M8 P4 adds Sensitive for the sensitive type modifier.
    /// A sensitive value: auto-redacts in `print()` and string interpolation.
    ///
    /// Only wraps `string` in v0.1. `.reveal()` strips the modifier.
    /// `.length` / `.count` / boolean methods return non-sensitive types per spec.
    Sensitive { inner: Box<Type> },
}

/// Human-readable type name for diagnostic messages.
///
/// Matches the Yinz keyword the user wrote, not internal implementation names.
/// Returns `String` (not `&'static str`) to handle dynamic shape names.
pub fn type_name(t: &Type) -> String {
    match t {
        Type::Nothing => "Nothing".into(),
        Type::String => "String".into(),
        Type::Error => "unknown".into(),
        Type::Int => "Int".into(),
        Type::Float => "Float".into(),
        Type::Number { .. } => "Number".into(),
        Type::Bool => "Boolean".into(),
        Type::Range { .. } => "Range".into(),
        Type::Shape { name } if name.starts_with("__anon__") => {
            // Render canonical anon-shape names as `{ field: type, ... }` for diagnostics.
            // Format: `__anon__fieldname__typename__fieldname__typename...`
            // (each name__type pair joined by `__`, prefix `__anon__`)
            let body = &name["__anon__".len()..];
            let parts: Vec<&str> = body.split("__").collect();
            let mut fields: Vec<String> = Vec::new();
            let mut i = 0;
            while i + 1 < parts.len() {
                fields.push(format!("{}: {}", parts[i], parts[i + 1]));
                i += 2;
            }
            if fields.is_empty() {
                return name.clone();
            }
            format!("{{ {} }}", fields.join(", "))
        }
        Type::Shape { name } => name.clone(),
        Type::Dynamic { contract } => format!("dynamic {contract}"),
        Type::TypeParam { name } => name.clone(),
        Type::Generic { name, args } => {
            let arg_str = args.iter().map(type_name).collect::<Vec<_>>().join(", ");
            format!("{name}<{arg_str}>")
        }
        Type::BuiltinArray { elem } => format!("Array<{}>", type_name(elem)),
        Type::BuiltinFixed { elem, .. } => format!("Fixed<{}>", type_name(elem)),
        Type::Maybe { inner } => format!("Maybe<{}>", type_name(inner)),
        Type::BuiltinMap { key, val } => format!("Map<{}, {}>", type_name(key), type_name(val)),
        Type::MapEntry { key, val } => format!("MapEntry<{}, {}>", type_name(key), type_name(val)),
        Type::BuiltinChannel { elem } => format!("Channel<{}>", type_name(elem)),
        // Inferred-only in v0.3 (not typeable source syntax); PascalCase like
        // other built-in types.
        Type::BackgroundHandle { result, .. } => {
            format!("background handle<{} errors>", type_name(result))
        }
        Type::Options { name } => name.clone(),
        Type::Union { variants } => variants
            .iter()
            .map(type_name)
            .collect::<Vec<_>>()
            .join(" | "),
        Type::ErrorsCapable { inner } => format!("{} errors", type_name(inner)),
        Type::Sensitive { inner } => format!("sensitive {}", type_name(inner)),
    }
}

/// The names of a slot's type and of the value stored in it, for a diagnostic that says they do
/// not match. When both are `fixed` lists and only their LENGTHS differ, each shows its length
/// (`fixed<int, 3>` and `fixed<int, 2>`): with `type_name` alone both read `fixed<int>`, and the
/// message reads as no mismatch at all. Anything else keeps `type_name`. O(size of the types).
pub fn type_names_for_mismatch(slot: &Type, value: &Type) -> (String, String) {
    match (slot, value) {
        (
            Type::BuiltinFixed {
                size: slot_size, ..
            },
            Type::BuiltinFixed {
                size: value_size, ..
            },
        ) if slot_size != value_size => (type_name_with_length(slot), type_name_with_length(value)),
        _ => (type_name(slot), type_name(value)),
    }
}

/// Can a `fixed` slot of length `slot` hold a list of length `value`? A written length takes
/// exactly that many items; a slot with no written length (`fixed<T>`) takes any list. A list
/// whose length the compiler does not know never fits a written length: the slot would read
/// cells the list may not have. O(1).
pub fn fixed_length_fits(slot: &FixedLength, value: &FixedLength) -> bool {
    match slot {
        FixedLength::Known(slot_count) => {
            matches!(value, FixedLength::Known(count) if count == slot_count)
        }
        FixedLength::Unknown | FixedLength::OfParam { .. } => true,
    }
}

/// `type_name`, but a `fixed` list of known length shows it (`fixed<int, 4>`): what a function
/// signature says, so hover and completion show the length a caller must pass (C1h, #433). Only the
/// whole type is read; a `fixed` inside another type keeps `type_name`'s form. O(size of the type).
pub fn type_name_with_length(ty: &Type) -> String {
    match ty {
        Type::BuiltinFixed {
            elem,
            size: FixedLength::Known(count),
        } => format!("Fixed<{}, {count}>", type_name(elem)),
        other => type_name(other),
    }
}

/// The widest `number<N>` that is a decimal128 value (an i128, no heap). A `number` wider than this is a
/// bignum: a pointer to heap decimal text, released like a `string`.
pub const DECIMAL128_MAX_PRECISION: u32 = 34;

/// True when a value of `ty` is text on the heap that one holder owns and every other holder copies: a
/// `string` or a bignum (`number<N>`, N > 34, a pointer to heap decimal text). The one fact the
/// string-ownership records (moves, non-owned reads, temporaries, the copy table) answer from.
pub fn is_owned_text(ty: &Type) -> bool {
    matches!(ty, Type::String) || is_bignum(ty)
}

/// True when `ty` is a bignum (`number<N>`, N > 34): the ONE type fact the release plan
/// (`heap_class_of`) and codegen's release table (`release_step`) both answer from.
pub fn is_bignum(ty: &Type) -> bool {
    matches!(ty, Type::Number { precision } if *precision > DECIMAL128_MAX_PRECISION)
}

/// True when a value of this type is passed by copy (no heap reference, no aliasing).
///
/// Trivially-copyable types — `int`, `float`, `boolean`, `number` — fit in a machine
/// register and are copied bit-for-bit when passed to a function. A copy cannot alias the
/// caller's value, so a callee that "writes" a copied scalar parameter never affects the
/// caller. Every other type (`shape`, `array`, `map`, `maybe`, union, `dynamic`, strings,
/// etc.) is a heap reference: passing it shares the underlying object, so a `lend`/`give`
/// write through it IS observable at the call site.
///
/// The auto-parallelization independence analysis uses this to decide whether a call
/// argument is a potential aliased write: only heap-typed, non-`share` arguments can be.
pub fn is_trivially_copyable(ty: &Type) -> bool {
    matches!(ty, Type::Int | Type::Float | Type::Bool)
        // N ≤ 34: decimal128, an i128 value — trivially copyable. N > 34: bignum, a pointer
        // to a heap decimal string (`llvm_type_for`, `ynz-codegen/src/emit.rs:2161-2162`) — a
        // bit-copy would alias the pointer, not copy the string. Deliberately not `Number { .. }`
        // (v0.3-M8 Phase 4 fix round 3, should-fix 5): bignum is unreachable from source today
        // (the parser defers non-34 precision), so this arm was never exercised, but codegen's
        // `owned_copy_plan` (`ynz-typeck/src/owned_copy.rs`) must classify it the same way.
        // `copy_parity_tests` in `ynz-codegen/src/emit.rs` holds them to that agreement.
        // (Was `copy_lowering_arm`, deleted in Phase 3 step 3.2 along with `AliasNoOp` — one
        // routine now answers what an owned copy is, so there is no second arm to agree with.)
        || matches!(ty, Type::Number { precision } if *precision <= 34)
}

// ── v0.3-M8 Phase 4: the ONE channel element-kind classification ─────────────
//
// `IMP-concurrency.md` "Which element types" / "Two mechanisms, one rule": the set of
// channel element kinds whose payload the runtime must free is defined ONCE, here, as an
// `Option<enum>` — typeck reads it for the transfer decision (`transfers_source`), codegen
// reads it for the drop-glue function (an exhaustive match whose arms are function values,
// never a nullable pointer), and `check_channel_construction`'s admitted set is DERIVED from
// it (`channel_elem_supported`). Adding an element kind is a new variant; the compiler then
// asks both questions of it — where the glue is, and whether the source binding is consumed
// — and neither can be satisfied with a null or a default (authoritative-derivation.md).

/// A channel element kind whose payload carries a runtime-owned heap allocation the
/// channel must free (at teardown, on a purged/refused send) — i.e. the element kinds for
/// which `ynz_channel_create` registers drop glue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelElemDrop {
    /// `array<T>`: the payload IS the sender's allocation (`ynz_array_drop`).
    Array,
    /// `map<K, V>`: the payload IS the sender's allocation (`ynz_map_drop`).
    Map,
    /// `number` (decimal128, precision ≤ 34): the payload is a fresh 16-byte cell the SEND
    /// mints (`number_to_heap_cell`) and the RECEIVE frees — never the sender's own storage
    /// (fr12, `IMP-concurrency.md`). Glue: `ynz_number_cell_free`.
    NumberCell,
    /// `string`: the payload is a counted string the channel owns from the send (a borrowed string
    /// is copied by the send, a movable one is handed over: `own_string_for_store`) until a
    /// receive takes it. Glue: `ynz_string_release`.
    String,
}

impl ChannelElemDrop {
    /// Does sending a value of this kind transfer the SOURCE binding — i.e. is the payload
    /// the sender's own allocation, so the binding must be consumed at the send? `Array`/`Map`
    /// hand over their allocation; a `NumberCell` is minted at the send, so the sender's
    /// `number` binding stays its own 16 bytes and remains usable (copy-through, like `int`).
    /// Exhaustive so a new kind must answer both questions.
    pub fn transfers_source(self) -> bool {
        match self {
            ChannelElemDrop::Array | ChannelElemDrop::Map => true,
            // A string is copied or moved by the send itself (`own_string_for_store`): the source
            // binding keeps the ownership rules every string read has.
            ChannelElemDrop::NumberCell | ChannelElemDrop::String => false,
        }
    }
}

/// THE classification of a channel element type into its drop kind (`None` = no
/// runtime-owned payload: `int`/`float`/`bool` value bits).
pub fn channel_elem_drop(elem: &Type) -> Option<ChannelElemDrop> {
    match elem {
        Type::BuiltinArray { .. } => Some(ChannelElemDrop::Array),
        Type::BuiltinMap { .. } => Some(ChannelElemDrop::Map),
        Type::String => Some(ChannelElemDrop::String),
        Type::Number { precision } if *precision <= 34 => Some(ChannelElemDrop::NumberCell),
        _ => None,
    }
}

/// The element types `channel<T>()` admits — DERIVED from [`channel_elem_drop`] (glue-bearing
/// kinds) plus the value-bit scalars, never a third hand-maintained list.
/// `shape` elements and bignum `number` (precision > 34) stay rejected
/// (`channel-element-heap-upgrade` in the feature registry).
pub fn channel_elem_supported(elem: &Type) -> bool {
    matches!(elem, Type::Int | Type::Float | Type::Bool) || channel_elem_drop(elem).is_some()
}

/// The user-facing names of the element types [`channel_elem_supported`] admits, in the
/// order the teaching text lists them ("Use one of: …"). Held to the predicate by
/// `channel_elem_supported_names_match_the_predicate` below — the prose list at the
/// construction check is rendered FROM this constant, never typed a second time.
pub const CHANNEL_ELEM_SUPPORTED_NAMES: &[&str] = &[
    "Int",
    "Float",
    "Boolean",
    "String",
    "Number",
    "Array<T>",
    "Map<K, V>",
];

/// Is `.copy()` on a value of this type a genuinely INDEPENDENT copy (a value nobody else
/// reaches), so provenance may classify the result `Fresh`?
///
/// A RE-EXPORT, not a second predicate: the one answer lives in
/// [`crate::owned_copy::copy_is_independent`], derived from `owned_copy_plan` — the same table
/// codegen's `.copy()` lowering and its `background`-argument path both consume. This name is
/// kept because it is what every existing caller imports; it must never grow a body of its own
/// (`.claude/rules/authoritative-derivation.md`).
pub use crate::owned_copy::copy_is_independent;

/// THE Auto-Arc compile-time floor (`IMP-ownership.md` "The beneficial-emission condition",
/// item 4): can a value of this type be shared across a `background` boundary as ONE refcounted
/// block that every task reads?
///
/// The block holds the value's own header inline (a shape's struct, an array's or map's header
/// cell) and owns every buffer, string and nested cell behind it; the last reference releases
/// them (C1o). A type is admitted when everything it owns is of a kind that release and the
/// owned copy at the mint both handle: `int`, `float`, `bool`, `string`, an `array` or `map` of
/// admitted items, a `shape` whose fields are admitted (a nested shape included, a `number` field
/// inline). Declined: `maybe`, unions, `channel`, `handle`, `fixed`, `dynamic`, `sensitive`,
/// ranges, bignum, and a `number` item of an array or map (a decimal cell the spawn path re-homes
/// on its own).
///
/// One predicate, consulted by the group admission in `check.rs` only; codegen reads the recorded
/// `BgOwnership::Arc` and never re-derives shareability (authoritative-derivation).
pub fn arc_shareable(ty: &Type, shapes: &crate::shapes::ShapeTable) -> bool {
    matches!(
        ty,
        Type::Shape { .. } | Type::BuiltinArray { .. } | Type::BuiltinMap { .. }
    ) && arc_member_admitted(ty, shapes, &mut Vec::new(), ArcMemberHome::Field)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ArcMemberHome {
    Field,
    Cell,
}

fn arc_member_admitted(
    ty: &Type,
    shapes: &crate::shapes::ShapeTable,
    entered_shapes: &mut Vec<String>,
    home: ArcMemberHome,
) -> bool {
    match ty {
        Type::Int | Type::Float | Type::Bool | Type::String => true,
        Type::Number { precision } => *precision <= 34 && home == ArcMemberHome::Field,
        Type::BuiltinArray { elem } => {
            arc_member_admitted(elem, shapes, entered_shapes, ArcMemberHome::Cell)
        }
        Type::BuiltinMap { key, val } => {
            matches!(
                key.as_ref(),
                Type::Int | Type::Float | Type::Bool | Type::String
            ) && arc_member_admitted(val, shapes, entered_shapes, ArcMemberHome::Cell)
        }
        Type::Shape { name } => {
            if entered_shapes.contains(name) {
                return false;
            }
            let Some(def) = shapes.get(name) else {
                return false;
            };
            entered_shapes.push(name.clone());
            let admitted = def.fields.iter().all(|field| {
                arc_member_admitted(&field.ty, shapes, entered_shapes, ArcMemberHome::Field)
            });
            entered_shapes.pop();
            admitted
        }
        _ => false,
    }
}

#[cfg(test)]
mod arc_shareable_tests {
    use super::*;
    use crate::shapes::{FieldDef, ShapeDef, ShapeTable};
    use ynz_diagnostics::SourceSpan;

    fn table_with(name: &str, fields: Vec<Type>) -> ShapeTable {
        let mut t = ShapeTable::empty();
        t.shapes.insert(
            name.to_string(),
            ShapeDef {
                name: name.to_string(),
                is_base: false,
                extends: None,
                follows: vec![],
                fields: fields
                    .into_iter()
                    .enumerate()
                    .map(|(i, ty)| FieldDef {
                        name: format!("f{i}"),
                        ty,
                        is_hidden: false,
                        is_inherited: false,
                        defined_at: SourceSpan::new("", 0, 0),
                    })
                    .collect(),
                contract_sigs: vec![],
                defined_at: SourceSpan::new("", 0, 0),
            },
        );
        t
    }

    /// One named test per case so the runner names the failing case. The checked type is the
    /// shape `Outer`, whose fields are `$fields`, unless `$checked` names another type.
    macro_rules! arc_shareable_case {
        ($test_name:ident, fields: $fields:expr, checked: $checked:expr, expected: $expected:expr) => {
            // bug: arc_shareable admits a type whose contents the block cannot own and release (or refuses one it can) | tier: High
            #[test]
            fn $test_name() {
                let shapes = table_with("Outer", $fields);
                assert_eq!(arc_shareable(&$checked, &shapes), $expected);
            }
        };
    }

    fn outer() -> Type {
        Type::Shape {
            name: "Outer".into(),
        }
    }

    arc_shareable_case!(
        primitive_and_string_fields_are_shareable,
        fields: vec![Type::String, Type::Int, Type::Float, Type::Bool],
        checked: outer(),
        expected: true
    );
    arc_shareable_case!(
        number_field_is_shareable,
        fields: vec![Type::Int, Type::Number { precision: 34 }],
        checked: outer(),
        expected: true
    );
    arc_shareable_case!(
        bignum_field_declines,
        fields: vec![Type::Int, Type::Number { precision: 40 }],
        checked: outer(),
        expected: false
    );
    arc_shareable_case!(
        array_field_is_shareable,
        fields: vec![Type::Int, Type::BuiltinArray { elem: Box::new(Type::Int) }],
        checked: outer(),
        expected: true
    );
    arc_shareable_case!(
        map_field_is_shareable,
        fields: vec![
            Type::Int,
            Type::BuiltinMap { key: Box::new(Type::String), val: Box::new(Type::Int) }
        ],
        checked: outer(),
        expected: true
    );
    arc_shareable_case!(
        maybe_field_declines,
        fields: vec![Type::Int, Type::Maybe { inner: Box::new(Type::Int) }],
        checked: outer(),
        expected: false
    );
    arc_shareable_case!(
        channel_field_declines,
        fields: vec![Type::Int, Type::BuiltinChannel { elem: Box::new(Type::Int) }],
        checked: outer(),
        expected: false
    );
    arc_shareable_case!(
        array_of_arrays_is_shareable,
        fields: vec![],
        checked: Type::BuiltinArray {
            elem: Box::new(Type::BuiltinArray { elem: Box::new(Type::Int) })
        },
        expected: true
    );
    arc_shareable_case!(
        array_of_strings_is_shareable,
        fields: vec![],
        checked: Type::BuiltinArray { elem: Box::new(Type::String) },
        expected: true
    );
    arc_shareable_case!(
        array_of_numbers_declines,
        fields: vec![],
        checked: Type::BuiltinArray { elem: Box::new(Type::Number { precision: 34 }) },
        expected: false
    );
    arc_shareable_case!(
        array_of_maybes_declines,
        fields: vec![],
        checked: Type::BuiltinArray { elem: Box::new(Type::Maybe { inner: Box::new(Type::Int) }) },
        expected: false
    );
    arc_shareable_case!(
        map_of_arrays_is_shareable,
        fields: vec![],
        checked: Type::BuiltinMap {
            key: Box::new(Type::String),
            val: Box::new(Type::BuiltinArray { elem: Box::new(Type::Int) })
        },
        expected: true
    );
    arc_shareable_case!(
        map_with_a_number_key_declines,
        fields: vec![],
        checked: Type::BuiltinMap {
            key: Box::new(Type::Number { precision: 34 }),
            val: Box::new(Type::Int)
        },
        expected: false
    );
    arc_shareable_case!(
        array_of_shapes_is_shareable,
        fields: vec![Type::Int, Type::String],
        checked: Type::BuiltinArray { elem: Box::new(outer()) },
        expected: true
    );
    arc_shareable_case!(
        array_of_shapes_with_a_maybe_field_declines,
        fields: vec![Type::Maybe { inner: Box::new(Type::Int) }],
        checked: Type::BuiltinArray { elem: Box::new(outer()) },
        expected: false
    );
    arc_shareable_case!(
        a_shape_that_contains_itself_declines,
        fields: vec![Type::Shape { name: "Outer".into() }],
        checked: outer(),
        expected: false
    );
    // bug: a nested shape field is refused (or admitted without its own fields being judged) | tier: High
    #[test]
    fn nested_shape_field_is_judged_by_its_own_fields() {
        let mut shapes = table_with(
            "Outer",
            vec![
                Type::Int,
                Type::Shape {
                    name: "Inner".into(),
                },
            ],
        );
        let inner_admitted = table_with("Inner", vec![Type::Int, Type::String]);
        shapes.shapes.extend(inner_admitted.shapes);
        assert!(arc_shareable(&outer(), &shapes));
        let inner_declined = table_with(
            "Inner",
            vec![Type::Maybe {
                inner: Box::new(Type::Int),
            }],
        );
        shapes.shapes.extend(inner_declined.shapes);
        assert!(!arc_shareable(&outer(), &shapes));
    }

    arc_shareable_case!(
        a_non_container_type_declines,
        fields: vec![Type::Int],
        checked: Type::Int,
        expected: false
    );
    arc_shareable_case!(
        an_unknown_shape_declines,
        fields: vec![Type::Int],
        checked: Type::Shape { name: "Missing".into() },
        expected: false
    );
}

#[cfg(test)]
mod channel_elem_tests {
    use super::*;
    use crate::type_variant_sampler::{all_type_variants, variant_tag};

    /// One named test per case so the runner names the failing case.
    macro_rules! channel_elem_supported_case {
        ($test_name:ident, $elem:expr, $expected:expr) => {
            // bug: channel<T>() admits an element kind with no drop glue (a leak or use-after-free) or refuses a supported one | tier: High
            #[test]
            fn $test_name() {
                assert_eq!(channel_elem_supported(&$elem), $expected);
            }
        };
    }

    // Case bug: each supported element kind is refused.
    channel_elem_supported_case!(int_element_is_supported, Type::Int, true);
    channel_elem_supported_case!(float_element_is_supported, Type::Float, true);
    channel_elem_supported_case!(bool_element_is_supported, Type::Bool, true);
    channel_elem_supported_case!(string_element_is_supported, Type::String, true);
    channel_elem_supported_case!(
        number_element_is_supported,
        Type::Number { precision: 34 },
        true
    );
    channel_elem_supported_case!(
        array_element_is_supported,
        Type::BuiltinArray {
            elem: Box::new(Type::Int)
        },
        true
    );
    channel_elem_supported_case!(
        map_element_is_supported,
        Type::BuiltinMap {
            key: Box::new(Type::String),
            val: Box::new(Type::Int)
        },
        true
    );
    // Case bug: bignum `Number` (precision > 34) is a within-variant edge the whole-variant sweep of
    // the parity test cannot see (it samples one supported `Number { precision: 34 }`); the registry
    // deferral `channel-element-heap-upgrade` still rejects it.
    channel_elem_supported_case!(
        bignum_number_element_is_rejected,
        Type::Number { precision: 40 },
        false
    );

    /// One sample per supported name, in the constant's order, plus — driven by the ONE
    /// authoritative variant sampler rather than a hand-picked `rejected` list (v0.3-M8 Phase 4
    /// fix round 3, should-fix 3) — every OTHER `Type` variant is asserted rejected:
    /// `supported ⊕ (all variants) == rejected`. Before this, `rejected` was hand-picked here
    /// while `channel_elem_drop` kept a `_ => None` wildcard, so a new variant could slip into
    /// "silently admitted" without either list noticing.
    ///
    /// The sweep over `all_type_variants()` is a runtime list in `ynz-typeck`, where
    /// `parallel_sweep` (ynz-driver tests) is unreachable; it stays a loop (rubric 11.9).
    // bug: the supported-name list and channel_elem_supported disagree, or a new Type variant is silently admitted as a channel element | tier: High
    #[test]
    fn channel_elem_supported_names_match_the_predicate() {
        let supported: Vec<(&str, Type)> = vec![
            ("Int", Type::Int),
            ("Float", Type::Float),
            ("Boolean", Type::Bool),
            ("String", Type::String),
            ("Number", Type::Number { precision: 34 }),
            (
                "Array<T>",
                Type::BuiltinArray {
                    elem: Box::new(Type::Int),
                },
            ),
            (
                "Map<K, V>",
                Type::BuiltinMap {
                    key: Box::new(Type::String),
                    val: Box::new(Type::Int),
                },
            ),
        ];
        let names: Vec<&str> = supported.iter().map(|(n, _)| *n).collect();
        assert_eq!(
            names, CHANNEL_ELEM_SUPPORTED_NAMES,
            "the prose list and the sampled predicate must name the same kinds in the same order"
        );

        // Every variant NOT in the supported set, sampled once each from the one authoritative
        // sampler, must be rejected.
        let supported_tags: std::collections::BTreeSet<&str> =
            supported.iter().map(|(_, ty)| variant_tag(ty)).collect();
        for ty in all_type_variants() {
            let tag = variant_tag(&ty);
            if supported_tags.contains(tag) {
                continue;
            }
            assert!(
                !channel_elem_supported(&ty),
                "{tag} ({ty:?}) is admitted as a channel element but is not one of the \
                 CHANNEL_ELEM_SUPPORTED_NAMES tags — either add it there and to \
                 channel_elem_drop, or channel_elem_drop must keep refusing it"
            );
        }
    }
}
