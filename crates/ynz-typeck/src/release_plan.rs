//! The persisted scope-exit release plan (v0.3-M9 C5, plan #17; `IMP-ownership.md` "The
//! persisted release plan").
//!
//! Heap locals are released by ownership when their scope exits. WHICH binding releases WHAT, on
//! WHICH exit edge, is decided here, once, by typeck; codegen (C6/C7) reads the record and derives
//! no transfer fact of its own (`.claude/rules/authoritative-derivation.md`).
//!
//! # What is recorded
//!
//! One TOTAL list per exit edge: every binding of a heap-capable type that leaves scope at that
//! edge appears, each with its [`Fate`]. Edges, keyed by source span:
//!
//! | edge | key | bindings listed |
//! |---|---|---|
//! | end of a block (a function body, an `if` body, a loop body per iteration, a match arm) | the `Block` span | the block's own frame, last declared first |
//! | a `return` | the `Stmt::Return` span | every open frame, innermost first |
//! | errors auto-propagation | the span of the identifier read that fires it | every open frame, innermost first |
//! | a statement of a function that suspends (C8 slice 6) | the statement span | every open frame, innermost first, as the live scope shows it at the START of the statement: what a task dropped while parked in that statement still owns |
//!
//! A binding whose type holds no heap (`int`, `boolean`, `options`, ...) is not listed.
//!
//! # Where each fate comes from (one source per fact)
//!
//! * **Owner** (who may release): the C5a transfer record's anchor ([`ReleaseAnchor`]). Only the
//!   class founder releases; every other member is `Omitted(NotOwner)`.
//! * **Moved / returned on this path**: the live scope at the edge (`Scope::consumed_classes`,
//!   `ScopeEntry::consumed_on_every_path`), the same state `check_transfer` reads, plus the
//!   returned value's holders. A class given, sent or stored on every path is
//!   `Omitted(Moved)`; on some paths only, `ReleaseIfLive` (the move site nulls the founder's
//!   slot, [`MoveSite`]).
//! * **Strings**: `TypedModule::string_moves` (C3b). A string is never statically moved: that record
//!   says a read MAY be taken by a store, and codegen decides at the store. A `let` string with
//!   a record-listed last-use read that can precede the edge is `ReleaseIfLive`, else `Release`; the
//!   listed reads are its [`MoveSite`]s. Plan and record are one fact, not two.
//!
//! # Decisions in force
//!
//! * A binding reassigned anywhere in its function is released like any owner, and each of its
//!   assignments releases the value it replaces ([`AssignRelease`]), behind the same null check:
//!   a take nulls the founder's slot, so a moved-from slot is skipped. A reassigned owner given
//!   on every path to an edge is `ReleaseIfLive` there (a later assignment may have revived it).
//! * Every binding whose value owns heap memory is classified with a real fate, of whatever kind
//!   (`maybe`, `union`, `dynamic`, `fixed`, errors-capable values, nested shapes and generic
//!   instances included); how codegen releases each kind is C6/C7's job. A value of a type
//!   parameter (or one that holds it, such as `maybe<T>`) is classified as if the parameter owned
//!   heap, as `ReleaseKind::TypeParameter`: a generic body is checked once, with the parameter
//!   unresolved, and its lists apply to every instance. Codegen lowers the body once per instance
//!   and resolves `ReleaseEntry::held` there, so an instance whose type owns no heap (`T` = `int`)
//!   releases nothing and one that does (`T` = `string`) releases by that type. A type that cannot
//!   own heap is not listed.
//! * The release owners (bindings with a releasing fate at some edge) feed the ONE crossing-set
//!   producer: a release is a read at its edge, see [`ReleaseReads`]. Only a kind with a frame
//!   home across a suspension ([`ReleaseKind::has_frame_backing`]: a pointer in a frame slot, or
//!   bytes in a frame region) is read; an errors-capable local has one (two frame
//!   slots, a region for a union result: C8 slice 4b). A local whose only crossing is its own
//!   release read is `CrossingNames::release_only`, which the guards that reject a read after a
//!   `wait` skip. A kind widens that one predicate together with its frame home.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};

use ynz_ast::nodes::{Block, Expr, Stmt};
use ynz_diagnostics::SourceSpan;

use crate::binding_names::{BindingNames, DeclKey};
use crate::check::is_envelope_union;
use crate::generics::{apply_substitution, GenericShapeTable};
use crate::shapes::ShapeTable;
use crate::string_ownership::StringMoves;
use crate::transfer_record::{MemberFacts, ReleaseAnchor, TransferRecord};
use crate::types::is_bignum;
use crate::types::{type_name, Type};

/// `(span.start, span.end)`.
pub type Span = (usize, usize);

/// What the release frees, by runtime mechanism.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReleaseKind {
    /// A heap or static string (`ynz_string_release` accepts any).
    String,
    /// `array<T>`.
    Array,
    /// `map<K, V>`.
    Map,
    /// `channel<T>`.
    Channel,
    /// A background task handle (releasing it stops the task).
    TaskHandle,
    /// A flat shape (no shape-typed field) with heap fields.
    Shape,
    /// A shape with a shape-typed field (each such field is a heap cell), or a recursive or
    /// undescribed shape.
    NestedShape,
    /// `maybe<T>` of a heap-owning `T`: the envelope and its payload.
    Maybe,
    /// A union with a heap-owning variant: the envelope and its payload, released by the variant
    /// its tag names (a union of heap variants such as `string | array<int>` included).
    Union,
    /// `dynamic Contract`: the boxed data behind the fat pointer.
    Dynamic,
    /// `fixed<T>` of a heap-owning `T`: the items it holds.
    Fixed,
    /// A map-iteration entry whose key or value owns heap (a loop cell: never an owner).
    MapEntry,
    /// An errors-capable value: the error object, and the payload when it owns heap.
    ErrorsCapable,
    /// A value of a type parameter of a generic function, or one that holds it (`maybe<T>`): a
    /// generic body is checked once, so the plan cannot say what the instance releases. Codegen
    /// resolves `ReleaseEntry::held` per instance (`T` = `string` releases a string, `T` = `int`
    /// releases nothing).
    TypeParameter,
}

impl ReleaseKind {
    /// True when a binding of this kind has a frame home that survives every suspension: a pointer
    /// in a frame slot (string, array, map, channel, task handle) or bytes in a frame region (shape,
    /// nested shape, union, `maybe`, `fixed` list). The crossing set reads only these kinds (see the
    /// module docs); an errors-capable local is one since C8 slice 4b.
    pub fn has_frame_backing(&self) -> bool {
        matches!(
            self,
            ReleaseKind::String
                | ReleaseKind::Array
                | ReleaseKind::Map
                | ReleaseKind::Channel
                | ReleaseKind::TaskHandle
                | ReleaseKind::Shape
                | ReleaseKind::Union
                | ReleaseKind::NestedShape
                | ReleaseKind::Maybe
                | ReleaseKind::Fixed
                | ReleaseKind::ErrorsCapable
        )
    }
}

/// Why a binding is not released at an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OmitReason {
    /// Its class was given, sent or stored on EVERY path to this edge.
    Moved,
    /// The returned value is, or reaches, its class.
    Returned,
    /// Another member of its class is the founder, or no member owns a fresh value.
    NotOwner,
    /// A `share`/`lend`/bare parameter is in its class: the caller owns the value.
    CallerOwns,
    /// A non-owner outlives every owner (`NoStaticFounder`): an imported `maybe<channel>` result; nothing releases it.
    NoStaticFounder,
    /// A `fixed<T>` of heap-owning items whose length is unknown (`FixedLength::Unknown`: a shape
    /// field, or the result of `filter`, `unique`, `limit`, `freeze`): the plan cannot say how many
    /// items to release, so none is, and they leak. A signature's `fixed` always has a length
    /// (card #433), so its items are released like any sized `fixed`.
    UnsizedFixed,
}

