use crate::span::SourceSpan;

/// How urgent a diagnostic is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// Won't compile. Shown first.
    Error,
    /// Compiles but indicates a problem.
    Warning,
    /// IDE-style hint. Shown last.
    Suggestion,
}

/// Structural category of a diagnostic, used to generate a terse caret label.
///
/// A `DiagnosticKind` on a diagnostic means the caret label is derived from the
/// kind (e.g. `"expected: int"`, `"not const"`) rather than from `what_instead`.
/// The full `what_instead` prose moves to the note position alongside `why`.
///
/// `None` (the default) falls back to the first ~40 chars of `what` as the caret label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticKind {
    /// Type mismatch — expected a specific type.
    TypeMismatch {
        expected: String,
    },
    /// Binding is `const` so the operation is rejected.
    MutationOfConst,
    /// Name is not defined in this scope.
    NotDefined,
    /// Field is missing from a shape literal.
    MissingField {
        field: String,
    },
    /// Field is hidden — not accessible from outside the declaring file.
    HiddenAccess,
    /// Import was not found.
    ImportNotFound,
    /// Value was already consumed (use-after-give).
    Consumed,
    /// Value was sent into a channel and read afterward (use-after-send) — v0.3-M8 Phase 4.
    ConsumedBySend,
    /// Value was stored into a container, a field, an index or another binding and read
    /// afterward (use-after-store) — v0.3-M9 C5a.
    ConsumedByStore,
    /// A parameter is given away (sent, or passed to a `give` position) without being
    /// declared `give` — v0.3-M8 Phase 4.
    ParamNeedsGive,
    /// A payload someone else still reaches (a field, an item, a loop cell, a literal built
    /// from named values, a call result that is a piece of its argument) is given away —
    /// v0.3-M8 Phase 4.
    TransferNeedsCopy,
    ReturnedPieceNeedsCopy,
    /// A handle-form spawn's command channel is not a named binding, so nothing outside the
    /// task could ever close it — v0.3-M8 Phase 4.
    HandleChannelArgNeedsBinding,
    /// A union value reaches a slot (argument, return, annotated `let`, shape field) that
    /// expects one of its variants. The union is a tagged envelope; the slot would read it as
    /// the bare variant — wrong data or memory past the envelope. v0.3-M9 C1b.
    UnionWhereVariantExpected,
    /// A plain value reaches a union slot whose matching variant the union's tagged box cannot
    /// hold yet (`number`, `maybe`, `fixed`, `dynamic`, `range`, an `options` type), or a
    /// shorter `number` meets a `number` variant of more than 34 digits. v0.3-M9 C1e: refused
    /// in typeck instead of at codegen's "compiler bug" refusal of the same case.
    UnionVariantNotStorable,
    /// An annotated `let` of a union type takes the result of a call that pauses and resumes
    /// (`let m: Mixed = wait count()`); that result is bound without the tag a union needs.
    /// v0.3-M9 C1e: refused in typeck instead of at codegen's "compiler bug" refusal.
    SuspendingResultIntoUnionLet,
    /// A `return` of a union-typed function takes the result of a call that pauses and resumes
    /// (`return wait count()`); that result is stored in the return slot without the tag a union
    /// needs. v0.3-M9 C1e: refused in typeck and by the codegen query instead of reaching the
    /// compiler's internal guard.
    SuspendingResultIntoUnionReturn,
    /// An argument whose type differs from the type a type parameter of a generic function was
    /// already made to stand for, by an earlier argument or an explicit type argument
    /// (`same(big, tiny)` makes `T` a `Big`, then a `Tiny` arrives). The function is built for
    /// the first type and would read the second as it. v0.3-M9 C1g.
    ArgumentConflictsWithTypeParameter,
    /// The length of a `fixed<T, N>` is not a whole number the compiler can use (`fixed<int, N>`,
    /// a number past 4294967295, or an argument after the length). v0.3-M9 C1h.
    FixedLengthNotUsable,
    /// A length written where only a function parameter or return type may write one (a local,
    /// a shape field, nested inside another type), or on a type that takes none (`array<int, 4>`).
    /// v0.3-M9 C1h.
    FixedLengthNotAllowedHere,
    /// A list whose length differs from the length a signature wrote: an argument, or a `return`
    /// value, of another length or of a length the compiler does not know. v0.3-M9 C1h.
    FixedLengthMismatch,
    /// An `export function` whose `fixed` parameter or return type does not write its length:
    /// another file sees only the signature. v0.3-M9 C1h.
    FixedLengthMissingInExport,
    /// A function whose `return` statements give lists of different lengths. v0.3-M9 C1h.
    FixedReturnLengthsDiffer,
    /// A function whose returned list length cannot be worked out from its `return` statements.
    /// v0.3-M9 C1h.
    FixedReturnLengthUnknown,
    /// A shape field written `fixed<T>` without a length: the shape holds the list inside itself,
    /// so its size must be known. v0.3-M9 C1h.
    FixedFieldLengthMissing,
    /// A function that pauses at a `wait`, or that may run as a task of its own, takes a `fixed<T>`
    /// parameter without a length: such a function is built once, so it needs the length written.
    /// v0.3-M9 C1h.
    FixedLengthMissingInTaskFunction,
    /// A `map` written with a key type whose value the map cannot hold in one of its key slots
    /// (8 bytes, or 16 for a `number` of up to 34 digits): a `number` of more than 34 digits, a
    /// shape, an array, any other type. The slot would hold only an address, so an equal key
    /// would miss. v0.3-M9 C6 follow-up, as ruled by the Product Manager.
    MapKeyNotStorable,
    /// A `background` call passes a union to a parameter the generic callee declares as a bare
    /// type parameter: the task has no slot to copy the union into. v0.3-M9 C6.
    BackgroundUnionToGenericParameter,
    /// A `for` loop walks a list, and its body assigns that list's holder, a prefix or the root of
    /// the walked place, an element it walks through, or calls a function that does: the
    /// assignment frees the list the loop is still reading. v0.3-M9 C10 (#387), plan #17.
    WalkedListWrittenInLoop,
    WalkedCollectionRemovedFromInLoop,
    /// A generic call whose declared return union (`nothing | T`, `Tiny | T`) has a type parameter
    /// the call binds to a union that would not be first in the instance's flat union: the value the
    /// instance returns keeps its own tags, which would name other variants. v0.3-M9 C1n (#387).
    GenericUnionBoundOutOfOrder,
    /// `.copy()` was called on a type that has no independent copy — a channel, a task
    /// handle, a `dynamic` value, a union, a collection whose items cannot be copied.
    /// v0.3 concurrency hardening Phase 3 (FRAGO 002 cluster C2): the ruling is that
    /// `.copy()` either produces a genuinely independent value or refuses out loud; this is
    /// the refusal. The three teaching slots come from
    /// `ynz_typeck::owned_copy::owned_copy_plan`, the single owned-copy table.
    CopyNotIndependent,
    /// A `background` argument whose spawner keeps reading the binding, of a type the
    /// owned-copy table refuses — the task would need its own value and none can be made.
    /// The `background` face of `CopyNotIndependent`, same table, same per-type text.
    SpawnArgNotIndependent,
    /// A `background` argument whose value is kept with the frame that made it (a `range`
    /// today) — the task outlives that frame, so there is nothing to hand it and nothing a
    /// copy could fix. Separate from `SpawnArgNotIndependent` because "hand it over instead"
    /// is the wrong advice here: handing it over does not move the storage.
    SpawnArgStorageDiesWithTheFrame,
    /// `.message`/`.suggestions`/`.trace`/`.source` read on an `errors`-capable value before
    /// it was checked with `.failed()` — `REF-errors.md:171-175` requires the check first;
    /// this is that requirement enforced at compile time — v0.3-M8 Phase 4 fix round 3.
    MessageBeforeFailedCheck,
    /// `.suggestions`/`.trace`/`.source` read on an `errors`-capable value that WAS checked
    /// with `.failed()` first, but has no real codegen lowering yet — refused at compile time
    /// instead of reaching codegen as an admitted-but-unlowered field. v0.3 concurrency
    /// hardening Phase 3 (FRAGO 002 singleton S1): the three teaching slots come from
    /// `ynz_typeck::errors_fields::ec_field_lowering`, the single table both the admission
    /// gate and codegen's field arm consume.
    EcFieldNotYetAvailable,
    /// Value is already borrowed.
    Borrowed,
    /// Function does not return on all paths.
    MissingReturn,
    /// A banned keyword was used.
    BannedKeyword {
        keyword: String,
    },
    /// A banned jargon word was used as an identifier — the identifier name is
    /// carried so the LSP code-action handler can build a quick-fix without
    /// re-parsing the source text.
    BannedJargon {
        term: String,
    },
    /// An old lowercase built-in type spelling (`int`) written where a type goes; the LSP
    /// quick-fix replaces it with the PascalCase name from `builtin_type_names`.
    OldBuiltinTypeName {
        old_name: String,
    },
    /// `|` written between types where Yinz writes `or`; the LSP quick-fix swaps it for `or`.
    UnionWrittenWithPipe,
    /// `or` joining two types on one `is` line of a `when`.
    OrInWhenArm,
    /// An imported name is never referenced in the file.
    UnusedImport {
        name: String,
    },
    /// A Tier 3 lint rule fired. `rule` is the kebab-case `[[lint_rule]]` registry name
    /// (`&'static str` because it always comes from the registry's baked constants) —
    /// it becomes the LSP `Diagnostic.code` so editors can group/dismiss by rule, and
    /// `ynz_registry::lsp_lint_rule_hover_for(code)` renders the rule's teaching hover.
    LintRule {
        rule: &'static str,
    },
}