/// What happens to a binding at one exit edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// Sole owner, not moved on any path to this edge: release it.
    Release(ReleaseKind),
    /// Moved on SOME paths: release it if its slot is non-null (every [`MoveSite`] nulls the
    /// founder's slot).
    ReleaseIfLive(ReleaseKind),
    Omitted(OmitReason),
}

impl Fate {
    /// True when codegen emits a release for this fate.
    pub fn releases(&self) -> bool {
        matches!(self, Fate::Release(_) | Fate::ReleaseIfLive(_))
    }
}

/// One binding at one edge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseEntry {
    pub decl: DeclKey,
    /// The unique name codegen's AST carries (`BindingNames`).
    pub codegen_name: String,
    /// The type the binding's slot holds (`slot_held_type`): what its release is called on.
    pub held: Type,
    pub fate: Fate,
}

/// Why a read takes a value out of its founder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveCause {
    /// The read was handed over (a give, a send, a store, a spawn that gives it): the value always
    /// leaves the founder, so codegen nulls its slot at the identifier read.
    Handed,
    /// A string at its last use: it leaves the founder only where the store seam takes it, so
    /// codegen nulls the slot there (a call that only borrows it leaves the string owned).
    LastUse,
}

/// A read that moves a value out of its founder: codegen nulls the founder's slot at the take.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MoveSite {
    pub founder: DeclKey,
    pub founder_codegen_name: String,
    /// What the founder releases (the kinds the plain emitter nulls slots of).
    pub kind: ReleaseKind,
    /// The type the founder's slot holds (`ReleaseEntry::held`): a founder of kind
    /// `TypeParameter` is nulled only in an instance whose type owns heap.
    pub held: Type,
    pub cause: MoveCause,
}

/// The assignment `name = value` releases the value it replaces: its binding is a released owner.
/// Codegen loads the slot after the value is evaluated, stores the new value, then releases the old
/// one if it was non-null (a take nulled the slot).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssignRelease {
    pub decl: DeclKey,
    pub codegen_name: String,
    /// The type the binding's slot holds (`slot_held_type`).
    pub held: Type,
    pub kind: ReleaseKind,
}

/// Which kind of exit an edge is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EdgeKind {
    BlockEnd,
    Return,
    Propagation,
    /// A statement of a function that suspends: what a task dropped while parked in it owns
    /// (`Cg` drop entry, C8 slice 6). Never a scope exit; the list is judged like a `return`'s.
    Suspension,
}

/// Whether a binding was given away on the path to an edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Moved {
    No,
    EveryPath,
    SomePaths,
}

// ── What a type holds ───────────────────────────────────────────────────────────────────────

/// What a binding of some type needs at scope exit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HeapClass {
    /// Its value owns no heap memory: nothing to release, not listed.
    NoHeap,
    /// Its value owns heap memory, of this kind.
    Heap(ReleaseKind),
    /// Its type is (or holds) a type parameter of a generic function, so the body alone cannot
    /// say whether it owns heap.
    TypeParameter,
}

/// The type tables a classification reads.
#[derive(Clone, Copy)]
pub struct TypeTables<'a> {
    pub shapes: &'a ShapeTable,
    pub generic_shapes: &'a GenericShapeTable,
}

/// Whether, and as what, a value of `ty` owns heap memory: the ONE answer the release plan lists
/// a binding by. A shape owns heap when a field does or a field is a shape (each shape-typed
/// field is a heap cell); a recursive or undescribed shape is assumed to (releasing a value that
/// owns nothing is a no-op, leaking one that does is not).
///
/// O(size of the type, with shapes expanded once each).
pub fn heap_class_of(ty: &Type, tables: &TypeTables<'_>) -> HeapClass {
    classify(ty, tables, &mut Vec::new())
}

/// The class of a shape from its (substituted) field types.
fn shape_class(fields: &[Type], tables: &TypeTables<'_>, visiting: &mut Vec<String>) -> HeapClass {
    if fields
        .iter()
        .any(|field| matches!(field, Type::Shape { .. } | Type::Generic { .. }))
    {
        return HeapClass::Heap(ReleaseKind::NestedShape);
    }
    // A `maybe` field is a pointer to a heap envelope cell whatever it holds (`store_field`,
    // `maybe_to_heap_cell`), so a shape with one owns heap even when the payload owns none.
    let has_a_maybe_field = fields
        .iter()
        .any(|field| matches!(field, Type::Maybe { .. }));
    let classes: Vec<HeapClass> = fields
        .iter()
        .map(|field| classify(field, tables, visiting))
        .collect();
    if has_a_maybe_field
        || classes
            .iter()
            .any(|class| matches!(class, HeapClass::Heap(_)))
    {
        HeapClass::Heap(ReleaseKind::Shape)
    } else if classes.contains(&HeapClass::TypeParameter) {
        HeapClass::TypeParameter
    } else {
        HeapClass::NoHeap
    }
}

/// The type a binding's slot really holds, for the release of what it owns: a union with no shape
/// variant and ONE heap-owning variant (`map<..> | nothing`) holds that variant's raw pointer, so
/// it is that variant (`classify` says the same); any other type is itself. A binding's
/// `local_types` entry can name either the declared union (a call result) or the plain variant (a
/// value written in place); both hold the same raw pointer, and this is the one answer.
///
/// O(size of the type, with shapes expanded once each).
pub fn slot_held_type(ty: &Type, tables: &TypeTables<'_>) -> Type {
    let Type::Union { variants } = ty else {
        return ty.clone();
    };
    if is_envelope_union(ty)
        || variants
            .iter()
            .any(|variant| heap_class_of(variant, tables) == HeapClass::TypeParameter)
    {
        return ty.clone();
    }
    let mut heap = variants
        .iter()
        .filter(|variant| matches!(heap_class_of(variant, tables), HeapClass::Heap(_)));
    match (heap.next(), heap.next()) {
        (Some(only), None) => slot_held_type(only, tables),
        _ => ty.clone(),
    }
}

fn classify(ty: &Type, tables: &TypeTables<'_>, visiting: &mut Vec<String>) -> HeapClass {
    match ty {
        // A bignum is heap decimal text, released like a string.
        Type::Number { .. } if is_bignum(ty) => HeapClass::Heap(ReleaseKind::String),
        Type::Nothing
        | Type::Error
        | Type::Int
        | Type::Float
        | Type::Number { .. }
        | Type::Bool
        | Type::Range { .. }
        | Type::Options { .. } => HeapClass::NoHeap,
        Type::String => HeapClass::Heap(ReleaseKind::String),
        Type::Sensitive { inner } => classify(inner, tables, visiting),
        Type::BuiltinArray { .. } => HeapClass::Heap(ReleaseKind::Array),
        Type::BuiltinMap { .. } => HeapClass::Heap(ReleaseKind::Map),
        Type::BuiltinChannel { .. } => HeapClass::Heap(ReleaseKind::Channel),
        Type::BackgroundHandle { .. } => HeapClass::Heap(ReleaseKind::TaskHandle),
        Type::Dynamic { .. } => HeapClass::Heap(ReleaseKind::Dynamic),
        // The error object is a heap allocation whatever the payload is.
        Type::ErrorsCapable { .. } => HeapClass::Heap(ReleaseKind::ErrorsCapable),
        Type::TypeParam { .. } => HeapClass::TypeParameter,
        Type::Shape { name } => {
            if visiting.contains(name) {
                // A shape that holds itself is boxed.
                return HeapClass::Heap(ReleaseKind::NestedShape);
            }
            let Some(definition) = tables.shapes.shapes.get(name) else {
                return HeapClass::Heap(ReleaseKind::NestedShape);
            };
            visiting.push(name.clone());
            let fields: Vec<Type> = definition
                .fields
                .iter()
                .map(|field| field.ty.clone())
                .collect();
            let class = shape_class(&fields, tables, visiting);
            visiting.pop();
            class
        }
        Type::Generic { name, args } => {
            let Some(definition) = tables.generic_shapes.get(name) else {
                return HeapClass::Heap(ReleaseKind::NestedShape);
            };
            let key = type_name(ty);
            if visiting.contains(&key) {
                return HeapClass::Heap(ReleaseKind::NestedShape);
            }
            let substitution = definition.make_substitution(args);
            visiting.push(key);
            let fields: Vec<Type> = definition
                .fields
                .iter()
                .map(|field| apply_substitution(&field.ty, &substitution))
                .collect();
            let class = shape_class(&fields, tables, visiting);
            visiting.pop();
            class
        }
        Type::Maybe { inner } => wrapped(classify(inner, tables, visiting), ReleaseKind::Maybe),
        Type::BuiltinFixed { elem, .. } => {
            // A shape or `maybe` item of a `fixed` list sits in a heap cell of its own whatever it
            // holds (`Cg::value_to_stable_bits`), so a list of heap-free shapes still owns cells.
            if matches!(
                elem.as_ref(),
                Type::Shape { .. } | Type::Generic { .. } | Type::Maybe { .. }
            ) && classify(elem, tables, visiting) == HeapClass::NoHeap
            {
                return HeapClass::Heap(ReleaseKind::Fixed);
            }
            wrapped(classify(elem, tables, visiting), ReleaseKind::Fixed)
        }
        Type::Union { variants } => {
            let classes: Vec<HeapClass> = variants
                .iter()
                .map(|variant| classify(variant, tables, visiting))
                .collect();
            // A union that is not an envelope union (`is_envelope_union`) holds at most one
            // variant beside `nothing`, or none that owns heap: its slot is that variant's raw
            // pointer, null for `nothing`, so it is that variant.
            if !is_envelope_union(ty) && !classes.contains(&HeapClass::TypeParameter) {
                if let Some(only) = classes
                    .iter()
                    .find(|class| matches!(class, HeapClass::Heap(_)))
                {
                    return *only;
                }
            }
            if classes
                .iter()
                .any(|class| matches!(class, HeapClass::Heap(_)))
            {
                HeapClass::Heap(ReleaseKind::Union)
            } else if classes.contains(&HeapClass::TypeParameter) {
                HeapClass::TypeParameter
            } else {
                HeapClass::NoHeap
            }
        }
        Type::MapEntry { key, val } => {
            let key_class = classify(key, tables, visiting);
            let val_class = classify(val, tables, visiting);
            if matches!(key_class, HeapClass::Heap(_)) || matches!(val_class, HeapClass::Heap(_)) {
                HeapClass::Heap(ReleaseKind::MapEntry)
            } else if key_class == HeapClass::TypeParameter || val_class == HeapClass::TypeParameter
            {
                HeapClass::TypeParameter
            } else {
                HeapClass::NoHeap
            }
        }
    }
}

/// A container whose own value owns heap exactly when its content does.
fn wrapped(content: HeapClass, kind: ReleaseKind) -> HeapClass {
    match content {
        HeapClass::NoHeap => HeapClass::NoHeap,
        HeapClass::TypeParameter => HeapClass::TypeParameter,
        HeapClass::Heap(_) => HeapClass::Heap(kind),
    }
}

// ── The walk-time record ────────────────────────────────────────────────────────────────────

/// One binding at one edge, as the live scope shows it.
#[derive(Clone, Debug)]
pub struct RawEntry {
    pub decl: DeclKey,
    pub heap: HeapClass,
    /// The type the slot holds (`slot_held_type`).
    pub held: Type,
    /// True for a `let`/`const` string: the only strings that own their bytes.
    pub string_owner: bool,
    /// The binding's alias class in the live scope at the edge.
    pub class: u64,
    pub moved: Moved,
}

#[derive(Clone, Debug)]
struct RawEdge {
    kind: EdgeKind,
    span: Span,
    /// The end of the source range a read counts as inside this edge's statement for a suspension
    /// edge (the statement and the run of call statements after it that codegen may overlap with it
    /// as one group); the edge's own `span.1` for every other edge.
    reach_end: usize,
    consumed_classes: BTreeSet<u64>,
    /// For a `return`: the bindings the returned value is, or reaches, when it is not a fresh copy.
    returned_holders: Vec<DeclKey>,
    entries: Vec<RawEntry>,
}

#[derive(Clone, Debug)]
struct RawMoveSite {
    span: Span,
    named: DeclKey,
}

#[derive(Clone, Debug)]
struct FunctionExits {
    name: String,
    file: String,
    body_span: Span,
    edges: Vec<RawEdge>,
    move_sites: Vec<RawMoveSite>,
    reassigned: HashSet<DeclKey>,
    /// Each `Stmt::Assign` (by statement span) and the binding it assigns.
    assigns: Vec<(Span, DeclKey)>,
    /// Every binding the function declares (heap or not): a user name that two of them share
    /// names no single binding, so no read is fed under it (`resolve_function`).
    declared: HashSet<DeclKey>,
    arc_transients: Vec<ArcTransient>,
}

/// The names a list is written in: what the user wrote, or the unique codegen name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Names {
    User,
    Codegen,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArcTransient {
    pub name: String,
    pub declared_before: Span,
    pub read_after: Vec<Span>,
}

/// The reads the release plan adds to a function: one per owner per edge, by edge key, in ONE
/// name space. The crossing-set producer adds these as reads at the edges (a release after a
/// suspension IS a use after it), so the owners cross exactly when the release does and the
/// suspension detection stays the single one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReleaseReads {
    file: String,
    body_span: Span,
    block_end: HashMap<Span, Vec<String>>,
    return_edge: HashMap<Span, Vec<String>>,
    propagation_edge: HashMap<Span, Vec<String>>,
    arc_transients: Vec<ArcTransient>,
}

impl ReleaseReads {
    /// True when every owner `earlier` reads at an edge is read here too (this one may read more:
    /// the copy owners, which are known only once the walk's reads are judged).
    pub fn covers(&self, earlier: &ReleaseReads) -> bool {
        let covers_edge = |mine: &HashMap<Span, Vec<String>>,
                           theirs: &HashMap<Span, Vec<String>>| {
            theirs.iter().all(|(span, names)| {
                mine.get(span)
                    .is_some_and(|here| names.iter().all(|name| here.contains(name)))
            })
        };
        self.file == earlier.file
            && self.body_span == earlier.body_span
            && covers_edge(&self.block_end, &earlier.block_end)
            && covers_edge(&self.return_edge, &earlier.return_edge)
            && covers_edge(&self.propagation_edge, &earlier.propagation_edge)
            && earlier
                .arc_transients
                .iter()
                .all(|transient| self.arc_transients.contains(transient))
    }

    /// The spans of the reads `with_reads` adds. None is the span of a source expression (a block
    /// end and a propagation read are zero-width, a `return` read has the statement's own span), so
    /// a crossing whose `use_span` is in this set was caused by a release alone, never by user code.
    ///
    /// O(e) time and memory for e edges.
    pub fn synthetic_read_spans(&self) -> HashSet<Span> {
        let block_ends = self.block_end.keys().map(|span| (span.1, span.1));
        let returns = self.return_edge.keys().copied();
        let propagations = self.propagation_edge.keys().map(|span| (span.1, span.1));
        let arc_reads = self
            .arc_transients
            .iter()
            .flat_map(|transient| transient.read_after.iter().map(|span| (span.1, span.1)));
        block_ends
            .chain(returns)
            .chain(propagations)
            .chain(arc_reads)
            .collect()
    }

    /// True when no edge releases anything.
    pub fn is_empty(&self) -> bool {
        self.block_end.is_empty()
            && self.return_edge.is_empty()
            && self.propagation_edge.is_empty()
            && self.arc_transients.is_empty()
    }

    /// `body` (a function body's statements) with a read of every owner appended at each edge:
    /// at the end of its block, after its `return`, after the statement holding the identifier
    /// that fires a propagation. The reads are `Stmt::Expr(Ident)` with a span no source
    /// expression has (a propagation read is zero-width at the end of the identifier).
    ///
    /// O(n + e) time and memory for n statements and e edges.
    pub fn with_reads(&self, body: &[Stmt]) -> Vec<Stmt> {
        let mut context = ReadsContext {
            reads: self,
            file: &self.file,
        };
        context.statements(body, Some(self.body_span))
    }
}