impl DiagnosticKind {
    /// The registry name for this variant — used as the LSP `Diagnostic.code` value
    /// and in `--json` output. PascalCase for `[[diagnostic_template]]`-class kinds
    /// (matches `kind_name` in `registry/features.toml`); kebab-case for `LintRule`
    /// (the `[[lint_rule]]` entry name, e.g. `"prefer-yielding-sleep"`).
    pub fn kind_name(&self) -> &'static str {
        match self {
            DiagnosticKind::TypeMismatch { .. } => "TypeMismatch",
            DiagnosticKind::MutationOfConst => "MutationOfConst",
            DiagnosticKind::NotDefined => "NotDefined",
            DiagnosticKind::MissingField { .. } => "MissingField",
            DiagnosticKind::HiddenAccess => "HiddenAccess",
            DiagnosticKind::ImportNotFound => "ImportNotFound",
            DiagnosticKind::Consumed => "Consumed",
            DiagnosticKind::ConsumedBySend => "ConsumedBySend",
            DiagnosticKind::ConsumedByStore => "ConsumedByStore",
            DiagnosticKind::ParamNeedsGive => "ParamNeedsGive",
            DiagnosticKind::TransferNeedsCopy => "TransferNeedsCopy",
            DiagnosticKind::ReturnedPieceNeedsCopy => "ReturnedPieceNeedsCopy",
            DiagnosticKind::HandleChannelArgNeedsBinding => "HandleChannelArgNeedsBinding",
            DiagnosticKind::UnionWhereVariantExpected => "UnionWhereVariantExpected",
            DiagnosticKind::UnionVariantNotStorable => "UnionVariantNotStorable",
            DiagnosticKind::SuspendingResultIntoUnionLet => "SuspendingResultIntoUnionLet",
            DiagnosticKind::SuspendingResultIntoUnionReturn => "SuspendingResultIntoUnionReturn",
            DiagnosticKind::ArgumentConflictsWithTypeParameter => {
                "ArgumentConflictsWithTypeParameter"
            }
            DiagnosticKind::MapKeyNotStorable => "MapKeyNotStorable",
            DiagnosticKind::FixedLengthNotUsable => "FixedLengthNotUsable",
            DiagnosticKind::FixedLengthNotAllowedHere => "FixedLengthNotAllowedHere",
            DiagnosticKind::FixedLengthMismatch => "FixedLengthMismatch",
            DiagnosticKind::FixedLengthMissingInExport => "FixedLengthMissingInExport",
            DiagnosticKind::FixedReturnLengthsDiffer => "FixedReturnLengthsDiffer",
            DiagnosticKind::FixedReturnLengthUnknown => "FixedReturnLengthUnknown",
            DiagnosticKind::FixedFieldLengthMissing => "FixedFieldLengthMissing",
            DiagnosticKind::FixedLengthMissingInTaskFunction => "FixedLengthMissingInTaskFunction",
            DiagnosticKind::BackgroundUnionToGenericParameter => {
                "BackgroundUnionToGenericParameter"
            }
            DiagnosticKind::WalkedListWrittenInLoop => "WalkedListWrittenInLoop",
            DiagnosticKind::WalkedCollectionRemovedFromInLoop => {
                "WalkedCollectionRemovedFromInLoop"
            }
            DiagnosticKind::GenericUnionBoundOutOfOrder => "GenericUnionBoundOutOfOrder",
            DiagnosticKind::CopyNotIndependent => "CopyNotIndependent",
            DiagnosticKind::SpawnArgNotIndependent => "SpawnArgNotIndependent",
            DiagnosticKind::SpawnArgStorageDiesWithTheFrame => "SpawnArgStorageDiesWithTheFrame",
            DiagnosticKind::MessageBeforeFailedCheck => "MessageBeforeFailedCheck",
            DiagnosticKind::EcFieldNotYetAvailable => "EcFieldNotYetAvailable",
            DiagnosticKind::Borrowed => "Borrowed",
            DiagnosticKind::MissingReturn => "MissingReturn",
            DiagnosticKind::BannedKeyword { .. } => "BannedKeyword",
            DiagnosticKind::BannedJargon { .. } => "BannedJargon",
            DiagnosticKind::OldBuiltinTypeName { .. } => "OldBuiltinTypeName",
            DiagnosticKind::UnionWrittenWithPipe => "UnionWrittenWithPipe",
            DiagnosticKind::OrInWhenArm => "OrInWhenArm",
            DiagnosticKind::UnusedImport { .. } => "unused-imports",
            DiagnosticKind::LintRule { rule } => rule,
        }
    }

    /// Every PascalCase (`[[diagnostic_template]]`-class) kind name — the list the
    /// registry-parity test walks so a template whose `kind_name` names no variant (dead
    /// data, parked item 7's class) is caught at build time. Pinned by that test's count
    /// assertion; extend it when a variant is added.
    pub const TEMPLATE_KIND_NAMES: &'static [&'static str] = &[
        "TypeMismatch",
        "MutationOfConst",
        "NotDefined",
        "MissingField",
        "HiddenAccess",
        "ImportNotFound",
        "Consumed",
        "ConsumedBySend",
        "ConsumedByStore",
        "ParamNeedsGive",
        "TransferNeedsCopy",
        "ReturnedPieceNeedsCopy",
        "HandleChannelArgNeedsBinding",
        "UnionWhereVariantExpected",
        "UnionVariantNotStorable",
        "SuspendingResultIntoUnionLet",
        "SuspendingResultIntoUnionReturn",
        "ArgumentConflictsWithTypeParameter",
        "MapKeyNotStorable",
        "FixedLengthNotUsable",
        "FixedLengthNotAllowedHere",
        "FixedLengthMismatch",
        "FixedLengthMissingInExport",
        "FixedReturnLengthsDiffer",
        "FixedReturnLengthUnknown",
        "FixedFieldLengthMissing",
        "FixedLengthMissingInTaskFunction",
        "BackgroundUnionToGenericParameter",
        "WalkedListWrittenInLoop",
        "WalkedCollectionRemovedFromInLoop",
        "GenericUnionBoundOutOfOrder",
        "CopyNotIndependent",
        "SpawnArgNotIndependent",
        "SpawnArgStorageDiesWithTheFrame",
        "MessageBeforeFailedCheck",
        "EcFieldNotYetAvailable",
        "Borrowed",
        "MissingReturn",
        "BannedKeyword",
        "BannedJargon",
    ];

    /// Generate the terse caret tag shown inline at the error site.
    pub fn tag(&self) -> String {
        match self {
            DiagnosticKind::TypeMismatch { expected } => format!("expected: {expected}"),
            DiagnosticKind::MutationOfConst => "not mutable".to_string(),
            DiagnosticKind::NotDefined => "not defined".to_string(),
            DiagnosticKind::MissingField { field } => format!("missing: {field}"),
            DiagnosticKind::HiddenAccess => "hidden".to_string(),
            DiagnosticKind::ImportNotFound => "not found".to_string(),
            DiagnosticKind::Consumed => "given away".to_string(),
            DiagnosticKind::ConsumedBySend => "sent away".to_string(),
            DiagnosticKind::ConsumedByStore => "handed over".to_string(),
            DiagnosticKind::ParamNeedsGive => "needs `give`".to_string(),
            DiagnosticKind::TransferNeedsCopy => "needs `.copy()`".to_string(),
            DiagnosticKind::ReturnedPieceNeedsCopy => "return a copy".to_string(),
            DiagnosticKind::HandleChannelArgNeedsBinding => "bind the channel first".to_string(),
            // True for all three recoveries `union_where_variant_expected_diag` picks from: the caret
            // label comes from the kind alone, so it must not name an `is` check that two of them
            // (a non-shape variant, an expression value) cannot offer as written.
            DiagnosticKind::UnionWhereVariantExpected => "might be a different type".to_string(),
            DiagnosticKind::UnionVariantNotStorable => "can't be stored in a union yet".to_string(),
            DiagnosticKind::SuspendingResultIntoUnionLet => {
                "store it in a variable first".to_string()
            }
            DiagnosticKind::SuspendingResultIntoUnionReturn => {
                "store it in a variable first".to_string()
            }
            DiagnosticKind::ArgumentConflictsWithTypeParameter => {
                "not the type this call needs".to_string()
            }
            DiagnosticKind::MapKeyNotStorable => "can't be a map key".to_string(),
            DiagnosticKind::FixedLengthNotUsable => "not a usable length".to_string(),
            DiagnosticKind::FixedLengthNotAllowedHere => "no length here".to_string(),
            DiagnosticKind::FixedLengthMismatch => "wrong number of items".to_string(),
            DiagnosticKind::FixedLengthMissingInExport => "write the length".to_string(),
            DiagnosticKind::FixedReturnLengthsDiffer => "different lengths".to_string(),
            DiagnosticKind::FixedReturnLengthUnknown => "length not known".to_string(),
            DiagnosticKind::FixedFieldLengthMissing => "write the length".to_string(),
            DiagnosticKind::FixedLengthMissingInTaskFunction => "write the length".to_string(),
            DiagnosticKind::BackgroundUnionToGenericParameter => {
                "declare the union type".to_string()
            }
            DiagnosticKind::WalkedListWrittenInLoop => "walk a copy".to_string(),
            DiagnosticKind::WalkedCollectionRemovedFromInLoop => "walk a copy".to_string(),
            DiagnosticKind::GenericUnionBoundOutOfOrder => {
                "put the type parameter first".to_string()
            }
            DiagnosticKind::CopyNotIndependent => "cannot be copied".to_string(),
            DiagnosticKind::SpawnArgNotIndependent => "cannot be copied for a task".to_string(),
            DiagnosticKind::SpawnArgStorageDiesWithTheFrame => {
                "cannot outlive this function".to_string()
            }
            DiagnosticKind::MessageBeforeFailedCheck => "needs `.failed()` first".to_string(),
            DiagnosticKind::EcFieldNotYetAvailable => "not available yet".to_string(),
            DiagnosticKind::Borrowed => "borrowed".to_string(),
            DiagnosticKind::MissingReturn => "missing return".to_string(),
            DiagnosticKind::BannedKeyword { keyword } => format!("`{keyword}` not valid here"),
            DiagnosticKind::BannedJargon { term } => format!("`{term}` is programmer jargon"),
            DiagnosticKind::OldBuiltinTypeName { old_name } => {
                match crate::builtin_type_names::pascal_case_name_for_old_builtin_type(old_name) {
                    Some(new_name) => format!("write `{new_name}`"),
                    None => format!("`{old_name}` is not a type name"),
                }
            }
            DiagnosticKind::UnionWrittenWithPipe => "write `or`".to_string(),
            DiagnosticKind::OrInWhenArm => "one `is` line per case".to_string(),
            DiagnosticKind::UnusedImport { name } => format!("`{name}` never used"),
            DiagnosticKind::LintRule { rule } => format!("lint: {rule}"),
        }
    }
}