struct ReadsContext<'a> {
    reads: &'a ReleaseReads,
    file: &'a str,
}

fn span_of(span: &SourceSpan) -> Span {
    (span.start, span.end)
}

pub fn stmt_span(stmt: &Stmt) -> Span {
    span_of(stmt_source_span(stmt))
}

/// The source span of `stmt`.
pub fn stmt_source_span(stmt: &Stmt) -> &SourceSpan {
    match stmt {
        Stmt::Expr(expr) => expr.span(),
        Stmt::Let { span, .. }
        | Stmt::Assign { span, .. }
        | Stmt::If { span, .. }
        | Stmt::Match { span, .. }
        | Stmt::While { span, .. }
        | Stmt::For { span, .. }
        | Stmt::Return { span, .. }
        | Stmt::FieldAssign { span, .. }
        | Stmt::IndexAssign { span, .. } => span,
    }
}

/// The blocks nested directly in `stmt`: the body of an `if`, `while` or `for`, every `match` arm and its `else` arm.
///
/// O(arms) time.
pub fn nested_blocks(stmt: &Stmt) -> Vec<&Block> {
    match stmt {
        Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => vec![body],
        Stmt::Match { arms, else_arm, .. } => arms
            .iter()
            .map(|arm| &arm.body)
            .chain(else_arm.iter())
            .collect(),
        _ => Vec::new(),
    }
}

/// The expressions `stmt` itself evaluates, not those of the blocks nested in it: the value of a
/// `let`, `return` or assignment, the condition of an `if` or `while`, the scrutinee of a `match`,
/// the iterable of a `for`.
///
/// O(1) time.
pub fn stmt_own_exprs(stmt: &Stmt) -> Vec<&Expr> {
    match stmt {
        Stmt::Expr(expr) => vec![expr],
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => vec![value],
        Stmt::Return { value, .. } => value.iter().collect(),
        Stmt::FieldAssign { target, value, .. } => vec![target, value],
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => vec![receiver, index, value],
        Stmt::If { cond, .. } | Stmt::While { cond, .. } => vec![cond],
        Stmt::Match { scrutinee, .. } => vec![scrutinee],
        Stmt::For { iter, .. } => vec![iter],
    }
}

fn encloses(outer: Span, inner: Span) -> bool {
    outer.0 <= inner.0 && inner.1 <= outer.1
}

impl ReadsContext<'_> {
    fn read_of(&self, name: &str, span: Span) -> Stmt {
        Stmt::Expr(Expr::Ident(
            name.to_string(),
            SourceSpan::new(self.file, span.0, span.1),
        ))
    }

    fn declaration_of(&self, name: &str, before: Span) -> Stmt {
        let span = SourceSpan::new(self.file, before.0, before.0);
        Stmt::Let {
            is_const: false,
            name: name.to_string(),
            name_span: span.clone(),
            ty: None,
            value: Expr::IntLit(0, span.clone()),
            span,
        }
    }

    fn statements(&mut self, stmts: &[Stmt], block_span: Option<Span>) -> Vec<Stmt> {
        let mut out: Vec<Stmt> = Vec::with_capacity(stmts.len());
        for stmt in stmts {
            let this_span = stmt_span(stmt);
            for transient in &self.reads.arc_transients {
                if transient.declared_before == this_span {
                    out.push(self.declaration_of(&transient.name, this_span));
                }
            }
            out.push(self.statement(stmt));
            for transient in &self.reads.arc_transients {
                if transient.read_after.contains(&this_span) {
                    out.push(self.read_of(&transient.name, (this_span.1, this_span.1)));
                }
            }
            if let Stmt::Return { .. } = stmt {
                if let Some(names) = self.reads.return_edge.get(&this_span) {
                    for name in names {
                        out.push(self.read_of(name, this_span));
                    }
                }
            }
            // A propagation fires inside the statement's own expressions, not in a nested block
            // (the nested block's statements get their own pass).
            let nested = nested_blocks(stmt);
            let mut fired: Vec<(&Span, &Vec<String>)> = self
                .reads
                .propagation_edge
                .iter()
                .filter(|(key, _)| {
                    // Keys are zero-width reads at the end of the identifier; the identifier ends there.
                    encloses(this_span, (key.0, key.1))
                        && !nested
                            .iter()
                            .any(|block| encloses(span_of(&block.span), (key.0, key.1)))
                })
                .collect();
            fired.sort();
            for (key, names) in fired {
                for name in names {
                    out.push(self.read_of(name, (key.1, key.1)));
                }
            }
        }
        if let Some(span) = block_span {
            if let Some(names) = self.reads.block_end.get(&span) {
                for name in names {
                    out.push(self.read_of(name, (span.1, span.1)));
                }
            }
        }
        out
    }

    fn block(&mut self, block: &Block) -> Block {
        Block {
            stmts: self.statements(&block.stmts, Some(span_of(&block.span))),
            span: block.span.clone(),
        }
    }

    fn statement(&mut self, stmt: &Stmt) -> Stmt {
        match stmt {
            Stmt::If { cond, body, span } => Stmt::If {
                cond: cond.clone(),
                body: self.block(body),
                span: span.clone(),
            },
            Stmt::While { cond, body, span } => Stmt::While {
                cond: cond.clone(),
                body: self.block(body),
                span: span.clone(),
            },
            Stmt::For {
                var,
                var_span,
                iter,
                body,
                span,
                destructure_pattern,
                map_destructure_pattern,
            } => Stmt::For {
                var: var.clone(),
                var_span: var_span.clone(),
                iter: iter.clone(),
                body: self.block(body),
                span: span.clone(),
                destructure_pattern: destructure_pattern.clone(),
                map_destructure_pattern: map_destructure_pattern.clone(),
            },
            Stmt::Match {
                scrutinee,
                arms,
                else_arm,
                span,
            } => Stmt::Match {
                scrutinee: scrutinee.clone(),
                arms: arms
                    .iter()
                    .map(|arm| ynz_ast::nodes::MatchArm {
                        pattern: arm.pattern.clone(),
                        body: self.block(&arm.body),
                        arrow_span: arm.arrow_span.clone(),
                    })
                    .collect(),
                else_arm: else_arm.as_ref().map(|block| self.block(block)),
                span: span.clone(),
            },
            other => other.clone(),
        }
    }
}

// ── Recording ───────────────────────────────────────────────────────────────────────────────

/// Fills a [`ReleasePlan`] while the checker walks the module, one function at a time. Mirrors
/// `TransferRecorder`: the checker calls it at the points that already hold the facts.
#[derive(Default, Clone)]
pub struct ReleaseRecorder {
    current: Option<FunctionExits>,
    finished: Vec<FunctionExits>,
    /// What each finished function's early reads were, to compare with the final ones.
    early_reads: HashMap<String, ReleaseReads>,
    internal_errors: Vec<String>,
}

impl ReleaseRecorder {
    /// Start walking the function `name` whose body block has span `body_span`; closes the
    /// previous one.
    pub fn begin_function(&mut self, name: &str, body_span: &SourceSpan) {
        self.close_current();
        self.current = Some(FunctionExits {
            name: name.to_string(),
            file: body_span.file.clone(),
            body_span: span_of(body_span),
            edges: Vec::new(),
            move_sites: Vec::new(),
            reassigned: HashSet::new(),
            assigns: Vec::new(),
            declared: HashSet::new(),
            arc_transients: Vec::new(),
        });
    }

    fn close_current(&mut self) {
        if let Some(previous) = self.current.take() {
            self.finished.push(previous);
        }
    }

    fn outside_function(&mut self, event: &str) {
        self.internal_errors.push(format!(
            "internal: the release plan was told {event} while no function was being walked"
        ));
    }

    /// An exit edge: the bindings leaving scope and the live scope's consumed classes.
    pub fn note_exit(
        &mut self,
        kind: EdgeKind,
        span: &SourceSpan,
        reach_end: usize,
        consumed_classes: BTreeSet<u64>,
        returned_holders: Vec<DeclKey>,
        entries: Vec<RawEntry>,
    ) {
        let Some(function) = self.current.as_mut() else {
            self.outside_function("an exit edge");
            return;
        };
        let key = span_of(span);
        if function
            .edges
            .iter()
            .any(|edge| edge.kind == kind && edge.span == key)
        {
            // A node walked twice records its edge once, as the other recorders do.
            return;
        }
        function.edges.push(RawEdge {
            kind,
            span: key,
            reach_end,
            consumed_classes,
            returned_holders,
            entries,
        });
    }

    /// A read at `span` handed the class `named` belongs to over (a give, a send, a store).
    pub fn note_move_site(&mut self, span: &SourceSpan, named: DeclKey) {
        let Some(function) = self.current.as_mut() else {
            self.outside_function("a move site");
            return;
        };
        let key = span_of(span);
        // One read can move several founders (a spawn that gives two arguments): keyed by both.
        if !function
            .move_sites
            .iter()
            .any(|site| site.span == key && site.named == named)
        {
            function.move_sites.push(RawMoveSite { span: key, named });
        }
    }

    pub fn note_arc_transient(&mut self, transient: ArcTransient) {
        let Some(function) = self.current.as_mut() else {
            self.outside_function("an Auto-Arc transient");
            return;
        };
        function.arc_transients.push(transient);
    }

    /// The checker declared the binding `decl` (the one place a binding enters the scope).
    pub fn note_declared(&mut self, decl: &DeclKey) {
        let Some(function) = self.current.as_mut() else {
            self.outside_function("a declaration");
            return;
        };
        function.declared.insert(decl.clone());
    }

    /// The statement at `span` assigns the binding `decl`.
    pub fn note_reassign(&mut self, span: &SourceSpan, decl: DeclKey) {
        let Some(function) = self.current.as_mut() else {
            self.outside_function("a reassignment");
            return;
        };
        let key = span_of(span);
        if !function.assigns.iter().any(|(seen, _)| *seen == key) {
            function.assigns.push((key, decl.clone()));
        }
        function.reassigned.insert(decl);
    }

    /// The current function's walk is over: its release reads in the user's names, computed from
    /// `facts` (`TransferRecorder::current_facts`). The suspension guards run on these, before
    /// the module's records are finished.
    pub fn end_function(&mut self, facts: &HashMap<DeclKey, MemberFacts>) -> ReleaseReads {
        let Some(function) = self.current.clone() else {
            self.outside_function("the end of a function");
            return ReleaseReads::default();
        };
        let lookup = |decl: &DeclKey| facts.get(decl).cloned();
        match resolve_function(&function, &lookup, None, Names::User, &|decl: &DeclKey| {
            decl.2.clone()
        }) {
            Ok(resolved) => {
                let reads = resolved.reads;
                self.early_reads
                    .insert(function.name.clone(), reads.clone());
                reads
            }
            Err(message) => {
                self.internal_errors.push(message);
                ReleaseReads::default()
            }
        }
    }

    /// Close the last function and build the plan. Codegen names come from `names`, the record's facts from
    /// `transfers`, string moves from `strings`. A hole is kept in `ReleasePlan::internal_errors`,
    /// never skipped.
    ///
    /// O(b · e) time for b bindings and e edges per function.
    pub fn finish(
        mut self,
        names: &BindingNames,
        transfers: &TransferRecord,
        strings: &StringMoves,
    ) -> ReleasePlan {
        self.close_current();
        let mut plan = ReleasePlan {
            internal_errors: self.internal_errors,
            ..ReleasePlan::default()
        };
        let holes: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let mut moves_by_binding: HashMap<DeclKey, Vec<Span>> = HashMap::new();
        for (span, decl) in strings.last_uses() {
            moves_by_binding.entry(decl.clone()).or_default().push(span);
        }
        for function in &self.finished {
            let lookup = |decl: &DeclKey| {
                let codegen_name = names.codegen_name(decl)?;
                transfers
                    .function(&function.name)?
                    .class_of(codegen_name)
                    .and_then(|class| class.facts_for(codegen_name))
            };
            let codegen_name_of =
                |decl: &DeclKey| codegen_name_or_note(names, decl, &function.name, &holes);
            let resolved = resolve_function(
                function,
                &lookup,
                Some(&moves_by_binding),
                Names::Codegen,
                &codegen_name_of,
            );
            let user_reads = resolve_function(
                function,
                &lookup,
                Some(&moves_by_binding),
                Names::User,
                &|decl: &DeclKey| decl.2.clone(),
            );
            match (resolved, user_reads) {
                (Ok(resolved), Ok(user_reads)) => {
                    // The early pass wrote the owners known before the walk's reads were judged
                    // (in the user's names); the final pass knows the copy owners too. It must
                    // keep every early owner, or the guards read a set the frame layout does not.
                    if !self
                        .early_reads
                        .get(&function.name)
                        .is_some_and(|early| user_reads.reads.covers(early))
                    {
                        plan.internal_errors.push(format!(
                            "internal: the release owners of `{}` changed between the end of \
                             its walk and the end of the module (an early owner is gone)",
                            function.name
                        ));
                    }
                    plan.absorb(
                        function,
                        resolved,
                        user_reads.reads,
                        &lookup,
                        names,
                        strings,
                    );
                }
                (Err(message), _) | (_, Err(message)) => plan.internal_errors.push(message),
            }
        }
        plan.note_holes(holes.into_inner());
        plan
    }
}

/// One edge as resolved: its kind, its span key and the fate of each listed binding.
type ResolvedEdge = (EdgeKind, Span, Vec<(DeclKey, Fate)>);

struct ResolvedFunction {
    /// Per edge, in walk order.
    edges: Vec<ResolvedEdge>,
    /// The reads in the user's names (early) or the codegen names (final), per `codegen_name_of`.
    reads: ReleaseReads,
}

/// The fate of every listed binding at every edge of `function`, and the reads they imply.
/// `moves_by_binding` is `None` for the early pass, which does not know the string moves yet; a
/// string then reads as `Release`, which reads exactly as `ReleaseIfLive` does. `names` says which
/// name space `name_of` writes the reads in: the user's names are shared by bindings of different
/// blocks, so an owner whose user name the function declares twice is not read in that space (the
/// crossing producer and its guards are name-based and would judge the name by the wrong binding).
/// Codegen's names are unique, so every owner is read there.
fn resolve_function(
    function: &FunctionExits,
    facts_of: &dyn Fn(&DeclKey) -> Option<MemberFacts>,
    moves_by_binding: Option<&HashMap<DeclKey, Vec<Span>>>,
    names: Names,
    name_of: &dyn Fn(&DeclKey) -> String,
) -> Result<ResolvedFunction, String> {
    let ambiguous = match names {
        Names::User => ambiguous_user_names(function),
        Names::Codegen => HashSet::new(),
    };
    let mut edges = Vec::with_capacity(function.edges.len());
    let mut reads = ReleaseReads {
        file: function.file.clone(),
        body_span: function.body_span,
        arc_transients: function.arc_transients.clone(),
        ..ReleaseReads::default()
    };
    for edge in &function.edges {
        let mut fates = Vec::with_capacity(edge.entries.len());
        let mut owners: Vec<String> = Vec::new();
        for entry in &edge.entries {
            let fate = fate_of(function, edge, entry, facts_of, moves_by_binding)?;
            // A release is a read at its edge, for the kinds with a frame slot across a suspension.
            // An owner whose user name is shared (`ambiguous`, empty in the codegen space) is
            // skipped on purpose, not dropped by accident: it is a frame-backed kind, which no
            // guard rejects on its own, and codegen's unique names still read it.
            if let Fate::Release(kind) | Fate::ReleaseIfLive(kind) = fate {
                if kind.has_frame_backing() && !ambiguous.contains(entry.decl.2.as_str()) {
                    owners.push(name_of(&entry.decl));
                }
            }
            fates.push((entry.decl.clone(), fate));
        }
        // A suspension edge adds no read: every owner it lists is released at a later exit edge too
        // (a binding with a releasing fate here is neither moved nor returned yet), so it is already
        // read after the suspension.
        if !owners.is_empty() {
            let target = match edge.kind {
                EdgeKind::BlockEnd => &mut reads.block_end,
                EdgeKind::Return => &mut reads.return_edge,
                EdgeKind::Propagation => &mut reads.propagation_edge,
                EdgeKind::Suspension => {
                    edges.push((edge.kind, edge.span, fates));
                    continue;
                }
            };
            target.insert(edge.span, owners);
        }
        edges.push((edge.kind, edge.span, fates));
    }
    Ok(ResolvedFunction { edges, reads })
}