/// A secondary span attached to a diagnostic with its own label.
#[derive(Clone, Debug, PartialEq)]
pub struct RelatedSpan {
    pub span: SourceSpan,
    pub label: String,
}

/// A single compiler diagnostic following the mandatory three-part format:
///
/// - **what**: one sentence describing what went wrong (plain English, no jargon)
/// - **what_instead**: the corrected code or action, ready to copy
/// - **why**: the reason — correctness, performance, convention, or safety
///
/// All three fields are required. The constructor panics if any is empty — this encodes
/// Golden Rule 3 in the type system so a missing "Why:" can never reach a user.
///
/// When `kind` is `Some`, the renderer uses `kind.tag()` as the caret label and
/// places `what_instead` in the note alongside `why`. When `kind` is `None`, the
/// caret label falls back to a truncated form of `what`.
#[derive(Clone, Debug, PartialEq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub span: SourceSpan,
    pub what: String,
    pub what_instead: String,
    pub why: String,
    pub related: Vec<RelatedSpan>,
    /// Optional structural kind — drives the caret label and note layout.
    pub kind: Option<DiagnosticKind>,
}

impl Diagnostic {
    pub fn new(
        severity: Severity,
        span: SourceSpan,
        what: impl Into<String>,
        what_instead: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        let what = what.into();
        let what_instead = what_instead.into();
        let why = why.into();

        assert!(
            !what.is_empty(),
            "Diagnostic.what must not be empty — Golden Rule 3 requires all three message parts"
        );
        assert!(
            !what_instead.is_empty(),
            "Diagnostic.what_instead must not be empty — Golden Rule 3 requires all three message parts"
        );
        assert!(
            !why.is_empty(),
            "Diagnostic.why must not be empty — Golden Rule 3 requires all three message parts"
        );

        Self {
            severity,
            span,
            what,
            what_instead,
            why,
            related: Vec::new(),
            kind: None,
        }
    }