/// The user names that two or more bindings of `function` share. O(declared bindings).
fn ambiguous_user_names(function: &FunctionExits) -> HashSet<&str> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut repeated: HashSet<&str> = HashSet::new();
    for decl in &function.declared {
        if !seen.insert(decl.2.as_str()) {
            repeated.insert(decl.2.as_str());
        }
    }
    repeated
}

/// THE fate rule. One function, read by the early and the final pass alike.
///
/// A suspension edge lists the scope as it is at the START of its statement, so a value the statement
/// itself hands over (a read inside it that is a move site of the binding's class) is still owned in
/// the scope it shows. Whether that read ran before the task parked is not known here: such a
/// binding is `ReleaseIfLive`, and the move site nulls its slot where the read runs, so the drop
/// entry releases it only if the park came first (C8 slice 6).
///
/// A binding's fate depends on what happened to ITS OWN value: whether a read naming it handed it
/// over (`MemberFacts::moved_directly`; the live scope's consumed state is per alias class, so it
/// also reports a give of any joined owner) and whether the returned value is, or may point into,
/// it (`MemberFacts::aliases` against the edge's returned holders).
fn fate_of(
    function: &FunctionExits,
    edge: &RawEdge,
    entry: &RawEntry,
    facts_of: &dyn Fn(&DeclKey) -> Option<MemberFacts>,
    moves_by_binding: Option<&HashMap<DeclKey, Vec<Span>>>,
) -> Result<Fate, String> {
    let fate = scope_fate_of(function, edge, entry, facts_of, moves_by_binding)?;
    if let (EdgeKind::Suspension, Fate::Release(kind)) = (edge.kind, fate) {
        if founder_moved_inside(
            function,
            (edge.span.0, edge.reach_end),
            &entry.decl,
            facts_of,
        ) {
            return Ok(Fate::ReleaseIfLive(kind));
        }
    }
    Ok(fate)
}

/// True when a read inside `span` is a move site of the class `decl` founds: it hands the class over.
///
/// O(move sites).
fn founder_moved_inside(
    function: &FunctionExits,
    span: Span,
    decl: &DeclKey,
    facts_of: &dyn Fn(&DeclKey) -> Option<MemberFacts>,
) -> bool {
    function.move_sites.iter().any(|site| {
        encloses(span, site.span)
            && matches!(
                facts_of(&site.named).map(|facts| facts.anchor),
                Some(ReleaseAnchor::Founder { decl: founder, .. }) if founder == *decl
            )
    })
}

fn scope_fate_of(
    function: &FunctionExits,
    edge: &RawEdge,
    entry: &RawEntry,
    facts_of: &dyn Fn(&DeclKey) -> Option<MemberFacts>,
    moves_by_binding: Option<&HashMap<DeclKey, Vec<Span>>>,
) -> Result<Fate, String> {
    let kind = match entry.heap {
        HeapClass::NoHeap => {
            return Err(format!(
                "internal: `{}` in `{}` is listed at an exit edge but holds no heap",
                entry.decl.2, function.name
            ))
        }
        HeapClass::TypeParameter => ReleaseKind::TypeParameter,
        HeapClass::Heap(kind) => kind,
    };
    // The items of an unsized `fixed` cannot be counted: a leak, never a wrong free (`OmitReason::UnsizedFixed`).
    if kind == ReleaseKind::Fixed
        && matches!(
            entry.held,
            Type::BuiltinFixed {
                size: crate::types::FixedLength::Unknown,
                ..
            }
        )
    {
        return Ok(Fate::Omitted(OmitReason::UnsizedFixed));
    }
    let reassigned = function.reassigned.contains(&entry.decl);
    let Some(facts) = facts_of(&entry.decl) else {
        return Err(format!(
            "internal: `{}` in `{}` has no release anchor in the transfer record",
            entry.decl.2, function.name
        ));
    };
    let moved = if facts.moved_directly {
        entry.moved
    } else {
        Moved::No
    };
    if kind == ReleaseKind::String {
        // A string owns its bytes whatever else it is joined to (a store copies or moves).
        if !entry.string_owner {
            return Ok(Fate::Omitted(OmitReason::NotOwner));
        }
        // A string given to a `give` parameter (or sent, stored) is handed over like any given value
        // (the callee releases it), so a caller whose string was given on every path omits it.
        // Only the founder of its OWN class is judged by the scope: a string joined to a piece's
        // class owns a copy that the class's give does not take.
        let owns_its_class = matches!(
            &facts.anchor,
            ReleaseAnchor::Founder { decl, .. } if *decl == entry.decl
        );
        if owns_its_class {
            match moved {
                // A later assignment may revive a binding given on every path to here.
                Moved::EveryPath if reassigned => return Ok(Fate::ReleaseIfLive(kind)),
                Moved::EveryPath => return Ok(Fate::Omitted(OmitReason::Moved)),
                Moved::SomePaths => return Ok(Fate::ReleaseIfLive(kind)),
                Moved::No => {}
            }
        }
        let edge_end = edge.span.1;
        let may_have_moved = moves_by_binding
            .and_then(|moves| moves.get(&entry.decl))
            .is_some_and(|spans| spans.iter().any(|span| span.0 < edge_end));
        return Ok(if may_have_moved {
            Fate::ReleaseIfLive(kind)
        } else {
            Fate::Release(kind)
        });
    }
    match &facts.anchor {
        ReleaseAnchor::CallerOwns { .. } => return Ok(Fate::Omitted(OmitReason::CallerOwns)),
        ReleaseAnchor::NoOwner => return Ok(Fate::Omitted(OmitReason::NotOwner)),
        ReleaseAnchor::NoStaticFounder(_) => return Ok(Fate::Omitted(OmitReason::NoStaticFounder)),
        ReleaseAnchor::Founder { decl, .. } if *decl != entry.decl => {
            return Ok(Fate::Omitted(OmitReason::NotOwner))
        }
        ReleaseAnchor::Founder { .. } => {}
    }
    if edge
        .returned_holders
        .iter()
        .any(|holder| facts.aliases.contains(holder))
    {
        return Ok(Fate::Omitted(OmitReason::Returned));
    }
    Ok(match moved {
        Moved::No => Fate::Release(kind),
        Moved::SomePaths => Fate::ReleaseIfLive(kind),
        Moved::EveryPath if reassigned => Fate::ReleaseIfLive(kind),
        Moved::EveryPath => Fate::Omitted(OmitReason::Moved),
    })
}

// ── The finished plan ───────────────────────────────────────────────────────────────────────

/// What the walk saw at one edge, kept beside the fates it produced so the plan can be checked
/// against the live scope and the transfer record ([`ReleasePlan::parity_violations`]).
#[derive(Clone, Debug)]
pub struct EdgeFacts {
    pub function: String,
    pub kind: EdgeKind,
    pub span: Span,
    /// `Scope::consumed_classes` at the edge.
    pub consumed_classes: BTreeSet<u64>,
    pub entries: Vec<EntryFacts>,
}

#[derive(Clone, Debug)]
pub struct EntryFacts {
    pub decl: DeclKey,
    pub codegen_name: String,
    pub heap: HeapClass,
    pub class: u64,
    pub returned: bool,
    pub fate: Fate,
}

/// The persisted release plan of a module, carried on `TypedModule::release_plan`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ReleasePlan {
    block_end: HashMap<Span, Vec<ReleaseEntry>>,
    return_edge: HashMap<Span, Vec<ReleaseEntry>>,
    propagation_edge: HashMap<Span, Vec<ReleaseEntry>>,
    suspension_edge: HashMap<Span, Vec<ReleaseEntry>>,
    move_sites: HashMap<Span, Vec<MoveSite>>,
    assign_releases: HashMap<Span, AssignRelease>,
    reads_user: HashMap<String, ReleaseReads>,
    reads_codegen: HashMap<String, ReleaseReads>,
    facts: Vec<EdgeFacts>,
    internal_errors: Vec<String>,
}

impl PartialEq for EdgeFacts {
    fn eq(&self, other: &Self) -> bool {
        self.function == other.function && self.kind == other.kind && self.span == other.span
    }
}

impl ReleasePlan {
    /// The list for the end of the block at `span`.
    pub fn block_end(&self, span: &SourceSpan) -> Option<&[ReleaseEntry]> {
        self.block_end.get(&span_of(span)).map(Vec::as_slice)
    }

    /// The list for the `return` at `span`.
    pub fn return_edge(&self, span: &SourceSpan) -> Option<&[ReleaseEntry]> {
        self.return_edge.get(&span_of(span)).map(Vec::as_slice)
    }

    /// The list for the auto-propagation fired by the identifier read at `span`.
    pub fn propagation_edge(&self, span: &SourceSpan) -> Option<&[ReleaseEntry]> {
        self.propagation_edge.get(&span_of(span)).map(Vec::as_slice)
    }

    /// The list for a task dropped while parked in the statement at `span` (a statement of a
    /// function that suspends): the bindings it still owns, as the scope shows them at the start of
    /// the statement, with every founder a read inside the statement moves marked `ReleaseIfLive`.
    pub fn suspension_edge(&self, span: &SourceSpan) -> Option<&[ReleaseEntry]> {
        self.suspension_edge.get(&span_of(span)).map(Vec::as_slice)
    }

    /// The release the assignment at `span` makes of the value it replaces; `None` when its
    /// binding is not a released owner (the old value is never freed there).
    pub fn assign_release(&self, span: &SourceSpan) -> Option<&AssignRelease> {
        self.assign_releases.get(&span_of(span))
    }

    /// The founders a read at `span` takes its value out of (one read can move several: a
    /// `background` spawn that gives two arguments); empty when the read is no move site.
    pub fn move_site(&self, span: &SourceSpan) -> &[MoveSite] {
        self.move_sites
            .get(&span_of(span))
            .map_or(&[], Vec::as_slice)
    }

    /// The codegen names of the founders whose slot a read inside `stmt` nulls (every move site
    /// within the statement's span, nested blocks included), sorted and deduplicated. A move is
    /// a write to the founder's slot, so a state-machine walk flushes it like an assignment
    /// (`collect_crossing_writes`). O(move sites).
    pub fn founders_moved_in(&self, stmt: &Stmt) -> Vec<String> {
        let span = stmt_span(stmt);
        let mut names: BTreeSet<String> = BTreeSet::new();
        for (site_span, sites) in &self.move_sites {
            if encloses(span, *site_span) {
                names.extend(sites.iter().map(|site| site.founder_codegen_name.clone()));
            }
        }
        names.into_iter().collect()
    }