    pub fn error(
        span: SourceSpan,
        what: impl Into<String>,
        what_instead: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        Self::new(Severity::Error, span, what, what_instead, why)
    }

    pub fn warning(
        span: SourceSpan,
        what: impl Into<String>,
        what_instead: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        Self::new(Severity::Warning, span, what, what_instead, why)
    }

    pub fn suggestion(
        span: SourceSpan,
        what: impl Into<String>,
        what_instead: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        Self::new(Severity::Suggestion, span, what, what_instead, why)
    }

    /// Attach an additional span with a label (e.g. "defined here", "first use here").
    pub fn with_related(mut self, span: SourceSpan, label: impl Into<String>) -> Self {
        self.related.push(RelatedSpan {
            span,
            label: label.into(),
        });
        self
    }

    /// Attach a structural kind that drives the caret label and note layout.
    pub fn with_kind(mut self, kind: DiagnosticKind) -> Self {
        self.kind = Some(kind);
        self
    }

    /// Convenience constructor for file-level errors with no meaningful span.
    ///
    /// Wraps the common pattern `Diagnostic::error(SourceSpan::new(path, 0, 0), ...)`.
    pub fn file_error(
        path: impl Into<String>,
        what: impl Into<String>,
        what_instead: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        Self::error(SourceSpan::new(path.into(), 0, 0), what, what_instead, why)
    }

    /// Convenience constructor for file-level warnings with no meaningful span.
    pub fn file_warning(
        path: impl Into<String>,
        what: impl Into<String>,
        what_instead: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        Self::warning(SourceSpan::new(path.into(), 0, 0), what, what_instead, why)
    }

    /// Convenience constructor for file-level suggestions with no meaningful span.
    pub fn file_suggestion(
        path: impl Into<String>,
        what: impl Into<String>,
        what_instead: impl Into<String>,
        why: impl Into<String>,
    ) -> Self {
        Self::suggestion(SourceSpan::new(path.into(), 0, 0), what, what_instead, why)
    }
}