    /// Every move site, as (read span, founder).
    pub fn move_sites(&self) -> impl Iterator<Item = (Span, &MoveSite)> + '_ {
        self.move_sites
            .iter()
            .flat_map(|(span, sites)| sites.iter().map(move |site| (*span, site)))
    }

    /// The release reads of `function` in `names`. Empty for a function the plan has no entry
    /// for; every function of a module is planned (`unplanned_functions`, checked before codegen
    /// reads the module).
    pub fn reads(&self, function: &str, names: Names) -> ReleaseReads {
        let table = match names {
            Names::User => &self.reads_user,
            Names::Codegen => &self.reads_codegen,
        };
        table.get(function).cloned().unwrap_or_default()
    }

    /// Holes in the walk's bookkeeping; `TypedModule::with_codegen_names` fails on them.
    pub fn internal_errors(&self) -> &[String] {
        &self.internal_errors
    }

    /// What the walk saw at each edge, in walk order.
    pub fn facts(&self) -> &[EdgeFacts] {
        &self.facts
    }

    /// Keep each distinct hole once in `internal_errors`.
    fn note_holes(&mut self, holes: Vec<String>) {
        for hole in holes {
            if !self.internal_errors.contains(&hole) {
                self.internal_errors.push(hole);
            }
        }
    }

    /// The names in `function_names` the plan has no entry for. `TypedModule::with_codegen_names`
    /// fails on any, so `reads` never meets an unplanned function. O(names).
    pub fn unplanned_functions<'a>(
        &self,
        function_names: impl Iterator<Item = &'a str>,
    ) -> Vec<&'a str> {
        function_names
            .filter(|name| !self.reads_user.contains_key(*name))
            .collect()
    }

    /// Add `site` at `span` unless that founder is already moved there.
    fn add_move_site(&mut self, span: Span, site: MoveSite) {
        let sites = self.move_sites.entry(span).or_default();
        if !sites.contains(&site) {
            sites.push(site);
        }
    }

    fn absorb(
        &mut self,
        function: &FunctionExits,
        resolved: ResolvedFunction,
        user_reads: ReleaseReads,
        facts_of: &dyn Fn(&DeclKey) -> Option<MemberFacts>,
        names: &BindingNames,
        strings: &StringMoves,
    ) {
        let holes: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let codegen_name_of =
            |decl: &DeclKey| codegen_name_or_note(names, decl, &function.name, &holes);
        let held_of: HashMap<DeclKey, Type> = function
            .edges
            .iter()
            .flat_map(|edge| edge.entries.iter())
            .map(|entry| (entry.decl.clone(), entry.held.clone()))
            .collect();
        let mut releasing_if_live: HashMap<DeclKey, ReleaseKind> = HashMap::new();
        let mut if_live_decls: HashSet<DeclKey> = HashSet::new();
        for ((kind, span, fates), raw_edge) in resolved.edges.iter().zip(&function.edges) {
            let list: Vec<ReleaseEntry> = fates
                .iter()
                .map(|(decl, fate)| {
                    if let Fate::ReleaseIfLive(kind) = fate {
                        if_live_decls.insert(decl.clone());
                        releasing_if_live.insert(decl.clone(), *kind);
                    }
                    ReleaseEntry {
                        decl: decl.clone(),
                        codegen_name: codegen_name_of(decl),
                        held: held_of.get(decl).cloned().unwrap_or(Type::Error),
                        fate: *fate,
                    }
                })
                .collect();
            let table = match kind {
                EdgeKind::BlockEnd => &mut self.block_end,
                EdgeKind::Return => &mut self.return_edge,
                EdgeKind::Propagation => &mut self.propagation_edge,
                EdgeKind::Suspension => &mut self.suspension_edge,
            };
            table.insert(*span, list);
            self.facts.push(EdgeFacts {
                function: function.name.clone(),
                kind: *kind,
                span: *span,
                consumed_classes: raw_edge.consumed_classes.clone(),
                entries: raw_edge
                    .entries
                    .iter()
                    .zip(fates)
                    .map(|(entry, (_, fate))| EntryFacts {
                        decl: entry.decl.clone(),
                        codegen_name: codegen_name_of(&entry.decl),
                        heap: entry.heap,
                        class: entry.class,
                        returned: *fate == Fate::Omitted(OmitReason::Returned),
                        fate: *fate,
                    })
                    .collect(),
            });
        }
        self.reads_user.insert(function.name.clone(), user_reads);
        self.reads_codegen
            .insert(function.name.clone(), resolved.reads);
        // An assignment releases the old value of a binding that is released at some edge, so the
        // reads that take its value must null its slot (move sites) even where every edge says
        // `Release`.
        let mut released_kinds: HashMap<DeclKey, ReleaseKind> = HashMap::new();
        for (_, _, fates) in &resolved.edges {
            for (decl, fate) in fates {
                if let Fate::Release(kind) | Fate::ReleaseIfLive(kind) = fate {
                    released_kinds.insert(decl.clone(), *kind);
                }
            }
        }
        for (span, decl) in &function.assigns {
            if let Some(&kind) = released_kinds.get(decl) {
                self.assign_releases.insert(
                    *span,
                    AssignRelease {
                        decl: decl.clone(),
                        codegen_name: codegen_name_of(decl),
                        held: held_of.get(decl).cloned().unwrap_or(Type::Error),
                        kind,
                    },
                );
                releasing_if_live.entry(decl.clone()).or_insert(kind);
            }
        }
        // Move sites: where a read takes a value out of a founder that may release later.
        for site in &function.move_sites {
            if let Some(MemberFacts {
                anchor: ReleaseAnchor::Founder { decl, .. },
                ..
            }) = facts_of(&site.named)
            {
                // A read that hands a binding over nulls THAT binding's slot; a binding another
                // one founds (a piece, a joined owner it does not own) has none to null.
                if decl != site.named {
                    continue;
                }
                if let Some(&kind) = releasing_if_live.get(&decl) {
                    let founder_codegen_name = codegen_name_of(&decl);
                    let held = held_of.get(&decl).cloned().unwrap_or(Type::Error);
                    self.add_move_site(
                        site.span,
                        MoveSite {
                            founder: decl,
                            founder_codegen_name,
                            kind,
                            held,
                            cause: MoveCause::Handed,
                        },
                    );
                }
            }
        }
        for (span, decl) in strings.last_uses() {
            if let (Some(&kind), true) = (
                releasing_if_live.get(decl),
                function_declares(function, decl),
            ) {
                self.add_move_site(
                    span,
                    MoveSite {
                        founder: decl.clone(),
                        founder_codegen_name: codegen_name_of(decl),
                        kind,
                        held: held_of.get(decl).cloned().unwrap_or(Type::Error),
                        cause: MoveCause::LastUse,
                    },
                );
            }
        }
        for decl in if_live_decls {
            let has_site = self
                .move_sites
                .values()
                .flatten()
                .any(|site| site.founder == decl);
            if !has_site {
                self.internal_errors.push(format!(
                    "internal: `{}` in `{}` is released only if live but no read moves it",
                    decl.2, function.name
                ));
            }
        }
        self.note_holes(holes.into_inner());
    }

    /// Where the plan disagrees with the live scope's consumed classes or the transfer record.
    /// Every listed binding must be classified with a real fate; an omission needs its reason:
    ///
    /// * a binding that owns no heap is never listed; a type-parameter value is judged like any
    ///   other heap owner, as `ReleaseKind::TypeParameter`;
    /// * a string is released (`Release`/`ReleaseIfLive`) or `NotOwner` (a parameter, a cell) or
    ///   or a reassigned binding given on every path to the edge (`ReleaseIfLive`);
    /// * any other heap owner that is not reassigned: when it is the founder of its class, its
    ///   class in `consumed_classes` and not returned => `Omitted(Moved)` or `ReleaseIfLive`, and
    ///   the record holds a given/sent/stored escape for the class; not consumed and not returned
    ///   => `Release`; returned => `Omitted(Returned)` and a returned escape; when it is not the
    ///   founder, the omission is the one the record's anchor gives (`NotOwner`, `CallerOwns`,
    ///   `NoStaticFounder`).
    ///
    /// Empty when they agree. O(entries · class size).
    pub fn parity_violations(&self, transfers: &TransferRecord) -> Vec<String> {
        use crate::transfer_record::Escape;
        let mut violations = Vec::new();
        for edge in &self.facts {
            let Some(function_transfers) = transfers.function(&edge.function) else {
                violations.push(format!("no transfer record for `{}`", edge.function));
                continue;
            };
            for entry in &edge.entries {
                let place = format!(
                    "{:?} edge at {:?} in `{}`: `{}`",
                    edge.kind, edge.span, edge.function, entry.codegen_name
                );
                let kind = match entry.heap {
                    HeapClass::NoHeap => {
                        violations.push(format!("{place} owns no heap but is listed"));
                        continue;
                    }
                    HeapClass::TypeParameter => ReleaseKind::TypeParameter,
                    HeapClass::Heap(kind) => kind,
                };
                if entry.fate == Fate::Omitted(OmitReason::UnsizedFixed) {
                    if kind != ReleaseKind::Fixed {
                        violations.push(format!(
                            "{place} is {kind:?} but omitted as an unsized `Fixed`"
                        ));
                    }
                    continue;
                }
                if kind == ReleaseKind::String {
                    let allowed = matches!(
                        entry.fate,
                        Fate::Release(_)
                            | Fate::ReleaseIfLive(_)
                            | Fate::Omitted(OmitReason::NotOwner)
                    ) || (entry.fate == Fate::Omitted(OmitReason::Moved)
                        && edge.consumed_classes.contains(&entry.class));
                    if !allowed {
                        violations.push(format!("{place} is a string with fate {:?}", entry.fate));
                    }
                    continue;
                }
                let Some(class) = function_transfers.class_of(&entry.codegen_name) else {
                    violations.push(format!("{place} has no class in the record"));
                    continue;
                };
                let is_founder = matches!(&class.anchor_for(&entry.codegen_name),
                    ReleaseAnchor::Founder { decl, .. } if *decl == entry.decl);
                if !is_founder {
                    let expected = match &class.anchor {
                        ReleaseAnchor::CallerOwns { .. } => OmitReason::CallerOwns,
                        ReleaseAnchor::NoStaticFounder(_) => OmitReason::NoStaticFounder,
                        ReleaseAnchor::NoOwner | ReleaseAnchor::Founder { .. } => {
                            OmitReason::NotOwner
                        }
                    };
                    if entry.fate != Fate::Omitted(expected) {
                        violations.push(format!(
                            "{place} ({kind:?}) has fate {:?}; the record's anchor {:?} says {expected:?}",
                            entry.fate, class.anchor
                        ));
                    }
                    continue;
                }
                let consumed = edge.consumed_classes.contains(&entry.class);
                let facts = class.facts_for(&entry.codegen_name);
                let moved_escape = facts.as_ref().is_some_and(|facts| facts.moved_directly);
                let returned_escape = facts.as_ref().is_some_and(|facts| {
                    class.members.iter().any(|member| {
                        facts.aliases.contains(&member.decl)
                            && member.escapes.contains(&Escape::Returned)
                    })
                });
                let ok = if entry.returned {
                    entry.fate == Fate::Omitted(OmitReason::Returned) && returned_escape
                } else if consumed && moved_escape {
                    matches!(
                        entry.fate,
                        Fate::Omitted(OmitReason::Moved) | Fate::ReleaseIfLive(_)
                    )
                } else {
                    entry.fate == Fate::Release(kind)
                        || (edge.kind == EdgeKind::Suspension
                            && entry.fate == Fate::ReleaseIfLive(kind))
                };
                if !ok {
                    violations.push(format!(
                        "{place} ({kind:?}) has fate {:?} but consumed={consumed}, returned={}, \
                         record escapes {:?}",
                        entry.fate, entry.returned, class.escapes
                    ));
                }
            }
        }
        violations
    }
}

/// The codegen name of `decl`. A declaration `names` lacks is a hole in the record: it is noted in
/// `holes` (the plan then fails `TypedModule::with_codegen_names`), and the user's name stands in
/// only so the walk can finish and report every hole.
fn codegen_name_or_note(
    names: &BindingNames,
    decl: &DeclKey,
    function: &str,
    holes: &RefCell<Vec<String>>,
) -> String {
    match names.codegen_name(decl) {
        Some(codegen_name) => codegen_name.to_string(),
        None => {
            holes.borrow_mut().push(format!(
                "internal: `{}` in `{function}` has no codegen name in the binding record",
                decl.2
            ));
            decl.2.clone()
        }
    }
}

fn function_declares(function: &FunctionExits, decl: &DeclKey) -> bool {
    function
        .edges
        .iter()
        .flat_map(|edge| edge.entries.iter())
        .any(|entry| &entry.decl == decl)
}
