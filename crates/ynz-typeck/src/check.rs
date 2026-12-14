use std::collections::{BTreeSet, HashMap, HashSet};

use ynz_ast::nodes::{
    BinOpKind, Block, CallExpr, Expr, FunctionDecl, Item, MatchArm, MatchPatternKind, Module,
    OwnershipModifier, PostfixOpKind, Stmt, StructLitField, Type as AstType, UnaryOpKind,
};
use ynz_diagnostics::{Diagnostic, DiagnosticBucket, DiagnosticKind, SourceSpan};

use crate::{
    builtins::{
        array_method_is_mutating, array_method_return, builtin_method_argument_count,
        builtin_method_argument_slots, collection_store_positions, fixed_method_is_mutating,
        fixed_method_return, map_method_is_mutating, map_method_return, maybe_method_return,
        sensitive_method_return, string_method_return,
    },
    effective_ownership::{
        classify_binding_in_stmts, provenance, stmt_rebinds, EffectiveOwnership, Freshness,
        Provenance, ProvenanceCtx,
    },
    generics::{
        apply_substitution, mentions_type_param, unify_param, GenericFnSig, GenericFnTable,
        GenericShapeTable, MonoSignature, MonomorphizationTable, Substitution,
    },
    intrinsics::PrimitiveIntrinsicTable,
    options_table::{collect_options, OptionsTable},
    return_paths::analyze_return_paths,
    scope::{BranchKind, ConsumedBy, ConsumedEntry, Origin, Scope, ScopeEntry},
    shapes::ShapeTable,
    signatures::SignatureTable,
    suspension_source::{is_base_suspension_intrinsic, CHANNEL_SUSPENDING_METHODS},
    transfer_record::{Escape, RoleEvidence, ValueSpan},
    types::{
        arc_shareable, channel_elem_drop, fixed_length_fits, type_name, type_names_for_mismatch,
        Type,
    },
};

mod fixed_lengths;

use crate::binding_names::{decl_key, DeclKey};
use crate::fixed_length::{close_instances, length_parameters, FixedCalls, FixedInstances};
use crate::release_plan::{
    heap_class_of, slot_held_type, EdgeKind, HeapClass, Moved, RawEntry, ReleaseReads, TypeTables,
};

/// One give made while a loop body was being checked: where it happened, why the entries it
/// reached are gone, and which entries those are. At the loop's end each is checked against the
/// NEXT pass (`Checker::check_loop_carried_gives`).
struct LoopGive {
    span: SourceSpan,
    cause: ConsumedBy,
    reached: Vec<ConsumedEntry>,
}

/// A transfer sink — where a value is about to leave this frame for a holder that will free
/// it (`IMP-ownership.md` "The transfer decision"). The list of sinks is closed and small;
/// the list of argument SHAPES is not, which is why sinks never inspect syntax.
enum TransferSink<'s> {
    /// `channel.send(v)` / `h.send(v)` of an owned-heap payload; `channel` is the binding.
    Send { channel: &'s str },
    /// A `give` position of `callee`. `chain_param` is `Some(p)` when the position is not
    /// declared `give` but the fixpoint found `callee`'s parameter `p` gives it away — the
    /// chain form of `{act}` that reports every frame in one compile.
    Give {
        callee: &'s str,
        chain_param: Option<&'s str>,
    },
    /// A store (`list.add(v)`, `x.field = v`, `let b = a`, a container literal): the place takes
    /// the value over. `place` is the place as the diagnostic names it, with its backticks;
    /// `copy_template` is the store written with the stored value as `{value}`, so a copy of any
    /// argument of the store can be spelled out.
    Store {
        place: &'s str,
        copy_template: &'s str,
    },
}

impl TransferSink<'_> {
    /// The cause recorded on the consumed alias class; `sent` is the binding named at the
    /// sink (the `{sent}` slot when a class-mate is read later).
    fn cause(&self, sent: &str) -> ConsumedBy {
        match self {
            TransferSink::Send { channel } => ConsumedBy::Sent {
                channel: channel.to_string(),
                sent: sent.to_string(),
                missed_revive: None,
            },
            TransferSink::Give { callee, .. } => ConsumedBy::Given {
                callee: callee.to_string(),
                given: sent.to_string(),
                missed_revive: None,
            },
            TransferSink::Store {
                place,
                copy_template,
            } => ConsumedBy::Stored {
                place: place.to_string(),
                stored: sent.to_string(),
                copy_form: copy_template.replace("{value}", &format!("{sent}.copy()")),
                missed_revive: None,
            },
        }
    }

    /// The `{act}` and `{copy_form}` slots for a value named `name` at this sink.
    fn render(&self, name: &str) -> (String, String) {
        match self {
            TransferSink::Send { channel } => (
                format!("sent into `{channel}`"),
                format!("{channel}.send({name}.copy())"),
            ),
            TransferSink::Give {
                callee,
                chain_param: None,
            } => (
                format!("given to `{callee}`"),
                format!("{callee}({name}.copy(), …)"),
            ),
            TransferSink::Give {
                callee,
                chain_param: Some(p),
            } => (
                format!("given to `{callee}`, whose `{p}` parameter gives it away"),
                format!("{callee}({name}.copy(), …)"),
            ),
            TransferSink::Store {
                place,
                copy_template,
            } => (
                format!("handed to {place}"),
                copy_template.replace("{value}", &format!("{name}.copy()")),
            ),
        }
    }
}

/// Render a registry `[[diagnostic_template]]` for `kind` with its `{slot}`s filled — the
/// registry is the ONE source of the text (parked items 7/8: the `Consumed` template used to
/// be dead data beside a hand-written twin). A missing template is a build-time invariant
/// (`diagnostic_templates_render_from_the_registry` in the tests) — panicking here names it.
fn registry_diag(span: SourceSpan, kind: DiagnosticKind, slots: &[(&str, &str)]) -> Diagnostic {
    let template_name = kind.kind_name();
    registry_diag_template(span, kind, template_name, slots)
}

/// `registry_diag` for a kind whose text has more than one recovery: `template_name` names the
/// `[[diagnostic_template]]` to render (a variant-less sibling of the kind's own template), and
/// the diagnostic still carries `kind`.
fn registry_diag_template(
    span: SourceSpan,
    kind: DiagnosticKind,
    template_name: &str,
    slots: &[(&str, &str)],
) -> Diagnostic {
    let template = ynz_registry::diagnostic_template_lookup(template_name).unwrap_or_else(|| {
        panic!(
            "registry/features.toml has no [[diagnostic_template]] with kind_name = {template_name:?}"
        )
    });
    let fill = |text: &str| -> String {
        let mut out = text.to_string();
        for (slot, value) in slots {
            out = out.replace(&format!("{{{slot}}}"), value);
        }
        out
    };
    Diagnostic::error(
        span,
        fill(template.what_template),
        fill(template.what_instead_template),
        fill(template.why_template),
    )
    .with_kind(kind)
}

/// Every name `expr` mentions, sorted so the order does not depend on hashing. The one place the
/// transfer record's "an untraceable value may hold anything it mentions" rule reads the
/// mentions from (`heap_holders_of`, `mentioned_declarations`). O(n log n) for n mentions.
fn mentioned_names(expr: &Expr) -> Vec<String> {
    let mut mentioned: HashSet<String> = HashSet::new();
    crate::independence::collect_ident_names(expr, &mut mentioned);
    let mut sorted: Vec<String> = mentioned.into_iter().collect();
    sorted.sort();
    sorted
}

/// Which recovery the WHAT-INSTEAD may name for a union reaching a variant slot. Only code that
/// compiles today is ever suggested: an `is` arm parses a bare shape-variant name and checks a
/// named binding (`check_is_arm_pattern`; non-shape variants are #418).
enum UnionRecovery {
    /// `if (value) { is Variant => … }` — the value is a name and the variant a listed shape of
    /// a union that has a shape variant.
    IsArmOnTheValue,
    /// The same, after `let checked = value` — the value is an expression, not a name.
    IsArmOnANamedCopy,
    /// No `is` arm can hand the value over: the variant is not a shape, or the union has no
    /// shape variant (it is the variant's own pointer, with no tag box).
    NoIsArm,
}

fn union_recovery(value: &Expr, source_union: &Type, expected_variant: &Type) -> UnionRecovery {
    let is_arm_can_name_variant = is_envelope_union(source_union)
        && matches!(expected_variant, Type::Shape { .. })
        && matches!(source_union, Type::Union { variants } if variants.contains(expected_variant));
    match (is_arm_can_name_variant, value) {
        (false, _) => UnionRecovery::NoIsArm,
        (true, Expr::Ident(..)) => UnionRecovery::IsArmOnTheValue,
        (true, _) => UnionRecovery::IsArmOnANamedCopy,
    }
}

/// The teaching diagnostic for a call with a different number of arguments than the function
/// declares. ONE text for every call form: the plain call, the generic call and the dot call
/// (`value.f(a)` is `f(value, a)`, so the dot call counts the receiver as the first argument).
///
/// `expected` and `given` always count the receiver of a dot call. `dot_receiver` is the source
/// text of the value before the dot, `None` for a plain call (a dot call whose receiver text is
/// unknown gets the plain call's text, which is still true, never an invented name). The first
/// sentence of the WHAT is the same for every form; a dot call adds to WHAT-INSTEAD and WHY what
/// the plain call has no need of: that the value before the dot is one of the arguments (without
/// it, "takes 2, but 1 were given" for `big.useBig()` has nothing to point at, since the
/// parentheses are empty).
fn wrong_argument_count_diag(
    span: SourceSpan,
    callee: &str,
    expected: usize,
    given: usize,
    dot_receiver: Option<&str>,
) -> Diagnostic {
    let what = format!("`{callee}` takes {expected} argument(s), but {given} were given.");
    let Some(receiver) = dot_receiver else {
        return Diagnostic::error(
            span,
            what,
            format!("Call it with {expected} argument(s)."),
            "Every function call must match the number of arguments the function declares.",
        );
    };
    let inside_parentheses = expected.saturating_sub(1);
    let what_instead = if inside_parentheses == 0 {
        format!(
            "Call it with {expected} argument(s). Put nothing inside the parentheses of `{receiver}.{callee}()`."
        )
    } else {
        format!(
            "Call it with {expected} argument(s). Put {inside_parentheses} argument(s) inside the parentheses of `{receiver}.{callee}(…)`."
        )
    };
    Diagnostic::error(
        span,
        what,
        what_instead,
        format!(
            "Every function call must match the number of arguments the function declares. A dot call counts the value before the dot, `{receiver}`, as the first argument."
        ),
    )
}

/// The teaching diagnostic for a union value reaching a slot that expects one of its variants
/// (`UnionWhereVariantExpected`). `needs` finishes the sentence "…, but {needs}" and names the
/// slot: `showBig` expects a `Big` here, the function must return a `Big`, …. The WHAT-INSTEAD
/// and WHY come from the registry template for the recovery that compiles (`union_recovery`).
fn union_where_variant_expected_diag(
    value: &Expr,
    source_union: &Type,
    expected_variant: &Type,
    needs: &str,
) -> Diagnostic {
    let other_variants = match source_union {
        Type::Union { variants } => variants
            .iter()
            .filter(|variant| *variant != expected_variant)
            .map(|variant| format!("`{}`", type_name(variant)))
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    };
    let slots = [
        ("value", expr_source_text(value)),
        ("union", type_name(source_union)),
        ("variant", type_name(expected_variant)),
        ("needs", needs.to_string()),
        ("others", other_variants),
    ];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let span = value.span().clone();
    match union_recovery(value, source_union, expected_variant) {
        UnionRecovery::IsArmOnTheValue => {
            registry_diag(span, DiagnosticKind::UnionWhereVariantExpected, &slots)
        }
        UnionRecovery::IsArmOnANamedCopy => registry_diag_template(
            span,
            DiagnosticKind::UnionWhereVariantExpected,
            "UnionWhereVariantExpectedNameIt",
            &slots,
        ),
        UnionRecovery::NoIsArm => registry_diag_template(
            span,
            DiagnosticKind::UnionWhereVariantExpected,
            "UnionWhereVariantExpectedNoIsArm",
            &slots,
        ),
    }
}

/// What made a type parameter stand for the type a later argument disagrees with.
enum TypeParamBinding<'call> {
    /// An earlier argument: the parameter it is passed for and its value.
    Argument {
        parameter: &'call str,
        value: &'call Expr,
    },
    /// The explicit type arguments of the call (`same<Big>(…)`), as written.
    ExplicitTypeArgs(&'call [String]),
}

/// The argument that conflicts with its type parameter, in the call's own names.
struct ConflictingArgument<'call> {
    callee: &'call str,
    parameter: &'call str,
    value: &'call Expr,
    actual: &'call Type,
}

/// `ArgumentConflictsWithTypeParameter`: an argument of another type than the one its type
/// parameter was made to stand for (`same(big, tiny)`, `same<Big>(big, tiny)`). The registry
/// template holds the text; `cause` and `alternative` are the two sentences that depend on
/// what bound the type parameter, and name only code that compiles.
fn argument_conflicts_with_type_parameter_diag(
    conflict: ConflictingArgument<'_>,
    type_param: &str,
    sig: &GenericFnSig,
    bound: &Type,
    binding: TypeParamBinding<'_>,
) -> Diagnostic {
    let actual = type_name(conflict.actual);
    let (cause, alternative) = match binding {
        TypeParamBinding::Argument {
            parameter: first_parameter,
            value: first_value,
        } => (
            format!(
                "`{}` and `{first_parameter}` share the type parameter `{type_param}`, and the \
                 argument `{}` for `{first_parameter}` already made it `{}`",
                conflict.parameter,
                expr_source_text(first_value),
                type_name(bound),
            ),
            format!(
                "Or give `{first_parameter}` a `{actual}` too, so `{first_parameter}` and `{}` \
                 have the same type",
                conflict.parameter,
            ),
        ),
        TypeParamBinding::ExplicitTypeArgs(written) => {
            let as_written = written.join(", ");
            let with_actual = sig
                .type_params
                .iter()
                .zip(written.iter())
                .map(|(declared, written_arg)| {
                    if declared == type_param {
                        actual.clone()
                    } else {
                        written_arg.clone()
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            (
                format!(
                    "`{}<{as_written}>` sets the type parameter `{type_param}` to `{}`",
                    conflict.callee,
                    type_name(bound),
                ),
                format!(
                    "Or write `{}<{with_actual}>` instead, if every argument that takes \
                     `{type_param}` is a `{actual}`",
                    conflict.callee,
                ),
            )
        }
    };
    let value = expr_source_text(conflict.value);
    let bound = type_name(bound);
    let slots = [
        ("value", value.as_str()),
        ("actual", actual.as_str()),
        ("callee", conflict.callee),
        ("param", conflict.parameter),
        ("typeParam", type_param),
        ("bound", bound.as_str()),
        ("cause", cause.as_str()),
        ("alternative", alternative.as_str()),
    ];
    registry_diag(
        conflict.value.span().clone(),
        DiagnosticKind::ArgumentConflictsWithTypeParameter,
        &slots,
    )
}

/// What a binding event (`let`, reassignment) makes the name denote: the origin and live alias
/// class it takes, and every declaration whose value it now holds (the transfer record's join
/// edges — the live scope only needs the class).
struct BindingEvent {
    origin: Origin,
    alias_class: u64,
    joined: Vec<DeclKey>,
}

/// True when a binding of this origin is the one holder of its value, so a `background` spawn
/// or a `for` loop over it may take the value away: a `let` that owns its value, or a `give`
/// parameter. THE one answer both read (`record_spawn_arg_ownership`,
/// `Checker::loop_hands_rows_over`); `check_transfer` decides the same by origin arm.
///
/// O(1) time.
fn origin_owns_value(origin: &Origin) -> bool {
    matches!(
        origin,
        Origin::Owned | Origin::Param(Some(OwnershipModifier::Give))
    )
}

/// What a binding event says about the binding's part in releasing its value.
fn role_evidence_of(origin: &Origin) -> RoleEvidence {
    match origin {
        Origin::Owned | Origin::Param(Some(OwnershipModifier::Give)) => RoleEvidence::Owner,
        Origin::Param(_) => RoleEvidence::BorrowedParam,
        Origin::Cell(_) | Origin::HandOverCell(_) | Origin::Reaches(_) | Origin::Unknown => {
            RoleEvidence::Piece
        }
    }
}

/// THE rendering of a consumed-binding diagnostic — the use-after-give (`Consumed`) or
/// use-after-send (`ConsumedBySend`) template, selected by the cause `Scope::consume` stamped
/// on the alias class. `name` is the binding the message talks about and `via` fills the `{via}`
/// slot. The two callers below pass different `name`/`via` and share every other slot, so the
/// canonical explanation stays one text.
fn consumed_diag(span: SourceSpan, name: &str, cause: &ConsumedBy, via: &str) -> Diagnostic {
    match cause {
        ConsumedBy::Given { given, .. } => registry_diag(
            span,
            DiagnosticKind::Consumed,
            &[("name", name), ("given", given), ("via", via)],
        ),
        ConsumedBy::Sent { channel, sent, .. } => registry_diag(
            span,
            DiagnosticKind::ConsumedBySend,
            &[
                ("name", name),
                ("channel", channel),
                ("sent", sent),
                ("via", via),
            ],
        ),
        ConsumedBy::Stored {
            place,
            stored,
            copy_form,
            ..
        } => registry_diag(
            span,
            DiagnosticKind::ConsumedByStore,
            &[
                ("name", name),
                ("place", place),
                ("stored", stored),
                ("copy_form", copy_form),
                ("via", via),
            ],
        ),
    }
}

/// The rendering of a READ of a consumed binding, with the `{via}` slot naming the class-mate
/// that was actually given or sent when it is not the name being read (v0.3-M8 Phase 4; parked
/// items 7/8 reconciled the `Consumed` template with this rendering, fix round 2 gave it the
/// `{via}` slot). Two callers, one text: `resolve_ident` (a read inferred after the consume)
/// and `check_transfer` (a read at a later position of the call that consumed it).
fn consumed_read_diag(span: SourceSpan, name: &str, cause: &ConsumedBy) -> Diagnostic {
    let via = match cause {
        ConsumedBy::Given { given, .. } if given != name => {
            format!(" — it shares its value with `{given}`, which is what was given away")
        }
        ConsumedBy::Sent { sent, .. } if sent != name => {
            format!(" — it shares its value with `{sent}`, which is what was sent")
        }
        ConsumedBy::Stored { stored, .. } if stored != name => {
            format!(" — it shares its value with `{stored}`, which is what was stored")
        }
        ConsumedBy::Given { .. } | ConsumedBy::Sent { .. } | ConsumedBy::Stored { .. } => {
            String::new()
        }
    };
    let via = match cause.missed_revive() {
        Some(kind) => format!("{via}{}", missed_revive_clause(kind)),
        None => via,
    };
    consumed_diag(span, name, cause, &via)
}

/// The `{via}` clause of a READ of a binding that one path reassigned and another did not: the
/// path that was left without a new value, named by the statement that split the paths (typeck has
/// no source buffer, so it names the statement, not its line). The give itself is still explained
/// by the canonical `Consumed` text.
fn missed_revive_clause(kind: BranchKind) -> &'static str {
    match kind {
        BranchKind::If => ", because the path where the `if` above did not run never reassigned it",
        BranchKind::Match => ", because a path through the `match` above never reassigned it",
        BranchKind::Loop => {
            ", because the path where the loop above ran zero times never reassigned it"
        }
    }
}

/// The use-after-give of a LOOP-CARRIED give: the loop gave a binding declared outside it away on
/// one pass and the next pass reads it again. The same templates as `consumed_read_diag` (one
/// canonical explanation per concept) about the binding that was given, with the loop named in
/// the `{via}` slot.
fn loop_carried_give_diag(span: SourceSpan, cause: &ConsumedBy) -> Diagnostic {
    match cause {
        ConsumedBy::Given { callee, given, .. } => {
            let via = format!(
                ", because the previous pass through this loop already gave it to `{callee}`"
            );
            consumed_diag(span, given, cause, &via)
        }
        ConsumedBy::Sent { sent, .. } => consumed_diag(
            span,
            sent,
            cause,
            ", because the previous pass through this loop already sent it",
        ),
        ConsumedBy::Stored { stored, place, .. } => {
            let via = format!(
                ", because the previous pass through this loop already stored it in {place}"
            );
            consumed_diag(span, stored, cause, &via)
        }
    }
}

/// The parts of a container literal, in source order: the elements of `[a, c]`, the keys and
/// values of a map literal, the field values of `{ first: a, second: c }`. Empty for any other
/// expression.
fn literal_parts(literal: &Expr) -> Vec<&Expr> {
    match literal {
        Expr::ArrayLit { elements, .. } => elements.iter().collect(),
        Expr::MapLit { entries, .. } => entries
            .iter()
            .flat_map(|(key, value)| [key, value])
            .collect(),
        Expr::StructLit { fields, .. } => fields.iter().map(|field| &field.value).collect(),
        _ => Vec::new(),
    }
}

/// A container literal written out with `part_texts` standing for its parts (one text per entry
/// of `literal_parts`): `[a, c]`, `{ `key`: value }`, `{ first: a, second: c }`. The one
/// rendering of a literal in diagnostic text, so the literal a message names and the literal its
/// WHAT-INSTEAD suggests (`{ first: a.copy(), second: c }`) are typeable Yinz.
fn literal_text(literal: &Expr, part_texts: &[String]) -> String {
    match literal {
        Expr::ArrayLit { .. } => format!("[{}]", part_texts.join(", ")),
        Expr::MapLit { .. } => {
            let entries: Vec<String> = part_texts.chunks(2).map(|entry| entry.join(": ")).collect();
            format!("{{ {} }}", entries.join(", "))
        }
        Expr::StructLit { fields, .. } => {
            let entries: Vec<String> = fields
                .iter()
                .zip(part_texts)
                .map(|(field, text)| format!("{}: {text}", field.name))
                .collect();
            format!("{{ {} }}", entries.join(", "))
        }
        other => expr_source_text(other),
    }
}

/// Source-shaped text for an expression in a diagnostic slot (`bucket.rows`, `matrix[0]`,
/// `pick(bucket)`, `[a]`, …). Typeck has no source buffer, so this renders from the AST;
/// it only needs to be recognizable, never byte-exact.
fn expr_source_text(expr: &Expr) -> String {
    match expr {
        Expr::Ident(n, _) => n.clone(),
        Expr::SelfValue { .. } => "self".to_string(),
        Expr::FieldAccess {
            receiver, field, ..
        } => format!("{}.{field}", operand_text(receiver)),
        Expr::IndexAccess {
            receiver, index, ..
        } => format!("{}[{}]", operand_text(receiver), expr_source_text(index)),
        Expr::Call(call) => format!(
            "{}({})",
            expr_source_text(&call.callee),
            call.args
                .iter()
                .map(expr_source_text)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } => format!(
            "{}.{method}({})",
            operand_text(receiver),
            args.iter()
                .map(expr_source_text)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Expr::ArrayLit { .. } | Expr::MapLit { .. } | Expr::StructLit { .. } => {
            let part_texts: Vec<String> = literal_parts(expr)
                .into_iter()
                .map(expr_source_text)
                .collect();
            literal_text(expr, &part_texts)
        }
        Expr::PostfixOp { receiver, op, .. } => match op {
            PostfixOpKind::Copy => format!("{}.copy()", operand_text(receiver)),
            PostfixOpKind::Freeze => format!("{}.freeze()", operand_text(receiver)),
        },
        Expr::IntLit(n, _) => n.to_string(),
        Expr::NumberLit(s, _) => s.clone(),
        Expr::BoolLit(b, _) => b.to_string(),
        Expr::StringLit(bytes, _) => format!("`{}`", String::from_utf8_lossy(bytes)),
        Expr::NoneLit { .. } => "none".to_string(),
        Expr::Wait(inner, _) => format!("wait {}", expr_source_text(inner)),
        Expr::Background(inner, _) => format!("background {}", expr_source_text(inner)),
        Expr::InterpolatedString(parts, _) => {
            let written: String = parts
                .iter()
                .map(|part| match part {
                    ynz_ast::nodes::StringPart::Lit(bytes, _) => {
                        String::from_utf8_lossy(bytes).into_owned()
                    }
                    ynz_ast::nodes::StringPart::Expr(inner, _) => {
                        format!("${{{}}}", expr_source_text(inner))
                    }
                })
                .collect();
            format!("`{written}`")
        }
        Expr::BinOp { op, lhs, rhs, .. } => format!(
            "{} {} {}",
            operand_text(lhs),
            binop_symbol(op),
            operand_text(rhs)
        ),
        Expr::UnaryOp { op, operand, .. } => {
            let symbol = match op {
                UnaryOpKind::Neg => "-",
                UnaryOpKind::Not => "!",
                UnaryOpKind::BitNot => "~",
            };
            format!("{symbol}{}", operand_text(operand))
        }
        Expr::Is { expr, ty, .. } => format!("{} is {}", operand_text(expr), ty.name),
        Expr::Error(..) => "this value".to_string(),
    }
}

/// `expr_source_text` of an operand or receiver, in parentheses when it is itself an operator
/// expression, so the text keeps the grouping the AST has (`(a + b).len()`, `-(a + b)`). Typeck has
/// no precedence table, so a nested operator expression is always grouped.
fn operand_text(expr: &Expr) -> String {
    match expr {
        Expr::BinOp { .. } | Expr::UnaryOp { .. } | Expr::Is { .. } => {
            format!("({})", expr_source_text(expr))
        }
        _ => expr_source_text(expr),
    }
}

fn binop_symbol(op: &BinOpKind) -> &'static str {
    match op {
        BinOpKind::Add => "+",
        BinOpKind::Sub => "-",
        BinOpKind::Mul => "*",
        BinOpKind::Div => "/",
        BinOpKind::Rem => "%",
        BinOpKind::Lt => "<",
        BinOpKind::LtEq => "<=",
        BinOpKind::GtEq => ">=",
        BinOpKind::Gt => ">",
        BinOpKind::EqEq => "==",
        BinOpKind::NotEq => "!=",
        BinOpKind::And => "&&",
        BinOpKind::Or => "||",
        BinOpKind::BitAnd => "&",
        BinOpKind::BitOr => "|",
        BinOpKind::BitXor => "^",
        BinOpKind::Shl => "<<",
        BinOpKind::Shr => ">>",
    }
}

/// A contract receiver's declared kind as the ownership word an implementing function's
/// `self` parameter carries.
fn receiver_kind_modifier(kind: &ynz_ast::nodes::ReceiverKind) -> OwnershipModifier {
    match kind {
        ynz_ast::nodes::ReceiverKind::Share => OwnershipModifier::Share,
        ynz_ast::nodes::ReceiverKind::Lend => OwnershipModifier::Lend,
        ynz_ast::nodes::ReceiverKind::Give => OwnershipModifier::Give,
    }
}

/// The record of strings a store takes by move (`crate::string_ownership`), for the finished
/// check of `module`. `local_fns` and `imported_fns` are every Yinz function a call can reach.
fn record_string_moves_of(
    module: &Module,
    expr_types: &HashMap<(usize, usize), Type>,
    binding_names: &crate::binding_names::BindingNames,
    local_fns: &HashSet<String>,
    imported_fns: &HashSet<String>,
    ownership: &crate::effective_ownership::EffectiveOwnershipReport,
) -> (
    crate::string_ownership::StringMoves,
    crate::non_owned_reads::NonOwnedReads,
) {
    let callable = callable_fns_of(local_fns, imported_fns);
    crate::string_ownership::record_moves_and_reads(
        module,
        expr_types,
        binding_names,
        &callable,
        imported_fns,
        ownership,
    )
}

/// The record of the temporaries of `module` (`crate::temporaries`), for the finished check.
/// `local_fns` and `imported_fns` are every Yinz function a call can reach.
#[allow(clippy::too_many_arguments)]
fn record_temporaries_of(
    module: &Module,
    expr_types: &HashMap<(usize, usize), Type>,
    union_coercions: &HashMap<(usize, usize), UnionCoercion>,
    local_fns: &HashSet<String>,
    imported_fns: &HashSet<String>,
    sig_table: &SignatureTable,
    generic_fn_table: &GenericFnTable,
    returned_containers: &crate::returned_containers::ReturnedContainers,
    tables: crate::release_plan::TypeTables<'_>,
) -> crate::temporaries::Temporaries {
    let callable = callable_fns_of(local_fns, imported_fns);
    let signatures = &sig_table.fns;
    crate::temporaries::record_temporaries(
        module,
        &crate::temporaries::TemporaryFacts {
            expr_types,
            union_coercions,
            callable_fns: &callable,
            signatures,
            generic_signatures: &generic_fn_table.fns,
            returned_containers,
            tables,
        },
    )
}

/// The refusals of the `background` arguments that are a piece of a value the spawn cannot give
/// the task a value of its own of (`Temporaries::refused_spawn_pieces`, decided by
/// `spawn_arg_refusal`): `background crunch(make().rows)` or `background f(bag.rows)` with `rows`
/// a `fixed<array<string>>`. The piece would be handed to the task as it is while the value it was
/// read from releases it, so the call is refused with the per-type text of the one refusal.
///
/// O(p) time for p refused pieces; O(1) space.
fn refuse_spawn_pieces(temporaries: &crate::temporaries::Temporaries) -> Vec<Diagnostic> {
    temporaries
        .refused_spawn_pieces()
        .iter()
        .map(|piece| {
            let fills = [
                ("type", type_name(&piece.ty)),
                ("detail", piece.refusal.detail.clone()),
                ("fix", piece.refusal.fix.clone()),
                ("why", piece.refusal.why.clone()),
            ];
            let slots: Vec<(&str, &str)> = fills
                .iter()
                .map(|(slot, value)| (*slot, value.as_str()))
                .collect();
            registry_diag_template(
                piece.span.clone(),
                DiagnosticKind::SpawnArgNotIndependent,
                "SpawnArgNotIndependentPiece",
                &slots,
            )
        })
        .collect()
}
/// Every Yinz function a call can reach: the module's own and the imported ones.
fn callable_fns_of(local_fns: &HashSet<String>, imported_fns: &HashSet<String>) -> HashSet<String> {
    local_fns.union(imported_fns).cloned().collect()
}

/// The names of the functions `module` defines — the local half of the call-graph boundary
/// `provenance` reads (an imported name is the other half).
fn local_fn_names(module: &Module) -> HashSet<String> {
    module
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Function(f) => Some(f.name.clone()),
            _ => None,
        })
        .collect()
}

/// P0-locked default channel capacity — the ONE authoritative source every consumer
/// threads from (authoritative-derivation.md): typeck's teaching diagnostics here,
/// codegen's `ynz_channel_create` default argument (`ynz-codegen/src/emit.rs`), and the
/// LSP `channel_capacity` inlay label/click-edit (`ynz-lsp/src/inlay_hint.rs`). The
/// registry hover text (`registry/features.toml` `channel_capacity`) is TOML data that
/// cannot read this constant, so a parity test in `ynz-lsp/tests/inlay_hint.rs` breaks
/// loudly if the two drift. Re-tune is a one-constant change parked with a trigger
/// (real workload evidence) — see the v0.3-M4 plan's Future Requirements.
pub const DEFAULT_CHANNEL_CAPACITY: i64 = 64;

/// The most digits a `number` map key can have: up to this the key is a 128-bit decimal the map
/// hashes and compares by value. Wider `number<N>` is a heap bignum.
const MAX_MAP_KEY_NUMBER_DIGITS: u32 = 34;

/// The `errors`-capable member names whose *dispatch* requires the receiver's un-stripped
/// `Type::ErrorsCapable` — `resolve_ident`'s auto-propagation may already have narrowed a
/// bare-ident receiver to its success type on THIS exact read (first use of an
/// `ErrorsCapable` binding inside an `errors` function narrows immediately, before either
/// dispatch path below sees it). ONE list feeds both `Expr::MethodCall` (`.failed()`,
/// `.or(...)` — parens) and `Expr::FieldAccess` (`.message`, `.suggestions`, `.trace`,
/// `.source` — no parens, per dot-postfix.md) dispatch, via `restore_ec_receiver_ty`, so the
/// two call forms cannot drift on which names need the restore (authoritative-derivation.md —
/// a second, hand-copied list here would be exactly the twin-derivation class it bans).
const EC_MEMBER_NAMES: &[&str] = &["or", "failed", "message", "suggestions", "trace", "source"];

// The four fields REF-errors.md gates behind an explicit `.failed()` check
// ("`.message` and other error fields require a `.failed()` check first",
// `REF-errors.md:171-175`) are no longer a separate hand-written list here — v0.3
// concurrency hardening Phase 3 (FRAGO 002 singleton S1) folded the admission list into
// `ynz_typeck::errors_fields::EcField::from_field_name`, the SAME table
// `check_errors_field_is_lowered` consults for whether codegen can build the field at all.
// `.failed()` itself and `.or(default)` are NOT gated — `.failed()` IS the check, and
// `.or(default)` supplies its own fallback, so neither is an `EcField` variant.

/// A plain value that flows into a slot of an ENVELOPE union type (`Tiny | Big`, `Circle | int`)
/// and so must be wrapped in the tagged `{tag, data}` envelope before it is stored or passed
/// (`TypedModule::union_coercions`).
#[derive(Clone, Debug, PartialEq)]
pub struct UnionCoercion {
    /// The union type of the slot the value flows into (a type parameter already substituted).
    pub slot: Type,
    /// Index in `slot`'s variants of the variant the value is: the envelope's tag.
    pub tag: usize,
}

/// Inferred ownership for a plain-ident argument at a `background` call site.
///
/// `OwnershipModifier` (from ynz-ast) covers `Share / Lend / Give` — the three
/// modifiers that appear in function signatures.  `background` inference additionally
/// needs `Copy` (the argument is cloned because the caller reads the binding again
/// after the spawn).  Rather than extend the AST enum (which is shared across all
/// compiler passes), we keep this typeck-local enum.
/// How a `background` argument came to be one the task solely holds
/// (`TypedModule::background_arg_sole_holder`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SoleHolder {
    /// A temporary nobody names: `provenance` says `Fresh`.
    FreshTemporary,
    /// A plain binding this spawn consumes, so no name reaches the value afterwards.
    ConsumedBinding,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BgOwnership {
    /// Transfer ownership to the background task — the caller does not read the
    /// binding again after this spawn.
    Give,
    /// Copy the value into the background task — the caller reads the binding after
    /// the spawn, so the task needs its own independent copy.
    Copy,
    /// v0.3-M4: share the underlying channel with the background task (refcounted alias —
    /// `ynz_channel_share`), because the spawner reads the binding again. Channels are the
    /// sanctioned cross-task conduit: BOTH sides must operate on the SAME bounded buffer, so a
    /// `copy` (two disconnected buffers) is never correct. A channel the spawner does not read
    /// again is `Give`: the task takes the spawner's own reference.
    Channel,
    /// v0.3-M8 Phase 5 Auto-Arc (`IMP-ownership.md` "Auto-Arc — Sharing Topology Across
    /// `background` Boundaries", topology (B)): this argument is a member of an admitted
    /// spawn GROUP — ≥2 spawn statements in one block passing the same whole shape binding,
    /// no suspension/rebinding/early exit between them, every callee proven `Reads`
    /// (`effective_ownership`), the caller proven `Reads` between the spawns, and the type
    /// `arc_shareable`. Codegen mints ONE shared block at the `first` member (held in a
    /// caller-side transient), `ynz_arc_clone`s a reference for EVERY member's task, and
    /// releases the transient right after the `last` member's spawn (`move_in`: after the binding's last read). Recorded by the ONE
    /// group admission (`admit_arc_group_for`); codegen consults no ownership fact of its own.
    Arc {
        group: u32,
        first: bool,
        last: bool,
        move_in: bool,
    },
}

struct ArcMoveInWindow {
    name: String,
    key: (String, usize, usize),
    window_end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArcLoopHoist {
    pub group: u32,
    pub binding: String,
    pub first_member: ynz_diagnostics::SourceSpan,
    pub move_in: bool,
}

/// The type-annotated view of a module.
#[derive(Clone, Debug, PartialEq)]
pub struct TypedModule {
    pub module: Module,
    /// Per-expression types keyed by `(span.start, span.end)`.
    ///
    /// Keying by start alone causes collisions when a BinOp's span.start
    /// equals its leftmost child's span.start — the parent overwrites the child.
    /// The full `(start, end)` pair is unique per expression node.
    pub expr_types: std::collections::HashMap<(usize, usize), Type>,
    /// Compiler-inferred ownership for each plain-ident argument at a
    /// `background` call site, keyed by `(arg_span.start, arg_span.end)`.
    ///
    /// Only plain `Expr::Ident` arguments are recorded here — arguments already
    /// written as `x.give` or `x.copy()` are handled by the postfix-op path and
    /// are NOT re-inferred (explicit always wins over inferred).
    ///
    /// Used by `ownership_call_site_hints` to emit the inferred modifier as a
    /// muted-text hint at the call site.
    pub background_arg_inferred_ownership: std::collections::HashMap<(usize, usize), BgOwnership>,
    pub arc_loop_hoists: std::collections::HashMap<(usize, usize), Vec<ArcLoopHoist>>,
    pub arc_move_in_releases: std::collections::HashMap<(usize, usize), Vec<u32>>,
    /// v0.3-M4 Phase 4: shape types the false-sharing transform pads with 64-byte
    /// cache-line field isolation, derived by `false_sharing::finalize_false_sharing`
    /// from the `Expr::Background` boundary record. EMPTY under `--no-auto-parallel`
    /// (the sequential oracle stays genuinely unpadded) and under kernel mode (no
    /// scheduler — `background` is a compile error there).
    ///
    /// v0.3-M5 Phase 4: this field is the RAW finalize record. Consumers read the
    /// resolved `LayoutDecisions` via `layout_decisions_query` (the ONE layout
    /// authority — codegen layout, padded-alloca alignment, and frame-slot sizing
    /// all thread its `padded_shapes`); a direct read outside that authority is
    /// the E3 twin-derivation corpse (authoritative-derivation.md).
    pub cross_thread_padded_shapes: std::collections::HashSet<String>,
    /// v0.3 concurrency hardening Phase 3 step 3.2 fix round: for each `background` argument
    /// where, after the spawn, the TASK IS THE SOLE HOLDER of the value — nothing the spawner
    /// can still name reaches it — WHICH of the two ways that came about.
    ///
    /// Codegen's spawn path asks exactly one question of this record: does the task need a
    /// value of its OWN, or can it take the one that already exists? Before this, that
    /// question was answered by matching an `Expr::` variant against a `Type::` variant at the
    /// call site (an explicit `.copy()` of an `array`, and a `Give` label on a `map`) —
    /// enumerating syntactic sites instead of threading the whole-program ownership analysis
    /// was tried and removed, because it breaks as follows: when
    /// `map`, `maybe` and `fixed` started allocating, the array-shaped enumeration did not
    /// widen with them, so every one of those spawns copied a value that had already been
    /// copied and leaked the first one.
    ///
    /// The two ways are recorded APART because codegen does different things with them, and
    /// the difference is a deliberate scope line rather than a property of the values: a
    /// [`SoleHolder::FreshTemporary`] is handed straight to the task, while a
    /// [`SoleHolder::ConsumedBinding`] only skips its copy for the types that already shipped
    /// that way (see `prepare_bg_arg_for_ctx`, which carries the reason).
    ///
    /// Membership is derived, never re-derived here:
    /// - `effective_ownership::provenance(arg) == Fresh` — a temporary nobody names (an
    ///   explicit `.copy()`, a call whose every return is fresh, a literal built from fresh
    ///   parts). The SAME classification every transfer sink consumes.
    /// - or the argument is a plain binding this spawn CONSUMES: a `Give` recorded for an
    ///   ident, on either statement form (`background f(x)` and `let h = background f(x)`),
    ///   which pushes the name onto `gives` and consumes its alias class immediately after.
    ///   The default-deny `Give` a non-ident argument gets is NOT a member: it consumes
    ///   nothing (`background eat(b.items)` leaves `b` holding the map).
    pub background_arg_sole_holder: std::collections::HashMap<(usize, usize), SoleHolder>,
    /// v0.3-M9 C5a: every named heap value a store handed over, keyed by the stored expression's
    /// `(span.start, span.end)`, with the place as the diagnostic names it (`` `list` ``,
    /// `` `x.field` ``, the literal `` `[a, c]` ``, `` `b` ``). Written by the ONE store decision
    /// (`Checker::store_value`); the muted hint at the store reads it, so the IDE says what the
    /// compiler decided and re-derives nothing.
    pub stores_handed_over: std::collections::HashMap<(usize, usize), String>,
    /// v0.3-M9 C1e (#421): every expression whose plain value flows into a slot of an envelope
    /// union type, keyed by the expression's `(span.start, span.end)`: the slot's union and the
    /// variant's tag. Written by the ONE recording function (`Checker::record_union_coercion`)
    /// at every point where a value meets a slot of declared type (annotated `let`, argument,
    /// `return`, shape field, built-in method argument); codegen wraps exactly these
    /// expressions, at the one place it lowers an expression, and nowhere else.
    pub union_coercions: std::collections::HashMap<(usize, usize), UnionCoercion>,
    /// v0.3-M7 Phase 6: function names ADMITTED to the back-edge poll-yield transform —
    /// state-machine functions whose loops become poll-yield suspension points.
    ///
    /// Computed ONCE per function by `back_edge_yield_admission` (the safe-default
    /// admission gate: declined functions keep pre-Phase-6 behavior byte-identically) and
    /// consumed by every downstream deriver — codegen's SM-walker routing, its
    /// suspension-point counting, and the crossing-local collection's `back_edge_yield`
    /// flag — so all consumers key off ONE producer (authoritative-derivation.md), never
    /// a per-consumer re-derivation.
    pub back_edge_yield_admitted: std::collections::HashSet<String>,
    /// v0.3-M9 C4: the unique codegen name of every binding declaration and the declaration
    /// each identifier use resolves to (typeck's resolver is the single source). Codegen applies
    /// it to its own AST clone via `BindingNames::apply`; diagnostics, lints and the LSP keep
    /// `module` and its user names.
    pub binding_names: crate::binding_names::BindingNames,
    /// v0.3-M9 C5a: the persisted transfer record — the final alias-class partition of every
    /// function with its release anchor and escapes (see `crate::transfer_record`).
    pub transfers: crate::transfer_record::TransferRecord,
    /// v0.3-M9 C5: the persisted scope-exit release plan - one total list per exit edge, with
    /// each binding's fate (`crate::release_plan`). Codegen releases from it and decides nothing.
    pub release_plan: crate::release_plan::ReleasePlan,
    /// v0.3-M9 C3b: every string-typed expression a store takes by move — a fresh string or the
    /// last use of a `let` binding (`crate::string_ownership`). Codegen copies every other
    /// string it stores and consults nothing else.
    pub string_moves: crate::string_ownership::StringMoves,
    /// C1f round 2: every heap-valued expression (shape, union, `maybe`) a store takes by move: the
    /// store's admitted transfer of a fresh value, of an owned binding it consumed, or a `return`
    /// of either (`crate::heap_moves`). Codegen deep-copies every other heap value it stores.
    pub heap_moves: crate::heap_moves::HeapMoves,
    pub returned_containers: crate::returned_containers::ReturnedContainers,
    /// C1q: the `for` loops that hand their rows over (the iterated list is not read again) and
    /// the stores of a loop variable that take the row and blank its cell
    /// (`crate::loop_row_handover`). Codegen copies every row the record does not name.
    pub loop_row_handovers: crate::loop_row_handover::LoopRowHandovers,
    /// Every non-owned read (a `let`/reassignment value, a loop variable, a call argument)
    /// judged a VIEW of its place or a MUST-COPY, by the span of the expression (`crate::non_owned_reads`).
    /// Codegen copies every read the record does not call a view, unless the store moves it.
    pub non_owned_reads: crate::non_owned_reads::NonOwnedReads,
    /// C7 slice 2: the fresh heap values no binding holds, each with the statement-end release point
    /// it dies at (`crate::temporaries`). Codegen releases them there and decides nothing.
    pub temporaries: crate::temporaries::Temporaries,
    /// Every function written in Yinz that a call can reach, local and imported: the one set the move
    /// record, the temporaries record and codegen test a call against (`string_ownership::is_user_call`).
    pub callable_fns: HashSet<String>,
    /// C1g (#424): the type arguments each generic call was checked with, keyed by the call's
    /// span. Codegen picks the instance a call runs from this record and nothing else.
    pub generic_call_instances: crate::generics::GenericCallInstances,
    /// C1h (#433): every call to a function with `fixed` length parameters and the specialised
    /// versions the program needs (`crate::fixed_length::close_instances`). Codegen reads each
    /// version from here and works out no length on its own.
    pub fixed_instances: FixedInstances,
    /// C1h (#433): the return type of each function whose return type is a `fixed` without a
    /// written length, with the length worked out from its `return` statements.
    pub inferred_return_types: std::collections::BTreeMap<String, Type>,
}

impl TypedModule {
    /// This module as codegen reads it: every binding declaration and use carries its unique
    /// codegen name (`binding_names`), so name-keyed backend structures hold one binding each.
    /// `self` — the AST diagnostics, lints and the LSP read — keeps the user's names.
    ///
    /// Hard error when the record has a hole (see `BindingNames::apply`,
    /// `TransferRecord::internal_errors`); never falls back to the raw names.
    ///
    /// O(size of the module and its type map) time and memory: one clone.
    pub fn with_codegen_names(&self) -> Result<TypedModule, String> {
        if !self.transfers.internal_errors().is_empty() {
            return Err(self.transfers.internal_errors().join("; "));
        }
        if !self.release_plan.internal_errors().is_empty() {
            return Err(self.release_plan.internal_errors().join("; "));
        }
        let unplanned = self
            .release_plan
            .unplanned_functions(self.module.items.iter().filter_map(|item| match item {
                Item::Function(function) => Some(function.name.as_str()),
                _ => None,
            }));
        if !unplanned.is_empty() {
            return Err(format!(
                "internal: the release plan has no entry for function(s) {}",
                unplanned.join(", ")
            ));
        }
        let module = self.binding_names.apply(&self.module)?;
        Ok(TypedModule {
            module,
            expr_types: self.expr_types.clone(),
            background_arg_inferred_ownership: self.background_arg_inferred_ownership.clone(),
            arc_loop_hoists: self.arc_loop_hoists.clone(),
            arc_move_in_releases: self.arc_move_in_releases.clone(),
            background_arg_sole_holder: self.background_arg_sole_holder.clone(),
            stores_handed_over: self.stores_handed_over.clone(),
            union_coercions: self.union_coercions.clone(),
            cross_thread_padded_shapes: self.cross_thread_padded_shapes.clone(),
            back_edge_yield_admitted: self.back_edge_yield_admitted.clone(),
            binding_names: self.binding_names.clone(),
            transfers: self.transfers.clone(),
            release_plan: self.release_plan.clone(),
            generic_call_instances: self.generic_call_instances.clone(),
            string_moves: self.string_moves.clone(),
            heap_moves: self.heap_moves.clone(),
            returned_containers: self.returned_containers.clone(),
            loop_row_handovers: self.loop_row_handovers.clone(),
            non_owned_reads: self.non_owned_reads.clone(),
            temporaries: self.temporaries.clone(),
            callable_fns: self.callable_fns.clone(),
            fixed_instances: self.fixed_instances.clone(),
            inferred_return_types: self.inferred_return_types.clone(),
        })
    }
}

/// Run the M5 type checker over all function bodies.
///
/// Returns the typed module, monomorphization table, accumulated diagnostics, and the
/// set of names that were resolved from the signature table or shape table during the
/// check pass. The caller (`check_query`) uses this to detect unused imports.
///
/// O(passes x one body check): one pass, plus at most one more per function whose `fixed` return
/// length is not written (see the loop below).
// Each argument is a distinct, required compiler table (signatures, shapes, generics,
// intrinsics, imported options, imported fn names); they don't bundle into a meaningful
// context type for a single-call-site entry point. Matches the convention used across
// emit.rs / ynz-watch for top-level entry functions.
#[allow(clippy::too_many_arguments)]
pub fn check(
    module: &Module,
    sig_table: &SignatureTable,
    shape_table: &ShapeTable,
    generic_fn_table: &GenericFnTable,
    generic_shape_table: &GenericShapeTable,
    intrinsics: &PrimitiveIntrinsicTable,
    imported_options: &std::collections::HashMap<String, crate::options_table::OptionsEntry>,
    ownership: &crate::effective_ownership::EffectiveOwnershipReport,
    imported_fn_names: &HashSet<String>,
) -> (
    TypedModule,
    MonomorphizationTable,
    DiagnosticBucket,
    HashSet<String>,
) {
    // C1h (#433): a function whose return type is a `fixed` without a written length gets its
    // length from its `return` statements, and its callers need it to type their calls. The
    // body check runs again with what the last run worked out until nothing new is found: one
    // run when no function has such a return type, and at most one more run per such function
    // (a chain of calls each waits for the one below it).
    let mut inferred_returns: HashMap<String, Type> = HashMap::new();
    let function_count = module
        .items
        .iter()
        .filter(|item| matches!(item, Item::Function(_)))
        .count();
    let mut passes = 1;
    loop {
        let (mut typed, mono_table, diags, referenced_names, worked_out) = check_one_pass(
            module,
            sig_table,
            shape_table,
            generic_fn_table,
            generic_shape_table,
            intrinsics,
            imported_options,
            ownership,
            imported_fn_names,
            &inferred_returns,
        );
        if worked_out == inferred_returns || passes > function_count {
            typed.inferred_return_types = worked_out.into_iter().collect();
            return (typed, mono_table, diags, referenced_names);
        }
        inferred_returns = worked_out;
        passes += 1;
    }
}

/// One run of the body check, typing each call of a function with an unwritten `fixed` return
/// length with `inferred_returns`. Returns, besides the result of `check`, what this run worked
/// out for those functions.
#[allow(clippy::too_many_arguments)]
fn check_one_pass(
    module: &Module,
    sig_table: &SignatureTable,
    shape_table: &ShapeTable,
    generic_fn_table: &GenericFnTable,
    generic_shape_table: &GenericShapeTable,
    intrinsics: &PrimitiveIntrinsicTable,
    imported_options: &std::collections::HashMap<String, crate::options_table::OptionsEntry>,
    ownership: &crate::effective_ownership::EffectiveOwnershipReport,
    imported_fn_names: &HashSet<String>,
    inferred_returns: &HashMap<String, Type>,
) -> (
    TypedModule,
    MonomorphizationTable,
    DiagnosticBucket,
    HashSet<String>,
    HashMap<String, Type>,
) {
    let mut diags = DiagnosticBucket::new();
    let mut options_table = collect_options(module, &mut diags);
    // Merge imported options so function bodies can use cross-file options types.
    for (name, entry) in imported_options {
        options_table
            .options
            .entry(name.clone())
            .or_insert_with(|| entry.clone());
    }

    let mut checker = Checker {
        intrinsics,
        sig_table,
        shape_table,
        generic_fn_table,
        generic_shape_table,
        options_table: &options_table,
        ownership,
        imported_fn_names,
        local_fn_names: local_fn_names(module),
        expr_types: HashMap::new(),
        diags,
        scope: Scope::new(),
        current_fn_name: String::new(),
        fixed_calls: FixedCalls::new(),
        returned_lengths: Vec::new(),
        inferred_returns: inferred_returns.clone(),
        inferred_return_out: HashMap::new(),
        in_signature_resolution: false,
        signature_top_pending: false,
        fixed_length_site: "here",
        current_fn_ret: Type::Nothing,
        current_shape: None,
        type_param_scope: HashMap::new(),
        mono_table: MonomorphizationTable::default(),
        generic_call_instances: crate::generics::GenericCallInstances::default(),
        maybe_non_none: HashSet::new(),
        union_narrowed: HashMap::new(),
        union_aliases: shape_table.union_aliases.clone(),
        errors_success_narrowed: HashSet::new(),
        errors_consumed: HashSet::new(),
        errors_failed_true_branch: Vec::new(),
        current_fn_errors_capable: false,
        referenced_names: HashSet::new(),
        kernel_mode: false,
        inside_wait: false,
        inside_background: false,
        current_fn_suspends: false,
        current_fn_reassigned_names: HashSet::new(),
        possibly_cpu_promoted: crate::queries::possibly_cpu_promoted(
            module,
            sig_table,
            imported_fn_names,
        ),
        bg_inferred: HashMap::new(),
        arc_loop_hoists: HashMap::new(),
        arc_move_in_releases: HashMap::new(),
        arc_moved_in_bindings: HashSet::new(),
        bg_sole_holder: HashMap::new(),
        stores_handed_over: HashMap::new(),
        heap_moves: crate::heap_moves::HeapMoves::default(),
        returned_containers: Default::default(),
        loop_row_handovers: Default::default(),
        handover_string_last_read: HashMap::new(),
        union_coercions: HashMap::new(),
        next_arc_group: 0,
        conduit_root_spans: HashSet::new(),
        derivable_conduits: HashSet::new(),
        channel_returning_fns: crate::may_block::collect_channel_returning_fns(module),
        cross_thread_shapes: HashMap::new(),
        padded_shapes: HashSet::new(),
        back_edge_yield_admitted: std::collections::HashSet::new(),
        bg_union_narrowed_diag_spans: HashSet::new(),
        binding_names: crate::binding_names::BindingNameRecorder::default(),
        transfers: crate::transfer_record::TransferRecorder::default(),
        release: crate::release_plan::ReleaseRecorder::default(),
        loop_gives: Vec::new(),
        loop_body_frames: Vec::new(),
        enclosing_remaining: Vec::new(),
        stored_literals: HashSet::new(),
        reported_consumed_reads: HashSet::new(),
    };
    checker.check_module(module);
    let binding_names = checker.binding_names.finish();
    let (string_moves, non_owned_reads) = record_string_moves_of(
        module,
        &checker.expr_types,
        &binding_names,
        &checker.local_fn_names,
        checker.imported_fn_names,
        checker.ownership,
    );
    let transfers = checker.transfers.finish(&binding_names, &non_owned_reads);
    let release_plan = checker
        .release
        .finish(&binding_names, &transfers, &string_moves);
    let temporaries = record_temporaries_of(
        module,
        &checker.expr_types,
        &checker.union_coercions,
        &checker.local_fn_names,
        checker.imported_fn_names,
        checker.sig_table,
        checker.generic_fn_table,
        &checker.returned_containers,
        crate::release_plan::TypeTables {
            shapes: checker.shape_table,
            generic_shapes: checker.generic_shape_table,
        },
    );
    for refusal in refuse_spawn_pieces(&temporaries) {
        checker.diags.push(refusal);
    }
    let fixed_instances = fixed_instances_of(
        std::mem::take(&mut checker.fixed_calls),
        checker.sig_table,
        &checker.possibly_cpu_promoted,
    );
    for refusal in unsized_lengths_of_once_only_functions(
        module,
        checker.sig_table,
        &checker.possibly_cpu_promoted,
    ) {
        checker.diags.push(refusal);
    }
    let typed = TypedModule {
        module: module.clone(),
        expr_types: checker.expr_types,
        background_arg_inferred_ownership: checker.bg_inferred,
        arc_loop_hoists: checker.arc_loop_hoists,
        arc_move_in_releases: checker.arc_move_in_releases,
        background_arg_sole_holder: checker.bg_sole_holder,
        stores_handed_over: checker.stores_handed_over,
        union_coercions: checker.union_coercions,
        cross_thread_padded_shapes: checker.padded_shapes,
        back_edge_yield_admitted: checker.back_edge_yield_admitted,
        binding_names,
        transfers,
        release_plan,
        generic_call_instances: checker.generic_call_instances,
        string_moves,
        heap_moves: checker.heap_moves,
        returned_containers: checker.returned_containers,
        loop_row_handovers: checker.loop_row_handovers,
        non_owned_reads,
        temporaries,
        callable_fns: callable_fns_of(&checker.local_fn_names, checker.imported_fn_names),
        fixed_instances,
        inferred_return_types: std::collections::BTreeMap::new(),
    };
    (
        typed,
        checker.mono_table,
        checker.diags,
        checker.referenced_names,
        checker.inferred_return_out,
    )
}

/// Like `check` but with kernel-mode enabled.
///
/// In kernel mode, `wait` and `background` are compile errors because the
/// thread-pool runtime does not run in kernel mode. This function is used in tests;
/// the `--kernel` build mode arrives in a later version.
#[allow(clippy::too_many_arguments)]
pub fn check_with_kernel_mode(
    module: &Module,
    sig_table: &SignatureTable,
    shape_table: &ShapeTable,
    generic_fn_table: &GenericFnTable,
    generic_shape_table: &GenericShapeTable,
    intrinsics: &PrimitiveIntrinsicTable,
    imported_options: &std::collections::HashMap<String, crate::options_table::OptionsEntry>,
) -> (TypedModule, MonomorphizationTable, DiagnosticBucket) {
    let mut diags = DiagnosticBucket::new();
    let mut options_table = collect_options(module, &mut diags);
    for (name, entry) in imported_options {
        options_table
            .options
            .entry(name.clone())
            .or_insert_with(|| entry.clone());
    }
    // Test-only entry: no fixpoint ran, so the transfer decision reads the conservative
    // empty report (an unseen callee consumes nothing and returns `MayAlias`).
    let empty_report = crate::effective_ownership::EffectiveOwnershipReport::empty();
    let no_imports: HashSet<String> = HashSet::new();
    let mut checker = Checker {
        intrinsics,
        sig_table,
        shape_table,
        generic_fn_table,
        generic_shape_table,
        options_table: &options_table,
        ownership: &empty_report,
        imported_fn_names: &no_imports,
        local_fn_names: local_fn_names(module),
        expr_types: HashMap::new(),
        diags,
        scope: Scope::new(),
        current_fn_name: String::new(),
        fixed_calls: FixedCalls::new(),
        returned_lengths: Vec::new(),
        inferred_returns: HashMap::new(),
        inferred_return_out: HashMap::new(),
        in_signature_resolution: false,
        signature_top_pending: false,
        fixed_length_site: "here",
        current_fn_ret: Type::Nothing,
        current_shape: None,
        type_param_scope: HashMap::new(),
        mono_table: MonomorphizationTable::default(),
        generic_call_instances: crate::generics::GenericCallInstances::default(),
        maybe_non_none: HashSet::new(),
        union_narrowed: HashMap::new(),
        union_aliases: shape_table.union_aliases.clone(),
        errors_success_narrowed: HashSet::new(),
        errors_consumed: HashSet::new(),
        errors_failed_true_branch: Vec::new(),
        current_fn_errors_capable: false,
        referenced_names: HashSet::new(),
        kernel_mode: true,
        inside_wait: false,
        inside_background: false,
        current_fn_suspends: false,
        current_fn_reassigned_names: HashSet::new(),
        possibly_cpu_promoted: HashSet::new(),
        bg_inferred: HashMap::new(),
        arc_loop_hoists: HashMap::new(),
        arc_move_in_releases: HashMap::new(),
        arc_moved_in_bindings: HashSet::new(),
        bg_sole_holder: HashMap::new(),
        stores_handed_over: HashMap::new(),
        heap_moves: crate::heap_moves::HeapMoves::default(),
        returned_containers: Default::default(),
        loop_row_handovers: Default::default(),
        handover_string_last_read: HashMap::new(),
        union_coercions: HashMap::new(),
        next_arc_group: 0,
        conduit_root_spans: HashSet::new(),
        derivable_conduits: HashSet::new(),
        channel_returning_fns: crate::may_block::collect_channel_returning_fns(module),
        cross_thread_shapes: HashMap::new(),
        padded_shapes: HashSet::new(),
        back_edge_yield_admitted: std::collections::HashSet::new(),
        bg_union_narrowed_diag_spans: HashSet::new(),
        binding_names: crate::binding_names::BindingNameRecorder::default(),
        transfers: crate::transfer_record::TransferRecorder::default(),
        release: crate::release_plan::ReleaseRecorder::default(),
        loop_gives: Vec::new(),
        loop_body_frames: Vec::new(),
        enclosing_remaining: Vec::new(),
        stored_literals: HashSet::new(),
        reported_consumed_reads: HashSet::new(),
    };
    checker.check_module(module);
    let binding_names = checker.binding_names.finish();
    let (string_moves, non_owned_reads) = record_string_moves_of(
        module,
        &checker.expr_types,
        &binding_names,
        &checker.local_fn_names,
        checker.imported_fn_names,
        checker.ownership,
    );
    let transfers = checker.transfers.finish(&binding_names, &non_owned_reads);
    let release_plan = checker
        .release
        .finish(&binding_names, &transfers, &string_moves);
    let temporaries = record_temporaries_of(
        module,
        &checker.expr_types,
        &checker.union_coercions,
        &checker.local_fn_names,
        checker.imported_fn_names,
        checker.sig_table,
        checker.generic_fn_table,
        &checker.returned_containers,
        crate::release_plan::TypeTables {
            shapes: checker.shape_table,
            generic_shapes: checker.generic_shape_table,
        },
    );
    for refusal in refuse_spawn_pieces(&temporaries) {
        checker.diags.push(refusal);
    }
    let typed = TypedModule {
        module: module.clone(),
        expr_types: checker.expr_types,
        background_arg_inferred_ownership: checker.bg_inferred,
        arc_loop_hoists: checker.arc_loop_hoists,
        arc_move_in_releases: checker.arc_move_in_releases,
        background_arg_sole_holder: checker.bg_sole_holder,
        stores_handed_over: checker.stores_handed_over,
        union_coercions: checker.union_coercions,
        cross_thread_padded_shapes: checker.padded_shapes,
        back_edge_yield_admitted: checker.back_edge_yield_admitted,
        binding_names,
        transfers,
        release_plan,
        generic_call_instances: checker.generic_call_instances,
        string_moves,
        heap_moves: checker.heap_moves,
        returned_containers: checker.returned_containers,
        loop_row_handovers: checker.loop_row_handovers,
        non_owned_reads,
        temporaries,
        callable_fns: callable_fns_of(&checker.local_fn_names, checker.imported_fn_names),
        fixed_instances: FixedInstances::default(),
        inferred_return_types: std::collections::BTreeMap::new(),
    };
    (typed, checker.mono_table, checker.diags)
}

/// Why a function is built once, as a state machine named after the function, so it cannot have a
/// version per length (`None` when it can): it pauses at a `wait`, or auto-parallel promotion may
/// run it as a task of its own (`once_only`). THE one answer, read by `fixed_instances_of` (which
/// gives such a function no versions) and by the refusal of an unsized `fixed` parameter on one.
/// O(1).
fn why_built_once(
    name: &str,
    signature: &crate::signatures::FunctionSig,
    once_only: &HashSet<String>,
) -> Option<&'static str> {
    if signature.suspends {
        Some("pauses at a `wait`")
    } else if once_only.contains(name) {
        Some("may be run as a task of its own")
    } else {
        None
    }
}

/// `FixedLengthMissingInTaskFunction` for every `fixed<T>` parameter without a written length of a
/// function that is built once (`why_built_once`) AND whose body needs that length
/// (`LengthUses::needs_length`): such a function has no versions, so the length has to be in its
/// signature. A function that only receives the list and never asks for its length keeps working.
/// O(parameters of the functions and the bodies they hand the list to).
fn unsized_lengths_of_once_only_functions(
    module: &Module,
    sig_table: &SignatureTable,
    once_only: &HashSet<String>,
) -> Vec<Diagnostic> {
    let mut refused = Vec::new();
    let uses = crate::fixed_length_use::LengthUses::new(module, sig_table);
    for item in &module.items {
        let Item::Function(function) = item else {
            continue;
        };
        let Some(signature) = sig_table.fns.get(&function.name) else {
            continue;
        };
        let Some(reason) = why_built_once(&function.name, signature, once_only) else {
            continue;
        };
        for (index, parameter) in function.params.iter().enumerate() {
            let AstType::Generic {
                name, args, span, ..
            } = &parameter.ty
            else {
                continue;
            };
            if name != "Fixed" {
                continue;
            }
            let written = crate::fixed_length::read_fixed_arguments(args);
            if written.length != crate::fixed_length::WrittenLength::Absent
                || !uses.needs_length(&function.name, index)
            {
                continue;
            }
            let element = written
                .element
                .map(render_ast_type)
                .unwrap_or_else(|| "Int".to_string());
            let written_text = render_ast_type(&parameter.ty);
            let suggested = format!("Fixed<{element}, 4>");
            let slots = [
                ("function", function.name.as_str()),
                ("parameter", parameter.name.as_str()),
                ("written", written_text.as_str()),
                ("suggested", suggested.as_str()),
                ("reason", reason),
            ];
            refused.push(registry_diag(
                span.clone(),
                DiagnosticKind::FixedLengthMissingInTaskFunction,
                &slots,
            ));
        }
    }
    refused
}

/// The specialised versions the program needs: the recorded calls closed over the length
/// parameters of every function in `sig_table` (`crate::fixed_length::close_instances`).
/// O(calls + versions).
///
/// A function that suspends, or that auto-parallel promotion may turn into a task host
/// (`once_only`), is compiled once, as it always was: it is a state machine named after the
/// function, and its length parameters read as unknown. It has no per-length versions, and a call
/// to it records none. An unsized `fixed` parameter of one is refused when its body asks for the
/// length (`unsized_lengths_of_once_only_functions`).
fn fixed_instances_of(
    calls: FixedCalls,
    sig_table: &SignatureTable,
    once_only: &HashSet<String>,
) -> FixedInstances {
    let length_parameters: std::collections::BTreeMap<String, Vec<String>> = sig_table
        .fns
        .iter()
        .filter(|(name, signature)| why_built_once(name, signature, once_only).is_none())
        .filter_map(|(name, signature)| {
            let parameters = length_parameters(&signature.params);
            (!parameters.is_empty()).then(|| (name.clone(), parameters))
        })
        .collect();
    let calls: FixedCalls = calls
        .into_iter()
        .filter(|(_, call)| length_parameters.contains_key(&call.callee))
        .collect();
    let instances = close_instances(&calls, &length_parameters);
    FixedInstances {
        calls,
        length_parameters,
        instances,
    }
}

/// `FixedLengthNotUsable`: the length in a written `fixed<…>` is not a whole number the compiler
/// can use. `problem` and `alternative` say what is wrong and the way out.
fn fixed_length_not_usable_diag(
    span: SourceSpan,
    written: &str,
    problem: &str,
    alternative: &str,
) -> Diagnostic {
    let slots = [
        ("written", written),
        ("problem", problem),
        ("alternative", alternative),
        ("limit", "4294967295"),
    ];
    registry_diag(span, DiagnosticKind::FixedLengthNotUsable, &slots)
}

/// `FixedLengthNotAllowedHere`: a length written on a type that is not the whole type of a
/// function parameter or return value, or on a generic that takes none.
fn fixed_length_not_allowed_here_diag(
    span: SourceSpan,
    written: &str,
    place: &str,
    alternative: &str,
) -> Diagnostic {
    let slots = [
        ("written", written),
        ("place", place),
        ("alternative", alternative),
    ];
    registry_diag(span, DiagnosticKind::FixedLengthNotAllowedHere, &slots)
}

/// `FixedFieldLengthMissing`: a shape field written `fixed<T>` with no length. `written` is the
/// field's type as written, `element` the element type.
fn fixed_field_length_missing_diag(
    span: SourceSpan,
    shape: &str,
    field: &str,
    written: &str,
    element: &str,
) -> Diagnostic {
    let suggested = format!("Fixed<{element}, 4>");
    let slots = [
        ("shape", shape),
        ("field", field),
        ("written", written),
        ("element", element),
        ("suggested", suggested.as_str()),
    ];
    registry_diag(span, DiagnosticKind::FixedFieldLengthMissing, &slots)
}

/// `FixedLengthMismatch`: an argument or a `return` whose length is not the length the signature
/// wrote. `what_is` is the whole first sentence, `alternative` the way out.
fn fixed_length_mismatch_diag(
    span: SourceSpan,
    what_is: &str,
    alternative: &str,
    element: &str,
    expected: usize,
) -> Diagnostic {
    let expected = expected.to_string();
    let slots = [
        ("what_is", what_is),
        ("alternative", alternative),
        ("element", element),
        ("expected", expected.as_str()),
    ];
    registry_diag(span, DiagnosticKind::FixedLengthMismatch, &slots)
}

/// `FixedLengthMissingInExport`: an exported function's `fixed` parameter or return type that
/// does not write its length.
fn fixed_length_missing_in_export_diag(
    span: SourceSpan,
    function: &str,
    part: &str,
    written: &str,
    suggested: &str,
) -> Diagnostic {
    let slots = [
        ("function", function),
        ("part", part),
        ("written", written),
        ("suggested", suggested),
    ];
    registry_diag(span, DiagnosticKind::FixedLengthMissingInExport, &slots)
}

/// `FixedReturnLengthsDiffer`: a function whose `return` statements give lists of different
/// lengths. `lengths` lists them (`3 items and 2 items`), `first` is the first one's.
fn fixed_return_lengths_differ_diag(
    span: SourceSpan,
    function: &str,
    lengths: &str,
    first: &str,
) -> Diagnostic {
    let slots = [
        ("function", function),
        ("lengths", lengths),
        ("first", first),
    ];
    registry_diag(span, DiagnosticKind::FixedReturnLengthsDiffer, &slots)
}

/// `FixedReturnLengthUnknown`: the length a function returns cannot be worked out from its
/// `return` statements.
fn fixed_return_length_unknown_diag(
    span: SourceSpan,
    function: &str,
    reason: &str,
    element: &str,
) -> Diagnostic {
    let slots = [
        ("function", function),
        ("reason", reason),
        ("element", element),
    ];
    registry_diag(span, DiagnosticKind::FixedReturnLengthUnknown, &slots)
}

/// Build the `wait_on_non_may_block` warning (registry `[[diagnostic_template]]` kind_name =
/// `"WaitOnNonMayBlockWarning"`) — explicit `wait` on a callee that never suspends.
///
/// Single-sourced here (v0.3-M3g Phase 1) because the two call sites that need it — the
/// CPU-only-intrinsic arm and the transitive-user-fn arm in `check_call` — previously each
/// hand-wrote their own WHAT/WHY text, and the two had drifted to three-way-different wording
/// (this exact hand-duplication pattern caused a v0.3-M3d gate block; the fix here prevents it
/// recurring now that `wait` legality on a CPU-group host is about to change in Phase 2/3).
/// `what_instead_call` is the callee-invocation text each call site renders for its own reason
/// (an intrinsic call site has no accessible argument list at this point, so it renders a plain
/// `...`; the user-fn call site renders the callee's formal parameter names) — kept as a
/// parameter rather than folded into this function so unifying WHAT/WHY does not also force an
/// unrelated behavior change in WHAT-INSTEAD's rendering.
fn wait_on_non_may_block_warning(
    span: SourceSpan,
    callee_name: &str,
    what_instead_call: &str,
) -> Diagnostic {
    Diagnostic::warning(
        span,
        "`wait` on a function that does not suspend — the `wait` has no effect.",
        format!("Remove the `wait` keyword — call `{what_instead_call}` directly."),
        format!(
            "`wait` only has effect when the awaited expression can suspend (calls a may-block \
             intrinsic or another function whose body contains `wait`). Calling a purely \
             CPU-bound callee with explicit `wait` is an ordering barrier — it ends any parallel \
             group that `{callee_name}` could have joined — so removing `wait` lets the compiler \
             overlap this call with adjacent independent calls when that is safe."
        ),
    )
}

/// One spawn argument as `record_spawn_arg_ownership` sees it: the argument, the name it is
/// written with when it is a plain binding, the spawned callee, its position in the call, and
/// the arguments after it (a read by a LATER argument of the same call counts as a later read).
struct SpawnArgSite<'call> {
    arg: &'call Expr,
    ident: Option<&'call str>,
    callee: Option<&'call str>,
    position: usize,
    later_args: &'call [&'call Expr],
}

/// A spawn whose argument labels `record_spawn_arguments` recorded: the callee it names (none for
/// a target with no user function) and the argument bindings the spawn consumes.
struct RecordedSpawn {
    callee: Option<String>,
    gives: Vec<(String, SourceSpan)>,
}

struct Checker<'b> {
    // ── Borrowed look-up tables (module-wide, read-only during check) ─────────
    //
    // These tables are built by the signature pre-pass and imported symbol
    // resolution before `check_module` runs.  They never change during a single
    // check pass.
    intrinsics: &'b PrimitiveIntrinsicTable,
    sig_table: &'b SignatureTable,
    shape_table: &'b ShapeTable,
    generic_fn_table: &'b GenericFnTable,
    generic_shape_table: &'b GenericShapeTable,
    options_table: &'b OptionsTable,
    /// The whole-program effective-ownership fixpoint (hoisted above the body check in
    /// v0.3-M8 Phase 4): `consumed[fn][i]` and `returns_fresh[fn]` feed the ONE transfer
    /// decision (`check_transfer`); never re-derived here.
    ownership: &'b crate::effective_ownership::EffectiveOwnershipReport,
    /// Names defined in OTHER modules — the cross-module boundary `provenance` reads.
    imported_fn_names: &'b HashSet<String>,
    /// Names of the functions this module defines (a UFCS `value.method()` whose method is
    /// one of these is a user call, receiver first).
    local_fn_names: HashSet<String>,
    /// The function whose body is being checked — the `{fn}` slot of `ParamNeedsGive`.
    current_fn_name: String,
    /// v0.3-M9 C1h: every call to a function with length parameters (`FixedInstances::calls`).
    fixed_calls: FixedCalls,
    /// The `return` statements of the function being checked whose return type is a `fixed`
    /// without a written length (`finish_function_returns` reads and clears them).
    returned_lengths: Vec<fixed_lengths::ReturnedLength>,
    /// What the previous pass worked out for each function whose return type is a `fixed`
    /// without a written length; this pass types its calls with it.
    inferred_returns: HashMap<String, Type>,
    /// What this pass worked out (`finish_function_returns`).
    inferred_return_out: HashMap<String, Type>,
    /// True while a parameter or return type is being resolved.
    in_signature_resolution: bool,
    /// True until `ast_type_to_type` reads it: the next type resolved is the whole type of a
    /// parameter or return value, where a written length is allowed.
    signature_top_pending: bool,
    /// Where the type being resolved sits, for a length written where none is allowed.
    fixed_length_site: &'static str,

    // ── Mutable module-level output ───────────────────────────────────────────
    //
    // These accumulate results across the entire module; they are NOT reset
    // between functions.
    expr_types: HashMap<(usize, usize), Type>,
    diags: DiagnosticBucket,
    /// Accumulated monomorphization entries for all generic call sites in this module.
    mono_table: MonomorphizationTable,
    /// The type arguments each generic call was checked with; see
    /// `TypedModule::generic_call_instances`.
    generic_call_instances: crate::generics::GenericCallInstances,
    /// M6: named union type aliases from `shape Shape = Circle | Square` declarations.
    /// Maps alias name → resolved union type. Populated before check_module runs.
    union_aliases: HashMap<String, Type>,

    // ── Per-function mutable state ────────────────────────────────────────────
    //
    // Reset at the start of each function body (see `check_function`).
    scope: Scope,
    /// Return type of the function currently being checked.
    current_fn_ret: Type,
    /// Name of the shape whose method we're currently checking (for `self`/`Self` resolution
    /// and hidden-field visibility). `None` when checking a free function.
    current_shape: Option<String>,
    /// Type parameters in scope for the function currently being checked.
    /// Maps type-param name → unit; presence means the name resolves to `TypeParam`.
    type_param_scope: HashMap<String, ()>,
    /// Whether the function currently being checked is itself errors_capable.
    current_fn_errors_capable: bool,
    /// True when building for --kernel mode. `wait` and `background` are rejected
    /// at compile time because the thread-pool runtime does not run in kernel mode.
    /// Defaults to false; set to true only via `check_with_kernel_mode`.
    kernel_mode: bool,

    // ── Flow-sensitive sets (reset per function; persist through if/else branches) ──
    //
    // `maybe_non_none` and `union_narrowed` are intentionally NOT reset between
    // functions — they track narrowing that may span nested scope levels within a
    // single function and are cleared at the start of each new function by
    // `check_function`.  `errors_success_narrowed` and `errors_consumed` are
    // explicitly cleared in `check_function` (see lines ~165-166).
    //
    // Summary of reset points:
    //   errors_success_narrowed — cleared at the start of each function
    //   errors_consumed          — cleared at the start of each function
    //   maybe_non_none           — managed per scope-push/pop inside if-guards
    //   union_narrowed           — managed per is-arm scope
    /// Flow-sensitive tracking: binding names known to be non-none inside an `.exists()` guard.
    maybe_non_none: HashSet<String>,
    /// M6: binding names narrowed to a specific union variant inside an `is`-arm body.
    /// Maps binding name → (narrowed variant type, the narrowed binding's `defined_at`). The
    /// overlay applies only while the name still resolves to that binding: a `let` in the arm
    /// that reuses the name is a different binding (`active_union_narrowing`).
    union_narrowed: HashMap<String, (Type, SourceSpan)>,
    /// Flow-sensitive: binding IDENTITIES (`ScopeEntry::alias_class`, not names) known to be
    /// in the success state after a `.failed() == false` check or after auto-propagation
    /// fired. These bindings have narrowed from `ErrorsCapable<T>` to `T`.
    ///
    /// Keyed by alias class, not name (v0.3 concurrency hardening Phase 3, FRAGO 002 cluster
    /// C3): a bare-`String` key let a shadowing inner `let x = ...` inside the guarded block
    /// inherit the outer `x`'s checked status, since both bindings share the name "x" but are
    /// different values with different alias classes. `alias_class` is the SAME
    /// binding-identity signal `Scope`'s use-after-give tracking already uses — threading it
    /// here instead of inventing a second identity scheme is the
    /// `.claude/rules/authoritative-derivation.md` discipline.
    errors_success_narrowed: HashSet<u64>,
    /// Binding identities that have been consumed by auto-propagation at first use or by
    /// a `.failed()` check. After consumption, calling `.failed()` is a compile
    /// error ("check-after-use"). Keyed by alias class — see `errors_success_narrowed`.
    errors_consumed: HashSet<u64>,
    /// Binding identities currently inside the TRUE branch of `if (name.failed())` — the one
    /// shape `REF-errors.md:171-183` documents as legal for reading `.message`/`.suggestions`/
    /// `.trace`/`.source`. Pushed by `check_stmt_if` right before checking the if-body,
    /// popped right after: lexical and block-scoped, unlike `errors_success_narrowed`/
    /// `errors_consumed` above (function-scoped auto-propagation bookkeeping that answers
    /// a different question — "has this binding EVER been checked" — not "am I textually
    /// inside its guarded block right now"). A `Vec`, not a `HashSet`, so a nested
    /// `if (x.failed()) { if (x.failed()) { … } }` pops correctly (v0.3-M8 Phase 4 fix
    /// round 3). Keyed by alias class, not name — see `errors_success_narrowed`.
    errors_failed_true_branch: Vec<u64>,
    /// Names that were actually resolved via the signature table or shape table
    /// during this check pass. Used by `check_query` to detect unused imports —
    /// any imported name absent from this set after the pass was never referenced.
    referenced_names: HashSet<String>,

    // ── v0.3-M2 wait-context flags ────────────────────────────────────────────
    //
    // Set to true while recursing inside `Expr::Wait` or `Expr::Background`
    // respectively. Used by call-site checks to distinguish:
    //   - `wait fn()` (inside_wait=true) → correct usage
    //   - `fn()` bare (both false) → known-safe (analysis drove the decision)
    //   - `background fn()` (inside_background=true) → graph cut, not propagated
    //
    // (true, true) is unreachable per parser: `background` is statement-position only;
    // `wait background X()` fails at parse time before typeck runs.
    //
    // Reset to false at the start of each expression; set to true only while the
    // direct inner of the corresponding wrapper is being checked.
    inside_wait: bool,
    inside_background: bool,
    /// True when the function currently being checked has `suspends == true` (transitive
    /// may-block analysis result). Set at the start of each function by `check_function`.
    ///
    /// The can't-infer diagnostic gates on this field: a caller that independently suspends
    /// (reaches an intra-unit `sleep`) AND makes an unanalyzable cross-module or
    /// dynamic-dispatch call gets the clean compile error. A caller that does NOT
    /// independently suspend treats the boundary call as a non-suspending leaf — the
    /// M2-documented under-approximation per `design/no-function-coloring.md:61-67`
    /// (cross-module suspension propagation requires M8 binary package metadata and
    /// ships in M3).
    current_fn_suspends: bool,
    current_fn_reassigned_names: HashSet<String>,
    /// The functions that may be state machines although they do not suspend: CPU-promotion
    /// candidates and their callers (`queries::possibly_cpu_promoted`). Their statements record a
    /// suspension edge too (C8 slice 6).
    possibly_cpu_promoted: HashSet<String>,

    /// Inferred ownership modifier for each plain-ident argument at a `background` call site.
    ///
    /// Populated during `check_stmts` when a `Stmt::Expr(Expr::Background(...))` is
    /// encountered. The key is `(arg_span.start, arg_span.end)`. Accumulates across all
    /// function bodies in the module. Moved into `TypedModule` when the check pass completes.
    ///
    /// Only plain `Expr::Ident` args are recorded — explicit `.give`/`.copy()` postfix
    /// args are handled by the postfix-op path; explicit always wins over inferred.
    bg_inferred: HashMap<(usize, usize), BgOwnership>,
    arc_loop_hoists: HashMap<(usize, usize), Vec<ArcLoopHoist>>,
    arc_move_in_releases: HashMap<(usize, usize), Vec<u32>>,
    arc_moved_in_bindings: HashSet<(String, usize, usize)>,

    /// Spans whose spawned task is the value's SOLE holder — the record
    /// `TypedModule::background_arg_sole_holder` is moved from. Written by the ONE spawn-arg
    /// recording function (`record_spawn_arg_ownership`).
    bg_sole_holder: HashMap<(usize, usize), SoleHolder>,
    /// The record `TypedModule::stores_handed_over` is moved from (`store_value`).
    stores_handed_over: HashMap<(usize, usize), String>,
    /// The record `TypedModule::heap_moves` is moved from (`record_heap_move`).
    heap_moves: crate::heap_moves::HeapMoves,
    returned_containers: crate::returned_containers::ReturnedContainers,
    /// The record `TypedModule::loop_row_handovers` is moved from.
    loop_row_handovers: crate::loop_row_handover::LoopRowHandovers,
    /// Per hand-over loop over `string` rows (by the span of its variable), the span of the
    /// variable's last read in the body: the one store that may hand the row over.
    handover_string_last_read: HashMap<(usize, usize), (usize, usize)>,
    /// The record `TypedModule::union_coercions` is moved from (`record_union_coercion`).
    union_coercions: HashMap<(usize, usize), UnionCoercion>,

    /// v0.3-M8 Phase 5: the next Auto-Arc group id (minted per admitted group, module-wide).
    next_arc_group: u32,

    /// v0.3-M4 Phase 2: spans at which a suspending conduit-method call (`ch.send(v)`,
    /// `ch.receive()`, `h.send(v)`, `h.receive()`) is allowed to appear — the ROOT of a
    /// bare expression statement or a `let` binding's value (optionally under an explicit
    /// `wait`). Set per statement by `check_stmts`/`check_let`; a conduit-method call whose
    /// span is not in this set is in nested-expression position and gets the bind-it-first
    /// teaching error (mirrors the existing sub-expression suspending-call discipline).
    conduit_root_spans: HashSet<(usize, usize)>,

    /// v0.3-M4 conduit-origin discipline: names of bindings in the CURRENT function whose
    /// conduit-ness (channel / background task handle) is syntactically derivable by the
    /// may-block resolver. Seeded from channel-typed params by `check_function` /
    /// `check_generic_function_body`, accumulated in statement order by `check_let` via
    /// THE shared predicate `may_block::let_binds_derivable_conduit` — never a second,
    /// hand-kept-in-sync derivation (authoritative-derivation.md).
    ///
    /// A flat per-function set (no scope popping), exactly matching the resolver's
    /// accumulation, so the two views stay equal on every program typeck accepts.
    /// `check_conduit_method_call` rejects a suspending `.send()`/`.receive()` whose
    /// receiver is not in this set — that rejection is what makes the resolver's
    /// "can never under-approximate what typeck accepted" invariant
    /// (suspension_source.rs) actually hold.
    derivable_conduits: HashSet<String>,

    /// Local functions whose declared return type is `channel<T>` — the SAME collection
    /// `may_block::build_call_graph` uses, via `may_block::collect_channel_returning_fns`.
    channel_returning_fns: HashSet<String>,

    /// v0.3-M4 Phase 4: shape types whose values cross a `background` spawn boundary,
    /// mapped to the FIRST spawn-site span that crossed them (the decline lint's anchor).
    ///
    /// Recorded exclusively by the `Expr::Background` arm in `infer_expr` — the single
    /// site BOTH spawn forms route through (bare fire-and-forget AND the handle form via
    /// `check_background_handle_spawn`'s `infer_expr` call), and the same arm that owns
    /// the borrow rejects and give/copy/channel-share classification. This is the RAW
    /// fact record; the padded-vs-declined partition (and the `--no-auto-parallel` /
    /// kernel gate) is derived ONCE in `false_sharing::finalize_false_sharing` at the
    /// end of `check_module` — consumers read `TypedModule::cross_thread_padded_shapes`,
    /// never this field.
    cross_thread_shapes: HashMap<String, SourceSpan>,

    /// v0.3-M4 Phase 4: the finalized padded-shape set (`finalize_false_sharing` output),
    /// moved into `TypedModule::cross_thread_padded_shapes` when the pass completes.
    padded_shapes: HashSet<String>,
    /// v0.3-M7 Phase 6: per-function back-edge poll-yield admission verdicts —
    /// moved into `TypedModule::back_edge_yield_admitted` at the end of `check`.
    back_edge_yield_admitted: std::collections::HashSet<String>,
    /// v0.3-M7 FRAGO 024 (round 8): dedup guard for `background_spawn_call_form`'s
    /// union-narrowed-receiver diagnostic (FRAGO 026). That helper is now called
    /// from MULTIPLE sites for the SAME spawn (the Stmt::Expr / handle-form
    /// pre-recording loops, AND the generic `Expr::Background` arm's structural
    /// admission backstop below) — without this guard the same diagnostic would be
    /// pushed twice for one spawn. Keyed by the receiver's span; the function's
    /// other return paths are pure (no side effect) and need no dedup.
    bg_union_narrowed_diag_spans: HashSet<(usize, usize)>,
    /// v0.3-M9 C4: every binding declaration and identifier use, with the unique codegen name of
    /// each declaration (`crate::binding_names`). Recorded by `declare_binding` /
    /// `note_binding_use`; carried on `TypedModule::binding_names`.
    binding_names: crate::binding_names::BindingNameRecorder,
    /// v0.3-M9 C5a: the persisted transfer record, filled at the same events that update the
    /// live scope (`declare_binding`, `binding_event_origin`, the store and return sites,
    /// `consume_binding`). Carried on `TypedModule::transfers`.
    transfers: crate::transfer_record::TransferRecorder,
    /// v0.3-M9 C5: the release plan under construction: exit edges and move sites, recorded at
    /// the points that hold the facts (`record_exit`, `consume_binding`, `check_assign`).
    release: crate::release_plan::ReleaseRecorder,
    /// Gives made while inside a loop body, in order, so the loop can check at its end that no
    /// give reached a binding the NEXT pass reads again (`check_loop_carried_gives`).
    loop_gives: Vec<LoopGive>,
    /// Frame index of the body of each enclosing loop, outermost first.
    loop_body_frames: Vec<usize>,
    /// For each compound statement (`if`, `match`, `while`, `for`) being checked, the statements
    /// that follow it in its own block, outermost first. With the statements that follow the
    /// current one inside the innermost block, they are everything that runs after the current
    /// statement before the function ends: the ONE answer "is this read later?" asks
    /// (`Checker::class_used_after`).
    enclosing_remaining: Vec<Vec<Stmt>>,
    /// The literals whose parts were already handed over (`hand_literal_parts_over`), by span: a
    /// literal inferred twice hands its parts over once.
    stored_literals: HashSet<(usize, usize)>,
    /// The reads already reported as a read of a consumed binding, by span
    /// (`report_consumed_read`): a sink reports a consumed argument unless its read was reported
    /// here, which is how an operand consumed by a LATER operand of the same statement is caught.
    reported_consumed_reads: HashSet<(usize, usize)>,
}

impl<'b> Checker<'b> {
    fn check_module(&mut self, module: &Module) {
        // `main` existence and signature are validated in `collect_signatures`.
        // Body checking just iterates all functions with the signature table available.
        // P3b: verify follows contracts after both tables are available.
        self.check_follows_contracts();
        for item in &module.items {
            match item {
                Item::Function(f) => self.check_function(f),
                Item::ShapeDecl(s) => {
                    // Walk the shape declaration to record imported names that are used
                    // only in structural positions (field types, extends parent). The
                    // check pass never enters ShapeDecl bodies — shapes are pre-resolved
                    // in shapes.rs — so without this walk those imports were invisible
                    // to referenced_names and incorrectly flagged as unused.
                    //
                    // `follows` contract names are recorded in check_follows_contracts
                    // (the single chokepoint for shapes that have contracts). `extends`
                    // is handled here because check_follows_contracts only visits shapes
                    // with non-empty follows lists.
                    if let Some((parent_name, _)) = &s.extends {
                        self.referenced_names.insert(parent_name.clone());
                    }
                    // Collect type-param names so the walker can skip them. A field
                    // typed `T` in `shape Box<T> { value: T }` is a local placeholder,
                    // not an imported name — walking it with ast_type_to_type would emit
                    // a spurious "T is not a known type" diagnostic. The diagnostic-free
                    // walker skips these names while still tracking concrete imported
                    // types used alongside type params (e.g. `meta: ImportedMeta`).
                    let type_params: HashSet<String> =
                        s.generics.iter().map(|g| g.name.clone()).collect();
                    for field in &s.fields {
                        self.check_shape_field_type(&s.name, &field.name, &field.ty);
                        self.collect_referenced_names_in_ast_type(&field.ty, &type_params);
                        // A hidden field with a default had its type checked, map keys
                        // included, by `check_hidden_field_defaults` below.
                        if !(field.is_hidden && field.default.is_some()) {
                            self.check_map_keys_in_ast_type(&field.ty);
                        }
                    }
                    self.check_hidden_field_defaults(s, &type_params);
                    // Union type alias RHS: `shape PghEvent = SouthSideEvent | StripeDistrictEvent`.
                    // alias_ty is the raw AstType (Union) written in source. Because the check
                    // pass never enters ShapeDecl bodies, these member names are otherwise
                    // invisible to referenced_names — the same gap the field-type walk above
                    // closes for regular shape fields.
                    if let Some(alias) = &s.alias_ty {
                        self.collect_referenced_names_in_ast_type(alias, &type_params);
                        self.check_map_keys_in_ast_type(alias);
                    }
                }
                // M6: options declarations are validated and registered by collect_options()
                // which runs before check_module. Nothing to do here.
                Item::OptionsDecl(_) => {}
                Item::ConstDecl(c) => {
                    // Walk the const declaration's type annotation and initializer so
                    // that imports referenced only in module-level const positions are
                    // recorded in referenced_names. Phase 0 tracks reference presence
                    // only — full type-checking of const bodies is out of scope here
                    // (infer_expr emits diagnostics and is reserved for function bodies).
                    // The diagnostic-free walkers below emit zero diagnostics; they only
                    // insert names into referenced_names so the unused-import pass does
                    // not false-positive on a genuinely-used import.
                    let no_type_params: HashSet<String> = HashSet::new();
                    if let Some(ty) = &c.ty {
                        self.collect_referenced_names_in_ast_type(ty, &no_type_params);
                    }
                    self.collect_referenced_names_in_expr(&c.value);
                }
                // M8: import/export declarations — validated by collect_exports/imports
                // which runs before check_module. Function-body typeck is unaffected.
                Item::ImportDecl(_) | Item::ReExport(_) => {}
            }
        }
        lint_repeated_inline_shapes(module, &mut self.diags);

        // v0.3-M4 Phase 4: partition the recorded cross-thread shape set into
        // padded-vs-declined — the ONE derivation every consumer threads (codegen
        // layout, frame sizing, and the decline lint all read this result). Gated
        // inside `finalize_false_sharing`: kernel mode and `--no-auto-parallel`
        // both yield the empty set and no lint.
        let outcome = crate::false_sharing::finalize_false_sharing(
            &self.cross_thread_shapes,
            module,
            self.shape_table,
            self.kernel_mode,
        );
        self.padded_shapes = outcome.padded;
        for diag in outcome.lints {
            self.diags.push(diag);
        }
    }

    fn check_function(&mut self, f: &FunctionDecl) {
        if f.return_type == AstType::Error || body_has_error_node(&f.body.stmts) {
            return;
        }

        for param in &f.params {
            self.check_inline_shape_fields(&param.ty);
        }
        self.check_inline_shape_fields(&f.return_type);
        if !f.generics.is_empty() {
            self.check_generic_function_body(f);
            return;
        }

        self.binding_names.begin_function(&f.span);
        self.transfers.begin_function(&f.name);
        self.release.begin_function(&f.name, &f.body.span);

        // ast_type_to_type resolves ErrorCapable → ErrorsCapable { inner } already.
        let ret_ty = self.ast_type_to_type_in_signature(&f.return_type);
        self.current_fn_ret = ret_ty.clone();
        self.current_fn_name = f.name.clone();
        self.check_exported_fixed_lengths(f);

        // M7 P3a: track whether the current function is errors-capable.
        self.current_fn_errors_capable = f.errors_capable;
        self.errors_success_narrowed.clear();
        self.errors_consumed.clear();
        self.errors_failed_true_branch.clear();
        // Track whether the caller transitively suspends (analysis result). The can't-infer
        // diagnostic gates on this: a function that independently reaches a suspension point
        // (intra-unit `sleep`) AND makes an unanalyzable boundary call gets the error.
        // Functions that do NOT independently suspend treat the boundary call as a
        // non-suspending leaf — the M2 under-approximation per design/no-function-coloring.md:75.
        self.current_fn_suspends = self
            .sig_table
            .fns
            .get(&f.name)
            .map(|s| s.suspends)
            .unwrap_or(false);

        self.current_fn_reassigned_names.clear();
        collect_reassigned_names(&f.body.stmts, &mut self.current_fn_reassigned_names);

        self.scope.push();

        // v0.3-M4 conduit-origin discipline: seed this function's derivable-conduit set from
        // its channel-typed params — the SAME seeding the may-block resolver performs
        // (`fn_contains_conduit_suspension`), via the shared `ast_type_is_channel`.
        self.derivable_conduits.clear();
        for param in &f.params {
            if crate::may_block::ast_type_is_channel(&param.ty) {
                self.derivable_conduits.insert(param.name.clone());
            }
        }

        // Register parameters. If the first param is named `self` and has a Shape type,
        // record the enclosing shape for hidden-field visibility and Self resolution.
        self.current_shape = None;
        for (i, param) in f.params.iter().enumerate() {
            let declared_ty = self.ast_type_to_type_in_signature(&param.ty);
            let param_ty = self.parameter_type_from_signature(&f.name, i, declared_ty);
            if i == 0 && param.name == "self" {
                if let Type::Shape { name } = &param_ty {
                    self.current_shape = Some(name.clone());
                }
            }
            let alias_class = self.scope.new_class();
            self.declare_binding(
                param.name.clone(),
                ScopeEntry {
                    ty: param_ty,
                    is_const: false,
                    is_param: true,
                    param_ownership: param.ownership.clone(),
                    is_loop_var: false,
                    consumed: None,
                    consumed_on_every_path: false,
                    origin: Origin::Param(param.ownership.clone()),
                    alias_class,
                    defined_at: param.name_span.clone(),
                },
            );
        }

        // Option-B deferral checks: emit clean teaching errors for wait patterns
        // that require the M3 coroutine-locals transform rather than silently
        // no-oping (loop case) or crashing the backend (local-crossing case).
        //
        // Both checks apply whenever the function contains ANY suspension point —
        // explicit (`wait expr` tokens) OR inferred (a bare call to a suspending
        // function, which M2 codegen also lowers as a state-machine step).
        // Without the inferred-suspension arm, a local that crosses a bare
        // `sleeper()` call (no `wait` keyword) slips past typeck and reaches LLVM
        // codegen where the composed frame doesn't back it → SSA dominance failure.
        let has_explicit_waits = block_contains_wait(&f.body);
        let is_suspending_fn = self.current_fn_suspends;

        // Build the suspending-function set once; reused by checks 2 and 3.
        // Contains all user-defined functions whose `suspends` flag is set by the
        // Phase-6 may-block fixpoint. `is_suspending_call` also folds in the base
        // suspension intrinsics (`sleep` etc., via `is_base_suspension_intrinsic`) which
        // are not in sig_table.
        let suspending_fns: std::collections::HashSet<&str> = if is_suspending_fn {
            self.sig_table
                .fns
                .iter()
                .filter_map(|(n, s)| if s.suspends { Some(n.as_str()) } else { None })
                .collect()
        } else {
            std::collections::HashSet::new()
        };

        // `wait` inside `for`/`while`/`match` is a supported, safe position.
        // Frame-backed loop state carries the loop counter and loop-carried locals across
        // each suspension (one ynz_alloc per task tree, sequential iterations), so no
        // positional guard is needed for loop-body waits. Only the checks below (wide-value
        // return; array-shape-runtime-field) remain active.

        // Check WideValueSuspendingReturn: a suspending function whose return type is a
        // wide-inner value that the SM return path cannot correctly handle without a dedicated
        // frame staging slot.
        //
        // Two classes remain rejected:
        //   • `-> Shape errors`   — EC success path stores a shape pointer that points into
        //                           the resume fn's stack frame; staging at FRAME_OFFSET_LOCALS_START
        //                           (offset 32) clobbers child sub-frames. Needs variable-size
        //                           staging (shape size varies) and is also entangled with the
        //                           pre-existing non-suspending shape-return base bug.
        //   • `-> Shape`          — Bare shape return stages bytes at FRAME_OFFSET_LOCALS_START+0
        //                           (offset 32), which is where child sub-frames begin. Writing
        //                           there clobbers the child frame → SIGSEGV at resume.
        //
        // `-> number errors` (decimal128 EC) is NOT rejected: its 16-byte staging slot is
        // allocated at a fixed offset in the composed frame (after own-local slots, before
        // child sub-frames) by build_frame_layouts. The slot lives inside the single composed
        // frame allocation — alloc=1/free=1 invariant preserved.
        //
        // The guard must NOT reject:
        //   `-> number errors`, `-> int errors`, `-> float`, `-> number`, `-> bool`,
        //   `-> string`, `-> array`, `-> map` from suspending functions — all verified clean.
        //
        // Scoped to RETURN TYPE only. Shapes as CROSSING LOCALS still work correctly
        // (frame-embedded via the crossing-local slot machinery, not the return-slot path).
        if !self.kernel_mode && is_suspending_fn {
            let is_wide_return = match &ret_ty {
                // `-> Shape` bare: crashing staging at child-sub-frame region.
                Type::Shape { .. } => true,
                // `-> Shape errors` (shape pointer into stack frame, variable-size staging).
                // `-> number errors` is explicitly NOT rejected — it has a correct implementation.
                Type::ErrorsCapable { inner } => {
                    matches!(inner.as_ref(), Type::Shape { .. })
                }
                _ => false,
            };
            if is_wide_return {
                let (what_instead, type_label) = match &ret_ty {
                    Type::Shape { .. } => {
                        let rendered = type_name(&ret_ty);
                        (
                            format!(
                                "Return the shape's fields individually as primitives, or \
                                 bind `{rendered}` to a crossing local and return a primitive derived from it."
                            ),
                            format!("`{rendered}`"),
                        )
                    }
                    Type::ErrorsCapable { inner } => match inner.as_ref() {
                        Type::Shape { .. } => {
                            let rendered = type_name(inner.as_ref());
                            (
                                "Return the shape's fields individually (e.g. `-> Int errors`), \
                                 or compute a primitive result inside the function and return that."
                                    .to_string(),
                                format!("`{rendered} errors`"),
                            )
                        }
                        _ => ("".to_string(), "this type".to_string()),
                    },
                    _ => ("".to_string(), "this type".to_string()),
                };
                self.diags.push(Diagnostic::error(
                    f.span.clone(),
                    format!("A suspending function cannot yet return {type_label} by value."),
                    what_instead,
                    "Returning a shape value from a suspended function needs a variable-size \
                     frame staging slot entangled with the shape-return base fix — that work is \
                     deferred. See design/concurrency.md 'WideValueSuspendingReturn'.",
                ));
            }
        }

        // Check 3: suspending call in a sub-expression position.
        //
        // The codegen compiles each suspending call as its own state-machine step. The
        // three supported direct-statement forms are: `foo()`, `let x = foo()`, and
        // `return foo()` (with or without `wait`). Any suspending call nested deeper —
        // as an operand of `+`/`-`/etc., inside an interpolation `${...}`, as an `if`
        // condition, as an argument to another call, etc. — falls through the codegen
        // switcher to a wrapper path that panics at runtime ("Cannot start a runtime
        // from within a runtime"). Catching it here (typeck) prevents the runtime abort.
        //
        // This guard is permanent (not a temporary M2 limitation): step-by-step style —
        // one operation per line with a named variable — is Yinz's deliberate design
        // (Golden Rule 9). Keeping each suspending call on its own statement also means
        // M3b's auto-parallelization of independent statements works naturally: two
        // `let a = wait fa()` / `let b = wait fb()` lines get parallelized automatically.
        self.check_stmts(&f.body.stmts);
        self.finish_function_returns(f, &ret_ty);
        self.record_exit(
            EdgeKind::BlockEnd,
            &f.body.span,
            f.body.span.end,
            Vec::new(),
        );
        self.scope.pop();

        // The release owners in the user's names, for the suspension guards below: the same
        // owners (and so the same crossing set) codegen's frame layout reads.
        let release_reads = self.release.end_function(&self.transfers.current_facts());

        // Check 3 runs AFTER check_stmts (v0.3-M6 P1-1 site 9 reorder, mirroring checks
        // 1a–1c below): the UFCS arm of the sub-expression walker reads receiver types
        // from `self.expr_types`, which check_stmts populates.
        if !self.kernel_mode && is_suspending_fn {
            let violations = suspending_calls_in_subexpr_position(
                &f.body.stmts,
                &suspending_fns,
                &self.expr_types,
            );
            for (span, callee_name) in violations {
                self.diags.push(Diagnostic::error(
                    span,
                    format!("`{callee_name}` is a suspending call inside a larger expression."),
                    format!(
                        "Give it its own line: `let result = {callee_name}(...)`, \
                         then use `result` in the expression."
                    ),
                    "Yinz compiles each suspending call as its own state-machine step, \
                     and the step-by-step style (one operation per line with a named \
                     variable) is the language's preferred form — it keeps code readable \
                     and enables the compiler to auto-parallelize independent statements.",
                ));
            }
        }

        // Checks 1a–1c (run after check_stmts so expr_types is populated — needed for
        // type lookups on identifiers in the for-loop iterator position):

        // Check 1a (StoredRangeWithWait): `let r = range(0,3); for (i in r) { wait }`.
        // The SM range arm in codegen calls `extract_range_bounds(iter)` which requires the
        // iter to be a literal `range(...)` call. A stored range variable reaches a different
        // code path that cannot yet recover the bounds from the frame-backed alloca. Emit a
        // WHAT/WHAT-INSTEAD/WHY error rather than letting codegen ICE.
        // See design/concurrency.md 'StoredRangeWithWait' and registry/features.toml.
        if !self.kernel_mode && has_explicit_waits {
            if let Some(span) = find_stored_range_wait_in_for(&f.body.stmts, &self.expr_types) {
                self.diags.push(Diagnostic::error(
                    span,
                    "a stored range variable cannot yet be the iterator of a `for` loop \
                     that contains a `wait`.",
                    "Inline the range directly in the loop: \
                     `for (i in range(0, n)) { ... }`. \
                     If `n` is a crossing local, it is already frame-backed and the inline \
                     form works without any extra changes.",
                    "The state-machine codegen re-evaluates the iterator expression at each \
                     loop header to reload the range bounds. For a stored range variable the \
                     bounds would need to be read from the range's frame-backed alloca, which \
                     is not yet implemented. See design/concurrency.md 'StoredRangeWithWait'.",
                ));
            }
        }

        // Check 1b (FixedArrayIterWithWait): `for (x in fixed<T>) { wait }`.
        // fixed<T> arrays are stack-allocated in the current resume-function's stack frame.
        // When a `wait` suspends and the resume function returns, the stack frame is freed.
        // The next resume reads the array pointer from the frame slot — a dangling address.
        // See design/concurrency.md 'FixedArrayIterWithWait' and registry/features.toml.
        if !self.kernel_mode && has_explicit_waits {
            if let Some(span) = find_fixed_array_iter_wait_in_for(&f.body.stmts, &self.expr_types) {
                self.diags.push(Diagnostic::error(
                    span,
                    "a `Fixed<T>` array cannot be the iterator of a `for` loop that contains a \
                     `wait`.",
                    "Use `Array<T>` instead: `let items: Array<T> = [...]`. An `Array<T>` is \
                     heap-allocated so its pointer survives suspension.",
                    "The elements of `Fixed<T>` live on the current resume-function's stack. \
                     When a `wait` suspends and the function returns to the scheduler, that stack \
                     frame is freed. On the next resume the element pointer is stale, producing \
                     undefined behavior. See design/concurrency.md 'FixedArrayIterWithWait'.",
                ));
            }
        }

        // Check 1c (ExpressionIterWithWait): `for (x in makeArray()) { wait }`.
        // A call-expression iterator is re-evaluated by the SM codegen on every loop header
        // visit — once for count check, once for element load. For expressions with side
        // effects, this evaluates N+1 times and breaks the one-alloc-per-task invariant.
        // See design/concurrency.md 'ExpressionIterWithWait' and registry/features.toml.
        if !self.kernel_mode && has_explicit_waits {
            if let Some(span) = find_expr_iter_wait_in_for(&f.body.stmts) {
                self.diags.push(Diagnostic::error(
                    span,
                    "a call-expression iterator cannot yet be used in a `for` loop that \
                     contains a `wait`.",
                    "Bind the collection to a variable first: \
                     `let items = makeArray()` then `for (x in items) { ... }`. \
                     The `items` variable will be frame-backed and survive `wait` correctly.",
                    "The state-machine codegen re-evaluates the iterator expression at each \
                     loop header, which would call the function once per iteration instead of \
                     once total. Binding the collection first ensures it is evaluated exactly \
                     once and the resulting pointer is stored in a stable frame slot. \
                     See design/concurrency.md 'ExpressionIterWithWait'.",
                ));
            }
        }

        // Check 2 (run after check_stmts so expr_types is populated):
        // A crossing local whose shape has a nested-shape field cannot yet cross a `wait`.
        // Shapes with only primitive / heap-stable fields (int, bool, float, number, string,
        // array, map) are frame-embedded inline and work correctly. Shapes with a nested-shape
        // field store an opaque pointer to a stack-allocated struct in their LLVM layout; that
        // pointer becomes invalid after the resume function returns and resumes.
        // Full recursive aggregate frame-embedding ships in a later milestone.
        // v0.3-M7 Phase 6: back-edge poll-yield admission — the ONE producer of the
        // verdict every downstream consumer (codegen routing / counting / crossing
        // collection) reads via `TypedModule::back_edge_yield_admitted`. Runs after
        // check_stmts (expr_types populated) exactly like Check 2 below. `is_sm` is
        // `is_suspending_fn` ALONE (the may-block fixpoint verdict): codegen SM-lowers
        // exactly the suspend-set members, and a function whose only wait is a no-op
        // wait-on-non-may-block never becomes a state machine.
        if back_edge_yield_admission(
            f,
            &ret_ty,
            is_suspending_fn,
            &suspending_fns,
            self.shape_table,
            &self.union_aliases,
            &self.expr_types,
            self.kernel_mode,
            &release_reads,
        ) {
            self.back_edge_yield_admitted.insert(f.name.clone());
        }

        if !self.kernel_mode && (has_explicit_waits || is_suspending_fn) {
            let param_names_ref: Vec<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
            // Provenance-aware call (v0.3-M6 Phase 1c): Check 2/2b need to know which
            // crossing names are arg-escape-only (handled by bind-time heap-cell
            // promotion) vs lexically crossing (read-after-wait — still rejected for
            // maybe/union). Same ONE producer as codegen's frame layout; only the
            // provenance is consumed in addition (authoritative-derivation.md).
            let CrossingNames {
                names: crossings,
                arg_escape_only,
                release_only,
            } = crossing_local_names_with_provenance(
                &f.body.stmts,
                &param_names_ref,
                &suspending_fns,
                &std::collections::HashSet::new(),
                &self.expr_types,
                // Checks 2/2b/2c grade the BASELINE crossing set (back_edge_yield =
                // false) even for Phase-6-admitted functions — a deliberate, recorded
                // choice: admission (back_edge_yield_admission) only ever GRANTS when
                // the widened set adds zero guard-firing names, so the diagnostics are
                // provably identical either way, and keeping the checks on the baseline
                // set means an admission-logic bug can never surface as a novel
                // user-facing compile error (it stays codegen-internal, caught by the
                // RED fixture set instead).
                false,
                // A release is a read at its edge: the owners cross where it does.
                &release_reads,
            );
            for crossing_name in &crossings {
                if release_only.contains(crossing_name.as_str()) {
                    continue;
                }
                // v0.3-M6 Phase 1c step 3c (FRAGO 014 ITEM 2): a union-ANNOTATED local
                // whose ONLY crossing provenance is arg-escape is held in a frame region of its
                // own (the union slot, payload inline; `crossing_local_slot_count` in codegen) —
                // no shape is frame-embedded, so the nested-shape
                // limitation this check guards cannot apply. Its RHS resolves to the
                // CONCRETE variant shape (`let fig: Figure = s` types as `Square`),
                // which is exactly why this check would otherwise fire on it.
                // Membership is the SPAN rule (`crossing_local_names_with_provenance`):
                // a name is `arg_escape_only` when EVERY crossing span the one lexical
                // scan recorded for it is an argument position the arg-escape collector
                // qualified. So a lexical crossing DOES land in `arg_escape_only` when
                // its span is such an argument position — that is the two collectors
                // describing one event, and it is the case bind-time promotion covers.
                // What still disqualifies a name is a crossing read anywhere ELSE: one
                // post-wait read at a non-argument span puts it back under this check,
                // because promotion does not make the parent's own reload safe.
                // Mirrored in `suspension_guards_fire_for_fn` (the M3d decline probe —
                // both touch points or the verdicts drift).
                // A nested-shape variant payload is safe under this flat one-level ABI-size
                // memcpy: since v0.3-M5 P2, `store_field` (emit.rs ~20154) heap-cells EVERY
                // shape-typed field store, so a nested-shape field is already a pointer to a
                // counted HEAP cell (not a stack sub-struct) at construction time — there is
                // no stack sub-struct left for the one-level promotion to miss (v0.3-M6 Phase
                // 1c verification probe; refutes a stale pre-M5 code-review premise that
                // assumed inline stack sub-structs).
                if arg_escape_only.contains(crossing_name.as_str()) {
                    let ann_is_union =
                        find_let_annotation_type_in_stmts(&f.body.stmts, crossing_name.as_str())
                            .and_then(|ast_ty| self.resolve_type_for_guard(&ast_ty))
                            .is_some_and(|ty| matches!(ty, Type::Union { .. }));
                    if ann_is_union {
                        continue;
                    }
                }
                // Look up the typeck-resolved type now that expr_types is populated.
                // For let-defined crossing locals, find_crossing_local_typeck_type_in_map
                // returns the RHS expression type. For for-loop vars (no Stmt::Let),
                // it returns None — use find_for_loop_var_type_in_stmts as the fallback
                // so the nested-shape check covers both positions.
                let resolved_ty = find_crossing_local_typeck_type_in_map(
                    &f.body.stmts,
                    crossing_name.as_str(),
                    &self.expr_types,
                )
                .or_else(|| {
                    find_for_loop_var_type_in_stmts(
                        &f.body.stmts,
                        crossing_name.as_str(),
                        &self.expr_types,
                    )
                });
                if let Some(Type::Shape {
                    name: ref shape_name,
                }) = resolved_ty
                {
                    let has_nested_shape = self
                        .shape_table
                        .shapes
                        .get(shape_name.as_str())
                        .is_some_and(|def| {
                            def.fields
                                .iter()
                                .any(|field| matches!(&field.ty, Type::Shape { .. }))
                        });
                    if has_nested_shape {
                        let span = find_crossing_local_span(&f.body.stmts, crossing_name.as_str())
                            .unwrap_or_else(|| f.span.clone());
                        self.diags.push(Diagnostic::error(
                            span,
                            format!(
                                "`{crossing_name}` is a `{shape_name}` value that crosses a \
                                 `wait` — but `{shape_name}` has a nested-shape field, which \
                                 cannot be frame-embedded yet."
                            ),
                            format!(
                                "Restructure `{shape_name}` so all its fields are primitive \
                                 types (int, bool, Float, Number, string), or flatten the \
                                 nested shape's fields into `{shape_name}` directly."
                            ),
                            "Shapes with nested-shape fields store an internal pointer to a \
                             stack buffer. That pointer becomes invalid after a `wait` suspends \
                             and resumes the function. Full recursive aggregate frame-embedding \
                             ships in a later milestone.",
                        ));
                    }
                }
            }

            // Check 2b (UnsupportedCrossingLocalType): a crossing local whose type cannot
            // yet be correctly frame-backed cannot cross a `wait`.
            //
            // The frame-slot classifier in codegen handles: int, bool, float, number,
            // string, array, map, Shape, ErrorsCapable. Types not in this list either fall
            // into the generic pointer flush/reload path (which calls `ptr_to_int` on the
            // alloca pointer) or have no scalar frame representation at all.
            //
            // Blocked categories and why:
            //   - `union` / `maybe<T>` / `dynamic Contract`: alloca points to a {tag,payload}
            //     struct on the RESUME FUNCTION'S STACK, which is destroyed between suspension
            //     and resume. Reloading the stored address after resume produces UB.
            //   - `fixed<T>` (let binding): fixed arrays are stack-allocated allocas in the
            //     resume function's stack frame. The same dangling-pointer hazard applies.
            //     (For-loop iteration over fixed<T> is caught separately by FixedArrayIterWithWait.)
            //   - MapEntry (for-loop var over a map): map entry vars are NOT in crossing_names
            //     (they are rebound fresh on each body-bb entry). Accessing entry.key/entry.value
            //     after a wait is caught separately by Check 2c (MapEntryFieldAfterWait).
            //
            // We check BOTH the RHS expression type (from expr_types, after check_stmts)
            // AND the resolved annotation type (from the AST `ty` field + union-alias lookup).
            // The annotation type catches union-alias annotations like `let fig: Figure = c`
            // where the RHS resolves to the concrete variant type (e.g. `Circle`), not the
            // union alias type (`Figure`). For for-loop vars (no Stmt::Let annotation), we
            // additionally check the iterator's element type via find_for_loop_var_type_in_stmts.
            // Any unsupported type in any source triggers the guard.
            for crossing_name in &crossings {
                // RHS expression type (catches let-binding inferred types).
                let rhs_ty = find_crossing_local_typeck_type_in_map(
                    &f.body.stmts,
                    crossing_name.as_str(),
                    &self.expr_types,
                );
                // A local that crosses only through its release is not read after a `wait`: nothing
                // here would be rejected for it (`CrossingNames::release_only`). The exception is a
                // received `fixed` result whose items own heap (`is_errors_of_fixed_with_heap_items`): its release
                // walks cells that sit in the resume function's stack, so the release itself reads a
                // dead frame.
                if release_only.contains(crossing_name.as_str())
                    && !rhs_ty
                        .as_ref()
                        .is_some_and(is_errors_of_fixed_with_heap_items)
                {
                    continue;
                }
                // Annotation type, resolved through union aliases (catches explicit annotations).
                let ann_ty =
                    find_let_annotation_type_in_stmts(&f.body.stmts, crossing_name.as_str())
                        .and_then(|ast_ty| self.resolve_type_for_guard(&ast_ty));
                // For-loop variable type: for vars bound by `for (x in iter)`, there is no
                // Stmt::Let so neither rhs_ty nor ann_ty is populated. Derive the element type
                // from the iterator expression via the for-loop scanner.
                let for_var_ty = find_for_loop_var_type_in_stmts(
                    &f.body.stmts,
                    crossing_name.as_str(),
                    &self.expr_types,
                );
                // Pick the first unsupported type from any source — prefer annotation over RHS
                // (it encodes the programmer's intent more precisely for union-aliased vars).
                let effective_ty = [&ann_ty, &rhs_ty, &for_var_ty]
                    .iter()
                    .find_map(|opt| {
                        opt.as_ref().filter(|ty| {
                            matches!(
                                ty,
                                Type::Union { .. }
                                    | Type::Maybe { .. }
                                    | Type::Dynamic { .. }
                                    | Type::BuiltinFixed { .. }
                                    | Type::Range { .. }
                            ) || is_errors_maybe_of_envelope_union(ty)
                                || is_errors_of_fixed(ty)
                        })
                    })
                    .cloned();
                // v0.3-M6 Phase 1c (FRAGOs 013/014): a `maybe` or `union` local whose
                // ONLY crossing provenance is the arg-escape collector is legal — codegen
                // promotes a `maybe` to a counted heap cell at bind time (`maybe_to_heap_cell`) and
                // keeps a `union` in a frame region of its own (`flush_crossing_union`), so the pointer the
                // callee holds across its own suspension targets surviving heap, not the
                // dead resume-fn stack. Membership is the SPAN rule, not collector
                // order (`crossing_local_names_with_provenance`): every crossing span the
                // lexical scan recorded for the name must be an argument position the
                // arg-escape collector qualified. A lexical crossing sitting exactly on
                // such an argument position therefore DOES qualify — the two collectors
                // are describing one event — while a crossing read at any other span
                // disqualifies the name and it stays rejected here, because the promotion
                // does not make the parent's own post-wait reload safe. The union skip keys on
                // the ANNOTATION resolving to Union (step 3c): codegen wraps the value in the union
                // envelope and `store_binding` promotes it, while typeck types the RHS as the
                // concrete variant shape.
                if arg_escape_only.contains(crossing_name.as_str())
                    && (matches!(effective_ty, Some(Type::Maybe { .. }))
                        || matches!(ann_ty, Some(Type::Union { .. })))
                {
                    continue;
                }
                if let Some(ty) = effective_ty {
                    let ty_display = type_name(&ty);
                    let (what_instead, why) = match &ty {
                        Type::BuiltinFixed { .. } => (
                            format!(
                                "Declare `{crossing_name}` as `Array<T>` instead of `Fixed<T>`. \
                                 An `Array<T>` is heap-allocated so its pointer survives suspension."
                            ),
                            "Fixed<T> arrays are stack-allocated in the resume function's stack \
                             frame. When a `wait` suspends the function and the resume function \
                             returns to the scheduler, that stack frame is freed. On the next \
                             resume, the crossing-local frame slot holds a dangling pointer to the \
                             old stack-allocated array — reading it is undefined behavior. \
                             See design/concurrency.md 'UnsupportedCrossingLocalType'.",
                        ),
                        Type::Range { .. } => (
                            format!(
                                "Inline the range directly in the `for` loop: \
                                 `for ({crossing_name} in range(...))` instead of binding it to \
                                 a `let` first. An inline range expression is reconstructed on \
                                 each resume; a stored range is a stack-allocated value whose \
                                 pointer dangles after suspension. \
                                 See design/concurrency.md 'UnsupportedCrossingLocalType'."
                            ),
                            "A range value is stack-allocated by the codegen; when a `wait` \
                             suspends the function the stack frame is freed, and the crossing-local \
                             frame slot holds a dangling pointer on the next resume. Iterating \
                             that dangling range produces zero iterations (silent wrong output). \
                             See design/concurrency.md 'UnsupportedCrossingLocalType'.",
                        ),
                        Type::ErrorsCapable { inner }
                            if matches!(inner.as_ref(), Type::BuiltinFixed { .. }) =>
                        (
                            format!(
                                "Read what you need from `{crossing_name}` and finish with it \
                                 before the `wait`: move the `wait` before the `receive()` that \
                                 binds it, or bind the result where no later `wait` follows."
                            ),
                            "A `Fixed` list a task returns is received into the stack of the \
                             function that received it, and no frame region holds those cells \
                             across a `wait`. When the `wait` suspends the function its stack frame \
                             is freed, so releasing the list afterwards would read a dead frame. \
                             See design/concurrency.md 'UnsupportedCrossingLocalType'.",
                        ),
                        Type::ErrorsCapable { .. } => (
                            format!(
                                "Handle the `errors` result and unwrap the `Maybe` before the \
                                 `wait` (for example `let value = {crossing_name}.or(none)`), and \
                                 carry only the plain values you need after the suspension."
                            ),
                            "The `Maybe` inside an `errors` result views a union slot on the \
                             stack of the function that bound it, and no frame region holds that \
                             slot across a `wait`. When the `wait` suspends the function its stack \
                             frame is freed, so a read after the `wait` would see a dead slot and \
                             quietly report `none` instead of the value. \
                             See design/concurrency.md 'UnsupportedCrossingLocalType'.",
                        ),
                        _ => (
                            format!(
                                "Extract the inner value before the `wait`, or restructure so \
                                 `{crossing_name}` is not needed after the suspension."
                            ),
                            "The frame-slot save/restore for `union`, `Maybe`, and `dynamic` \
                             values is not yet implemented — without it the value would be read \
                             from a stack address that no longer exists after the function resumes. \
                             See design/concurrency.md 'UnsupportedCrossingLocalType'.",
                        ),
                    };
                    let span = find_crossing_local_span(&f.body.stmts, crossing_name.as_str())
                        .unwrap_or_else(|| f.span.clone());
                    self.diags.push(Diagnostic::error(
                        span,
                        format!("a `{ty_display}` value cannot yet cross a `wait`."),
                        what_instead,
                        why,
                    ));
                }
            }

            // Check 2c (MapEntryFieldAfterWait): a `for (entry in map)` loop whose body
            // contains a `wait` and reads `entry.key` or `entry.value` AFTER the wait.
            //
            // The SM map codegen creates a fresh {key, value} entry struct on each body-bb
            // entry from ynz_map_iter_get. When a wait suspends the resume function, the
            // struct alloca lives on the resume function's stack — which is freed when the
            // function returns. On the next resume call, reading entry.key or entry.value
            // through the old stack alloca is a dangling-pointer read (SIGSEGV).
            //
            // The entry loop variable is intentionally NOT added to crossing_names for map
            // loops (it is re-bound fresh on each body-bb entry and needs no frame slot).
            // This guard catches the case where the programmer tries to use entry.* after
            // a wait, which is the only dangerous pattern.
            if let Some(span) = find_map_entry_field_after_wait(&f.body.stmts, &self.expr_types) {
                self.diags.push(Diagnostic::error(
                    span,
                    "a map entry field (`entry.key` or `entry.value`) cannot be read after a \
                     `wait` inside a `for (entry in map)` loop.",
                    "Read `entry.key` and `entry.value` before the `wait` and bind them to \
                     separate `let` bindings — e.g. `let k = entry.key; let v = entry.value` — \
                     then use `k` and `v` after the `wait`. An outer accumulator that does not \
                     read entry fields can cross the `wait` freely.",
                    "A map-iteration loop variable is rebound from the runtime on each \
                     iteration. When a `wait` suspends the function, the entry's key-value data \
                     lives on the resume function's stack, which is freed on suspension. On the \
                     next resume, reading entry fields through the old stack address produces \
                     garbage or a crash. \
                     See design/concurrency.md 'map-entry-fields-after-wait'.",
                ));
            }

            // Check 2d (ArrayShapeRuntimeFieldWithWait) — LIFTED by v0.3-M5 Phase 3.
            // The interim guard rejected `array<Shape>` crossing locals with runtime-computed
            // element field values because elements were stored as pointers to stack allocas
            // that dangled after suspension. The M5 by-value ABI cut stores element bytes
            // inline in the heap buffer (stable owner across any suspension), so the entire
            // rejection class is obsolete. Acceptance coverage:
            // crates/ynz-driver/tests/integration.rs `m5_p3_array_shape_*_runs` tests.

            // Check 3 (shadow detection): a `let` that re-declares a crossing-local name
            // is ambiguous — the same name means two different values across a `wait`. Reject
            // it with a clean WHAT/WHAT-INSTEAD/WHY error.
            //
            // Codegen keys frame slots by NAME: one alloca per name, pre-created in sm_entry.
            // Two bindings with the same name around a suspension share ONE slot — the later
            // write clobbers the earlier value, producing a silent wrong answer. Rejecting is
            // the correct design: two bindings with the same name across a suspension is
            // confusing (Golden Rule 4) AND currently unrepresentable in the frame-slot layout.
            //
            // Two distinct collision shapes are caught here:
            //   (a) Nested shadow: outer `let x` before suspension + inner `let x` in a nested
            //       block (if/while/for/match body) — shadowing inside a nested scope means
            //       codegen generates two writes to the same name-keyed slot.
            //   (b) Top-level redeclaration: outer `let x` before suspension + another `let x`
            //       at the TOP LEVEL of the function body after the suspension — same slot,
            //       different values, guaranteed clobber at the assignment point.
            //
            // Only apply this check when the crossing local has a TOP-LEVEL outer `let`
            // declaration in the function body (one not nested inside any if/while/for/match).
            // An inner-only crossing local (declared solely inside a nested block) cannot be
            // shadowed by a later outer `let` with the same name — the outer `let` is not a
            // crossing local, so there is no alloca ambiguity.
            for crossing_name in &crossings {
                let name_str = crossing_name.as_str();
                if !outer_is_genuine_crossing_local(
                    &f.body.stmts,
                    name_str,
                    &suspending_fns,
                    &self.expr_types,
                ) {
                    // The outer `let target` either doesn't exist, appears after the first
                    // suspension, or has no reads/redeclarations after a top-level suspension
                    // attributable to the outer binding. Shadow detection must not fire — there
                    // is no outer crossing local to protect.
                    continue;
                }
                // Shape (a): nested shadow — inner `let name` inside a nested block.
                if find_shadow_in_stmts(&f.body.stmts, name_str) {
                    let span = find_crossing_local_span(&f.body.stmts, name_str)
                        .unwrap_or_else(|| f.span.clone());
                    self.diags.push(Diagnostic::error(
                        span,
                        format!(
                            "`{crossing_name}` is declared again inside a nested scope, but the \
                             outer `{crossing_name}` crosses a `wait`."
                        ),
                        format!(
                            "Rename the inner binding to something distinct (e.g., \
                             `let inner_{crossing_name} = ...`) so the two values are \
                             unambiguously named across the suspension boundary."
                        ),
                        "Across a `wait`, one name must mean one value. A shadowing `let` inside \
                         a nested scope creates a second binding with the same name — the compiler \
                         cannot tell which value should survive the suspension.",
                    ));
                }
                // Shape (b): top-level redeclaration after suspension — a second `let name`
                // at the top level of the function body, after a suspension point. Both the
                // pre-wait outer binding and the post-wait redeclaration share the same
                // name-keyed frame slot; the redeclaration clobbers the outer value.
                if has_top_level_let_after_suspension(
                    &f.body.stmts,
                    name_str,
                    &suspending_fns,
                    &self.expr_types,
                ) {
                    let span = find_crossing_local_span(&f.body.stmts, name_str)
                        .unwrap_or_else(|| f.span.clone());
                    self.diags.push(Diagnostic::error(
                        span,
                        format!(
                            "`{crossing_name}` is declared before a `wait` and then declared \
                             again at the top level after the `wait`."
                        ),
                        format!(
                            "Rename the second binding to something distinct (e.g., \
                             `let {crossing_name}_after = ...`) so the two values are \
                             unambiguously named across the suspension boundary."
                        ),
                        "Across a `wait`, one name must mean one value. Two top-level `let` \
                         declarations with the same name — one before and one after a `wait` — \
                         share the same frame slot. The second declaration overwrites the first, \
                         producing a silent wrong answer.",
                    ));
                }
            }

            // Check 3b (parameter-shadow detection): a `let` that re-declares a PARAMETER
            // name triggers the same alloca-collision as the let-vs-let case above — parameters
            // are frame-slotted at function entry, so their name occupies a slot from the
            // moment the function is entered. The frame-slot system keys slots by name; a
            // nested `let pname` shares that same slot, and the codegen cannot hold two
            // distinct values under one name simultaneously.
            //
            // Two collision shapes for parameters:
            //   (a) Nested shadow: a `let param_name` inside any nested block (if/while/
            //       for/match body) shares the parameter's name-keyed frame slot. Even a
            //       shadow that does NOT itself cross a `wait` is unsafe: the Part-A
            //       entry-block alloca path would place the inner alloca in sm_entry and
            //       reload_params_from_frame in each continuation state would overwrite
            //       cg.locals[pname] with the inner alloca — corrupting the parameter across
            //       any subsequent suspension. Per design/concurrency.md § ShadowsCrossingLocal
            //       (M3c roadmap), same-name shadows in async functions are rejected until
            //       per-binding-ID slot allocation lands (1–2 sessions, tracked in M3c plan).
            //       Workaround: use a distinct name for the inner binding.
            //   (b) Top-level redeclaration: `let param_name` at the TOP LEVEL of the
            //       function body — same slot as the parameter, guaranteed clobber.
            for param in &f.params {
                let pname = param.name.as_str();
                // Shape (a): any nested `let pname` in any block body. The conservative
                // reject covers all nested shadows regardless of whether the inner binding
                // itself crosses a suspension — the name-keyed frame slot is shared, and
                // the reload path in continuation states cannot distinguish inner from outer.
                // See design/concurrency.md § ShadowsCrossingLocal for the per-binding-ID
                // lifting path (roadmap M3c).
                if param_has_nested_let_shadow(&f.body.stmts, pname) {
                    self.diags.push(Diagnostic::error(
                        param.span.clone(),
                        format!(
                            "`{pname}` is already bound in this function, which suspends at a \
                             `wait`. Re-using the name `{pname}` in a nested scope would share \
                             one frame slot across the suspension."
                        ),
                        format!(
                            "Rename the inner binding to something distinct (e.g., \
                             `let inner_{pname} = ...`). (Full same-name support across a \
                             suspension is tracked — see design/concurrency.md \
                             ShadowsCrossingLocal.)"
                        ),
                        "In a function that suspends at a `wait`, every name maps to one frame \
                         slot. Two bindings sharing a name across a suspension boundary share \
                         that slot — the compiler cannot hold both values simultaneously under \
                         one name.",
                    ));
                }
                // Shape (b): top-level redeclaration of parameter — a `let param_name` at
                // the top level of the function body shares the parameter's frame slot and
                // clobbers it, regardless of whether any read resolves to the parameter or
                // the redeclaration. Only applicable when the function has a suspension
                // (otherwise the parameter is not frame-slotted at all).
                if first_top_level_suspension_idx(&f.body.stmts, &suspending_fns, &self.expr_types)
                    .is_some()
                    && has_top_level_let_in_stmts(&f.body.stmts, pname)
                {
                    self.diags.push(Diagnostic::error(
                        param.span.clone(),
                        format!(
                            "`{pname}` is a parameter that is declared again at the top level \
                             of the function, but `{pname}` crosses a `wait`."
                        ),
                        format!(
                            "Rename the top-level binding to something distinct (e.g., \
                             `let {pname}_val = ...`) so the parameter and the local value \
                             are unambiguously named across the suspension boundary."
                        ),
                        "Across a `wait`, one name must mean one value. A top-level `let` that \
                         re-declares a parameter name shares the parameter's frame slot — the \
                         declaration overwrites the parameter value, producing a silent wrong \
                         answer.",
                    ));
                }
            }
        }

        // Return-path analysis for non-nothing functions.
        // For ErrorsCapable functions, report the inner type name (not "string errors")
        // so the error message reads naturally. Also skip analysis for -> nothing errors
        // (inner is Nothing) since implicit fallthrough is valid for nothing-returning fns.
        let ret_ty_for_analysis = match &ret_ty {
            Type::ErrorsCapable { inner } => *inner.clone(),
            other => other.clone(),
        };
        if ret_ty != Type::Nothing && ret_ty != Type::Error && ret_ty_for_analysis != Type::Nothing
        {
            let analysis = analyze_return_paths(&f.body);
            if !analysis.all_paths_return {
                self.diags.push(Diagnostic::error(
                    f.span.clone(),
                    format!(
                        "`{}` must return a `{}` on every path, but some paths fall off the end without returning.",
                        f.name,
                        type_name(&ret_ty_for_analysis)
                    ),
                    "Add `return value` at the end of the function, or add an `else =>` default arm to any multi-case `if` that needs to return.",
                    "Every path through the function must produce a value. A path that falls off the end produces no value, which is a bug.",
                ));
            }
            for dead_span in analysis.dead_code {
                self.diags.push(Diagnostic::warning(
                    dead_span,
                    "This code will never run.",
                    "Remove the unreachable code, or move the `return` statement after it.",
                    "A `return` statement ends the function immediately. Any code after it in the same block is never reached.",
                ));
            }
        }
    }

    /// Check every hidden-field default of `shape` against the field's declared type.
    ///
    /// Only hidden-field defaults are lowered as defaults (non-hidden fields must be provided at
    /// construction, so their default expression is dead), so the check matches that scope. A
    /// default is a value meeting a slot of declared type, so it gets the same three outcomes as
    /// a shape-literal field: the int-literal-into-`number` teaching gate (`hidden cache: number
    /// = 5`, which otherwise ICEs lowering the raw i64 into the decimal128 slot), the ordinary
    /// mismatch diagnostic (`hidden extra: string = 4096`), and, for a union-typed field, the
    /// coercion record (`record_union_coercion`) that makes codegen wrap the default in the
    /// tagged envelope. Without the record a plain variant default was stored as the bare value
    /// where the envelope pointer belongs.
    ///
    /// The default is inferred under the shape's own type parameters (`hidden buffer: array<T>
    /// = []`), outside any function body, in a scope frame of its own.
    ///
    /// Time: O(fields x default size)  Space: O(1) beyond the recorded types
    fn check_hidden_field_defaults(
        &mut self,
        shape: &ynz_ast::nodes::ShapeDecl,
        type_params: &HashSet<String>,
    ) {
        for param in type_params {
            self.type_param_scope.insert(param.clone(), ());
        }
        self.scope.push();
        for field in &shape.fields {
            if !field.is_hidden {
                continue;
            }
            let Some(default_expr) = &field.default else {
                continue;
            };
            let field_ty = self.ast_type_to_type_in_signature(&field.ty);
            if self.reject_int_literal_number_slot(
                NumberSlotRole::Field { name: &field.name },
                &field_ty,
                default_expr,
            ) {
                continue;
            }
            let default_ty = self.infer_expr(default_expr, Some(&field_ty));
            // An unknown name inside a union (`Big | Missing`) leaves a nested `Error`: it was
            // already reported at the annotation, so a second error naming `unknown` would only
            // repeat it.
            if default_ty == Type::Error || type_contains_error(&field_ty) {
                continue;
            }
            if can_assign(&field_ty, &default_ty) {
                self.record_union_coercion(default_expr, &field_ty, &default_ty);
            } else if is_union_into_its_variant(&field_ty, &default_ty) {
                self.diags.push(union_where_variant_expected_diag(
                    default_expr,
                    &default_ty,
                    &field_ty,
                    &format!(
                        "`{}.{}` is declared as a `{}`",
                        shape.name,
                        field.name,
                        type_name(&field_ty)
                    ),
                ));
            } else {
                self.diags.push(Diagnostic::error(
                    default_expr.span().clone(),
                    format!(
                        "Hidden field `{}` expects `{}`, but its default is `{}`.",
                        field.name,
                        type_name(&field_ty),
                        type_name(&default_ty)
                    ),
                    format!(
                        "Give `{}` a default of type `{}`, or change the field's type.",
                        field.name,
                        type_name(&field_ty)
                    ),
                    format!(
                        "`{}.{}` was declared as `{}`, and every new `{}` starts with its default.",
                        shape.name,
                        field.name,
                        type_name(&field_ty),
                        shape.name
                    ),
                ));
            }
        }
        self.scope.pop();
        for param in type_params {
            self.type_param_scope.remove(param);
        }
    }

    /// Type-check the body of a generic function under its type-parameter scope.
    ///
    /// Generic bodies are checked with TypeParam types in scope. No return-path
    /// analysis at P3a — the generic signature is trusted; codegen verifies per-instantiation.
    fn check_generic_function_body(&mut self, f: &FunctionDecl) {
        self.binding_names.begin_function(&f.span);
        self.transfers.begin_function(&f.name);
        self.release.begin_function(&f.name, &f.body.span);
        // Push type param names into the type_param_scope.
        for gp in &f.generics {
            self.type_param_scope.insert(gp.name.clone(), ());
        }

        let ret_ty = self.ast_type_to_type_in_signature(&f.return_type);
        self.current_fn_ret = ret_ty;
        self.current_fn_name = f.name.clone();
        self.current_shape = None;

        self.scope.push();
        // v0.3-M4 conduit-origin discipline: same per-function seeding as `check_function`.
        self.derivable_conduits.clear();
        for param in &f.params {
            if crate::may_block::ast_type_is_channel(&param.ty) {
                self.derivable_conduits.insert(param.name.clone());
            }
        }
        for param in &f.params {
            let param_ty = self.ast_type_to_type_in_signature(&param.ty);
            let alias_class = self.scope.new_class();
            self.declare_binding(
                param.name.clone(),
                ScopeEntry {
                    ty: param_ty,
                    is_const: false,
                    is_param: true,
                    param_ownership: param.ownership.clone(),
                    is_loop_var: false,
                    consumed: None,
                    consumed_on_every_path: false,
                    origin: Origin::Param(param.ownership.clone()),
                    alias_class,
                    defined_at: param.name_span.clone(),
                },
            );
        }
        self.check_stmts(&f.body.stmts);
        self.record_exit(
            EdgeKind::BlockEnd,
            &f.body.span,
            f.body.span.end,
            Vec::new(),
        );
        self.scope.pop();

        self.release.end_function(&self.transfers.current_facts());

        // Clear type params when done with this function.
        for gp in &f.generics {
            self.type_param_scope.remove(&gp.name);
        }
    }

    /// THE one spawn-argument ownership recording function (`IMP-ownership.md` "What typeck
    /// records and what codegen reads") — the statement-form liveness pass, the handle-form
    /// pre-record, and the `Expr::Background` backstop all derive their label HERE, so the
    /// three sites cannot drift on what a spawn argument is. Returns the label recorded at
    /// the argument's span (`None` when nothing is recorded: a non-ident argument typeck
    /// proved safe).
    ///
    /// Precedence: an `Arc` entry the group admission placed wins outright (and a fill-only
    /// caller never overwrites any existing entry). For a plain binding the label is `Give`
    /// when the callee's signature declares the position `give`, or when the remaining
    /// statements are in hand and the class-aware liveness rule (v0.3-M8 Phase 4, `IMP-
    /// ownership.md` sink 3) holds: origin `Owned`/`Param(give)` and no alias-class member
    /// is read afterwards (a read by a LATER argument of the same call counts, so of one
    /// binding passed twice only the last read gives it, the earlier ones copy it). Otherwise
    /// a `channel` binding is `Channel` (the spawner reads it again, so both sides share it)
    /// and anything else is `Copy` (the safe direction — the caller keeps its original). Both
    /// spawn statement forms pass the remaining statements, so they label identically; only
    /// the `Expr::Background` backstop has no view and records `Copy`. A non-ident argument
    /// that is not provably safe (`bg_arg_is_provably_safe`, default-deny FRAGO 022) records
    /// `Give` so codegen's presence-gated heap-upgrade fires. A `Copy` is always RECORDED,
    /// never omitted — codegen's `is_heap_arg` gate reads PRESENCE (parked item 19, the fr23 class).
    fn record_spawn_arg_ownership(
        &mut self,
        site: SpawnArgSite<'_>,
        remaining: Option<&[Stmt]>,
        fill_only: bool,
    ) -> Option<BgOwnership> {
        let SpawnArgSite {
            arg,
            ident,
            callee,
            position,
            later_args,
        } = site;
        let span = arg.span();
        let key = (span.start, span.end);
        // The sole-holder record (`TypedModule::background_arg_sole_holder`), written BEFORE
        // either early return below so it covers every spawn argument this function sees —
        // including the ones it records no ownership label for (a `.copy()` argument is
        // "provably safe" and returns early, and it is exactly the argument codegen was
        // double-copying).
        //
        // Half one: a temporary nobody names (`spawn_arg_is_fresh_temporary`: `provenance`, the
        // whole-program classification every transfer sink consumes, and for text the string
        // authority), so the spawn path has no syntactic opinion of its own about who holds a
        // value.
        // Called on EVERY visit rather than once: the three recording sites run at different
        // points in the check, and only the `Expr::Background` backstop runs after
        // `infer_expr` has typed the argument's own sub-expressions. A visit with less type
        // knowledge can only answer LESS freshly (`provenance`'s type oracle is consulted to
        // SKIP value-typed parts and to type a `.copy()` receiver; an absent answer degrades
        // to `Reaches`/`Unknown`), so a union across visits cannot manufacture a false
        // `Fresh`.
        if self.spawn_arg_is_fresh_temporary(arg) {
            self.bg_sole_holder.insert(key, SoleHolder::FreshTemporary);
        }
        if let Some(existing) = self.bg_inferred.get(&key) {
            if fill_only || matches!(existing, BgOwnership::Arc { .. }) {
                return Some(existing.clone());
            }
        }
        let label = match ident {
            Some(name) => {
                let is_channel = self
                    .scope
                    .lookup(name)
                    .is_some_and(|e| matches!(e.ty, Type::BuiltinChannel { .. }));
                let declared_give = callee
                    .and_then(|c| self.sig_table.fns.get(c))
                    .and_then(|sig| sig.param_ownerships.get(position))
                    .is_some_and(|o| matches!(o, Some(OwnershipModifier::Give)));
                let last_read_by_owner = remaining.is_some_and(|remaining| {
                    let (origin_ok, members) = match self.scope.lookup(name) {
                        Some(e) => (
                            !e.is_const && origin_owns_value(&e.origin),
                            self.scope.visible_members_of(e.alias_class),
                        ),
                        None => (false, vec![name.to_string()]),
                    };
                    origin_ok && !self.class_used_after(name, &members, later_args, remaining)
                });
                if declared_give || last_read_by_owner {
                    BgOwnership::Give
                } else if is_channel {
                    BgOwnership::Channel
                } else {
                    BgOwnership::Copy
                }
            }
            None => {
                if self.bg_arg_is_provably_safe(arg) {
                    return None;
                }
                BgOwnership::Give
            }
        };
        // A `Copy` spawn argument means the spawner keeps reading the binding, so the task
        // must get a value of its OWN. When neither the spawn path's own re-homing nor the
        // shared owned-copy table can produce one, refuse the spawn here instead of letting
        // codegen hand both sides the same pointer — the `background` face of the same ruling `.copy()` obeys,
        // reading the SAME table rather than a second opinion about it
        // (`.claude/rules/authoritative-derivation.md`). A `Give` argument is untouched: the
        // spawner's binding is consumed at the spawn, so nothing needs to be independent.
        if let Some(name) = ident {
            let arg_ty = self.scope.lookup(name).map(|e| e.ty.clone());
            if let Some(ty) = arg_ty {
                if let Some((cause, refusal)) = crate::owned_copy::spawn_arg_refusal(&ty) {
                    // `NoIndependentCopy` is a `Copy`-only refusal: under `Give` there is
                    // nothing to be independent FROM. `StorageDiesWithTheFrame` fires under
                    // either label, because a consumed binding's storage dies with the frame
                    // exactly as an unconsumed one's does — and the alternative for it is the
                    // emitter's own bare error string with no teaching slots at all.
                    // The one exception to "under `Give` there is nothing to be independent
                    // FROM": a `fixed` list's cells are kept with the spawner's frame, so a
                    // consumed `fixed` still has to be copied out for the task, and when its
                    // items cannot be copied the spawn hands the task a pointer into the dead
                    // frame (a use after return, and nothing releases the items). Refused here,
                    // under either label, so codegen's `consumed_shape_needs_no_copy` arm never
                    // sees a `fixed` with frame cells.
                    let consumed_fixed = matches!(label, BgOwnership::Give)
                        && matches!(ty, Type::BuiltinFixed { .. })
                        && matches!(
                            cause,
                            crate::owned_copy::SpawnRefusalCause::NoIndependentCopy
                        );
                    let fires = matches!(label, BgOwnership::Copy)
                        || consumed_fixed
                        || matches!(
                            cause,
                            crate::owned_copy::SpawnRefusalCause::StorageDiesWithTheFrame
                        );
                    if fires {
                        let items = match &ty {
                            Type::BuiltinFixed { elem, .. } => type_name(elem),
                            _ => String::new(),
                        };
                        let fills = [
                            ("name", name),
                            ("type", &type_name(&ty)),
                            ("items", &items),
                            ("detail", &refusal.detail),
                            ("fix", &refusal.fix),
                            ("why", &refusal.why),
                        ];
                        // Two calls rather than one over a computed kind: each template's own
                        // name has to appear literally inside a `registry_diag(...)` argument
                        // list, which is what `diagnostic_template_parity` scans for to prove
                        // no shipped template is dead.
                        let diag = match cause {
                            // A consumed `fixed` is the same kind with its own text: the
                            // hand-over advice of the row below is already what this program does.
                            crate::owned_copy::SpawnRefusalCause::NoIndependentCopy
                                if consumed_fixed =>
                            {
                                registry_diag_template(
                                    span.clone(),
                                    DiagnosticKind::SpawnArgNotIndependent,
                                    "SpawnArgNotIndependentHandedOver",
                                    &fills,
                                )
                            }
                            crate::owned_copy::SpawnRefusalCause::NoIndependentCopy => {
                                registry_diag(
                                    span.clone(),
                                    DiagnosticKind::SpawnArgNotIndependent,
                                    &fills,
                                )
                            }
                            crate::owned_copy::SpawnRefusalCause::StorageDiesWithTheFrame => {
                                registry_diag(
                                    span.clone(),
                                    DiagnosticKind::SpawnArgStorageDiesWithTheFrame,
                                    &fills,
                                )
                            }
                        };
                        self.diags.push(diag);
                    }
                }
            }
        }
        // Half two of the sole-holder record: a plain binding this spawn CONSUMES. `Give`
        // alone is NOT that fact: the `ident.is_none()` default-deny route (FRAGO 022)
        // records `Give` for any non-ident argument it cannot prove safe while consuming
        // NOTHING, so `background eat(b.items)` would otherwise claim the task is the sole
        // holder of a map `b` still owns. An ident `Give` consumes its binding on both
        // statement forms (`consume_spawn_gives`), and a callee's declared `give` parameter
        // is consumed by the call check on the backstop.
        if ident.is_some() && matches!(label, BgOwnership::Give) {
            self.bg_sole_holder
                .entry(key)
                .or_insert(SoleHolder::ConsumedBinding);
        }
        self.bg_inferred.insert(key, label.clone());
        Some(label)
    }

    /// True when the spawn argument `arg` is a temporary nobody names. Text (`string`, `sensitive
    /// string`, a bignum) is judged by the string authority (`string_ownership::
    /// is_fresh_string_expr`), because `provenance` counts every text value as value-like bits:
    /// a store copies it, so `maybe.or(text)` and a literal read `Fresh` there while the task
    /// would be handed a string the spawner (or the program's static data) still holds. An
    /// argument whose type is not known yet is judged as text too, so an earlier visit can never
    /// record a hand-over a later, better-typed visit would refuse.
    fn spawn_arg_is_fresh_temporary(&self, arg: &Expr) -> bool {
        let span = arg.span();
        let is_text = match self.expr_types.get(&(span.start, span.end)) {
            None => true,
            Some(Type::Sensitive { inner }) => crate::types::is_owned_text(inner),
            Some(ty) => crate::types::is_owned_text(ty),
        };
        if is_text {
            let callable = callable_fns_of(&self.local_fn_names, self.imported_fn_names);
            return crate::string_ownership::is_fresh_string_expr(arg, &self.expr_types, &callable);
        }
        matches!(self.provenance_of(arg), Provenance::Fresh)
    }

    /// Record the label of every argument of the spawn `inner` through
    /// `record_spawn_arg_ownership`, for both spawn statement forms. `remaining` is the rest of the
    /// statement's block. Returns the bindings the labels give away, to be consumed by
    /// `consume_spawn_gives` once the spawn has been checked.
    fn record_spawn_arguments(
        &mut self,
        inner: &Expr,
        remaining: Option<&[Stmt]>,
    ) -> Option<RecordedSpawn> {
        let (callee, args) = self.background_spawn_call_form(inner)?;
        let callee = callee.map(str::to_string);
        let mut gives: Vec<(String, SourceSpan)> = Vec::new();
        for (position, arg) in args.iter().enumerate() {
            let ident = match arg {
                Expr::Ident(name, _) => Some(name.as_str()),
                _ => None,
            };
            let recorded = self.record_spawn_arg_ownership(
                SpawnArgSite {
                    arg,
                    ident,
                    callee: callee.as_deref(),
                    position,
                    later_args: &args[position + 1..],
                },
                remaining,
                false,
            );
            if let (Some(name), Some(BgOwnership::Give)) = (ident, recorded.as_ref()) {
                gives.push((name.to_string(), arg.span().clone()));
            }
        }
        Some(RecordedSpawn { callee, gives })
    }

    /// Consume the bindings a checked spawn gives away, at the argument's span, so a later read
    /// is the use-after-give error and codegen nulls the binding's slot where the spawn reads it.
    /// A `const` is never consumed: its value is always live.
    fn consume_spawn_gives(&mut self, spawn: &RecordedSpawn) {
        let callee = spawn.callee.as_deref().unwrap_or("the task");
        for (name, arg_span) in &spawn.gives {
            if let Some(entry) = self.scope.lookup(name.as_str()) {
                if !entry.is_const && entry.consumed.is_none() {
                    self.consume_binding(
                        name.as_str(),
                        ConsumedBy::Given {
                            callee: callee.to_string(),
                            given: name.clone(),
                            missed_revive: None,
                        },
                        arg_span,
                    );
                }
            }
        }
    }

    /// The spawn statement forms the Auto-Arc group admission scans: a bare
    /// `background f(...)` statement or the handle form `let h = background f(...)`, both
    /// normalized through the ONE call-form normalization (`background_spawn_call_form`).
    fn stmt_spawn_form<'e>(&mut self, stmt: &'e Stmt) -> Option<(Option<&'e str>, Vec<&'e Expr>)> {
        match stmt {
            Stmt::Expr(Expr::Background(inner, _))
            | Stmt::Let {
                value: Expr::Background(inner, _),
                ..
            } => self.background_spawn_call_form(inner.as_ref()),
            _ => None,
        }
    }

    /// v0.3-M8 Phase 5: run the Auto-Arc group admission for every whole-binding ident
    /// argument of the spawn statement at `stmts[start]` that no earlier admission covered.
    fn admit_arc_groups_from(&mut self, stmts: &[Stmt], start: usize) -> Vec<ArcMoveInWindow> {
        let Some((_, args)) = self.stmt_spawn_form(&stmts[start]) else {
            return Vec::new();
        };
        let mut names: Vec<String> = Vec::new();
        for arg in args {
            if let Expr::Ident(name, span) = arg {
                if !self.bg_inferred.contains_key(&(span.start, span.end))
                    && !names.iter().any(|n| n == name)
                {
                    names.push(name.clone());
                }
            }
        }
        names
            .iter()
            .filter_map(|name| self.admit_arc_group_for(stmts, start, name))
            .collect()
    }

    /// THE Auto-Arc beneficial-emission condition (`IMP-ownership.md` "The beneficial-
    /// emission condition"), judged for binding `name` on the spawn group that begins at
    /// `stmts[start]`. Records `BgOwnership::Arc { group, first, last }` for every member
    /// when ALL hold, and records nothing (the shipped `Give`/`Copy` inference then runs
    /// unchanged) when any fails:
    ///
    /// 1. ≥ 2 spawn STATEMENTS in this block pass `name` as a whole binding, with no group
    ///    boundary between the first and the last. A boundary is: a top-level rebinding of
    ///    `name` (`stmt_rebinds` — the group closes; the next spawn opens a new one, judged on
    ///    its own), a statement that may suspend (the caller-side transient is a straight-line
    ///    temporary that must never cross a frame boundary — judged CONSERVATIVELY and
    ///    syntactically by `stmt_may_suspend_conservative`, because expression types of the
    ///    statements ahead are not yet inferred when this runs), or a statement containing a
    ///    `return` at any depth (an early exit would skip the transient's release — the one
    ///    boundary this implementation adds beyond the signed text, recorded in the design).
    ///    "Caller + 1 task" is out by construction (one statement is not a group).
    /// 2. Task-side: `report.ownership_of(callee, position) == Reads` for every member —
    ///    `effective_ownership`'s whole-program fixpoint, never a second classifier.
    /// 3. Caller-side: `classify_binding_in_stmts(name, stmts[first..=last]) == Reads` — the
    ///    same walker over the member spawn statements themselves AND everything between
    ///    them (a rebinding INSIDE a nested block is `Writes` there, per the walker's
    ///    `stmt_rebinds` arm). The members are INCLUDED because a write can hide inside a
    ///    member's own argument list — `background render(scene, bump(scene))` with `bump`
    ///    declared `lend` — and arguments are prepared in order, so the block would be
    ///    minted from `scene` BEFORE `bump` ran and a later member's clone would read stale
    ///    bytes (fix round 2, `red:code-reviewer`; the walker's `Call` arm already returns
    ///    `Writes` for a declared `lend`/`give` position, and the whole-binding positions
    ///    classify `Reads` from the same report the task-side proof read).
    /// 4. `arc_shareable(type)` — the compile-time floor in `types.rs`.
    fn admit_arc_group_for(
        &mut self,
        stmts: &[Stmt],
        start: usize,
        name: &str,
    ) -> Option<ArcMoveInWindow> {
        let shareable = self
            .scope
            .lookup(name)
            .is_some_and(|e| arc_shareable(&e.ty, self.shape_table));
        if !shareable {
            return None;
        }
        // `let v = background f(v)` — the spawn reads the OLD `v`, the statement binds a
        // new one; a later spawn would pass a different value. Not a group opener.
        if stmt_rebinds(&stmts[start], name) {
            return None;
        }
        // (stmt index, arg span key, callee, argument position) per member, in order.
        let mut members: Vec<(usize, (usize, usize), String, usize)> = Vec::new();
        for (k, stmt) in stmts.iter().enumerate().skip(start) {
            if k > start && self.stmt_breaks_arc_group(stmt, name) {
                break;
            }
            let Some((callee, args)) = self.stmt_spawn_form(stmt) else {
                continue;
            };
            for (position, arg) in args.iter().enumerate() {
                if let Expr::Ident(n, span) = arg {
                    if n == name {
                        // A spawn whose callee has no name cannot be proven `Reads`.
                        let Some(callee) = callee else {
                            return None;
                        };
                        members.push((k, (span.start, span.end), callee.to_string(), position));
                    }
                }
            }
        }
        let distinct_stmts: HashSet<usize> = members.iter().map(|m| m.0).collect();
        if distinct_stmts.len() < 2 {
            return None;
        }
        let report = self.ownership;
        for (_, _, callee, position) in &members {
            if report.ownership_of(callee, *position) != EffectiveOwnership::Reads {
                return None;
            }
        }
        let first = members[0].0;
        let last = members[members.len() - 1].0;
        let members_and_between = &stmts[first..=last];
        if classify_binding_in_stmts(name, members_and_between, report, self.imported_fn_names)
            != EffectiveOwnership::Reads
        {
            return None;
        }
        let group = self.next_arc_group;
        self.next_arc_group += 1;
        let window = self.arc_move_in_window(stmts, name, first, last);
        let mut member_statements: Vec<(usize, usize)> = distinct_stmts
            .iter()
            .map(|index| crate::release_plan::stmt_span(&stmts[*index]))
            .collect();
        if let Some(window) = &window {
            member_statements.push(self.note_arc_window_end(stmts, window, group));
        }
        self.release
            .note_arc_transient(crate::release_plan::ArcTransient {
                name: crate::frame_home::arc_transient_name(group),
                declared_before: crate::release_plan::stmt_span(&stmts[first]),
                read_after: member_statements,
            });
        let n = members.len();
        for (i, (_, key, _, _)) in members.into_iter().enumerate() {
            self.bg_inferred.insert(
                key,
                BgOwnership::Arc {
                    group,
                    first: i == 0,
                    last: i + 1 == n,
                    move_in: window.is_some(),
                },
            );
        }
        window
    }

    fn admit_arc_loop_hoists(&mut self, stmts: &[Stmt], loop_index: usize) -> Vec<ArcMoveInWindow> {
        let loop_stmt = &stmts[loop_index];
        let Some(body) = loop_body_of(loop_stmt) else {
            return Vec::new();
        };
        if self.current_fn_errors_capable || stmt_contains_return(loop_stmt) {
            return Vec::new();
        }
        let mut spawn_statements: Vec<&Stmt> = Vec::new();
        collect_spawn_statements(body, &mut spawn_statements);
        let mut candidates: Vec<String> = Vec::new();
        for stmt in &spawn_statements {
            let Some((_, args)) = self.stmt_spawn_form(stmt) else {
                continue;
            };
            for arg in args {
                if let Expr::Ident(name, _) = arg {
                    if !candidates.contains(name) {
                        candidates.push(name.clone());
                    }
                }
            }
        }
        candidates
            .iter()
            .filter_map(|name| {
                self.admit_arc_loop_hoist_for(stmts, loop_index, &spawn_statements, name)
            })
            .collect()
    }

    fn admit_arc_loop_hoist_for(
        &mut self,
        stmts: &[Stmt],
        loop_index: usize,
        spawn_statements: &[&Stmt],
        name: &str,
    ) -> Option<ArcMoveInWindow> {
        let loop_stmt = &stmts[loop_index];
        let shareable = self
            .scope
            .lookup(name)
            .is_some_and(|e| arc_shareable(&e.ty, self.shape_table));
        if !shareable {
            return None;
        }
        let report = self.ownership;
        let mut member_keys: Vec<(usize, usize)> = Vec::new();
        let mut first_member_span: Option<ynz_diagnostics::SourceSpan> = None;
        let mut member_statement_spans: Vec<(usize, usize)> = Vec::new();
        for stmt in spawn_statements {
            let Some((callee, args)) = self.stmt_spawn_form(stmt) else {
                continue;
            };
            for (position, arg) in args.iter().enumerate() {
                let Expr::Ident(arg_name, span) = arg else {
                    continue;
                };
                if arg_name != name {
                    continue;
                }
                let key = (span.start, span.end);
                let Some(callee) = callee else {
                    return None;
                };
                if self.bg_inferred.contains_key(&key)
                    || report.ownership_of(callee, position) != EffectiveOwnership::Reads
                {
                    return None;
                }
                member_keys.push(key);
                first_member_span.get_or_insert_with(|| span.clone());
                let statement_span = crate::release_plan::stmt_span(stmt);
                if !member_statement_spans.contains(&statement_span) {
                    member_statement_spans.push(statement_span);
                }
            }
        }
        let first_member = first_member_span?;
        if classify_binding_in_stmts(
            name,
            std::slice::from_ref(loop_stmt),
            report,
            self.imported_fn_names,
        ) != EffectiveOwnership::Reads
        {
            return None;
        }
        let group = self.next_arc_group;
        self.next_arc_group += 1;
        let window = self.arc_move_in_window(stmts, name, loop_index, loop_index);
        for key in member_keys {
            self.bg_inferred.insert(
                key,
                BgOwnership::Arc {
                    group,
                    first: false,
                    last: false,
                    move_in: window.is_some(),
                },
            );
        }
        let loop_span = crate::release_plan::stmt_span(loop_stmt);
        self.arc_loop_hoists
            .entry(loop_span)
            .or_default()
            .push(ArcLoopHoist {
                group,
                binding: name.to_string(),
                first_member,
                move_in: window.is_some(),
            });
        member_statement_spans.push(loop_span);
        if let Some(window) = &window {
            member_statement_spans.push(self.note_arc_window_end(stmts, window, group));
        }
        self.release
            .note_arc_transient(crate::release_plan::ArcTransient {
                name: crate::frame_home::arc_transient_name(group),
                declared_before: loop_span,
                read_after: member_statement_spans,
            });
        window
    }

    /// Move-in (`ArcMoveInWindow`): `name`'s whole value is handed to the shared block of the
    /// spawn group that opens at `stmts[first]` and whose last member is `stmts[last]`, and the
    /// binding is released with the block, when ALL hold, else `None` (the block then takes the
    /// one owned copy). The binding is last read by `stmts[window_end]`, nothing after it reads it
    /// or a member of its alias class, and the window has no return and no write.
    fn arc_move_in_window(
        &mut self,
        stmts: &[Stmt],
        name: &str,
        first: usize,
        last: usize,
    ) -> Option<ArcMoveInWindow> {
        if self.current_fn_errors_capable {
            return None;
        }
        if self.current_fn_reassigned_names.contains(name) {
            return None;
        }
        let entry = self.scope.lookup(name)?;
        let owns_whole_value = !entry.is_const
            && !entry.is_param
            && entry.consumed.is_none()
            && matches!(entry.origin, Origin::Owned)
            && self.scope.frame_of(name) == Some(self.scope.innermost_frame());
        if !owns_whole_value {
            return None;
        }
        let defined_at = entry.defined_at.clone();
        let members = self.scope.visible_members_of(entry.alias_class);
        if members.len() != 1 {
            return None;
        }
        let window_end = (last..stmts.len())
            .rev()
            .find(|index| ident_read_in_stmt(&stmts[*index], name))
            .unwrap_or(last);
        let window = &stmts[first..=window_end];
        if window.iter().any(stmt_contains_return)
            || classify_binding_in_stmts(name, window, self.ownership, self.imported_fn_names)
                != EffectiveOwnership::Reads
            || self.class_used_after(name, &members, &[], &stmts[window_end + 1..])
        {
            return None;
        }
        let key = (name.to_string(), defined_at.start, defined_at.end);
        self.arc_moved_in_bindings.insert(key.clone());
        Some(ArcMoveInWindow {
            name: name.to_string(),
            key,
            window_end,
        })
    }

    fn note_arc_window_end(
        &mut self,
        stmts: &[Stmt],
        window: &ArcMoveInWindow,
        group: u32,
    ) -> (usize, usize) {
        let window_end_span = crate::release_plan::stmt_span(&stmts[window.window_end]);
        self.arc_move_in_releases
            .entry(window_end_span)
            .or_default()
            .push(group);
        window_end_span
    }

    fn finish_arc_move_ins(&mut self, windows: &mut Vec<ArcMoveInWindow>, next_index: usize) {
        let (finished, open): (Vec<_>, Vec<_>) = std::mem::take(windows)
            .into_iter()
            .partition(|window| window.window_end < next_index);
        *windows = open;
        for window in &finished {
            self.finish_arc_move_in(window);
        }
    }

    /// The window of `window` is over: the binding is consumed (a later edge omits its release),
    /// and the block alone owns the value.
    fn finish_arc_move_in(&mut self, window: &ArcMoveInWindow) {
        self.arc_moved_in_bindings.remove(&window.key);
        let declaration = self.declaration_of(&window.name);
        let cause = ConsumedBy::Given {
            callee: "the shared block".to_string(),
            given: window.name.clone(),
            missed_revive: None,
        };
        self.scope.consume(&window.name, cause);
        if let Some(declaration) = declaration {
            self.transfers.escape(
                &declaration,
                Escape::Given {
                    callee: "the shared block".to_string(),
                },
            );
        }
    }

    /// Does `stmt` end an Auto-Arc spawn group for `name`? See `admit_arc_group_for` item 1.
    fn stmt_breaks_arc_group(&self, stmt: &Stmt, name: &str) -> bool {
        stmt_rebinds(stmt, name)
            || stmt_contains_return(stmt)
            || (self.current_fn_errors_capable
                && stmt_may_suspend_conservative(stmt, self.sig_table))
    }

    fn check_stmts(&mut self, stmts: &[Stmt]) {
        let gives_at_start = self.loop_gives.len();
        // Collect early-return narrowing facts: when an `if (!m.exists()) { return }` or
        // `if (!m.exists()) { panic(...) }` is detected, mark `m` as non-none for all
        // subsequent statements in this block.
        let mut early_return_narrowed: Vec<String> = Vec::new();
        let mut move_ins: Vec<ArcMoveInWindow> = Vec::new();

        // Indexed iteration so that `background` inference can look at stmts[i+1..].
        for (i, stmt) in stmts.iter().enumerate() {
            self.finish_arc_move_ins(&mut move_ins, i);
            // A function that suspends may park in this statement: record what a task dropped there
            // still owns (the scope as it is before the statement runs). A function that never
            // suspends records nothing (C8 slice 6).
            if self.current_fn_suspends
                || self.possibly_cpu_promoted.contains(&self.current_fn_name)
            {
                self.record_exit(
                    EdgeKind::Suspension,
                    crate::release_plan::stmt_source_span(stmt),
                    group_reach_end(stmts, i),
                    Vec::new(),
                );
            }
            // Apply any early-return narrowing facts from previous `if (!x.exists()) { return }`.
            for name in &early_return_narrowed {
                self.maybe_non_none.insert(name.clone());
            }

            // v0.3-M8 Phase 5: Auto-Arc group admission runs at the FIRST spawn of a
            // candidate group, before either spawn form records its per-argument label, so
            // the shared recording function finds the group's `Arc` entries already placed.
            if matches!(
                stmt,
                Stmt::Expr(Expr::Background(..))
                    | Stmt::Let {
                        value: Expr::Background(..),
                        ..
                    }
            ) {
                move_ins.extend(self.admit_arc_groups_from(stmts, i));
            }

            if matches!(stmt, Stmt::While { .. } | Stmt::For { .. }) {
                move_ins.extend(self.admit_arc_loop_hoists(stmts, i));
            }

            // The statements after a compound statement are read after everything inside it.
            let compound_with_rest = i + 1 < stmts.len()
                && matches!(
                    stmt,
                    Stmt::If { .. } | Stmt::Match { .. } | Stmt::While { .. } | Stmt::For { .. }
                );
            if compound_with_rest {
                self.enclosing_remaining.push(stmts[i + 1..].to_vec());
            }
            match stmt {
                Stmt::Expr(expr) => {
                    // v0.3-M4 Phase 2: record the conduit-method root span for this statement
                    // (bare `ch.send(v)` / `ch.receive()` statements are the allowed position).
                    self.record_conduit_root(expr);
                    // Give/copy inference for `background fn(x)` plain-ident arguments.
                    //
                    // Safe direction: if we cannot prove the binding is dead after the spawn,
                    // infer `.copy` (caller keeps original, task gets its own copy). Only infer
                    // `.give` when we can prove the binding is NOT read in any remaining statement.
                    if let Expr::Background(inner, _) = expr {
                        if let Some(spawn) =
                            self.record_spawn_arguments(inner.as_ref(), Some(&stmts[i + 1..]))
                        {
                            self.infer_expr(expr, None);
                            self.consume_spawn_gives(&spawn);
                            continue;
                        }
                    }
                    self.infer_expr(expr, None);
                }
                Stmt::Let {
                    is_const,
                    name,
                    name_span,
                    ty,
                    value,
                    span: _,
                } => {
                    self.check_let(
                        *is_const,
                        name,
                        name_span,
                        ty.as_ref(),
                        value,
                        &stmts[i + 1..],
                    );
                }
                Stmt::Assign {
                    target,
                    target_span,
                    value,
                    span,
                } => {
                    // Reassignment invalidates early-return narrowing for the target binding.
                    early_return_narrowed.retain(|n| n != target);
                    self.check_assign(target, target_span, value, span);
                }
                Stmt::If { cond, body, .. } => {
                    // Detect early-return narrowing: `if (!m.exists()) { <recognized-exit> }`.
                    // After this if, `m` is proven to exist for the rest of the block.
                    let negated_exists = self.extract_negated_exists_binding(cond);
                    let body_always_exits = analyze_return_paths(body).all_paths_return;
                    if !negated_exists.is_empty() && body_always_exits {
                        for name in &negated_exists {
                            early_return_narrowed.push(name.clone());
                        }
                    }
                    self.check_stmt_if(cond, body);
                }
                Stmt::Match {
                    scrutinee,
                    arms,
                    else_arm,
                    ..
                } => {
                    self.check_stmt_match(scrutinee, arms, else_arm.as_ref());
                }
                Stmt::While { cond, body, .. } => {
                    self.check_stmt_while(cond, body);
                }
                Stmt::For {
                    var,
                    var_span,
                    iter,
                    body,
                    ..
                } => {
                    self.check_stmt_for(var, var_span, iter, body);
                }
                Stmt::Return { value, span } => {
                    self.check_stmt_return(value.as_ref(), span);
                }
                Stmt::FieldAssign {
                    target,
                    value,
                    span,
                } => {
                    self.check_field_assign(target, value, span);
                }
                Stmt::IndexAssign {
                    receiver,
                    index,
                    value,
                    span,
                } => {
                    self.check_index_assign(receiver, index, value, span);
                }
            }
            if compound_with_rest {
                self.enclosing_remaining.pop();
            }
        }
        self.finish_arc_move_ins(&mut move_ins, stmts.len());
        // Clean up early-return narrowing facts when leaving the block.
        for name in &early_return_narrowed {
            self.maybe_non_none.remove(name.as_str());
        }
        // A block that always returns never reaches a loop's back-edge, so a give made in it is
        // not carried into the next pass. O(n) per block that made a give, only then.
        if self.loop_gives.len() > gives_at_start
            && crate::return_paths::analyze_stmts(stmts).all_paths_return
        {
            self.loop_gives.truncate(gives_at_start);
        }
    }

    fn check_let(
        &mut self,
        is_const: bool,
        name: &str,
        name_span: &SourceSpan,
        annotation: Option<&AstType>,
        value: &Expr,
        remaining: &[Stmt],
    ) {
        // v0.3-M4 Phase 2: `let h = background fn(...)` — the background handle-form
        // (lifting the M8 P5 rejection). The binding gets an inferred-only task-handle type
        // supporting `.send()` (into the task's first `channel<T>` parameter) and repeated
        // `.receive()` (message replies + the task's own completion value, typed `T errors`).
        if let Expr::Background(inner, bg_span) = value {
            let handle_ty =
                self.check_background_handle_spawn(inner, bg_span, annotation, value, remaining);
            // v0.3-M4 conduit-origin discipline: a spawn binding is a derivable conduit —
            // mirrors the resolver's `Expr::Background` arm in `let_binds_derivable_conduit`.
            self.derivable_conduits.insert(name.to_string());
            // A task handle is the spawn's sole reference: `Fresh` → `Owned`, its own class.
            let alias_class = self.scope.new_class();
            self.declare_binding(
                name.to_string(),
                ScopeEntry {
                    ty: handle_ty,
                    is_const,
                    is_param: false,
                    param_ownership: None,
                    is_loop_var: false,
                    consumed: None,
                    consumed_on_every_path: false,
                    origin: Origin::Owned,
                    alias_class,
                    defined_at: name_span.clone(),
                },
            );
            return;
        }

        // v0.3-M4 Phase 2: `let x = ch.receive()` / `let r = ch.send(v)` are allowed
        // root positions for suspending conduit-method calls.
        self.record_conduit_root(value);

        if let Some(annotation) = annotation {
            self.check_inline_shape_fields(annotation);
        }
        self.fixed_length_site = "on a local variable";
        let annotated_ty = annotation.map(|t| self.ast_type_to_type(t));
        self.fixed_length_site = "here";
        let value_ty = self.infer_expr(value, annotated_ty.as_ref());

        // v0.3-M6 store-site stopgap (no-duct-tape live-exposure): `let x: number = 5`
        // hints the int literal to `number`, so `can_assign(number, number)`
        // admits it — then codegen ICEs storing a raw i64 into the decimal128 pointer
        // slot (the store-site #9 class). Route it through the SAME shared teaching
        // gate as every other int-literal→`number` slot (authoritative-derivation: one
        // gate, no per-slot twin). The int→number COERCION stays deferred to the
        // 2026-07-04-v0-3-hotfix-int-literal-number stub plan — this rejects, not coerces.
        if let Some(ann_ty) = &annotated_ty {
            if self.reject_int_literal_number_slot(
                NumberSlotRole::StoreBinding { name },
                ann_ty,
                value,
            ) {
                // Bind the name at the annotated `number` type so later uses don't
                // cascade into spurious unknown-variable diagnostics.
                let alias_class = self.scope.new_class();
                self.declare_binding(
                    name.to_string(),
                    ScopeEntry {
                        ty: ann_ty.clone(),
                        is_const,
                        is_param: false,
                        param_ownership: None,
                        is_loop_var: false,
                        consumed: None,
                        consumed_on_every_path: false,
                        origin: Origin::Owned,
                        alias_class,
                        defined_at: name_span.clone(),
                    },
                );
                return;
            }
        }

        // M7 P3c: range values are first-class — no restriction on storage.
        // (The M3 restriction is removed here.)

        let binding_ty = if let Some(ann_ty) = &annotated_ty {
            if value_ty == Type::Error || *ann_ty == Type::Error {
                Type::Error
            } else if !can_assign(ann_ty, &value_ty) {
                if is_union_into_its_variant(ann_ty, &value_ty) {
                    self.diags.push(union_where_variant_expected_diag(
                        value,
                        &value_ty,
                        ann_ty,
                        &format!("`{name}` is declared as `{}`", type_name(ann_ty)),
                    ));
                } else {
                    self.diags.push(Diagnostic::error(
                        value.span().clone(),
                        format!(
                            "This value is `{}`, but `{}` is declared as `{}`.",
                            type_name(&value_ty),
                            name,
                            type_name(ann_ty)
                        ),
                        format!(
                            "Change the annotation to `{}`, or use a different value.",
                            type_name(&value_ty)
                        ),
                        "The value on the right side must match the type annotation on the left.",
                    ));
                }
                Type::Error
            } else if matches!(ann_ty, Type::Union { .. }) {
                // M6: for union type annotations, use the declared union type as the binding type,
                // not the concrete variant. `let s: Shape = circle` → s is Shape, not Circle.
                self.record_union_coercion(value, ann_ty, &value_ty);
                self.refuse_suspending_result_into_union_let(name, value, ann_ty);
                crate::fixed_length::union_binding_type_with_value_length(ann_ty, &value_ty)
            } else {
                // Use the value_ty to preserve size information from ArrayLit inference.
                value_ty
            }
        } else {
            value_ty
        };

        // v0.3-M4 conduit-origin discipline: accumulate derivable conduit bindings with THE
        // shared resolver predicate — statement order and set semantics identical to the
        // may-block resolver's `Stmt::Let` arm, so the two views can never drift
        // (authoritative-derivation.md).
        if crate::may_block::let_binds_derivable_conduit(
            annotation,
            value,
            &self.derivable_conduits,
            &self.channel_returning_fns,
        ) {
            self.derivable_conduits.insert(name.to_string());
        }

        // The binding EVENT (v0.3-M8 Phase 4, `IMP-ownership.md` "Binding events"): origin
        // and alias class come from the initializer's provenance — a NEW entry; a shadowed
        // outer entry keeps its own origin, class and consumed state (it still names its
        // old value). The same rule `check_assign` applies on a reassignment.
        let event = if self.let_takes_element_out(is_const, annotation, name, value, remaining) {
            self.record_element_take(value);
            BindingEvent {
                origin: Origin::Owned,
                alias_class: self.scope.new_class(),
                joined: Vec::new(),
            }
        } else {
            self.binding_event_origin(value, name, annotation, &format!("let {name} = {{value}}"))
        };
        let declaration = decl_key(name_span, name);
        let value_span = Some((value.span().start, value.span().end));
        self.declare_binding_of(
            name.to_string(),
            ScopeEntry {
                ty: binding_ty,
                is_const,
                is_param: false,
                param_ownership: None,
                is_loop_var: false,
                consumed: None,
                consumed_on_every_path: false,
                origin: event.origin,
                alias_class: event.alias_class,
                defined_at: name_span.clone(),
            },
            value_span,
        );
        self.record_joins(&declaration, &event.joined, value_span);
    }

    /// fr23 (v0.3-M7 Phase 9, FRAGO 016; unified FRAGO 020; consumption redesigned
    /// FRAGO 022): the ONE authoritative, side-effect-free, EXHAUSTIVELY-MATCHED
    /// classifier of "what type does this expression resolve to" — consulted ONLY
    /// by `bg_call_return_type_readonly` / `bg_ufcs_return_type` /
    /// `bg_apply_generic_return_subst` to seed a generic callee's type-parameter
    /// substitution at ANY nesting depth (a call's own return type may depend on a
    /// NESTED argument's resolved type, recursively, since those functions route
    /// back through this same classifier).
    ///
    /// **This function is NOT the `background`-spawn admission gate.** Before
    /// FRAGO 022, this classifier's `Option<Type>` result doubled as the admission
    /// answer too (`bg_arg_is_materialized_shape_temp` treated `Some(Type::Shape)`
    /// as "needs heap-upgrade" and everything else — including every case this
    /// function genuinely cannot resolve — as "safe to skip"). That conflated "I
    /// proved this is NOT a Shape" with "I don't know" and was the root cause of
    /// SIX rounds of confirmed-live UAF findings (FRAGO 016 → 021): a `StructLit`,
    /// a `MapEntry<K,Shape>.value`, a nested `.copy()`, and a nested `wait` all
    /// return `None` here for reasons that have nothing to do with being
    /// non-`Shape` — they are either context-dependent (a bare `StructLit` has no
    /// type without the caller's expected-parameter context) or simply
    /// unclassified by this function's small arm list — and the OLD admission
    /// logic silently read that `None` as "proven safe." The admission decision
    /// now lives in `bg_arg_is_provably_safe`, below, which is FAIL-CLOSED: a
    /// `None` from THIS function feeding into a generic substitution just leaves a
    /// type parameter unresolved, which `bg_arg_is_provably_safe`'s `Call`/
    /// `MethodCall` arms correctly read as "not proven safe" (default to
    /// heap-upgrade) rather than "proven safe." This function's own arms are
    /// UNCHANGED by FRAGO 022 — they remain a genuinely useful, if incomplete,
    /// best-effort resolver for the seeding question; incompleteness here no
    /// longer has any safety consequence because the CONSUMER of an unresolved
    /// result now fails closed instead of open.
    ///
    /// Every `Expr` variant is classified EXPLICITLY below — there is deliberately
    /// NO `_ =>` catch-all arm, so the Rust compiler itself refuses to build the
    /// moment a future `Expr` variant is added without a classification decision
    /// here. This exhaustiveness is still worth keeping even though it is no
    /// longer load-bearing for SAFETY (an unresolved substitution seed fails
    /// closed regardless) — it forces a conscious choice about how a new variant
    /// contributes to substitution-seeding PRECISION.
    ///
    /// Deliberately `&self`/side-effect-free (never calls `infer_expr`/
    /// `ast_type_to_type`, which mutate `referenced_names`/diagnostics): this
    /// classifier runs speculatively over every `background`-spawn arg/receiver,
    /// including ones that never end up spawn-relevant, and must not pollute typeck
    /// state for args the caller ultimately discards.
    ///
    /// Recursion (`Call`/`MethodCall` arms) terminates structurally: each recursive
    /// call descends into a strictly smaller argument subexpression of the same
    /// finite, cycle-free AST (a call's arguments can never contain the call
    /// itself), so depth is bounded by the source's own nesting depth — the same
    /// bound every other recursive walk in this file (`infer_expr` included) already
    /// relies on.
    fn bg_expr_resolved_type(&self, expr: &Expr) -> Option<Type> {
        match expr {
            // Base case every other arm's recursion eventually bottoms out on: a
            // plain ident binding's narrowed type.
            Expr::Ident(name, _) => self.binding_ty_narrowed(name),

            // B′: maybe-payload access (`m.value`) on an ident binding of type
            // `maybe<Shape>`. A `.value` access with a NON-ident base is
            // unreachable here: the flow-sensitive `.exists()` check (`maybe.value`
            // narrowing) only proves safety for ident bindings, so any other base
            // is a compile error before this question is asked.
            Expr::FieldAccess {
                receiver, field, ..
            } if field == "value" => {
                let Expr::Ident(base, _) = receiver.as_ref() else {
                    return None;
                };
                match self.binding_ty_narrowed(base) {
                    Some(Type::Maybe { inner }) if matches!(inner.as_ref(), Type::Shape { .. }) => {
                        Some(inner.as_ref().clone())
                    }
                    _ => None,
                }
            }

            // C2 (+ recursive nesting): a direct call, concrete or generic,
            // resolved by the authoritative recursive helper below.
            Expr::Call(call) => self.bg_call_return_type_readonly(call),

            // UFCS chain (`receiver.method(args)`): the SAME question as `Call`,
            // normalized identically to codegen's `synthesize_ufcs_call_expr` /
            // this file's `background_spawn_call_form` (method name as callee,
            // receiver as argument 0). RECURSIVE because the receiver may itself be
            // any materializing shape (another `MethodCall`, a `Call`, a
            // `FieldAccess`) — this is the exact gap this round fixes: a UFCS chain
            // NESTED inside a generic call's argument previously fell through to
            // `None` because the old nested-argument resolver had no `MethodCall`
            // arm at all.
            Expr::MethodCall {
                receiver,
                method,
                args,
                ..
            } => self.bg_ufcs_return_type(receiver, method, args),

            // Every remaining `Expr` variant is NOT resolved by this classifier for
            // the substitution-seeding question — either it genuinely can never
            // produce a Shape (most literals/operators/collection forms) or its
            // type is context-dependent and this side-effect-free classifier has
            // no context to resolve it with (`StructLit`, `FieldAccess` whose field
            // isn't `.value`, `PostfixOp`, `Wait`'s inner expression, `SelfValue`).
            // Per FRAGO 022, `None` here is READ, by every consumer, as "unresolved"
            // — NOT as "proven safe" — so leaving these unclassified has no safety
            // consequence (see this function's own doc comment). Listed explicitly
            // (never `_`) purely to keep the seeding-precision exhaustiveness
            // guarantee described above; a future `Expr` variant added here
            // defaults to `None` (unresolved) either way once classified.
            Expr::FieldAccess { .. }
            | Expr::StringLit(..)
            | Expr::Error(..)
            | Expr::IntLit(..)
            | Expr::NumberLit(..)
            | Expr::BoolLit(..)
            | Expr::BinOp { .. }
            | Expr::UnaryOp { .. }
            | Expr::StructLit { .. }
            | Expr::PostfixOp { .. }
            | Expr::SelfValue { .. }
            | Expr::NoneLit { .. }
            | Expr::IndexAccess { .. }
            | Expr::ArrayLit { .. }
            | Expr::MapLit { .. }
            | Expr::Is { .. }
            | Expr::InterpolatedString(..)
            | Expr::Wait(..)
            | Expr::Background(..) => None,
        }
    }

    /// fr23 (v0.3-M7 Phase 9, FRAGO 016 → 021; DEFAULT-DENY REDESIGN, FRAGO 022): is
    /// this `background` spawn argument or receiver PROVABLY SAFE — a stable,
    /// already-owned binding, or an expression whose STATIC TYPE can never be a
    /// `Shape` — such that it needs NO heap-upgrade?
    ///
    /// **This supersedes the six-round ALLOWLIST architecture.** FRAGO 016 → 021
    /// answered a different question — "is this expression ONE OF THE SHAPES we
    /// have confirmed materializes a dangerous Shape temp?" — and every round found
    /// another shape the enumeration missed (`FieldAccess.value` on a
    /// `maybe<Shape>`, a `Call`, a UFCS `MethodCall` chain, a `StructLit`, a
    /// `MapEntry<K,Shape>.value`, a nested `.copy()`, a nested `wait` — 10
    /// confirmed-live UAF shapes across 6 rounds, on the SAME predicate, with
    /// nothing structurally guaranteeing round 7 would not find an 11th). This
    /// function asks the INVERSE question — "is this expression PROVABLY safe?" —
    /// and every caller heap-upgrades (`Give`) whatever this function does NOT
    /// affirmatively recognize, via the trailing wildcard arm. That inversion is
    /// what closes the class STRUCTURALLY rather than accumulating one more
    /// allowlist entry: a brand-new `Expr` variant added in a future milestone, or
    /// any expression shape this round's own adversarial testing did not think of,
    /// defaults to heap-upgraded (safe, at worst wastefully) with ZERO code change
    /// here — it is never silently un-upgraded the way every one of the 10 prior
    /// shapes was.
    ///
    /// **Why "over-upgrading" costs nothing.** A heap-upgrade attempt on an
    /// expression that turns out NOT to be `Shape`/`BuiltinArray`/`Maybe`-typed is
    /// free, not merely cheap: `prepare_bg_arg_for_ctx` (`emit.rs`) only emits real
    /// work for those three resolved types — every other CODEGEN-resolved type
    /// (`Int`/`Bool`/`Float`/`String`/`map`/`union`/…) falls through to that
    /// function's own `_ => Ok((val, BgArgFreeKind::None))` no-op arm regardless of
    /// whether THIS function recorded it as needing upgrade. So marking more
    /// expressions `Give` than strictly necessary costs one extra typeck-time
    /// hashmap entry and zero extra LLVM IR. That asymmetry — a false "safe" is a
    /// live UAF; a false "unsafe" is free — is the entire reason default-deny is
    /// the correct default DIRECTION, independent of how precisely any one
    /// expression kind gets classified.
    ///
    /// The safe set (small and closed, per the dispatch's own default-deny
    /// architecture):
    /// - `Ident`: handled entirely by the separate liveness-based give/copy path in
    ///   `check_stmts` BEFORE this function is ever consulted for a given arg —
    ///   listed here defensively (fail SAFE, not silently unsafe, if some future
    ///   refactor ever reaches this function on an `Ident`).
    /// - `IntLit`/`StringLit`/`BoolLit`/`NumberLit`: always a scalar primitive by
    ///   their own AST shape — no expression of these kinds can ever be `Shape`.
    /// - `NoneLit`: always wrapped in an outer `Maybe`, never a bare `Shape`.
    /// - `PostfixOp { op: Copy, .. }` used directly as the spawn arg: codegen's own
    ///   `is_heap_arg` AST match (`emit.rs`) unconditionally heap-upgrades an
    ///   explicit `.copy()` BEFORE ever consulting `background_arg_inferred_ownership`
    ///   — recording it here too would be a redundant, dead entry, not a behavior
    ///   change either way, so it is recognized as its own already-handled case
    ///   rather than defaulting through the wildcard.
    /// - `Call` / `MethodCall`: the ONE pair that still consults the recursive
    ///   return-type resolver (`bg_call_return_type_readonly` / `bg_ufcs_return_type`
    ///   — UNCHANGED from FRAGO 020/021, reused rather than rewritten per
    ///   authoritative-derivation.md), but the result is read FAIL-CLOSED: safe
    ///   ONLY when the resolved type is AFFIRMATIVELY one of the narrow primitive
    ///   types `type_provably_not_shape` recognizes. An unresolved call (unknown
    ///   callee, or a generic whose type parameter never got seeded because a
    ///   nested argument's own `bg_expr_resolved_type` arm returns `None` — e.g.
    ///   `identity(c.copy())`'s `T` staying an unbound `TypeParam`) is NOT proof of
    ///   safety and falls through to `Give`. This is precisely what closes FRAGO
    ///   021 findings 3 and 4 WITHOUT adding a single new arm to the seeding
    ///   resolver: an inconclusive seed now fails closed instead of being silently
    ///   read as "not Shape."
    ///
    /// **`SelfValue` was REMOVED from this safe set in FRAGO 024 (round 8) — it is
    /// NOT a special case anymore, it rides the trailing wildcard like everything
    /// else below.** The prior claim here ("Yinz shapes are always passed by
    /// pointer, so `self` never independently materializes a fresh per-call temp")
    /// is true for the SINGLE-LEVEL case FRAGO 021 arm #15 actually tested (`give
    /// self`/`share self` spawned directly from an ordinary, non-backgrounded
    /// caller) but false for a NESTED spawn: a `give self` parameter whose OWNING
    /// function is itself reached via `background` (e.g. `background
    /// relay(makeCargo())` where `relay(give self: Cargo) { background
    /// self.haul() }`). There, `self`'s heap cell is freed by the OUTER task's own
    /// end-of-scope free ladder immediately after the inner fire-and-forget spawn
    /// returns (spawning does not wait for the child task to run), racing the
    /// inner task's delayed read of `self` — confirmed-live 14/14 (both `give
    /// self` and default `self`), isolated via an `Ident`-parameter control that
    /// correctly avoided the bug (the `Ident` liveness path in `check_stmts`
    /// always records SOME ownership entry for a plain-named parameter, forcing
    /// heap-upgrade at codegen; `SelfValue`'s blanket `true` recorded NONE). `self`
    /// now falls through to `Give` by default exactly like every other
    /// non-enumerated shape below — a redundant heap copy in the single-level case
    /// FRAGO 021 arm #15 tested (still correct, per the cost note above), and the
    /// fix that closes the nested-spawn race.
    ///
    /// Everything else defaults to `Give` via the trailing wildcard —
    /// `SelfValue` (see above), `StructLit` (finding 1), `FieldAccess` in BOTH its
    /// forms (the `.value` maybe-payload case AND FRAGO 021 finding 2's
    /// `MapEntry<K,Shape>.value`, AND the still-latent A/C1 `field != "value"`
    /// class), `IndexAccess`, `ArrayLit`,
    /// `MapLit`, `Is`, `InterpolatedString`, `Wait`, `Background`, `BinOp`,
    /// `UnaryOp`, `PostfixOp { op: Freeze, .. }`. Several of these ARE provably
    /// non-`Shape` by the same literal-AST-shape reasoning that makes the four
    /// literals above safe (`Is` is always `Bool`; `InterpolatedString` is always
    /// `String`; `Background` is always `Nothing`; `BinOp`/`UnaryOp` never dispatch
    /// to a user operator overload today — FRAGO 021's 22-arm audit confirmed all
    /// of these by exhaustive code read). They are deliberately NOT special-cased
    /// here anyway: per the cost note above, precision buys nothing at runtime, and
    /// this round's adversarial test set specifically exercises several of them to
    /// prove the WILDCARD — not a per-arm carve-out — is what protects them.
    ///
    /// A/C1 field-access shapes (`ship.cargo`, `field != "value"`) are deliberately
    /// NOT excluded from the wildcard even though their storage is ALREADY a
    /// counted `field_own` heap cell (FRAGO 011's separate, pre-existing
    /// protection): riding the default `Give` path produces one redundant shallow
    /// heap copy — the identical "byte-copy the struct into a fresh `ynz_alloc`'d
    /// cell" the Ident/Give path already performs for every ordinary Shape-typed
    /// give — not a new correctness risk, and excluding them would need a second
    /// classification check for no safety benefit. Simplicity wins here per the
    /// dispatch's own explicit latitude on this call.
    fn bg_arg_is_provably_safe(&self, arg: &Expr) -> bool {
        match arg {
            Expr::Ident(..) => true,
            Expr::IntLit(..)
            | Expr::StringLit(..)
            | Expr::BoolLit(..)
            | Expr::NumberLit(..)
            | Expr::NoneLit { .. } => true,
            Expr::PostfixOp {
                op: PostfixOpKind::Copy,
                ..
            } => true,
            Expr::Call(call) => matches!(
                self.bg_call_return_type_readonly(call),
                Some(ref t) if Self::type_provably_not_shape(t)
            ),
            Expr::MethodCall {
                receiver,
                method,
                args,
                ..
            } => matches!(
                self.bg_ufcs_return_type(receiver, method, args),
                Some(ref t) if Self::type_provably_not_shape(t)
            ),
            // SelfValue (FRAGO 024 — removed from the safe set; nested-spawn
            // free-ladder race), StructLit, FieldAccess (any field), IndexAccess,
            // ArrayLit, MapLit,
            // Is, InterpolatedString, Wait, Background, BinOp, UnaryOp,
            // PostfixOp{Freeze}, Error, and any future Expr variant: NOT provably
            // safe. Default-deny (FRAGO 022) — heap-upgrade.
            _ => false,
        }
    }

    /// The narrow, closed set of resolved types that can NEVER be — or, for this
    /// predicate's purposes, need not be treated as possibly being — a `Shape`
    /// value needing the spawner-frame heap-upgrade. Consulted ONLY by
    /// `bg_arg_is_provably_safe`'s `Call`/`MethodCall` arms to decide whether a
    /// SUCCESSFULLY resolved return type proves safety.
    ///
    /// Deliberately narrow: `Type::Maybe`/`Type::BuiltinArray`/`Type::MapEntry`/
    /// `Type::TypeParam`/`Type::Shape`/`Type::Dynamic`/union types are ALL excluded
    /// (return `false`) even where a specific instantiation might itself be
    /// provably safe (e.g. `array<int>`, `maybe<int>`) — the cost of a missed
    /// narrowing is zero (see `bg_arg_is_provably_safe`'s doc comment on why
    /// over-upgrading is free), so there is no reason to widen this past the exact
    /// cases FRAGO 022 needs to prove a `Call`/`MethodCall` result safe.
    fn type_provably_not_shape(t: &Type) -> bool {
        matches!(
            t,
            Type::Int
                | Type::Float
                | Type::Number { .. }
                | Type::Bool
                | Type::String
                | Type::Nothing
        )
    }

    /// The authoritative, side-effect-free, RECURSIVE resolver for "what type does
    /// this call expression return" — consulted by `bg_expr_resolved_type`'s `Call`
    /// arm (both for a spawn-site call itself and for any NESTED call argument, at
    /// any depth, since `bg_expr_resolved_type` routes back through this function).
    /// Recursive so a generic callee's type parameter can be bound by a
    /// call-materialized argument AT ANY NESTING DEPTH — `identity(x)`,
    /// `identity(identity(x))`, `identity(identity(identity(x)))`, … — instead of a
    /// fixed number of hand-unrolled levels that the next deeper nesting silently
    /// falls through (M7 completion-gate round 3, FRAGO 019).
    ///
    /// - **Concrete (non-generic) callee**: the declared return type directly — no
    ///   substitution needed.
    /// - **Generic callee** (resolved via the SAME sig_table/generic_fn_table split
    ///   the borrow-reject check's `.or_else` fallback and the outer `Expr::Call`
    ///   arm both already use — never a third lookup scheme): substitution is seeded
    ///   and applied by the shared `bg_apply_generic_return_subst` step below —
    ///   never a second scheme, and shared with `bg_ufcs_return_type`'s UFCS
    ///   resolution. A plain-`Call` form's argument list does NOT include an
    ///   explicit `self` argument (existing convention, unchanged by this round —
    ///   see `bg_ufcs_return_type`'s doc comment for why UFCS alignment differs).
    fn bg_call_return_type_readonly(&self, call: &CallExpr) -> Option<Type> {
        let Expr::Ident(fname, _) = &call.callee else {
            return None;
        };
        if let Some(sig) = self.sig_table.fns.get(fname.as_str()) {
            return Some(sig.ret.clone());
        }
        let gsig = self.generic_fn_table.fns.get(fname.as_str())?;
        let non_self_params: Vec<&Type> = gsig
            .params
            .iter()
            .filter(|(p, _)| p != "self")
            .map(|(_, ty)| ty)
            .collect();
        let aligned: Vec<(&Expr, &Type)> = call.args.iter().zip(non_self_params).collect();
        Some(self.bg_apply_generic_return_subst(gsig, call.type_args.as_ref(), &aligned))
    }

    /// The UFCS twin of `bg_call_return_type_readonly`, for a `receiver.method(args)`
    /// expression — consulted ONLY by `bg_expr_resolved_type`'s `MethodCall` arm.
    /// Normalizes identically to `background_spawn_call_form` / codegen's
    /// `synthesize_ufcs_call_expr`: the receiver fills the callee's FIRST parameter
    /// position. Unlike `bg_call_return_type_readonly`'s plain-`Call` alignment,
    /// this does NOT filter out a literal `self`-named parameter — the receiver IS
    /// that parameter's argument here, not an implicit extra, so filtering it would
    /// misalign every subsequent parameter against the wrong argument. `MethodCall`
    /// carries no explicit type-args syntax (unlike `CallExpr::type_args`), so
    /// `None` is passed for that slot. Same concrete-then-generic two-table lookup
    /// and the same shared `bg_apply_generic_return_subst` substitution step as
    /// `bg_call_return_type_readonly` — never a third resolution scheme.
    fn bg_ufcs_return_type(&self, receiver: &Expr, method: &str, args: &[Expr]) -> Option<Type> {
        if let Some(sig) = self.sig_table.fns.get(method) {
            return Some(sig.ret.clone());
        }
        let gsig = self.generic_fn_table.fns.get(method)?;
        let full_args: Vec<&Expr> = std::iter::once(receiver).chain(args.iter()).collect();
        let param_types: Vec<&Type> = gsig.params.iter().map(|(_, ty)| ty).collect();
        let aligned: Vec<(&Expr, &Type)> = full_args.into_iter().zip(param_types).collect();
        Some(self.bg_apply_generic_return_subst(gsig, None, &aligned))
    }

    /// Shared substitution-seed-and-apply step for a generic callee's declared
    /// return type, consumed by BOTH `bg_call_return_type_readonly` (plain `Call`)
    /// and `bg_ufcs_return_type` (UFCS `MethodCall`) — never a second scheme. The
    /// two callers differ ONLY in how they align arguments to declared parameters
    /// (plain-`Call` excludes any literal `self` parameter; UFCS includes the
    /// receiver AS `self`'s argument) — each resolves that alignment itself and
    /// hands this function the already-aligned `(arg-expr, declared-param-type)`
    /// pairs. Matches `check_generic_fn_call`'s own `unify_param`/
    /// `apply_substitution` machinery. Each argument's resolvable type is read via
    /// `bg_expr_resolved_type` — RECURSIVELY, so a nested call or UFCS chain at any
    /// depth can seed the substitution. Partial substitution is tolerated exactly as
    /// in `check_generic_fn_call`: an unresolved `TypeParam` stays a `TypeParam` and
    /// never matches `Shape`, so this can never false-admit.
    fn bg_apply_generic_return_subst(
        &self,
        gsig: &GenericFnSig,
        type_args: Option<&Vec<AstType>>,
        aligned_args: &[(&Expr, &Type)],
    ) -> Type {
        let mut subst: Substitution = HashMap::new();
        if let Some(type_args) = type_args {
            for (tp_name, ast_ty) in gsig.type_params.iter().zip(type_args.iter()) {
                if let AstType::Named(n, _) = ast_ty {
                    if self.shape_table.contains(n) {
                        subst.insert(tp_name.clone(), Type::Shape { name: n.clone() });
                    }
                }
            }
        }
        for (arg, param_ty) in aligned_args {
            if let Some(actual) = self.bg_expr_resolved_type(arg) {
                let _ = unify_param(param_ty, &actual, &mut subst);
            }
        }
        apply_substitution(&gsig.ret, &subst)
    }

    /// Normalize a `background` spawn target to its Call-form (callee ident, argument
    /// list): a plain call contributes its callee + args as-is; a shape-receiver method
    /// call (UFCS) contributes the method name + `[receiver, ...args]` — the typeck twin
    /// of codegen's `synthesize_ufcs_call_expr` spawn-site normalization
    /// (`background ship.haul()` IS `background haul(ship)`; never a second
    /// normalization scheme). BOTH spawn forms consume this one helper: the statement
    /// form's give/copy inference (`check_stmts`) and the handle form's ownership
    /// pre-record + callee resolution (`check_background_handle_spawn`). Without the
    /// receiver in the argument list its ident span never enters
    /// `background_arg_inferred_ownership`, codegen's Shape heap-upgrade gate skips it,
    /// and the spawned task reads the receiver through a raw pointer into the spawner's
    /// dead resume-fn stack frame once the spawner suspends — a use-after-free
    /// (M6 Phase 3c: FRAGO 024 statement form; FRAGO 025 handle form). The receiver's
    /// shape test reads the narrowing-aware `binding_ty_narrowed` — never a raw
    /// `scope.lookup`. A union receiver narrowed to a shape variant (its shape-ness
    /// comes from the `union_narrowed` overlay, the same overlay `binding_ty_narrowed`
    /// reads) is FAIL-CLOSED REJECTED with a teaching error here (FRAGO 026): the
    /// binding still holds the 16-byte `{tag, data}` union storage, so codegen's Shape
    /// heap-upgrade would `load` `sizeof(shape)` bytes from it — a confirmed
    /// out-of-bounds read (CWE-125), 48+ bytes past the storage for every variant.
    /// The durable fix (extracting the variant's payload from the union slot) is
    /// deferred as Future Requirements #21; until it lands, the spawn is a
    /// deterministic compile error, never a silent OOB (the Check 2b / FRAGO 005
    /// precedent: un-embeddable crossings teach, never ship silently wrong).
    /// Non-shape receivers (conduit/intrinsic method calls) are not UFCS function
    /// calls — the same exclusion codegen's normalization applies. Returns `None` for
    /// non-call targets, non-UFCS method calls, and the rejected narrowed-union case;
    /// the callee ident is `None` for a non-ident `Call` callee.
    fn background_spawn_call_form<'e>(
        &mut self,
        inner: &'e Expr,
    ) -> Option<(Option<&'e str>, Vec<&'e Expr>)> {
        match inner {
            Expr::Call(call) => {
                let callee = match &call.callee {
                    Expr::Ident(n, _) => Some(n.as_str()),
                    _ => None,
                };
                Some((callee, call.args.iter().collect()))
            }
            Expr::MethodCall {
                receiver,
                method,
                args,
                ..
            } => {
                let Expr::Ident(rname, rspan) = receiver.as_ref() else {
                    // fr23 (M7 Phase 9, FRAGO 016; default-deny FRAGO 022): a
                    // non-ident receiver IS a UFCS spawn worth normalizing (so
                    // ownership recording sees the receiver as argument 0)
                    // whenever it is NOT provably safe — codegen's
                    // `synthesize_ufcs_call_expr` already normalizes ANY
                    // shape-typed receiver regardless of what this side-effect-
                    // free classifier can resolve, so typeck's admission-
                    // recording mirror must be AT LEAST as broad. The OLD
                    // positive-allowlist gate here (`bg_arg_is_materialized_
                    // shape_temp`) reproduced the exact allowlist bug this FRAGO
                    // closes: FRAGO 021 finding 2 (`entry.value.haul()`, a
                    // `MapEntry<K,Shape>.value` receiver) fell through this exact
                    // gate because `bg_expr_resolved_type`'s narrow `.value` arm
                    // only recognizes a `maybe<Shape>` producer, not a
                    // `MapEntry.value` producer — reusing `bg_arg_is_provably_safe`
                    // (the SAME predicate the arg-admission loop below uses) fixes
                    // it for free: a `FieldAccess` is never in that predicate's
                    // safe set, so it is normalized here regardless of which
                    // `.value` producer it came from. Over-admitting a receiver
                    // that turns out NOT to be a real UFCS-to-user-function target
                    // is harmless: a non-existent callee name is rejected
                    // downstream by the ordinary `sig_table.fns` lookup
                    // (unaffected by this normalization), and a channel/MapEntry/
                    // number receiver is protected by its own UNCONDITIONAL
                    // codegen pre-gate regardless of what this function records.
                    if !self.bg_arg_is_provably_safe(receiver.as_ref()) {
                        return Some((
                            Some(method.as_str()),
                            std::iter::once(receiver.as_ref())
                                .chain(args.iter())
                                .collect(),
                        ));
                    }
                    return None;
                };
                let Some(Type::Shape { name: variant }) = self.binding_ty_narrowed(rname) else {
                    return None;
                };
                // FRAGO 026: the receiver's shape-ness comes from union-narrowing
                // (the binding is in the `union_narrowed` overlay — the exact source
                // `binding_ty_narrowed` read above), so the value is still the union's
                // storage, not the shape. Fail closed with a teaching error instead of
                // letting codegen's Shape heap-upgrade over-read it. NOTE: the
                // WHAT-INSTEAD deliberately steers to spawning on the original
                // shape-typed binding at the value's CREATION site (before the union
                // store) AND explicitly warns against re-binding the narrowed value:
                // probed live, `let inner: Circle = fig` copies the union storage
                // into a shape-sized binding — an OOB read that SIGSEGVs on a
                // pointer-field read, one binding over (Future Requirements #24).
                if self.active_union_narrowing(rname).is_some() {
                    // FRAGO 024 (round 8): this function is now called MULTIPLE
                    // times for the same spawn (the pre-recording loops in
                    // `check_stmts`/`check_background_handle_spawn` AND the
                    // generic `Expr::Background` arm's structural admission
                    // backstop) — dedup by span so the diagnostic fires exactly
                    // once per spawn instead of once per call site.
                    if self
                        .bg_union_narrowed_diag_spans
                        .insert((rspan.start, rspan.end))
                    {
                        self.diags.push(Diagnostic::error(
                            rspan.clone(),
                            format!(
                                "a union value narrowed to `{variant}` cannot yet be used \
                                 as a `background` receiver."
                            ),
                            format!(
                                "Start the background task where the `{variant}` value is \
                                 created, before it is stored into the union — call \
                                 `background <binding>.{method}()` on the original \
                                 `{variant}`-typed binding at that point. Do not copy \
                                 `{rname}` into a new `{variant}`-typed binding here (for \
                                 example, `let inner: {variant} = {rname}`): inside this \
                                 `is` arm `{rname}` is still the union, so the new binding \
                                 would hold the union's storage, not a `{variant}` value."
                            ),
                            format!(
                                "Inside an `is {variant}` arm, `{rname}` still holds the \
                                 whole union — which variant it is plus that variant's \
                                 data — not a standalone `{variant}` value. The compiler \
                                 cannot yet copy the variant's data out of a union to hand \
                                 the background task its own `{variant}`, so it stops here \
                                 instead of starting the task with wrong or unsafe data."
                            ),
                        ));
                    }
                    return None;
                }
                Some((
                    Some(method.as_str()),
                    std::iter::once(receiver.as_ref())
                        .chain(args.iter())
                        .collect(),
                ))
            }
            _ => None,
        }
    }

    /// v0.3-M4 Phase 2: typecheck `let h = background fn(...)` and compute the handle type.
    ///
    /// Runs the standard `Expr::Background` checks (kernel gate, must-wrap-a-call, borrow
    /// rejects, large-copy warnings) via `infer_expr`, then derives the handle type from
    /// the spawned callee's signature:
    /// - `result` = the callee's SUCCESS type (the `T` of `-> T errors`, or the plain
    ///   return type) — `.receive()` returns `T errors`;
    /// - `msg_elem` = the element type of the callee's first `channel<T>` parameter
    ///   (the conduit `h.send(v)` feeds), `None` when it has no channel parameter.
    ///
    /// The callee must be a SUSPENDING function: the handle substrate is an independent
    /// joinable Tokio task driving a state-machine frame (never a `CpuJoinHandle` — trap
    /// door 1a). A non-suspending (pure-CPU) callee is rejected with a teaching error;
    /// the registry records the deferral (`background-handle-nonsuspending-callee`).
    fn check_background_handle_spawn(
        &mut self,
        inner: &Expr,
        bg_span: &SourceSpan,
        annotation: Option<&AstType>,
        full_value: &Expr,
        remaining: &[Stmt],
    ) -> Type {
        if let Some(ann) = annotation {
            // A task handle has no typeable source annotation in v0.3 — the binding's type
            // is inferred from the spawn expression.
            let _ = self.ast_type_to_type(ann);
            self.diags.push(Diagnostic::error(
                bg_span.clone(),
                "A background task handle has no type annotation — drop the annotation.",
                "Write `let h = background fn(...)` without a type annotation.",
                "The handle's type is figured out automatically from the spawned function's \
                 signature; there is no way to write it in source in v0.3.",
            ));
        }

        // Pre-record inferred ownership for plain-ident args BEFORE the Background arm's
        // large-copy warning reads it. The spawn target is normalized to its Call-form first
        // (`background_spawn_call_form` — the one normalization both spawn forms consume), so
        // a UFCS shape receiver registers exactly like a Call-form arg: its span entering
        // `background_arg_inferred_ownership` is what gates codegen's Shape heap-upgrade.
        // Without it the receiver rides into the task as a raw pointer to the spawner's dead
        // resume-fn frame — the FRAGO 025 handle-form twin of the FRAGO 024 statement-form
        // use-after-free.
        //
        // The labels come from the ONE shared recording function, with the statements after
        // this `let` in hand, so a last-use binding is `Give` (and consumed below) exactly as
        // on the statement form. An Arc entry the group admission already placed (the
        // `check_stmts` loop runs it before this `let` is checked) is never overwritten.
        let spawn = self.record_spawn_arguments(inner, Some(remaining));

        // Standard Background checks (kernel gate, call enforcement, borrow rejects,
        // large-copy warnings). Its Type::Nothing result is replaced below.
        let _ = self.infer_expr(full_value, None);
        if let Some(spawn) = &spawn {
            self.consume_spawn_gives(spawn);
        }

        // Resolve the spawned callee's signature for the handle type — from the SAME
        // Call-form normalization (a UFCS spawn's callee is the method name: `haul` in
        // `let h = background barge.haul()`).
        let call_form = self.background_spawn_call_form(inner);
        let callee_name = call_form
            .as_ref()
            .and_then(|(callee, _)| callee.map(str::to_string));
        let Some(callee_name) = callee_name else {
            // No user-defined callee to derive a handle type from: a non-call target
            // (the Background arm's must-wrap-a-call error already fired), a non-ident
            // `Call` callee, or a non-UFCS method call (a non-shape receiver — a
            // conduit/intrinsic method is not a user function). The binding stays
            // `Type::Error` so later uses of the handle do not cascade.
            return Type::Error;
        };
        let Some((suspends, signature_ret, params)) = self
            .sig_table
            .fns
            .get(&callee_name)
            .map(|sig| (sig.suspends, sig.ret.clone(), sig.params.clone()))
        else {
            self.diags.push(Diagnostic::error(
                bg_span.clone(),
                format!(
                    "`{callee_name}` is not a user-defined function — a task handle needs one."
                ),
                "Spawn a function you defined: `let h = background worker(...)`.",
                "The handle form runs a whole function as an independent task and collects \
                 its completion value; built-in operations have nothing to collect.",
            ));
            return Type::Error;
        };
        if !suspends {
            self.diags.push(Diagnostic::error(
                bg_span.clone(),
                format!(
                    "`{callee_name}` never suspends — the handle form needs a suspending function in v0.3."
                ),
                format!(
                    "Either drop the `let` (fire-and-forget `background {callee_name}(...)` works \
                     for CPU-bound functions), or make `{callee_name}` suspending (it suspends if \
                     it uses `wait`, a channel, or calls a function that does)."
                ),
                "A handled task runs on the scheduler's cooperative pool, which drives \
                 functions that can suspend and resume. A function that never suspends runs \
                 on the CPU pool instead, where there is no handle to collect from yet — \
                 that support ships in a later milestone \
                 (`background-handle-nonsuspending-callee` in the feature registry).",
            ));
            return Type::Error;
        }

        // The length typeck worked out for a `fixed` return written without one.
        let ret = self.seeded_return_type(&callee_name, &signature_ret);
        let result = match &ret {
            Type::ErrorsCapable { inner } => inner.clone(),
            other => Box::new(other.clone()),
        };
        let msg_param_index = params
            .iter()
            .position(|(_, t)| matches!(t, Type::BuiltinChannel { .. }));
        let msg_elem = msg_param_index.and_then(|i| match &params[i].1 {
            Type::BuiltinChannel { elem } => Some(elem.clone()),
            _ => None,
        });
        // v0.3-M8 Phase 4 (`HandleChannelArgNeedsBinding`, a hard compile ERROR — FRAGO 009
        // ruling 2): the argument that binds the callee's FIRST `channel<T>` parameter — the
        // channel `h.send` feeds — must be a named binding, or nothing outside the task can
        // ever `close()` it (a handle has no `close()`; `commands.close()` is the act). Only
        // the handle form: the statement form with a call-materialized channel is a
        // single-holder degenerate shape the child alone produces and consumes.
        if let (Some(i), Some((_, args))) = (msg_param_index, &call_form) {
            if let Some(arg) = args.get(i) {
                if !matches!(arg, Expr::Ident(..)) {
                    let text = expr_source_text(arg);
                    self.diags.push(registry_diag(
                        arg.span().clone(),
                        DiagnosticKind::HandleChannelArgNeedsBinding,
                        &[("callee", &callee_name), ("expr", &text)],
                    ));
                }
            }
        }
        let handle_ty = Type::BackgroundHandle { result, msg_elem };
        // Overwrite the Background expression's recorded type (the generic arm stored
        // `nothing`) so codegen and later reads see the handle type.
        let vspan = full_value.span();
        self.expr_types
            .insert((vspan.start, vspan.end), handle_ty.clone());
        handle_ty
    }

    fn check_assign(
        &mut self,
        target: &str,
        target_span: &SourceSpan,
        value: &Expr,
        statement_span: &SourceSpan,
    ) {
        self.note_binding_use(target, target_span);
        let value_ty = self.infer_expr(value, None);

        match self.scope.lookup(target) {
            None => {
                let mut candidates: Vec<&str> = self.scope.all_names();
                candidates.extend(self.sig_table.all_names());
                self.diags.push(make_not_defined_diag(
                    target,
                    target_span.clone(),
                    &candidates,
                    format!("Declare it first: `let {target} = ...`"),
                    "You can only assign to variables that have been declared with `let`.",
                ));
            }
            Some(entry) if entry.is_param => {
                self.diags.push(Diagnostic::error(
                    target_span.clone(),
                    format!("`{target}` is a parameter — parameters cannot be reassigned."),
                    format!("To work with a modified value, declare a new variable: `let my_{target} = {target}`"),
                    "In Yinz, function parameters are read-only by default. If you need to mutate the value, declare a `let` binding: `let my_name = name` then modify `my_name` instead.",
                ));
            }
            Some(entry) if entry.is_loop_var => {
                self.diags.push(Diagnostic::error(
                    target_span.clone(),
                    format!("`{target}` is the loop variable — it cannot be changed inside the loop body."),
                    format!("Declare a separate variable if you need a counter: `let count = {target}`"),
                    "The loop variable steps through values automatically each iteration. Changing it inside the body would cause confusing behavior.",
                ));
            }
            Some(entry) if entry.is_const => {
                self.diags.push(Diagnostic::error(
                    target_span.clone(),
                    format!(
                        "`{target}` cannot be changed — it was declared with `const`."
                    ),
                    format!(
                        "Change `const {target} = ...` to `let {target} = ...` if you need to reassign it."
                    ),
                    "`const` declares a value that never changes. Use `let` when the value needs to be updated.",
                ));
            }
            Some(entry) => {
                let bound_ty = entry.ty.clone();
                // The binding EVENT for a reassignment (`IMP-ownership.md` "Binding
                // events", `Stmt::Assign` row — the SECOND caller of the one rule
                // `check_let` applies): the entry LEAVES its old alias class (the class
                // keeps its other members and their consumed state — they still hold the
                // old value), its consumed state is CLEARED (a consumed name that is
                // reassigned names a NEW value — revive-on-reassign: `eat(rows); rows =
                // [4, 5]; rows.count()` is a correct program), and it joins the new value's
                // class per the initializer table.
                let event = self.binding_event_origin(
                    value,
                    target,
                    None,
                    &format!("{target} = {{value}}"),
                );
                let declaration = self.declaration_of(target);
                self.transfers_note_reassign(
                    declaration.as_ref(),
                    &event,
                    Some((value.span().start, value.span().end)),
                );
                if let Some(declaration) = &declaration {
                    self.release
                        .note_reassign(statement_span, declaration.clone());
                }
                // A reassignment names a NEW value, so the binding is no longer given away, and
                // takes the new value's origin and class, on the path that reaches here only; a
                // branch join decides what holds after it (`Scope::rebind`,
                // `Scope::end_branches`).
                self.scope.rebind(target, event.origin, event.alias_class);
                if value_ty != Type::Error && value_ty != bound_ty {
                    let (bound_name, value_name) = type_names_for_mismatch(&bound_ty, &value_ty);
                    self.diags.push(Diagnostic::error(
                        value.span().clone(),
                        format!("Cannot store a `{value_name}` in `{target}` — it holds `{bound_name}`."),
                        format!("The value must be a `{bound_name}`."),
                        format!(
                            "`{target}` was declared as `{bound_name}`. Storing a `{value_name}` in it would change its type."
                        ),
                    ));
                }
            }
        }
    }

    fn check_stmt_if(&mut self, cond: &Expr, body: &Block) {
        let cond_ty = self.infer_expr(cond, None);
        if cond_ty != Type::Error && cond_ty != Type::Bool {
            self.diags.push(Diagnostic::error(
                cond.span().clone(),
                format!("The condition of an `if` must be `Boolean`, but this is `{}`.", type_name(&cond_ty)),
                "Write a comparison that produces `true` or `false`, e.g. `x > 0`.",
                "`if` branches on whether the condition is `true` or `false`. Any other type cannot be used as a condition.",
            ));
        }

        // Flow-sensitive narrowing: if condition is `m.exists()`, mark `m` as known-non-none
        // inside the if body so `.value` is allowed without another guard.
        let narrowed = self.extract_exists_binding(cond);
        for name in &narrowed {
            self.maybe_non_none.insert(name.clone());
        }

        // M7 P3a: if condition is `x.failed()`, mark `x` as "consumed by failed check"
        // inside the if body. After the block, `x` is narrowed to success.
        //
        // v0.3 concurrency hardening Phase 3 (FRAGO 002 cluster C3): resolved to the CURRENT
        // binding's alias class here, before `self.scope.push()` opens the guarded block. A
        // shadowing inner `let x = ...` inside that block mints its own fresh alias class
        // (`binding_event_origin`, same mechanism `Scope`'s use-after-give tracking uses), so
        // it is never a member of `failed_binding_classes` and cannot inherit the outer `x`'s
        // checked status — the compile-time hole `check_errors_field_needs_failed_check` used
        // to have when this was keyed by the bare name "x".
        let failed_binding = self.extract_failed_binding(cond);
        let failed_binding_classes: Vec<u64> = failed_binding
            .iter()
            .filter_map(|name| self.scope.lookup(name).map(|e| e.alias_class))
            .collect();
        for class in &failed_binding_classes {
            self.errors_consumed.insert(*class);
        }
        // v0.3-M8 Phase 4 fix round 3: the binding is inside the TRUE branch of its own
        // `.failed()` check for the extent of this body — the one shape REF-errors.md
        // admits for reading `.message`/`.suggestions`/`.trace`/`.source` (see
        // `errors_failed_true_branch`'s doc comment). Pushed here, popped below —
        // strictly nested with the `check_stmts(body)` call between them.
        for class in &failed_binding_classes {
            self.errors_failed_true_branch.push(*class);
        }

        // The body runs on one path; the other path (condition false) enters no arm.
        self.scope.begin_branches(BranchKind::If);
        self.check_branch_body(body);
        self.scope.end_branches(true);

        for class in &failed_binding_classes {
            debug_assert_eq!(
                self.errors_failed_true_branch.last(),
                Some(class),
                "errors_failed_true_branch push/pop must nest strictly around check_stmts(body)"
            );
            self.errors_failed_true_branch.pop();
        }

        // Remove narrowing flags after the block exits.
        for name in &narrowed {
            self.maybe_non_none.remove(name.as_str());
        }

        // M7 P3a: after `if (x.failed()) { ... }`, narrow `x` to success for subsequent code.
        for class in &failed_binding_classes {
            self.errors_success_narrowed.insert(*class);
        }
    }

    /// M7 P3a: extract the binding name from a `.failed()` condition.
    ///
    /// Matches `x.failed()` → `vec!["x"]` so the if-body can use error fields
    /// and subsequent code sees `x` narrowed to its success type.
    fn extract_failed_binding(&self, cond: &Expr) -> Vec<String> {
        if let Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } = cond
        {
            if method == "failed" && args.is_empty() {
                if let Expr::Ident(name, _) = receiver.as_ref() {
                    // Only extract when the binding is actually ErrorsCapable.
                    if let Some(entry) = self.scope.lookup(name) {
                        if matches!(entry.ty, Type::ErrorsCapable { .. }) {
                            return vec![name.clone()];
                        }
                    }
                }
            }
        }
        Vec::new()
    }

    /// Extract the binding name from an `.exists()` condition for flow-sensitive narrowing.
    ///
    /// Matches `m.exists()` → `vec!["m"]` so the if-body can use `m.value`.
    /// Any other form returns an empty vec.
    fn extract_exists_binding(&self, cond: &Expr) -> Vec<String> {
        if let Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } = cond
        {
            if method == "exists" && args.is_empty() {
                if let Expr::Ident(name, _) = receiver.as_ref() {
                    return vec![name.clone()];
                }
            }
        }
        Vec::new()
    }

    /// Extract the binding name from a NEGATED `.exists()` condition for early-return narrowing.
    ///
    /// Matches `!m.exists()` → `vec!["m"]` — after this if-block always returns,
    /// `m` is non-none for the rest of the enclosing block.
    fn extract_negated_exists_binding(&self, cond: &Expr) -> Vec<String> {
        if let Expr::UnaryOp {
            op: ynz_ast::nodes::UnaryOpKind::Not,
            operand,
            ..
        } = cond
        {
            return self.extract_exists_binding(operand);
        }
        Vec::new()
    }

    fn check_stmt_match(&mut self, scrutinee: &Expr, arms: &[MatchArm], else_arm: Option<&Block>) {
        let scrutinee_ty = self.infer_expr(scrutinee, None);
        self.scope.begin_branches(BranchKind::Match);

        for arm in arms {
            match &arm.pattern.kind {
                MatchPatternKind::Value(pat_expr) => {
                    let pat_ty = self.infer_expr(pat_expr, Some(&scrutinee_ty));
                    // Int literal as an arm pattern against a `number`
                    // scrutinee — the hinted infer silently types it `number`
                    // and the LLVM verifier rejects the raw-i64
                    // `ynz_decimal_compare` operand at codegen (#14).
                    if self.reject_int_literal_number_slot(
                        NumberSlotRole::MatchArm,
                        &scrutinee_ty,
                        pat_expr,
                    ) {
                        continue;
                    }
                    if pat_ty != Type::Error
                        && scrutinee_ty != Type::Error
                        && pat_ty != scrutinee_ty
                    {
                        self.diags.push(Diagnostic::error(
                            pat_expr.span().clone(),
                            format!(
                                "This arm pattern is `{}`, but the matched value is `{}`.",
                                type_name(&pat_ty),
                                type_name(&scrutinee_ty)
                            ),
                            format!(
                                "Use a `{}` literal or expression as the pattern.",
                                type_name(&scrutinee_ty)
                            ),
                            "Each arm pattern must have the same type as the value being matched.",
                        ));
                    }
                }
                // Is: M6 union narrowing — validate variant, narrow inside arm body.
                MatchPatternKind::Is(type_path) => {
                    self.check_is_arm_pattern(&scrutinee_ty, type_path, &arm.pattern.span);
                    // Narrowing: inside this arm's body, the scrutinee binding is narrowed.
                    // We push a scope with the narrowed type for the binding if we can identify it.
                    // (Full binding-name extraction is P3b — basic case: scrutinee is a direct Ident)
                    let narrowed_name = simple_ident_name(scrutinee).map(|s| s.to_string());
                    // The overlay the arm replaces, put back at the arm's end: a nested arm on a
                    // same-named shadowing binding must not drop the outer binding's narrowing.
                    let mut enclosing_narrowing = None;
                    if let Some(ref name) = narrowed_name {
                        if let Some(narrowed_binding) = self.scope.lookup(name) {
                            let defined_at = narrowed_binding.defined_at.clone();
                            enclosing_narrowing = self.union_narrowed.insert(
                                name.clone(),
                                (
                                    Type::Shape {
                                        name: type_path.name.clone(),
                                    },
                                    defined_at,
                                ),
                            );
                        }
                    }
                    self.check_branch_body(&arm.body);
                    if let Some(ref name) = narrowed_name {
                        match enclosing_narrowing {
                            Some(enclosing) => {
                                self.union_narrowed.insert(name.clone(), enclosing);
                            }
                            None => {
                                self.union_narrowed.remove(name);
                            }
                        }
                    }
                    continue; // skip the standard scope push/pop below
                }
                // OptionName: M6 options multi-case arm.
                MatchPatternKind::OptionName(variant_name) => {
                    self.check_option_name_arm(&scrutinee_ty, variant_name, &arm.pattern.span);
                }
            }
            self.check_branch_body(&arm.body);
        }

        // Exhaustiveness check for options multi-case.
        if let Type::Options { name: opts_name } = &scrutinee_ty {
            if let Some(entry) = self.options_table.get(opts_name) {
                let covered: std::collections::HashSet<&str> = arms
                    .iter()
                    .filter_map(|arm| {
                        if let MatchPatternKind::OptionName(v) = &arm.pattern.kind {
                            Some(v.as_str())
                        } else {
                            None
                        }
                    })
                    .collect();
                if else_arm.is_none() {
                    let missing: Vec<&str> = entry
                        .variants
                        .iter()
                        .filter(|v| !covered.contains(v.as_str()))
                        .map(String::as_str)
                        .collect();
                    if !missing.is_empty() {
                        self.diags.push(Diagnostic::error(
                            scrutinee.span().clone(),
                            format!(
                                "Non-exhaustive options multi-case — `{}` has {} variants; {} are not handled: {}.",
                                opts_name,
                                entry.variants.len(),
                                missing.len(),
                                missing.join(", ")
                            ),
                            format!("Add the missing arms (e.g. `{} =>`) or add an `else =>` default arm.", missing[0]),
                            "The compiler knows every variant at compile time. A missing arm means some values would silently fall through — likely a bug.",
                        ));
                    }
                }
            }
        }

        // M6: Union exhaustiveness check for `Is` arms.
        if let Type::Union { variants } = &scrutinee_ty {
            let covered: std::collections::HashSet<String> = arms
                .iter()
                .filter_map(|arm| {
                    if let MatchPatternKind::Is(tp) = &arm.pattern.kind {
                        Some(tp.name.clone())
                    } else {
                        None
                    }
                })
                .collect();
            if else_arm.is_none() {
                // Every variant an `is` arm does not name is unhandled, shape or not. Two
                // exemptions, each because no arm CAN name the variant:
                //   - `nothing` is the absent case of `T | nothing`; there is no `is nothing`
                //     arm, and skipping the absent case is the defined "only if present"
                //     idiom (no data is dropped), so it never needs an `else`.
                //   - a non-shape variant (`int`, `string`, …) is also unnameable today — the
                //     `is` arm accepts shape variants only (`check_is_arm_pattern`) — so it can
                //     only be handled by `else =>`, which is why it is reported rather than
                //     exempted: skipping it would silently drop a real value.
                let missing: Vec<(String, bool)> = variants
                    .iter()
                    .filter_map(|v| match v {
                        Type::Nothing => None,
                        Type::Shape { name } if covered.contains(name) => None,
                        Type::Shape { name } => Some((name.clone(), true)),
                        other => Some((type_name(other), false)),
                    })
                    .collect();
                if !missing.is_empty() {
                    let missing_names: Vec<String> =
                        missing.iter().map(|(name, _)| name.clone()).collect();
                    // Only suggest what compiles today: an `is` arm names a shape variant
                    // only, so a non-shape variant is handled by `else =>`.
                    let what_instead = match missing.iter().find(|(_, is_shape)| *is_shape) {
                        Some((shape_name, _)) => format!(
                            "Add the missing arms (e.g. `is {shape_name} =>`) or add an `else =>` default arm."
                        ),
                        None => format!(
                            "Add an `else =>` default arm to handle {}.",
                            missing_names.join(", ")
                        ),
                    };
                    self.diags.push(Diagnostic::error(
                        scrutinee.span().clone(),
                        format!(
                            "Non-exhaustive union multi-case — {} variant{} not handled: {}.",
                            missing.len(),
                            if missing.len() == 1 { " is" } else { "s are" },
                            missing_names.join(", ")
                        ),
                        what_instead,
                        "The compiler knows every union variant at compile time. A missing arm means some values silently fall through — likely a bug.",
                    ));
                }
            }
        }

        if let Some(else_body) = else_arm {
            self.check_branch_body(else_body);
        }
        // A path enters no arm unless the arms cover every value (`match_covers_every_value`).
        let exhaustive = else_arm.is_some() || self.match_covers_every_value(&scrutinee_ty, arms);
        self.scope.end_branches(!exhaustive);
    }

    /// True only when `arms` (no `else`) provably cover every value of `scrutinee_ty`: an options
    /// type whose every variant has its arm, or a union whose every variant is a shape with its
    /// `is` arm. Decided from the arms themselves, not from the exhaustiveness diagnostics above:
    /// those skip a union's non-shape variants (`Circle | int` with only `is Circle` is not
    /// diagnosed), and the branch join must not believe a path enters an arm when it may not.
    /// O(arms + variants) time.
    fn match_covers_every_value(&self, scrutinee_ty: &Type, arms: &[MatchArm]) -> bool {
        match scrutinee_ty {
            Type::Options { name } => {
                let Some(entry) = self.options_table.get(name) else {
                    return false;
                };
                entry.variants.iter().all(|variant| {
                    arms.iter().any(|arm| {
                        matches!(&arm.pattern.kind, MatchPatternKind::OptionName(covered) if covered == variant)
                    })
                })
            }
            Type::Union { variants } => variants.iter().all(|variant| match variant {
                Type::Shape { name } => arms.iter().any(|arm| {
                    matches!(&arm.pattern.kind, MatchPatternKind::Is(type_path) if &type_path.name == name)
                }),
                _ => false,
            }),
            _ => false,
        }
    }

    /// One arm of an open branch point (an `if` body, a match arm): its own frame, and what it
    /// revived is handed to the join. Not for loops, which interleave the loop-carried check.
    fn check_branch_body(&mut self, body: &Block) {
        self.scope.push();
        self.scope.begin_arm();
        self.check_stmts(&body.stmts);
        self.end_branch_arm(body);
        self.scope.pop();
    }

    /// Close the arm `body` of the open branch point: an arm that always returns never reaches the
    /// join. O(size of `body`) for the return-path analysis.
    fn end_branch_arm(&mut self, body: &Block) {
        self.record_exit(EdgeKind::BlockEnd, &body.span, body.span.end, Vec::new());
        let returns = crate::return_paths::analyze_stmts(&body.stmts).all_paths_return;
        self.scope.end_arm(returns);
    }

    fn check_stmt_while(&mut self, cond: &Expr, body: &Block) {
        // The loop is open before the condition is checked: the condition runs at the top of
        // EVERY pass, so a give made in it (`while (ok(x))` with `ok(give rows)`) reaches the next
        // pass exactly as a give in the body does.
        self.scope.push();
        let loop_mark = self.begin_loop_body();
        let cond_ty = self.infer_expr(cond, None);
        if cond_ty != Type::Error && cond_ty != Type::Bool {
            self.diags.push(Diagnostic::error(
                cond.span().clone(),
                format!("The condition of a `while` loop must be `Boolean`, but this is `{}`.", type_name(&cond_ty)),
                "Write a comparison that produces `true` or `false`, e.g. `x > 0`.",
                "`while` loops until the condition becomes `false`. Any other type cannot be used as a condition.",
            ));
        }
        // The body's branch point opens AFTER the condition: the condition also runs on the path
        // that leaves the loop (the last check that is false), so its gives hold on every path
        // after the loop, the zero-trip one included. A body may run zero times: a reassignment
        // in it covers only its own pass.
        self.scope.begin_branches(BranchKind::Loop);
        self.scope.begin_arm();
        self.check_stmts(&body.stmts);
        self.end_loop_body(loop_mark, Some(cond), body);
        self.end_branch_arm(body);
        self.scope.pop();
        self.scope.end_branches(true);
    }

    fn check_stmt_for(&mut self, var: &str, var_span: &SourceSpan, iter: &Expr, body: &Block) {
        let iter_ty = self.infer_expr(iter, None);

        // M7 P3c: Iterable<T> protocol dispatch. Each built-in collection type
        // maps to an element type. User shapes are checked for a next() function
        // matching the Iterable<T> contract.
        let elem_ty = match &iter_ty {
            Type::Range { element, .. } => *element.clone(),
            Type::BuiltinArray { elem } => *elem.clone(),
            Type::BuiltinFixed { elem, .. } => *elem.clone(),
            Type::BuiltinMap { key, val } => Type::MapEntry {
                key: key.clone(),
                val: val.clone(),
            },
            // M7 P3c: string iteration yields one code-point string per step.
            Type::String => Type::String,
            // M7 P3c: user shape iteration — requires a standalone next() function
            // whose return type is maybe<T>. The element type T is extracted from it.
            Type::Shape { name } => self.infer_iterable_element_for_shape(name, iter.span()),
            Type::Error => Type::Error,
            other => {
                self.diags.push(Diagnostic::error(
                    iter.span().clone(),
                    format!("`for` loops over `{}` are not supported.", type_name(other)),
                    "Use `range(...)`, iterate over `Array<T>`, `Fixed<T>`, `Map<K, V>`, `String`, or a shape that follows `Iterable<T>`.",
                    "For custom types, define `function next(lend self: YourShape) -> Maybe<T>` to make them iterable.",
                ));
                Type::Error
            }
        };

        let hands_rows_over = self.loop_hands_rows_over(iter, &iter_ty, body);
        // A string row is not consumed by its store (a string store never reaches `check_transfer`):
        // the loop variable keeps the list's class and `Origin::Cell`, and the one store that is
        // the row's last read hands it over (`record_string_row_handover`).
        let consumes_row = hands_rows_over && !matches!(elem_ty, Type::String);
        self.scope.begin_branches(BranchKind::Loop);
        self.scope.push();
        self.scope.begin_arm();
        // A loop variable is one CELL of the iterated value — never transferable — and joins
        // the alias class of every binding the iterated value reaches (if a root is given away,
        // the cells go with it). Computed before the variable is declared: `for (a in a.items)`.
        let iterated_holders = self.heap_holders_of(iter);
        let alias_class = match iterated_holders
            .iter()
            .find_map(|(name, _)| self.scope.class_of(name))
        {
            // A row the loop hands over is consumed on its own: handing it over must not consume
            // the list (the persisted record below still joins it to the list as a piece).
            _ if consumes_row => self.scope.new_class(),
            Some(kept) => {
                for (name, _) in &iterated_holders {
                    if let Some(other) = self.scope.class_of(name) {
                        self.scope.merge_classes(kept, other);
                    }
                }
                kept
            }
            None => self.scope.new_class(),
        };
        let cell_reason = match iterated_holders.first() {
            Some((root, _)) => format!("one cell of `{root}`, which this loop is walking"),
            None => "one cell of the value this loop is walking".to_string(),
        };
        self.declare_binding(
            var.to_string(),
            ScopeEntry {
                ty: elem_ty,
                is_const: false,
                is_param: false,
                param_ownership: None,
                is_loop_var: true,
                consumed: None,
                consumed_on_every_path: false,
                origin: if consumes_row {
                    Origin::HandOverCell(cell_reason)
                } else {
                    Origin::Cell(cell_reason)
                },
                alias_class,
                defined_at: var_span.clone(),
            },
        );
        if hands_rows_over {
            self.loop_row_handovers
                .insert_loop(var_span.start, var_span.end);
            if !consumes_row {
                if let Some(last_read) = last_ident_read_in_stmts(&body.stmts, var) {
                    self.handover_string_last_read.insert(
                        (var_span.start, var_span.end),
                        (last_read.start, last_read.end),
                    );
                }
            }
        }
        if let Some(declaration) = self.declaration_of(var) {
            for (_, holder) in &iterated_holders {
                self.transfers.join(&declaration, holder, None);
            }
        }
        let loop_mark = self.begin_loop_body();
        self.check_stmts(&body.stmts);
        // After the body, so the receiver types of its method calls are known.
        self.check_walked_list_kept(var, iter, &iter_ty, body);
        self.end_loop_body(loop_mark, None, body);
        self.end_branch_arm(body);
        self.scope.pop();
        self.scope.end_branches(true);
    }

    /// Refuse a loop whose body frees the list it is walking (`crate::walked_place`): an
    /// assignment to the root binding, a prefix of the walked place or an element it walks
    /// through, or a call that passes the root or a prefix to a function that writes that place
    /// (`FunctionSig::written_param_places`). The binding or field path the body assigns exactly
    /// stays legal: codegen holds that list (`Cg::begin_loop_held`). One refusal per loop: the
    /// first write found, the fix is the same copy for all of them.
    ///
    /// O(size of the loop body * path length) time.
    fn check_walked_list_kept(
        &mut self,
        loop_variable: &str,
        iter: &Expr,
        iter_ty: &Type,
        body: &Block,
    ) {
        if !matches!(
            iter_ty,
            Type::BuiltinArray { .. }
                | Type::BuiltinFixed { .. }
                | Type::BuiltinMap { .. }
                | Type::String
        ) {
            return;
        }
        let Some(walked) = crate::walked_place::walked_place_steps(iter) else {
            return;
        };
        let direct_write = crate::walked_place::assignment_freeing_walked_list(body, &walked).map(
            |(span, written)| {
                let released = crate::walked_place::place_text(&written);
                (span.clone(), format!("assigns `{released}`"), released)
            },
        );
        let Some((span, write, released)) =
            direct_write.or_else(|| self.call_freeing_walked_list(body, &walked))
        else {
            return;
        };
        let walked_text = expr_source_text(iter);
        let walked_kind = match iter_ty {
            Type::BuiltinMap { .. } => "map",
            Type::String => "string",
            _ => "list",
        };
        let copy_name = match walked.last() {
            Some(crate::walked_place::PlaceStep::Field(name))
            | Some(crate::walked_place::PlaceStep::Root(name)) => format!("{name}Copy"),
            _ => match walked.first() {
                Some(crate::walked_place::PlaceStep::Root(name)) => format!("{name}Copy"),
                _ => "walkedCopy".to_string(),
            },
        };
        self.diags.push(registry_diag(
            span,
            DiagnosticKind::WalkedListWrittenInLoop,
            &[
                ("loopVariable", loop_variable),
                ("walked", walked_text.as_str()),
                ("walkedKind", walked_kind),
                ("write", write.as_str()),
                ("released", released.as_str()),
                ("copyName", copy_name.as_str()),
            ],
        ));
    }

    /// The first call in `body` that passes the walked root, or a prefix of the walked place, to a
    /// parameter whose function writes the walked place or a prefix of it: where the call is, how
    /// the diagnostic words it, and the place it writes. A callee the call form cannot name (a
    /// generic one, a method of another receiver type) is not a user function here and is skipped.
    ///
    /// O(size of the body * path length * written places) time.
    fn call_freeing_walked_list(
        &self,
        body: &Block,
        walked: &[crate::walked_place::PlaceStep<'_>],
    ) -> Option<(SourceSpan, String, String)> {
        let mut found = None;
        for stmt in &body.stmts {
            crate::walked_place::visit_calls_in_stmt(stmt, &mut |site| {
                if found.is_some() {
                    return;
                }
                let Some(sig) = self.sig_table.fns.get(site.callee) else {
                    return;
                };
                if sig.params.len() != site.arguments.len() {
                    return;
                }
                if site.is_method_form {
                    let receiver_span = site.arguments[0].span();
                    let receiver_ty = self
                        .expr_types
                        .get(&(receiver_span.start, receiver_span.end));
                    if receiver_ty != Some(&sig.params[0].1) {
                        return;
                    }
                }
                for (position, argument) in site.arguments.iter().enumerate() {
                    let Some(through_parameter) = sig.written_param_places.get(position) else {
                        continue;
                    };
                    let written_places = crate::walked_place::places_written_by_call(
                        argument,
                        sig.param_ownerships.get(position).and_then(Option::as_ref),
                        through_parameter,
                    );
                    for written in written_places {
                        if crate::walked_place::write_frees_walked_list(&written, walked, false) {
                            let released = crate::walked_place::place_text(&written);
                            let write = format!(
                                "calls `{}`, which assigns `{released}`",
                                expr_source_text(site.call)
                            );
                            found = Some((site.call.span().clone(), write, released));
                            return;
                        }
                    }
                }
            });
            if found.is_some() {
                break;
            }
        }
        found
    }

    /// True when the loop over `iter` hands its rows over (`crate::loop_row_handover`): `iter` is
    /// a plain binding that owns its list (`let`, or a `give` parameter; not `const`, not
    /// consumed, no non-`give` parameter in its alias class) of `array` or `fixed` items that own
    /// heap, and neither the binding nor any name sharing its value is read inside the body or
    /// after the loop (`class_used_after`, the same answer the `background` give inference
    /// reads). In a function that may suspend the list is an `array` whose rows are `array`,
    /// `map` or `string`. Everything else keeps `Origin::Cell`: a row there needs `.copy()`.
    ///
    /// O(size of the loop body and of what follows the loop) time.
    fn loop_hands_rows_over(&self, iter: &Expr, iter_ty: &Type, body: &Block) -> bool {
        let Expr::Ident(name, _) = iter else {
            return false;
        };
        let may_suspend =
            self.current_fn_suspends || self.possibly_cpu_promoted.contains(&self.current_fn_name);
        let items = match iter_ty {
            Type::BuiltinArray { elem } => elem,
            // A `fixed` list of shapes keeps each shape in a cell of its own that a take would
            // leak (probed: 2 allocations unfreed), so those rows keep the `.copy()` refusal.
            Type::BuiltinFixed { elem, .. }
                if !may_suspend
                    && !matches!(elem.as_ref(), Type::Shape { .. } | Type::Union { .. }) =>
            {
                elem
            }
            _ => return false,
        };
        if may_suspend
            && !matches!(
                **items,
                Type::BuiltinArray { .. } | Type::BuiltinMap { .. } | Type::String
            )
        {
            return false;
        }
        // A string row hands over through the same record (`record_string_row_handover`); any
        // other item that is bits owns nothing to hand over.
        if crate::effective_ownership::value_like(items) && !matches!(**items, Type::String) {
            return false;
        }
        let Some(entry) = self.scope.lookup(name) else {
            return false;
        };
        if entry.is_const
            || entry.consumed.is_some()
            || !origin_owns_value(&entry.origin)
            || self.non_give_param_in_class(entry.alias_class).is_some()
        {
            return false;
        }
        let members = self.scope.visible_members_of(entry.alias_class);
        let read_in_body = body.stmts.iter().any(|stmt| {
            members
                .iter()
                .any(|member| ident_read_in_stmt(stmt, member.as_str()))
        });
        // A write to the list inside the body (`matrix = [...]`) releases the list the loop is
        // still walking: a row taken from a cell of the released list is read through freed
        // memory, so such a loop keeps the `.copy()` refusal.
        let written_in_body = body.stmts.iter().any(|stmt| {
            members
                .iter()
                .any(|member| stmt_writes_binding(stmt, member.as_str()))
        });
        !read_in_body && !written_in_body && !self.class_used_after(name, &members, &[], &[])
    }

    /// M7 P3c: look up the element type T for iterating over a user-defined shape.
    ///
    /// A shape is iterable if there is a standalone `next` function in the signature
    /// table whose first parameter is `Shape { name }` and whose return type is
    /// `Maybe { inner: T }`. If no such function exists, emits a diagnostic and
    /// returns `Type::Error`.
    fn infer_iterable_element_for_shape(&mut self, shape_name: &str, span: &SourceSpan) -> Type {
        if let Some(sig) = self.sig_table.fns.get("next") {
            let shape_ty = Type::Shape {
                name: shape_name.to_string(),
            };
            if let Some((_, first_ty)) = sig.params.first() {
                if *first_ty == shape_ty {
                    // next() returns maybe<T> — extract T as the element type.
                    return match &sig.ret {
                        Type::Maybe { inner } => *inner.clone(),
                        other => {
                            self.diags.push(Diagnostic::error(
                                span.clone(),
                                format!("`{shape_name}.next()` must return `Maybe<T>` to be iterable, but it returns `{}`.", type_name(other)),
                                format!("Change `function next(lend self: {shape_name}) -> {}` to return `Maybe<T>` instead.", type_name(other)),
                                "The `Iterable<T>` contract requires `next(lend self) -> Maybe<T>`. When the iterator is exhausted, return `none`.",
                            ));
                            Type::Error
                        }
                    };
                }
            }
        }
        self.diags.push(Diagnostic::error(
            span.clone(),
            format!("`{shape_name}` cannot be iterated — it does not follow `Iterable<T>`."),
            format!("Add `function next(lend self: {shape_name}) -> Maybe<T>` to make it iterable."),
            "For a `for` loop to work on a custom shape, the shape needs a standalone `next` function returning `Maybe<T>`. When the iterator is done, return `none`.",
        ));
        Type::Error
    }

    fn check_stmt_return(&mut self, value: Option<&Expr>, span: &SourceSpan) {
        self.check_stmt_return_value(value, span);
        // The release edge: every open frame leaves scope, minus whatever the returned value is
        // or reaches. After the value was inferred, so a give inside it is already consumed.
        let returned_holders = value.map_or_else(Vec::new, |expr| self.returned_holders_of(expr));
        self.record_exit(EdgeKind::Return, span, span.end, returned_holders);
    }

    fn check_stmt_return_value(&mut self, value: Option<&Expr>, span: &SourceSpan) {
        let expected = self.current_fn_ret.clone();
        match (value, &expected) {
            (None, Type::Nothing) => {}
            (None, Type::Error) => {}
            (None, ret) => {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!(
                        "`return` without a value, but this function must return `{}`.",
                        type_name(ret)
                    ),
                    "Add a return value: `return expr`",
                    "A non-`Nothing` function must return a value on every path that exits.",
                ));
            }
            (Some(expr), Type::Nothing) => {
                self.infer_expr(expr, None);
                self.diags.push(Diagnostic::error(
                    expr.span().clone(),
                    "`return` with a value in a `-> Nothing` function.",
                    "Remove the value: write `return` with no expression.",
                    "Functions declared `-> Nothing` do not produce a value. A `return` inside them ends the function — no value allowed.",
                ));
            }
            (Some(expr), ret) => {
                let val_ty = self.infer_expr(expr, Some(ret));
                self.record_return(expr);
                // A `-> T errors` function returns its success value `T`: its length is the one
                // checked and inferred (an `errors` wrapper on either side is peeled).
                self.record_returned_length(peel_errors(ret), peel_errors(&val_ty), expr.span());
                // Int literal returned from a `-> number` function — the hinted
                // infer silently types it `number` and the LLVM verifier rejects
                // the raw-i64 ret at codegen (Future-Req #14, shared gate).
                if self.reject_int_literal_number_slot(NumberSlotRole::Return, ret, expr) {
                    return;
                }
                if val_ty != Type::Error && *ret != Type::Error && !can_assign(ret, &val_ty) {
                    // M7 P3a: in an errors-capable function, returning the inner success
                    // type is valid (the auto-propagation machinery wraps it at codegen).
                    let compatible = if let Type::ErrorsCapable { inner } = ret {
                        can_assign(inner, &val_ty)
                    } else if let Type::ErrorsCapable { inner } = &val_ty {
                        // Returning an ErrorsCapable value from an errors function is also valid.
                        self.current_fn_errors_capable && can_assign(ret, inner)
                    } else {
                        false
                    };
                    // The variant the return type declares, with an `errors` wrapper peeled.
                    let declared_variant = match ret {
                        Type::ErrorsCapable { inner } => inner.as_ref(),
                        _ => ret,
                    };
                    if !compatible && is_union_into_its_variant(declared_variant, &val_ty) {
                        self.diags.push(union_where_variant_expected_diag(
                            expr,
                            &val_ty,
                            declared_variant,
                            &format!("this function must return a `{}`", type_name(ret)),
                        ));
                    } else if !compatible
                        && !differs_only_in_fixed_length(declared_variant, peel_errors(&val_ty))
                    {
                        self.diags.push(Diagnostic::error(
                            expr.span().clone(),
                            format!(
                                "`return` produces `{}`, but this function must return `{}`.",
                                type_name(&val_ty),
                                type_name(ret)
                            ),
                            format!("Return a `{}` value instead.", type_name(ret)),
                            format!(
                                "The function's declared return type is `{}`. Every `return` must produce a value of that type.",
                                type_name(ret)
                            ),
                        ));
                    }
                }
                // A plain value returned into a union slot (`-> Thing`, or `-> Thing errors`:
                // the success type is the slot) is wrapped in the tagged envelope.
                let returned_slot = match ret {
                    Type::ErrorsCapable { inner } => inner.as_ref(),
                    _ => ret,
                };
                if val_ty != Type::Error && can_assign(returned_slot, &val_ty) {
                    self.record_union_coercion(expr, returned_slot, &val_ty);
                    self.refuse_suspending_result_into_union_return(expr, returned_slot);
                }
            }
        }
    }

    /// Heuristic estimate of conceptual copy cost when the user writes `.copy()`:
    /// 8 bytes per field for shape values (assumes each field is i64-sized).
    ///
    /// This is NOT the C-ABI slot size at the background-spawn site (codegen packs each
    /// arg into a single i64 regardless of the shape's field count). Used only to decide
    /// whether to emit the large-copy warning; not load-bearing for correctness.
    fn estimate_type_size_bytes(&self, ty: &Type) -> usize {
        match ty {
            Type::Shape { name, .. } => {
                if let Some(def) = self.shape_table.shapes.get(name.as_str()) {
                    // Each field = 8 bytes (i64 ABI slot)
                    def.fields.len() * 8
                } else {
                    8
                }
            }
            // Scalar and pointer types: always 8 bytes in the i64 ABI
            _ => 8,
        }
    }

    /// Infer the type of `expr`.
    ///
    /// `hint` is an optional expected type passed from a `let` annotation.
    /// It only affects literal expressions (`IntLit`, `NumberLit`) — it does
    /// not change how compound expressions like `BinOp` are inferred.
    fn infer_expr(&mut self, expr: &Expr, hint: Option<&Type>) -> Type {
        let ty = match expr {
            Expr::StringLit(_, _) => Type::String,
            Expr::Ident(name, span) => self.resolve_ident(name, span),
            Expr::Call(call) => self.check_call(call),
            Expr::Error(span) => {
                self.expr_types.insert((span.start, span.end), Type::Error);
                return Type::Error;
            }

            Expr::IntLit(_, _) => match hint {
                Some(Type::Number { precision: 34 }) => Type::Number { precision: 34 },
                Some(Type::Float) => Type::Float,
                _ => Type::Int,
            },

            Expr::NumberLit(_, _) => match hint {
                Some(Type::Float) => Type::Float,
                // M8 P6: use the annotated precision when a number annotation is present.
                Some(Type::Number { precision }) => Type::Number {
                    precision: *precision,
                },
                _ => Type::Number { precision: 34 },
            },

            Expr::BoolLit(_, _) => Type::Bool,

            Expr::BinOp { op, lhs, rhs, span } => {
                let lhs_ty = self.infer_expr(lhs, None);
                let rhs_ty = self.infer_expr(rhs, None);
                self.check_binop(op, &lhs_ty, &rhs_ty, span)
            }

            Expr::UnaryOp { op, operand, span } => {
                let operand_ty = self.infer_expr(operand, None);
                self.check_unaryop(op, &operand_ty, span)
            }

            Expr::MethodCall {
                receiver,
                method,
                method_span,
                args,
                span: method_call_span,
            } => {
                let receiver_ty = self.infer_expr(receiver, None);
                // EC-specific methods on a let/const-bound ErrorsCapable value inside an
                // errors-capable function: resolve_ident auto-propagates the binding from
                // ErrorsCapable<T> → T (so the compiler can insert early-return IR). That
                // means receiver_ty here is the bare inner type, and check_method_call
                // cannot find .or/.failed/.message etc. on it. `restore_ec_receiver_ty`
                // undoes the strip for dispatch (shared with `infer_field_access` — see its
                // doc comment and `EC_MEMBER_NAMES`).
                let effective_receiver_ty =
                    self.restore_ec_receiver_ty(receiver, receiver_ty, method);
                // v0.3-M4 Phase 2: suspending conduit-method surface — `.send()`/`.receive()`
                // on a `channel<T>` value or a background task handle. Dispatched BEFORE the
                // generic method paths so the element-typed argument check and the
                // receiver/statement-position discipline apply.
                if matches!(
                    effective_receiver_ty,
                    Type::BuiltinChannel { .. } | Type::BackgroundHandle { .. }
                ) {
                    self.check_conduit_method_call(
                        &effective_receiver_ty,
                        receiver,
                        method,
                        method_span,
                        args,
                        method_call_span,
                    )
                // A built-in method called with the wrong number of arguments is refused here,
                // BEFORE the one-argument intrinsic path below (which would accept
                // `s.substring(1)`) and before `check_method_call` (which never counts them):
                // codegen indexes the argument list by position, so a missing argument is a
                // panic and an extra one is dropped without a word.
                } else if self.reject_wrong_builtin_method_argument_count(
                    &effective_receiver_ty,
                    receiver,
                    method,
                    method_span,
                    args,
                ) {
                    Type::Error
                } else
                // M4 P5: one-arg intrinsic methods (wrapping/saturating arithmetic).
                // Must NOT use `return` here — the match value feeds expr_types.insert below.
                if args.len() == 1 {
                    if let Some((expected_arg_ty, ret_ty)) = self
                        .intrinsics
                        .lookup_method_1arg(&effective_receiver_ty, method)
                    {
                        let expected = expected_arg_ty.clone();
                        let actual = self.infer_expr(&args[0], Some(&expected));
                        if actual != expected && actual != Type::Error {
                            self.diags.push(ynz_diagnostics::Diagnostic::error(
                                args[0].span().clone(),
                                format!("`.{method}()` expects `{}` but got `{}`.", crate::types::type_name(&expected), crate::types::type_name(&actual)),
                                format!("Pass an `{}` value.", crate::types::type_name(&expected)),
                                format!("`.{method}()` is a primitive arithmetic operation that only works on `{}`.", crate::types::type_name(&expected)),
                            ));
                        }
                        ret_ty
                    } else {
                        self.infer_builtin_method_arguments(&effective_receiver_ty, method, args);
                        self.check_method_call(
                            &effective_receiver_ty,
                            Some(receiver),
                            method,
                            method_span,
                            args,
                        )
                    }
                } else {
                    self.infer_builtin_method_arguments(&effective_receiver_ty, method, args);
                    self.check_method_call(
                        &effective_receiver_ty,
                        Some(receiver),
                        method,
                        method_span,
                        args,
                    )
                }
            }

            Expr::FieldAccess {
                receiver,
                field,
                field_span,
                ..
            } => {
                // M4 P5: type-attached constants (e.g. `int.max`, `number.epsilon`).
                // Intercept before inferring receiver type to avoid "undefined `int`" error.
                if let Expr::Ident(type_name_str, _) = receiver.as_ref() {
                    if let Some(const_ty) = type_attached_const_type(type_name_str, field) {
                        const_ty
                    } else if self.options_table.contains(type_name_str) {
                        // M6: OptionsValue — `Status.active` where Status is an options type.
                        self.check_options_value(type_name_str, field, field_span)
                    } else {
                        self.infer_field_access(receiver, field, field_span)
                    }
                } else {
                    self.infer_field_access(receiver, field, field_span)
                }
            }
            Expr::StructLit { fields, span } => {
                let ty = self.check_struct_lit(fields, hint, span);
                self.hand_literal_parts_over(expr);
                ty
            }
            Expr::PostfixOp { receiver, op, span } => self.check_postfix_op(receiver, op, span),
            // `self` is a binding like any other: a `give self` handed over is not read again.
            Expr::SelfValue { span } if self.check_consumed_read("self", span) => Type::Error,
            Expr::SelfValue { span } => match self.scope.lookup("self") {
                Some(entry) => entry.ty.clone(),
                None => {
                    self.diags.push(Diagnostic::error(
                            span.clone(),
                            "`self` can only be used inside a function whose first parameter is named `self`.",
                            "Add `share self: ShapeName` as the first parameter of this function.",
                            "`self` refers to the value the function was called on. It must be declared as the first parameter.",
                        ));
                    Type::Error
                }
            },
            Expr::NoneLit { span } => {
                // M7 P3a: if the hint is ErrorsCapable wrapping Maybe, unwrap to the Maybe type.
                let effective_hint = match hint {
                    Some(Type::ErrorsCapable { inner })
                        if matches!(inner.as_ref(), Type::Maybe { .. }) =>
                    {
                        Some(inner.as_ref())
                    }
                    other => other,
                };
                match effective_hint {
                    Some(Type::Maybe { .. }) => effective_hint.unwrap().clone(),
                    // When hint is Type::Error, an upstream annotation error was already emitted —
                    // suppress the cascade by returning Error silently.
                    Some(Type::Error) => Type::Error,
                    None => {
                        self.diags.push(Diagnostic::error(
                            span.clone(),
                            "Cannot work out which type `none` should be here.",
                            "Annotate the binding: `let x: Maybe<Int> = none`.",
                            "`none` is the absent value of `Maybe<T>` for some T. The compiler needs the annotation to know which T.",
                        ));
                        Type::Error
                    }
                    Some(other) => {
                        let other_name = type_name(other);
                        self.diags.push(Diagnostic::error(
                            span.clone(),
                            format!("`none` cannot be a `{other_name}` value."),
                            "Use `Maybe<T>` for optional values: `let x: Maybe<Int> = none`.",
                            "`none` is only valid as the absent value of `Maybe<T>`. It cannot be used where a concrete type is expected.",
                        ));
                        Type::Error
                    }
                }
            }
            Expr::IndexAccess {
                receiver,
                index,
                span,
            } => {
                let recv_ty = self.infer_expr(receiver, None);
                let _idx_ty = self.infer_expr(index, Some(&Type::Int));
                match &recv_ty {
                    Type::BuiltinArray { elem } | Type::BuiltinFixed { elem, .. } => Type::Maybe {
                        inner: elem.clone(),
                    },
                    Type::BuiltinMap { key, val } => {
                        // Int literal as a `number` bracket key (`names[5]` on a
                        // `map<number, V>`) — the index is inferred with an
                        // unconditional `int` hint and never checked against the
                        // key type (silent bit-identity corruption; #14).
                        self.reject_int_literal_number_slot(
                            NumberSlotRole::Collection {
                                container: "map",
                                noun: "key",
                            },
                            key.as_ref(),
                            index,
                        );
                        Type::Maybe { inner: val.clone() }
                    }
                    // M7 P3b: string bracket access desugars to .get(n) → maybe<string>
                    Type::String => Type::Maybe {
                        inner: Box::new(Type::String),
                    },
                    Type::Error => Type::Error,
                    other => {
                        self.diags.push(Diagnostic::error(
                            span.clone(),
                            format!("`{}` does not support bracket access.", type_name(other)),
                            "Bracket access works on `Array<T>`, `Fixed<T>`, `Map<K, V>`, and `String`.",
                            "Use `.get(index)` on built-in collections or access shape fields with dot notation.",
                        ));
                        Type::Error
                    }
                }
            }
            Expr::ArrayLit { elements, span } => {
                let ty = self.check_array_lit(elements, hint, span);
                self.hand_literal_parts_over(expr);
                ty
            }
            Expr::MapLit { entries, span } => {
                let ty = self.check_map_lit(entries, hint, span);
                self.hand_literal_parts_over(expr);
                ty
            }
            // M6: `x is Foo` type-narrowing predicate — returns bool.
            Expr::Is {
                expr: inner,
                ty: type_path,
                span,
            } => self.check_is_expr(inner, type_path, span),
            // M7 P3b: interpolated string — validate that each ${...} expression
            // has a stringifiable type. Primitive types are always valid; shapes
            // require a standalone `toString` function.
            // M8 P4: if ANY interpoland is `sensitive`, the result is `sensitive string`.
            Expr::InterpolatedString(parts, _) => {
                let mut has_sensitive = false;
                for part in parts {
                    if let ynz_ast::nodes::StringPart::Expr(e, span) = part {
                        let part_ty = self.infer_expr(e, None);
                        if matches!(&part_ty, Type::Sensitive { .. }) {
                            has_sensitive = true;
                        } else if !is_stringifiable(&part_ty, self.sig_table) {
                            let type_name_str = type_name(&part_ty);
                            self.diags.push(Diagnostic::error(
                                span.clone(),
                                format!("`{type_name_str}` cannot be used inside a string interpolation."),
                                format!(
                                    "Add a `.toString()` method to `{type_name_str}`: \
                                     `function toString(share self: {type_name_str}) -> String {{ ... }}`"
                                ),
                                "String interpolation calls `.toString()` on each `${{}}` expression. \
                                 Primitive types (int, Float, bool, string) work automatically. \
                                 Custom shapes need a standalone `toString` function.",
                            ));
                        }
                    }
                }
                if has_sensitive {
                    Type::Sensitive {
                        inner: Box::new(Type::String),
                    }
                } else {
                    Type::String
                }
            }
            // `wait expr` — kernel-mode rejects `wait` (no scheduler runtime).
            // M2: adds non-call-expression error + may-block warning.
            Expr::Wait(inner, span) => {
                if self.kernel_mode {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "`wait` is not available in --kernel mode.",
                        "Remove the keyword or build without `--kernel`. Kernel-mode programs run without a scheduler runtime.",
                        "The thread-pool runtime that powers `wait` does not run in kernel mode. See `design/no-runtime-mode.md` for the kernel-mode contract.",
                    ));
                    // Return Type::Error without recursing into the inner expression. Recursing
                    // would visit the inner Expr::Call and trigger the call-dispatch kernel guard,
                    // emitting a second diagnostic for the same site. One diagnostic per site is
                    // the contract — the `wait` rejection already names the cause.
                    return Type::Error;
                }
                // `wait` must be followed by a call expression.
                // `wait background X()` is a parser error (background is statement-position only),
                // so the (inside_wait=true, inside_background=true) corner is unreachable here.
                let is_call = matches!(inner.as_ref(), Expr::Call(_) | Expr::MethodCall { .. });
                if !is_call {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "`wait` must be followed by a function call.",
                        "Write `wait someFn()` to wait for `someFn` to complete.",
                        "`wait` schedules a suspension point. It only applies to function calls \
                         whose result must be waited for.",
                    ));
                    return self.infer_expr(inner, hint);
                }
                // Set inside_wait context so call dispatch can emit may-block warning.
                let prev_inside_wait = self.inside_wait;
                self.inside_wait = true;
                let result = self.infer_expr(inner, hint);
                self.inside_wait = prev_inside_wait;
                result
            }
            // `background expr` — must be a function call; return type is Nothing
            // (return value is discarded). Ownership rules enforced in check_stmt.
            Expr::Background(inner, span) => {
                // Kernel-mode rejection — background requires the thread-pool runtime.
                if self.kernel_mode {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "`background` is not available in --kernel mode.",
                        "Remove the keyword or build without `--kernel`. Kernel-mode programs run without a scheduler runtime.",
                        "The thread-pool runtime that powers `background` does not run in kernel mode. See `design/no-runtime-mode.md` for the kernel-mode contract.",
                    ));
                    // Still infer inner for completeness; return Nothing.
                    let _ = self.infer_expr(inner, None);
                    return Type::Nothing;
                }

                // Set inside_background so the call-site `wait_required_on_state_machine_call`
                // check exempts this call — `background sm_fn()` from inside a state machine
                // is a legal route-to-I/O-pool pattern (Round 2 Required Fix #2).
                let prev_inside_background = self.inside_background;
                self.inside_background = true;
                let inner_ty = self.infer_expr(inner, None);
                self.inside_background = prev_inside_background;
                // background must wrap a function call — enforce this.
                if !matches!(inner.as_ref(), Expr::Call(_) | Expr::MethodCall { .. }) {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "`background` must be followed by a function call.",
                        "Write `background process(data)` to call `process` in the background.",
                        "`background` schedules a function call to run outside the current scope. \
                         It cannot be applied to non-call expressions.",
                    ));
                }
                // v0.3-M7 FRAGO 024 (round 8): structural admission-recording
                // backstop.
                //
                // `check_stmts`'s Stmt::Expr loop and `check_background_handle_spawn`
                // each pre-record ownership for the args THEY see, BEFORE calling
                // into this arm — but every OTHER statement form that can host a
                // `background` spawn (`Assign`, `FieldAssign`, `IndexAssign`, and any
                // future statement kind) routes straight through `infer_expr` with NO
                // pre-recording at all, so codegen's `is_heap_arg` gate (`emit.rs`)
                // finds no recorded span for those args and skips the heap-upgrade
                // unconditionally — a total UAF bypass (FRAGO 024 Bug 1,
                // live-reproduced: `hd.slot = background makeCargo().haul()`, a
                // `FieldAssign` target, reads dead-frame garbage at O0).
                //
                // This arm is the ONE place every spawn form provably passes through
                // (already the sole recording site for `cross_thread_shapes` below),
                // so it is the correct place to close the class STRUCTURALLY — one
                // definition every syntactic position inherits — rather than hunting
                // down and hand-wiring a fourth, fifth, ... call site every time a new
                // statement form is added. `.contains_key` + explicit insert (not
                // `.entry().or_insert_with()`, to keep the borrow-checker happy with
                // `self` reborrows) never clobbers a MORE PRECISE Give/Copy decision
                // `check_stmts`'s liveness pass already made for a Stmt::Expr spawn —
                // it only fills in what nothing else has recorded yet. Codegen's
                // `is_heap_arg` gate does not distinguish Give from Copy (either
                // records "heap-upgrade this"), so this default-Copy backstop is
                // fully memory-safe even without liveness precision; only the
                // finer-grained give/copy DISTINCTION (whether the binding gets
                // consumed, used-after-give diagnostics, inlay hints) stays
                // Stmt::Expr-exclusive, exactly as before.
                //
                // `background_spawn_call_form` is ALSO the receiver-normalization
                // step (so a UFCS `background self.haul()` sees `self` as arg 0) —
                // reusing it here, rather than a second hand-rolled extraction,
                // is what closes FRAGO 024 Bug 2 (the `SelfValue` false-safe) for
                // every syntactic position at once, not just the two `bg_inferred`
                // pre-recording loops. It is idempotent across repeat calls for the
                // same spawn (`bg_union_narrowed_diag_spans` dedups its one
                // diagnostic side effect, above).
                if let Some((callee, bg_args)) = self.background_spawn_call_form(inner.as_ref()) {
                    let callee_for_sig: Option<String> = callee.map(str::to_string);
                    for (position, arg) in bg_args.iter().enumerate() {
                        // `Ident` or `SelfValue` (FRAGO 024 Bug 2: `self` no longer
                        // defaults to provably-safe — see `bg_arg_is_provably_safe` — so
                        // it reaches the ident path exactly like a plain-named parameter
                        // would). v0.3-M8 Phase 5: through the ONE shared recording
                        // function, fill-only (never clobbers a prior, more precise entry).
                        let _ = self.record_spawn_arg_ownership(
                            SpawnArgSite {
                                arg,
                                ident: simple_ident_name(arg),
                                callee: callee_for_sig.as_deref(),
                                position,
                                later_args: &bg_args[position + 1..],
                            },
                            None,
                            true,
                        );
                    }
                }

                // Locked M8 decision (spec/concurrency.md:164-177): `background` must
                // reject callees that borrow their arguments via `share`. A `share`
                // borrow may outlive the caller's scope once the task runs in the background.
                // Reject `lend`-param callees: a borrow may outlive the owner across the
                // thread boundary — same safety hole as `share`.
                let callee_name: Option<&str> = match inner.as_ref() {
                    Expr::Call(call) => {
                        if let Expr::Ident(name, _) = &call.callee {
                            Some(name.as_str())
                        } else {
                            None
                        }
                    }
                    Expr::MethodCall { method, .. } => Some(method.as_str()),
                    _ => None,
                };
                if let Some(name) = callee_name {
                    // v0.3-M4 Phase 3 (R3 boundary exactness): resolve the callee from
                    // EITHER the concrete signature table OR the generic table. A generic
                    // share/lend-param callee (`background reveal<Config>(cfg)`) lives in
                    // `generic_fn_table.fns`, NOT `sig_table.fns`, so before this milestone it
                    // skipped the borrow reject silently — a teaching-consistency gap (the
                    // background ABI already heap-copies the arg into the task ctx, so it was
                    // never a live-borrow dangle, but the user was denied the same give/copy
                    // nudge a non-generic callee gets). Both callee kinds now feed the ONE
                    // `borrowed_non_channel` predicate below (authoritative-derivation: the
                    // channel-exemption boundary rule is extended to a second callee kind,
                    // never forked into a second predicate).
                    let resolved = self
                        .sig_table
                        .fns
                        .get(name)
                        .map(|s| (&s.param_ownerships, &s.params))
                        .or_else(|| {
                            self.generic_fn_table
                                .fns
                                .get(name)
                                .map(|s| (&s.param_ownerships, &s.params))
                        });
                    if let Some((param_ownerships, params)) = resolved {
                        // v0.3-M4: `channel<T>` parameters are EXEMPT from the borrow
                        // rejects. A channel is the sanctioned cross-task conduit: the
                        // underlying bounded buffer is heap-owned, internally thread-safe,
                        // and refcount-shared at the spawn (`ynz_channel_share`) — the
                        // borrow-outlives-owner hole the rejects close cannot occur.
                        //
                        // FRAGO 024 (round 8) Bug 3 — INVESTIGATED, NOT APPLIED (see the
                        // FRAGO 024 audit entry's four-field deferral, sharpened by FRAGO 025):
                        // an unannotated (`None`) Shape parameter compiles to the same
                        // `readonly` ABI pointer as an explicit `share` one, and widening this
                        // reject to also fire on default ownership was the literal instruction.
                        // Applying it live broke 15/15 `fr23_uaf_planned_red.rs` fixtures
                        // outright (grep-confirmed: 18 of the crate's `.ynz` fixtures
                        // combine `background` with the unannotated
                        // `function haul(self: Cargo)` UFCS-receiver idiom this whole
                        // fr23 saga's own regression suite is built on — likely more
                        // across the wider M1–M7 corpus using a differently-named
                        // unannotated receiver, not indexed here). The reject is
                        // SIGNATURE-only (never call-site-aware), so it cannot
                        // distinguish "a hazardous caller-retained alias" from "a
                        // harmless materialized temp the fr23 admission machinery
                        // ALREADY heap-upgrades independent of the callee's declared
                        // ownership" — widening it as instructed would outlaw the
                        // dominant idiom, not close a narrow gap. Deferred rather than
                        // forced through; see the audit entry for the full WHAT/WHY/COST/
                        // TRIGGER. Two DISTINCT residual claims, named separately (FRAGO 025 —
                        // do not fold them back into one "not a hazard" sentence): (1) this
                        // gap is MEMORY-SAFE, verified — the fr23 admission machinery already
                        // heap-upgrades the underlying argument regardless of this diagnostic,
                        // so no UAF/dangling-pointer exposure exists here. (2) A SEPARATE,
                        // still-open semantic-correctness gap exists independent of (1): a
                        // `background`-spawned function that MUTATES an unannotated Shape
                        // parameter silently mutates only the task's PRIVATE heap-upgraded
                        // copy, never the caller's original binding — with zero diagnostic
                        // warning that this happens. That silent value-divergence is a real,
                        // un-closed teaching-completeness gap (not a memory-safety hole) and is
                        // exactly what widening this reject to `give`-only would have taught the
                        // user to expect.
                        let borrowed_non_channel = |modifier: OwnershipModifier| {
                            param_ownerships
                                .iter()
                                .zip(params.iter())
                                .any(|(o, (_, ty))| {
                                    o.as_ref() == Some(&modifier)
                                        && !matches!(ty, Type::BuiltinChannel { .. })
                                })
                        };
                        if borrowed_non_channel(OwnershipModifier::Share) {
                            self.diags.push(Diagnostic::error(
                                inner.span().clone(),
                                "Cannot use `background` with a function that borrows its arguments.",
                                "Change the parameter to `give` (take ownership) or pass a copy: `background fn(value.copy())`.",
                                "`background` will run this function outside the current scope. If the function only borrows its argument (via `share`), the borrow may outlive the value — a memory-safety hole. Pass ownership (`give`) or a copy so the background task has its own value.",
                            ));
                        }
                        // `lend` across a thread boundary is a safety error (same hole as `share`).
                        if borrowed_non_channel(OwnershipModifier::Lend) {
                            self.diags.push(Diagnostic::error(
                                inner.span().clone(),
                                "Cannot use `background` with a function that mutates its arguments via `lend`.",
                                "Change the parameter to `give` (transfer ownership) or pass a copy: `background fn(value.copy)`.",
                                "`background` runs this function outside the current scope. A `lend` borrow allows mutation through the borrow; if the value's owner reassigns or drops it concurrently, the background task's mutations would corrupt freed memory. Transfer ownership (`give`) or pass a copy so the background task owns its argument.",
                            ));
                        }
                    }
                }

                self.check_background_union_argument_for_generic_callee(inner, callee_name);

                // v0.3-M4 Phase 4: record the shape types whose values cross THIS spawn
                // boundary — the raw facts the false-sharing padding analysis partitions
                // at end-of-module (`false_sharing::finalize_false_sharing`). This arm is
                // the ONE recording site: both spawn forms route through it (the handle
                // form calls `infer_expr` on the full Background expression), so no second
                // boundary walk exists anywhere (authoritative-derivation.md).
                //
                // Collected from the resolved callee signature: every parameter type
                // (give/copy-crossing args AND `channel<T>` conduit element types — a
                // conduit's payloads flow between the two tasks) plus the return type
                // (a handle-collected completion value crosses back parent-ward; the arm
                // cannot distinguish handle-bound from bare spawns, and over-recording is
                // the safe memory-for-throughput direction, so every spawn records it).
                // Fallback when no signature resolves: the argument expression types.
                {
                    let mut crossing: HashSet<String> = HashSet::new();
                    let resolved_sig = callee_name.and_then(|name| {
                        self.sig_table
                            .fns
                            .get(name)
                            .map(|s| (s.params.clone(), s.ret.clone()))
                            .or_else(|| {
                                self.generic_fn_table
                                    .fns
                                    .get(name)
                                    .map(|s| (s.params.clone(), s.ret.clone()))
                            })
                    });
                    if let Some((params, ret)) = resolved_sig {
                        for (_, ty) in &params {
                            crate::false_sharing::collect_shape_type_names(ty, &mut crossing);
                        }
                        crate::false_sharing::collect_shape_type_names(&ret, &mut crossing);
                    } else if let Expr::Call(call) = inner.as_ref() {
                        for arg in &call.args {
                            let key = (arg.span().start, arg.span().end);
                            if let Some(ty) = self.expr_types.get(&key) {
                                let ty = ty.clone();
                                crate::false_sharing::collect_shape_type_names(&ty, &mut crossing);
                            }
                        }
                    }
                    for shape_name in crossing {
                        self.cross_thread_shapes
                            .entry(shape_name)
                            .or_insert_with(|| span.clone());
                    }
                }

                // Large-copy warning (Tier 3 lint): warn when a `.copy` arg (explicit or
                // inferred) is a shape with estimated size > 64 bytes.
                // Size estimate: each field = 8 bytes (all values are i64-sized in the
                // background ctx ABI). Threshold matches cache-line size.
                //
                // Phase 4 note (deliberate): the estimate stays DECLARATION-based — it does
                // not add the false-sharing padding bytes for padded shapes. The warning
                // teaches a user-fixable copy (`.copy` vs restructure-for-`.give`); padding
                // is a compiler-chosen layout trade the user cannot remove at this call
                // site, so counting it here would fire this warning on every padded
                // two-field shape and drown the give/copy lesson in layout noise.
                const BACKGROUND_LARGE_COPY_BYTES: usize = 64;
                if let Expr::Call(call) = inner.as_ref() {
                    for arg in &call.args {
                        // Explicit `.copy` postfix: PostfixOp { op: Copy, receiver }
                        if let Expr::PostfixOp { op, receiver, .. } = arg {
                            if *op == ynz_ast::nodes::PostfixOpKind::Copy {
                                let arg_ty = self.infer_expr(receiver, None);
                                let size = self.estimate_type_size_bytes(&arg_ty);
                                if size > BACKGROUND_LARGE_COPY_BYTES {
                                    self.diags.push(Diagnostic::warning(
                                        arg.span().clone(),
                                        format!("Copying {} bytes into a background task.", size),
                                        "If you don't need the value after the spawn, remove the `.copy()` — the compiler will transfer ownership to the task without copying.",
                                        "Transferring ownership is faster than copying for large values — the compiler does it automatically when the value is not used after the spawn. Use `.copy()` only when you need to keep using the value in the caller after the spawn.",
                                    ));
                                }
                            }
                        }
                        // Compiler-chosen `.copy` for plain Ident args where the value is
                        // read again after the spawn (so the task needs its own independent copy).
                        if let Expr::Ident(_, span) = arg {
                            let key = (span.start, span.end);
                            if matches!(self.bg_inferred.get(&key), Some(BgOwnership::Copy)) {
                                let arg_ty = self.infer_expr(arg, None);
                                let size = self.estimate_type_size_bytes(&arg_ty);
                                if size > BACKGROUND_LARGE_COPY_BYTES {
                                    self.diags.push(Diagnostic::warning(
                                        arg.span().clone(),
                                        format!("Copying {} bytes into a background task (the compiler chose copy because the value is used after the spawn).", size),
                                        "If you don't need the value after the spawn, restructure so the value is not read again — the compiler will transfer ownership instead of copying.",
                                        "When a value is not read after the spawn point, the compiler transfers ownership to the background task without copying. When the value IS read after the spawn, the compiler makes a copy so both the caller and the task have their own independent value.",
                                    ));
                                }
                            }
                        }
                    }
                }

                let _ = inner_ty;
                Type::Nothing // background discards the return value
            }
        };

        self.expr_types
            .insert((expr.span().start, expr.span().end), ty.clone());
        ty
    }

    /// THE one place a binding enters the scope. Besides `Scope::insert` it records the
    /// declaration for the per-binding codegen names (`crate::binding_names`), keyed by where
    /// the binding was declared and the name it was declared with.
    fn declare_binding(&mut self, name: String, entry: ScopeEntry) {
        self.declare_binding_of(name, entry, None);
    }

    /// `declare_binding` for a binding whose first event read the value at `value` (a `let`).
    fn declare_binding_of(&mut self, name: String, entry: ScopeEntry, value: Option<ValueSpan>) {
        let declaration = decl_key(&entry.defined_at, &name);
        self.binding_names.declare(declaration.clone());
        self.release.note_declared(&declaration);
        self.transfers.declare(
            declaration,
            self.scope.path(),
            role_evidence_of(&entry.origin),
            value,
        );
        self.scope.insert(name, entry);
    }

    /// The declaration key of the binding `name` currently resolves to.
    fn declaration_of(&self, name: &str) -> Option<DeclKey> {
        self.scope
            .lookup(name)
            .map(|entry| decl_key(&entry.defined_at, name))
    }

    /// Record that the binding just declared (or reassigned) as `target` now denotes or reaches
    /// the same value as every binding in `joined`.
    fn record_joins(&mut self, target: &DeclKey, joined: &[DeclKey], value: Option<ValueSpan>) {
        for other in joined {
            self.transfers.join(target, other, value);
        }
    }

    /// A reassignment is a binding event: it adds role evidence for the binding and joins it to
    /// the declarations its new value holds.
    fn transfers_note_reassign(
        &mut self,
        declaration: Option<&DeclKey>,
        event: &BindingEvent,
        value: Option<ValueSpan>,
    ) {
        let Some(declaration) = declaration else {
            return;
        };
        self.transfers
            .note_event(declaration, role_evidence_of(&event.origin), value);
        self.record_joins(declaration, &event.joined, value);
    }

    /// The named bindings that hold (some of) the heap value `value` denotes, as (name,
    /// declaration). Empty when the value is fresh, not a heap value, or held by nobody named.
    /// An untraceable value (an imported call's result) may hold anything its expression
    /// mentions, so it yields every mentioned binding.
    fn heap_holders_of(&self, value: &Expr) -> Vec<(String, DeclKey)> {
        let span = value.span();
        if self
            .expr_types
            .get(&(span.start, span.end))
            .is_some_and(crate::effective_ownership::value_like)
        {
            return Vec::new();
        }
        let names: Vec<String> = match self.provenance_of(value) {
            Provenance::Fresh => Vec::new(),
            Provenance::Whole(name) => vec![name],
            Provenance::Reaches(roots) => roots,
            Provenance::Unknown => mentioned_names(value),
        };
        names
            .into_iter()
            .filter_map(|name| self.declaration_of(&name).map(|key| (name, key)))
            .collect()
    }

    /// True when `expr` is typed as bits (int, float, bool, number, options, string, a `maybe` of
    /// those): copying it is the value, so storing it hands nothing over.
    fn expr_is_bits(&self, expr: &Expr) -> bool {
        let span = expr.span();
        self.expr_types
            .get(&(span.start, span.end))
            .is_some_and(crate::effective_ownership::value_like)
    }

    /// A heap value stored into a place (`o.add(a)`, `o.set(k, a)`, `o[i] = a`, `b.f = a`,
    /// `let b = a`, a part of a container literal): the place takes the value over, so the store
    /// is a transfer like a give or a send, decided by the ONE `check_transfer`. A value that is
    /// bits is not handed over. Returns true when the value was admitted.
    fn store_value(&mut self, value: &Expr, place: &str, copy_template: &str) -> bool {
        self.record_string_row_handover(value);
        if self.expr_is_bits(value) {
            return true;
        }
        let sink = TransferSink::Store {
            place,
            copy_template,
        };
        let admitted = self.check_transfer(value, &sink);
        // An admitted store of a fresh value or of a consumed owned binding is a MOVE: codegen
        // takes the value's boxes without cloning them (`crate::heap_moves`).
        if admitted {
            self.record_heap_move(value);
        }
        // A named binding handed over is what the muted hint at the store says.
        if admitted && matches!(self.provenance_of(value), Provenance::Whole(_)) {
            let span = value.span();
            self.stores_handed_over
                .insert((span.start, span.end), place.to_string());
        }
        admitted
    }

    /// A string row of a hand-over loop (`loop_hands_rows_over`) stored at its LAST read, outside
    /// any loop nested in the body, is the row's hand-over: record the read, and codegen takes the
    /// string without a copy and blanks its cell in the list. A string store never reaches
    /// `check_transfer`, and the row stays a plain `Origin::Cell` that nothing consumes, so a row
    /// read again after the store (or stored twice) is not recorded and the store copies as before.
    ///
    /// O(1) time.
    fn record_string_row_handover(&mut self, value: &Expr) {
        let Expr::Ident(name, span) = value else {
            return;
        };
        let Some(entry) = self.scope.lookup(name) else {
            return;
        };
        if !entry.is_loop_var || !matches!(entry.ty, Type::String) {
            return;
        }
        let loop_key = (entry.defined_at.start, entry.defined_at.end);
        let is_last_read =
            self.handover_string_last_read.get(&loop_key) == Some(&(span.start, span.end));
        if is_last_read && !self.bound_outside_current_loop(name) {
            self.loop_row_handovers.insert_store(span.start, span.end);
        }
    }

    /// The stores of one collection-method call (`o.add(a)`, `m.set(k, a)`): each argument at a
    /// store position is handed to the receiver `receiver`. `positions` comes from
    /// `builtins::collection_store_positions`. The second store of
    /// `m.set(a, a)` finds `a` consumed and reports that read (`check_transfer`).
    fn store_into_collection(
        &mut self,
        receiver: &Expr,
        method: &str,
        args: &[Expr],
        positions: &[usize],
    ) {
        if positions.is_empty() {
            return;
        }
        let place = format!("`{}`", expr_source_text(receiver));
        for &position in positions {
            let Some(stored) = args.get(position) else {
                continue;
            };
            let written_args = args
                .iter()
                .enumerate()
                .map(|(index, arg)| {
                    if index == position {
                        "{value}".to_string()
                    } else {
                        expr_source_text(arg)
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            let copy_template = format!("{}.{method}({written_args})", expr_source_text(receiver));
            self.store_value(stored, &place, &copy_template);
        }
    }

    /// A container literal built from named heap values (`[a, c]`, `{ first: a, second: c }`)
    /// takes them over: each part is stored in the literal (`store_value`), so the literal is the
    /// one owner of everything in it and `a`, `c` are gone. A part that is bits is copied.
    /// Runs once per literal, after every part is inferred. O(parts) time.
    fn hand_literal_parts_over(&mut self, literal: &Expr) {
        if !self
            .stored_literals
            .insert((literal.span().start, literal.span().end))
        {
            return;
        }
        let parts = literal_parts(literal);
        let place = format!("the literal `{}`", expr_source_text(literal));
        for (position, part) in parts.iter().enumerate() {
            let written_parts: Vec<String> = parts
                .iter()
                .enumerate()
                .map(|(index, other)| {
                    if index == position {
                        "{value}".to_string()
                    } else {
                        expr_source_text(other)
                    }
                })
                .collect();
            let copy_template = literal_text(literal, &written_parts);
            self.store_value(part, &place, &copy_template);
        }
    }

    /// Record the exit edge `kind` at `span`: the bindings of heap-capable type that leave scope
    /// there, as the live scope shows them (`crate::release_plan`). A block end lists the
    /// innermost frame; a `return` and an auto-propagation list every open frame, innermost first.
    /// Each frame lists its last declared binding first. `returned_classes` are the alias
    /// classes the returned value is or reaches. O(open entries).
    fn record_exit(
        &mut self,
        kind: EdgeKind,
        span: &SourceSpan,
        reach_end: usize,
        returned_holders: Vec<DeclKey>,
    ) {
        let innermost = self.scope.innermost_frame();
        let frames: Vec<usize> = match kind {
            EdgeKind::BlockEnd => vec![innermost],
            EdgeKind::Return | EdgeKind::Propagation | EdgeKind::Suspension => {
                (0..=innermost).rev().collect()
            }
        };
        let mut entries: Vec<RawEntry> = Vec::new();
        let mut moved_into_arc_classes: BTreeSet<u64> = BTreeSet::new();
        for frame_index in frames {
            for (name, entry) in self.scope.frame_entries(frame_index).into_iter().rev() {
                let heap = heap_class_of(
                    &entry.ty,
                    &TypeTables {
                        shapes: self.shape_table,
                        generic_shapes: self.generic_shape_table,
                    },
                );
                if matches!(heap, HeapClass::NoHeap) {
                    continue;
                }
                let moved_into_arc = self.arc_moved_in_bindings.contains(&(
                    name.to_string(),
                    entry.defined_at.start,
                    entry.defined_at.end,
                ));
                if moved_into_arc {
                    moved_into_arc_classes.insert(entry.alias_class);
                }
                let moved = match (&entry.consumed, entry.consumed_on_every_path) {
                    (None, _) if moved_into_arc => Moved::EveryPath,
                    (None, _) => Moved::No,
                    (Some(_), true) => Moved::EveryPath,
                    (Some(_), false) => Moved::SomePaths,
                };
                entries.push(RawEntry {
                    decl: decl_key(&entry.defined_at, name),
                    held: slot_held_type(
                        &entry.ty,
                        &TypeTables {
                            shapes: self.shape_table,
                            generic_shapes: self.generic_shape_table,
                        },
                    ),
                    heap,
                    // A `let`/`const` string, or a `give` parameter, owns its bytes; a `share`/
                    // `lend`/bare parameter and a loop cell do not.
                    string_owner: (!entry.is_param
                        || matches!(entry.origin, Origin::Param(Some(OwnershipModifier::Give))))
                        && !entry.is_loop_var
                        && !matches!(entry.origin, Origin::Cell(_) | Origin::HandOverCell(_)),
                    class: entry.alias_class,
                    moved,
                });
            }
        }
        let mut consumed_classes = self.scope.consumed_classes();
        consumed_classes.extend(moved_into_arc_classes);
        self.release.note_exit(
            kind,
            span,
            reach_end,
            consumed_classes,
            returned_holders,
            entries,
        );
    }

    /// Record that a heap-valued `value` is taken by move: codegen takes its boxes without
    /// cloning them (`crate::heap_moves`). Bits are copied, never moved, so they are not recorded.
    fn record_heap_move(&mut self, value: &Expr) {
        if self.expr_is_bits(value) {
            return;
        }
        let span = value.span();
        self.heap_moves.insert(span.start, span.end);
    }

    /// The bindings a `return` of `value` leaves holding something the caller now has: those the
    /// returned value is or reaches, unless it is a fresh copy. A string, array, map or shape the
    /// return does not MOVE is copied at the `return` (`own_returned_value`), so the caller holds
    /// a value of its own and nothing here is returned; any other type is returned as it is.
    fn returned_holders_of(&self, value: &Expr) -> Vec<DeclKey> {
        let ty = self
            .expr_types
            .get(&(value.span().start, value.span().end))
            .cloned()
            .unwrap_or(Type::Error);
        if let Some(verdict) = self.returned_container_verdict_of(value) {
            return match verdict {
                crate::returned_containers::ContainerReturn::HandOver => self
                    .heap_holders_of(value)
                    .into_iter()
                    .map(|(_, holder)| holder)
                    .collect(),
                crate::returned_containers::ContainerReturn::CopyAtReturn
                | crate::returned_containers::ContainerReturn::MoveOut
                | crate::returned_containers::ContainerReturn::Refuse => Vec::new(),
            };
        }
        // A `maybe` copies its payload at every `return`, a moved one included (a moved shape keeps
        // only its own bytes; its strings are cloned), so no binding is left holding what it returns.
        if crate::owned_copy::copied_at_return(&ty)
            && (matches!(ty, Type::Maybe { .. }) || !self.return_moves(value))
        {
            return Vec::new();
        }
        self.heap_holders_of(value)
            .into_iter()
            .map(|(_, holder)| holder)
            .collect()
    }

    /// True when a `return` of `value` hands the caller the value itself, not a copy: a fresh value,
    /// or an owned local at its last use (nothing runs after a `return`); a parameter, a `const`, a
    /// field or an element stays with its holder.
    fn return_moves(&self, value: &Expr) -> bool {
        match self.provenance_of(value) {
            Provenance::Fresh => true,
            Provenance::Whole(name) => self.scope.lookup(&name).is_some_and(|entry| {
                !entry.is_const
                    && entry.consumed.is_none()
                    && matches!(
                        entry.origin,
                        Origin::Owned | Origin::Param(Some(OwnershipModifier::Give))
                    )
                    && self.non_give_param_in_class(entry.alias_class).is_none()
            }),
            Provenance::Reaches(_) | Provenance::Unknown => false,
        }
    }

    fn returned_container_verdict_of(
        &self,
        value: &Expr,
    ) -> Option<crate::returned_containers::ContainerReturn> {
        let span = value.span();
        self.returned_containers.verdict_of(span.start, span.end)
    }

    fn reads_a_text_element(&self, value: &Expr) -> bool {
        let type_of = |expr: &Expr| {
            let span = expr.span();
            self.expr_types.get(&(span.start, span.end)).cloned()
        };
        crate::returned_containers::is_text_element_read(value, &type_of)
    }

    fn returns_a_container_maybe(&self, value: &Expr) -> bool {
        let span = value.span();
        matches!(
            self.expr_types.get(&(span.start, span.end)),
            Some(Type::Maybe { inner })
                if crate::owned_copy::maybe_payload(inner)
                    == crate::owned_copy::MaybePayload::Container
        )
    }

    fn returns_a_maybe_of_type_parameter(&self, value: &Expr) -> bool {
        let span = value.span();
        matches!(
            self.expr_types.get(&(span.start, span.end)),
            Some(Type::Maybe { inner }) if matches!(inner.as_ref(), Type::TypeParam { .. })
        )
    }

    fn holder_after_return(&self, name: &str) -> crate::returned_containers::HolderAfterReturn {
        use crate::returned_containers::HolderAfterReturn;
        match self.scope.lookup(name) {
            Some(entry) if self.non_give_param_in_class(entry.alias_class).is_none() => {
                HolderAfterReturn::DiesWithTheCall
            }
            _ => HolderAfterReturn::OutlivesTheCall,
        }
    }

    fn element_owner_dies_with_the_call(&self, owner: &Expr) -> bool {
        if self.current_fn_suspends || self.possibly_cpu_promoted.contains(&self.current_fn_name) {
            return false;
        }
        match owner {
            Expr::Ident(name, _) => self.scope.lookup(name).is_some_and(|entry| {
                !entry.is_const
                    && entry.consumed.is_none()
                    && origin_owns_value(&entry.origin)
                    && self.non_give_param_in_class(entry.alias_class).is_none()
            }),
            _ => self.provenance_of(owner) == Provenance::Fresh,
        }
    }

    fn let_takes_element_out(
        &self,
        is_const: bool,
        annotation: Option<&AstType>,
        name: &str,
        value: &Expr,
        remaining: &[Stmt],
    ) -> bool {
        let returned_next = remaining.iter().any(|stmt| {
            matches!(
                stmt,
                Stmt::Return { value: Some(Expr::Ident(returned, _)), .. } if returned == name
            )
        });
        if is_const
            || annotation.is_some()
            || !returned_next
            || !self.returns_a_container_maybe(value)
        {
            return false;
        }
        let type_of = |expr: &Expr| {
            let span = expr.span();
            self.expr_types.get(&(span.start, span.end)).cloned()
        };
        let Some(owner) = crate::returned_containers::element_taken_from(value, &type_of) else {
            return false;
        };
        if !self.element_owner_dies_with_the_call(owner) {
            return false;
        }
        match owner {
            Expr::Ident(owner_name, _) => self.scope.lookup(owner_name).is_some_and(|entry| {
                let members = self.scope.visible_members_of(entry.alias_class);
                !self.class_used_after(owner_name, &members, &[], remaining)
            }),
            _ => true,
        }
    }

    fn record_default_read_take(&mut self, value: &Expr) {
        let Expr::MethodCall {
            receiver, method, ..
        } = value
        else {
            return;
        };
        if method != "or" || !self.returns_a_container_maybe(receiver) {
            return;
        }
        let type_of = |expr: &Expr| {
            let span = expr.span();
            self.expr_types.get(&(span.start, span.end)).cloned()
        };
        let dies = crate::returned_containers::element_taken_from(receiver, &type_of)
            .is_some_and(|owner| self.element_owner_dies_with_the_call(owner));
        if dies {
            self.record_element_take(receiver);
        }
    }

    fn record_element_take(&mut self, value: &Expr) {
        let type_of = |expr: &Expr| {
            let span = expr.span();
            self.expr_types.get(&(span.start, span.end)).cloned()
        };
        let Some(owner) = crate::returned_containers::element_taken_from(value, &type_of) else {
            return;
        };
        let owner_text = expr_source_text(owner);
        let span = value.span();
        self.returned_containers
            .insert_move_out(span.start, span.end, owner_text);
    }

    fn returned_source_of(&self, value: &Expr) -> crate::returned_containers::ReturnedSource {
        use crate::returned_containers::ReturnedSource;
        let type_of = |expr: &Expr| {
            let span = expr.span();
            self.expr_types.get(&(span.start, span.end)).cloned()
        };
        if crate::returned_containers::element_taken_from(value, &type_of)
            .is_some_and(|owner| self.element_owner_dies_with_the_call(owner))
        {
            return ReturnedSource::CellOfDyingOwner;
        }
        match self.provenance_of(value) {
            Provenance::Fresh => ReturnedSource::Fresh,
            Provenance::Whole(_) if self.return_moves(value) => ReturnedSource::OwnedLocalAtLastUse,
            Provenance::Whole(name) => ReturnedSource::Held(vec![self.holder_after_return(&name)]),
            Provenance::Reaches(roots) if roots.is_empty() => ReturnedSource::PieceOfTemporary,
            Provenance::Reaches(roots) => ReturnedSource::Held(
                roots
                    .iter()
                    .map(|root| self.holder_after_return(root))
                    .collect(),
            ),
            Provenance::Unknown => ReturnedSource::Untraceable,
        }
    }

    fn returned_container_reason(
        &self,
        value: &Expr,
        source: &crate::returned_containers::ReturnedSource,
    ) -> String {
        use crate::returned_containers::ReturnedSource;
        let fn_name = &self.current_fn_name;
        let held = match (self.provenance_of(value), source) {
            (Provenance::Whole(name), _) => match self.scope.lookup(&name) {
                Some(entry) => match &entry.origin {
                    Origin::Cell(reason) | Origin::Reaches(reason) => reason.clone(),
                    Origin::Unknown => "a value the compiler cannot trace to one owner".to_string(),
                    _ if entry.is_const => {
                        format!("a `const`, which `{name}` keeps for its whole life")
                    }
                    _ => format!("a local of `{fn_name}`"),
                },
                None => "a value the compiler cannot trace to one owner".to_string(),
            },
            (_, ReturnedSource::PieceOfTemporary) => {
                return format!(
                    "a piece of a temporary value, which `{fn_name}` frees when it returns"
                )
            }
            (_, ReturnedSource::Untraceable) => {
                return "a value the compiler cannot trace to one owner".to_string()
            }
            _ => self.reaches_reason(value),
        };
        format!("{held}, which `{fn_name}` frees when it returns")
    }

    fn record_container_return(
        &mut self,
        value: &Expr,
    ) -> Option<crate::returned_containers::ContainerReturn> {
        let payload_is_a_type_parameter = self.returns_a_maybe_of_type_parameter(value);
        if !self.returns_a_container_maybe(value) && !payload_is_a_type_parameter {
            return None;
        }
        let source = self.returned_source_of(value);
        let verdict = crate::returned_containers::returned_container_verdict(&source);
        if payload_is_a_type_parameter
            && !matches!(
                verdict,
                crate::returned_containers::ContainerReturn::MoveOut
                    | crate::returned_containers::ContainerReturn::CopyAtReturn
            )
        {
            return None;
        }
        let span = value.span().clone();
        if verdict == crate::returned_containers::ContainerReturn::MoveOut {
            self.record_element_take(value);
        } else {
            self.returned_containers
                .insert(span.start, span.end, verdict);
        }
        let consumed_read_already_reported = matches!(
            self.provenance_of(value),
            Provenance::Whole(ref name)
                if self.scope.lookup(name).is_some_and(|entry| entry.consumed.is_some())
        );
        if verdict == crate::returned_containers::ContainerReturn::Refuse
            && !consumed_read_already_reported
        {
            let text = expr_source_text(value);
            let type_text = self.expr_type_name(value);
            let reason = self.returned_container_reason(value, &source);
            let fn_name = self.current_fn_name.clone();
            self.diags.push(registry_diag(
                span,
                DiagnosticKind::ReturnedPieceNeedsCopy,
                &[
                    ("expr", &text),
                    ("fn", &fn_name),
                    ("type", &type_text),
                    ("reason", &reason),
                    ("fix", &format!("{text}.copy()")),
                ],
            ));
        }
        Some(verdict)
    }

    /// A `return`: every binding holding (a piece of) the returned value escapes.
    fn record_return(&mut self, value: &Expr) {
        let container_verdict = self.record_container_return(value);
        self.record_default_read_take(value);
        let holders_escape = !matches!(
            container_verdict,
            Some(
                crate::returned_containers::ContainerReturn::CopyAtReturn
                    | crate::returned_containers::ContainerReturn::MoveOut
                    | crate::returned_containers::ContainerReturn::Refuse
            )
        );
        if holders_escape {
            for (_, holder) in self.heap_holders_of(value) {
                self.transfers.escape(&holder, Escape::Returned);
            }
        }
        // A fresh value, or an owned local at its last use (nothing runs after a `return`), is
        // handed to the caller whole; a parameter, a `const`, a field or an element stays with
        // its holder, so the returned copy must own boxes of its own.
        let returns_a_maybe = self
            .expr_types
            .get(&(value.span().start, value.span().end))
            .is_some_and(|ty| matches!(ty, Type::Maybe { .. }));
        let hands_a_container_over =
            container_verdict == Some(crate::returned_containers::ContainerReturn::HandOver);
        if self.return_moves(value) && (!returns_a_maybe || hands_a_container_over) {
            self.record_heap_move(value);
        }
    }

    /// THE consume: mark `name`'s whole alias class consumed with `cause`, record the escape, and
    /// remember the give when a loop body is open so the loop can check it against the next
    /// pass. Every transfer sink (`check_transfer`, the `background` liveness give) comes here.
    fn consume_binding(&mut self, name: &str, cause: ConsumedBy, span: &SourceSpan) {
        let declaration = self.declaration_of(name);
        let reached = self.scope.consume(name, cause.clone());
        let takes_loop_row = self
            .loop_row_handovers
            .is_handover_store(span.start, span.end);
        if let (Some(declaration), false) = (&declaration, takes_loop_row) {
            self.release.note_move_site(span, declaration.clone());
        }
        if let Some(declaration) = &declaration {
            self.transfers.escape(
                declaration,
                match &cause {
                    ConsumedBy::Given { callee, .. } => Escape::Given {
                        callee: callee.clone(),
                    },
                    ConsumedBy::Sent { channel, .. } => Escape::Sent {
                        channel: channel.clone(),
                    },
                    ConsumedBy::Stored { place, .. } => Escape::Stored {
                        place: place.clone(),
                    },
                },
            );
        }
        if !self.loop_body_frames.is_empty() && !reached.is_empty() {
            self.loop_gives.push(LoopGive {
                span: span.clone(),
                cause,
                reached,
            });
        }
    }

    /// True when a loop body is open and `name` resolves to a binding declared outside the
    /// innermost one — a binding the next pass reads again.
    fn bound_outside_current_loop(&self, name: &str) -> bool {
        match (self.loop_body_frames.last(), self.scope.frame_of(name)) {
            (Some(body_frame), Some(frame)) => frame < *body_frame,
            _ => false,
        }
    }

    /// THE one "is this read later?" answer: true when `name`, or any binding in `members` (its
    /// alias class), is read by something that runs after the current statement: the NEXT pass of
    /// an enclosing loop (the binding is declared outside it), a later argument of the same call
    /// (`later_args`), the statements after it in its own block (`remaining`), or the statements
    /// after every enclosing `if`, `match`, `while` and `for` up to the function's end
    /// (`enclosing_remaining`). The `background` give inference (`record_spawn_arg_ownership`) and
    /// the loop-row hand-over (`check_stmt_for`) both read it, so the two cannot disagree on what
    /// "later" is (`.claude/rules/authoritative-derivation.md`).
    ///
    /// O(size of the statements after the current one) time per call; O(1) memory.
    fn class_used_after(
        &self,
        name: &str,
        members: &[String],
        later_args: &[&Expr],
        remaining: &[Stmt],
    ) -> bool {
        let read_by = |stmt: &Stmt| {
            members
                .iter()
                .any(|member| ident_read_in_stmt(stmt, member.as_str()))
        };
        self.bound_outside_current_loop(name)
            || later_args.iter().any(|later| {
                members
                    .iter()
                    .any(|member| expr_refs_ident(later, member.as_str()))
            })
            || remaining.iter().any(read_by)
            || self
                .enclosing_remaining
                .iter()
                .any(|block| block.iter().any(read_by))
    }

    /// Open a loop body (its frame is already pushed). Returns the mark `end_loop_body` needs.
    fn begin_loop_body(&mut self) -> usize {
        self.loop_body_frames.push(self.scope.innermost_frame());
        self.loop_gives.len()
    }

    /// Close a loop body. A give made in it reaches the NEXT pass whenever it consumed a binding
    /// declared outside the loop and the binding is still consumed here (a reassignment on the
    /// way to the back-edge revives it; a path that returns never gets here —
    /// `check_stmts` drops the gives of a block that always returns). Rust rejects the same
    /// program: use of a moved value in a later iteration. The text is the one canonical
    /// use-after-give wording with the loop named in the `{via}` slot.
    ///
    /// Only an entry the next pass READS (by name, in `condition` or `body`) is carried: a
    /// class-mate the loop never mentions stays consumed but nothing reads it, and a read after the
    /// loop is the ordinary use-after-give. A give this loop does not carry passes to the
    /// enclosing loop, if any, which checks it the same way. O(entries . loop size) per give
    /// per enclosing loop.
    fn end_loop_body(&mut self, mark: usize, condition: Option<&Expr>, body: &Block) {
        let Some(body_frame) = self.loop_body_frames.pop() else {
            return;
        };
        let gives = self.loop_gives.split_off(mark);
        for give in gives {
            let carried = give.reached.iter().any(|entry| {
                entry.frame_index < body_frame
                    && (condition.is_some_and(|cond| expr_refs_ident(cond, &entry.name))
                        || body
                            .stmts
                            .iter()
                            .any(|stmt| ident_read_in_stmt(stmt, &entry.name)))
                    && self
                        .scope
                        .entry_in_frame(entry.frame_index, &entry.name)
                        .is_some_and(|live| {
                            live.defined_at == entry.defined_at && live.consumed.is_some()
                        })
            });
            if carried {
                let diag = loop_carried_give_diag(give.span, &give.cause);
                self.diags.push(diag);
            } else if !self.loop_body_frames.is_empty() {
                // Not carried into THIS loop's next pass, but every enclosing loop runs this
                // whole loop again: hand the give up so the enclosing loop checks it against
                // its own next pass (`for j { let y = x; for i { eat(y); y = [0] } }` gives
                // `x`'s value once per outer pass).
                self.loop_gives.push(give);
            }
        }
    }

    /// Record which declaration the identifier `name` written at `use_span` resolves to — the
    /// SAME scope lookup that types it, so the codegen names can never disagree with typeck's
    /// own resolution. A name with no binding in scope records nothing (a function, a type, or
    /// an error already diagnosed).
    fn note_binding_use(&mut self, name: &str, use_span: &SourceSpan) {
        if let Some(entry) = self.scope.lookup(name) {
            let declaration = crate::binding_names::decl_key(&entry.defined_at, name);
            self.binding_names
                .note_use(crate::binding_names::use_key(use_span, name), declaration);
        }
    }

    /// Narrowing-aware plain-ident binding type: the union `is`-arm overlay
    /// (`union_narrowed`) wins over the raw scope entry. This is the ONE
    /// narrowing-aware, side-effect-free read for "what type does this binding have
    /// right here" — the background spawn-site shape-receiver predicate
    /// (`background_spawn_call_form`) consumes it, and `resolve_ident`'s narrowing head
    /// delegates its overlay branch to it — so no reader can drift back to a raw
    /// `scope.lookup` twin. FRAGO 025 deviation 2: the raw read returned the
    /// un-narrowed union for a receiver narrowed to a shape variant, skipping the
    /// spawn heap-upgrade — the same UAF one subcase over.
    fn binding_ty_narrowed(&self, name: &str) -> Option<Type> {
        self.active_union_narrowing(name)
            .or_else(|| self.scope.lookup(name).map(|e| e.ty.clone()))
    }

    /// The `is`-arm variant `name` is narrowed to, when `name` still resolves to the binding the
    /// arm narrowed. A `let` inside the arm that reuses the name declares a different binding
    /// (another `defined_at`), which keeps its own type: reading it as the arm's variant would
    /// tag its value with the wrong variant wherever it enters a union slot.
    ///
    /// Time: O(s) for s scopes searched by `scope.lookup`  Space: O(1)
    fn active_union_narrowing(&self, name: &str) -> Option<Type> {
        let (narrowed_ty, narrowed_binding) = self.union_narrowed.get(name)?;
        let current = self.scope.lookup(name)?;
        (current.defined_at == *narrowed_binding).then(|| narrowed_ty.clone())
    }

    /// Report the read of `name` at `span` when its binding is consumed (given, sent or stored);
    /// true when it is. The consumed-read check of every read the type checker infers, a name or
    /// `self`.
    fn check_consumed_read(&mut self, name: &str, span: &SourceSpan) -> bool {
        let Some(cause) = self
            .scope
            .lookup(name)
            .and_then(|entry| entry.consumed.clone())
        else {
            return false;
        };
        self.report_consumed_read(span, name, &cause);
        true
    }

    /// THE emit of a read of a consumed binding: a use-after-give / use-after-send /
    /// use-after-store, rendered by `consumed_read_diag` (the ONE rendering of the `Consumed*`
    /// templates), once per read span. Its callers are the read check above and the sinks
    /// (`check_transfer`, `check_read_of_same_call_consumed`), which see the reads the read check
    /// could not: an operand inferred while its binding was live and consumed by a LATER operand
    /// of the same statement (`eatBoth(rows, [rows])`, `[rows, eatBack(rows)]`).
    fn report_consumed_read(&mut self, span: &SourceSpan, name: &str, cause: &ConsumedBy) {
        if self.reported_consumed_reads.insert((span.start, span.end)) {
            let diag = consumed_read_diag(span.clone(), name, cause);
            self.diags.push(diag);
        }
    }

    fn resolve_ident(&mut self, name: &str, span: &SourceSpan) -> Type {
        self.note_binding_use(name, span);
        // The consumed check runs BEFORE the `is` overlay below: a read of the narrowed binding
        // is a read of the same value, and the arm that handed it over
        // (`circles.add(figure)`) must not read it again.
        if self.check_consumed_read(name, span) {
            return Type::Error;
        }
        // M6: if inside a union `is` arm, the binding is narrowed to a specific variant.
        // The overlay branch reads through `binding_ty_narrowed` (the one narrowing-aware
        // source); only the narrowed case returns here — the un-narrowed path continues
        // below to the ErrorsCapable narrowing the overlay window bypasses.
        if self.active_union_narrowing(name).is_some() {
            if let Some(narrowed_ty) = self.binding_ty_narrowed(name) {
                return narrowed_ty;
            }
        }
        if let Some(entry) = self.scope.lookup(name) {
            // M7 P3a: ErrorsCapable binding use handling.
            // Return the ErrorsCapable type as-is so method dispatch (.failed, .or, etc.)
            // can handle it. Auto-propagation fires when the binding is passed to a function
            // expecting the plain success type — that check happens in check_user_fn_call.
            if let Type::ErrorsCapable { inner } = &entry.ty {
                let inner = inner.as_ref().clone();

                // Already narrowed to success type (after .failed() check or prior use) —
                // return the success type directly. Keyed by alias class, not name
                // (FRAGO 002 cluster C3) — see `errors_success_narrowed`'s doc comment.
                if self.errors_success_narrowed.contains(&entry.alias_class) {
                    return inner;
                }

                if self.current_fn_errors_capable {
                    // Inside an errors function: auto-propagation fires — narrow the
                    // binding to its success type. The compiler will insert early-return-
                    // on-failure IR at P4a; for typeck, just return the inner type.
                    let propagated_class = entry.alias_class;
                    self.errors_success_narrowed.insert(propagated_class);
                    self.errors_consumed.insert(propagated_class);
                    // Auto-propagation returns early from here: every open frame leaves scope,
                    // and the failed value is what the function returns, so its class is not
                    // released there (the caller owns the error).
                    if let Some(declaration) = self.declaration_of(name) {
                        self.transfers.escape(&declaration, Escape::Returned);
                    }
                    let propagated: Vec<DeclKey> = self.declaration_of(name).into_iter().collect();
                    self.record_exit(EdgeKind::Propagation, span, span.end, propagated);
                    return inner;
                }
                // Outside an errors function: return the full ErrorsCapable type.
                // check_user_fn_call will emit the diagnostic if it's passed as
                // a success-typed argument. Method calls (.failed, .or) are fine.
            }

            return entry.ty.clone();
        }

        let mut candidates: Vec<&str> = self.scope.all_names();
        candidates.extend(self.sig_table.all_names());
        candidates.extend(["print", "range"]);
        self.diags.push(make_not_defined_diag(
            name,
            span.clone(),
            &candidates,
            format!("Check the spelling, or declare it: `let {name} = ...`"),
            &format!(
                "`{name}` has no declaration in scope. Declare it with `let {name} = ...` before \
                 using it, or check whether it's defined in a file you haven't imported yet."
            ),
        ));
        Type::Error
    }

    fn check_call(&mut self, call: &CallExpr) -> Type {
        let callee_name = match &call.callee {
            Expr::Ident(name, _) => name.clone(),
            _ => {
                self.infer_expr(&call.callee, None);
                return Type::Error;
            }
        };

        // Phase 6: explicit `wait` on a known-CPU-only intrinsic — the `wait` has no effect.
        // Only fires for non-suspending builtins. `sleep` and `__testFallibleAsync` are
        // may-block so they are excluded. User-defined function dispatch handles `suspends`
        // via the transitive analysis result on the sig table.
        if self.inside_wait
            && matches!(
                callee_name.as_str(),
                "print" | "range" | "sleepBlocking" | "sensitive"
            )
        {
            self.diags.push(wait_on_non_may_block_warning(
                call.span.clone(),
                &callee_name,
                &format!("{callee_name}(...)"),
            ));
        }

        // `wait`/`background` apply to the directly-awaited/backgrounded call itself — not to
        // calls nested inside its argument list. Save and clear so argument recursion sees no
        // wait/background context; restore after the dispatch returns.
        let was_inside_wait = self.inside_wait;
        let was_inside_background = self.inside_background;
        self.inside_wait = false;
        self.inside_background = false;

        let result = match callee_name.as_str() {
            "print" => self.check_print_call(call),
            "range" => self.check_range_call(call),
            // sleepBlocking(ms: int) — synchronous blocking sleep; lowers to ynz_thread_sleep_ms.
            "sleepBlocking" => self.check_sleep_blocking_call(call),
            // sleep(ms: int) — non-blocking sleep; codegen emits state-machine wait point.
            // Under the Phase-6 inference model, `sleep` is auto-awaited by the
            // transitive may-block analysis. Writing `wait sleep(...)` is valid-but-redundant
            // (the `wait_on_non_may_block` warning does NOT fire for may-block intrinsics).
            "sleep" => {
                if self.kernel_mode {
                    self.diags.push(Diagnostic::error(
                        call.span.clone(),
                        "`sleep` is not available in --kernel mode.",
                        "Use `sleepBlocking` for blocking sleep, or remove the call. \
                         Kernel-mode programs run without a scheduler runtime.",
                        "`sleep` requires the Tokio runtime (started by `ynz_rt_init`), \
                         which does not run in kernel mode. \
                         See `design/no-runtime-mode.md` for the kernel-mode contract.",
                    ));
                    for arg in &call.args {
                        self.infer_expr(arg, None);
                    }
                    return Type::Nothing;
                }
                self.check_sleep_call(call)
            }
            // __testFallibleAsync(succeed: bool) -> int errors — internal M2 test intrinsic.
            // Not in registry; not in LSP completion. Used only in P3/P5 driver fixtures.
            "__testFallibleAsync" => {
                if self.kernel_mode {
                    self.diags.push(Diagnostic::error(
                        call.span.clone(),
                        "`__testFallibleAsync` is not available in --kernel mode.",
                        "Remove the call or build without `--kernel`.",
                        "`__testFallibleAsync` requires the Tokio runtime.",
                    ));
                    for arg in &call.args {
                        self.infer_expr(arg, None);
                    }
                    return Type::Nothing;
                }
                // Resolve via internal lookup — not in the public registry free_fns.
                if let Some(sig) = self
                    .intrinsics
                    .lookup_free_fn_including_internal("__testFallibleAsync", call.args.len())
                {
                    let sig = sig.clone();
                    let ret = sig.ret.clone();
                    for (arg, expected_ty) in call.args.iter().zip(sig.params.iter()) {
                        let actual = self.infer_expr(arg, Some(expected_ty));
                        if actual != *expected_ty && actual != Type::Error {
                            self.diags.push(Diagnostic::error(
                                arg.span().clone(),
                                format!(
                                    "`__testFallibleAsync` argument type mismatch: \
                                     expected `{}`, got `{}`.",
                                    type_name(expected_ty),
                                    type_name(&actual)
                                ),
                                "Pass `true` or `false`.",
                                "`__testFallibleAsync` is an internal M2 test intrinsic.",
                            ));
                        }
                    }
                    ret
                } else {
                    self.diags.push(Diagnostic::error(
                        call.span.clone(),
                        format!(
                            "`__testFallibleAsync` takes 1 argument, got {}.",
                            call.args.len()
                        ),
                        "Write `wait __testFallibleAsync(true)`.",
                        "`__testFallibleAsync` is an internal M2 test intrinsic.",
                    ));
                    Type::Error
                }
            }
            // M8 P4: `sensitive(value)` constructor — wraps a string in Type::Sensitive.
            "sensitive" => {
                if call.args.len() != 1 {
                    self.diags.push(Diagnostic::error(
                        call.span.clone(),
                        format!("`sensitive` takes exactly one argument, got {}.", call.args.len()),
                        "Write `sensitive(`my secret value`)`.",
                        "`sensitive` marks a string value as sensitive so it auto-redacts in print output.",
                    ));
                    return Type::Error;
                }
                let arg_ty = self.infer_expr(&call.args[0], None);
                if arg_ty != Type::String && arg_ty != Type::Error {
                    self.diags.push(Diagnostic::error(
                        call.args[0].span().clone(),
                        format!(
                            "`sensitive` only wraps strings, not `{}`.",
                            type_name(&arg_ty)
                        ),
                        "Pass a string value: `sensitive(`my secret`)`.",
                        "Only string values can be marked sensitive in v0.1.",
                    ));
                    return Type::Error;
                }
                Type::Sensitive {
                    inner: Box::new(Type::String),
                }
            }
            // v0.3-M4: `channel<T>()` / `channel<T>(N)` — bounded task-communication channel
            // construction. A built-in generic constructor (like the `range(...)` free fn), NOT a
            // user function and NOT a `[[keyword]]` (P0 Lock 9). The suspending `.send()`/
            // `.receive()` method surface is Phase 2 (FRAGO 004) — Phase 1 ships only construction.
            "Channel" => self.check_channel_construction(call),
            // `channel<Int>(8)`: the constructor is a type now, so the old lowercase spelling gets
            // the same teaching error as any other built-in type name.
            "channel" if call.type_args.is_some() => {
                if let Some(teaching_error) =
                    ynz_diagnostics::builtin_type_names::old_builtin_type_name_diagnostic(
                        call.callee.span().clone(),
                        "channel",
                    )
                {
                    self.diags.push(teaching_error);
                }
                for arg in &call.args {
                    self.infer_expr(arg, None);
                }
                Type::Error
            }
            name => {
                // Non-generic user-defined function?
                if let Some(sig) = self.sig_table.fns.get(name) {
                    self.referenced_names.insert(name.to_string());
                    let params = sig.params.clone();
                    let ownerships = sig.param_ownerships.clone();
                    let ret = self.seeded_return_type(name, &sig.ret);
                    let callee_suspends = sig.suspends;

                    // Cross-module calls are resolved: `check_query` on the imported module
                    // sets `callee_suspends` correctly via the may-block fixpoint seeded by
                    // `imported_suspending_names`. No can't-infer error is emitted here —
                    // the call graph is fully traversable across module boundaries.

                    // Kernel-mode rejection for bare suspending calls. Every Yinz suspending
                    // call auto-suspends without an explicit `wait` keyword — the no-coloring
                    // model. The `wait`/`background`/`sleep` arms above each reject under kernel
                    // mode. This arm must also reject any suspending user-defined callee (bare
                    // auto-suspension form) to close the gap: a bare cross-module suspending
                    // call must not reach codegen under --kernel. Exactly ONE diagnostic per
                    // call site: when the call is under a `wait` that already rejected (the
                    // `Expr::Wait` arm returns early after emitting its error), this code is not
                    // reached, so there is no double-report.
                    if self.kernel_mode && callee_suspends {
                        self.diags.push(Diagnostic::error(
                            call.span.clone(),
                            format!("`{name}` suspends, which is not available in --kernel mode."),
                            format!("Remove the call to `{name}` or build without `--kernel`. Kernel-mode programs run without a scheduler runtime."),
                            "Suspension requires the thread-pool runtime, which does not run in kernel mode. See `design/no-runtime-mode.md` for the kernel-mode contract.",
                        ));
                    }

                    // Phase 6: explicit `wait` on a non-suspending callee — redundant hint.
                    // Uses the transitive `suspends` predicate (not the local `contains_wait`).
                    // Explicit `wait` on a suspending callee is valid-but-redundant; no warning.
                    if was_inside_wait && !callee_suspends && !is_base_suspension_intrinsic(name) {
                        let what_instead_args = params
                            .iter()
                            .map(|(n, _)| n.as_str())
                            .collect::<Vec<_>>()
                            .join(", ");
                        self.diags.push(wait_on_non_may_block_warning(
                            call.span.clone(),
                            name,
                            &format!("{name}({what_instead_args})"),
                        ));
                    }

                    // Phase 6: `wait_required_on_state_machine_call` is RETIRED under inference.
                    // Under the transitive analysis, every suspending caller is itself a state
                    // machine, and every suspending call is an inline-poll-yield — `wait` is
                    // never required. No replacement warning is needed.

                    let r = self.check_user_fn_call(call, name, &params, &ownerships, ret);
                    // M7 P3a: if the called function returns ErrorsCapable, handle context.
                    self.inside_wait = was_inside_wait;
                    self.inside_background = was_inside_background;
                    return self.handle_errors_capable_call_result(r, name, call.span.clone());
                }
                // Generic user-defined function?
                if let Some(sig) = self.generic_fn_table.fns.get(name) {
                    let sig = sig.clone();
                    self.inside_wait = was_inside_wait;
                    self.inside_background = was_inside_background;
                    return self.check_generic_fn_call(call, name, &sig);
                }
                // Unknown
                let mut candidates: Vec<&str> = self.sig_table.all_names();
                candidates.extend(self.generic_fn_table.all_names());
                candidates.extend(["print", "range", "sleepBlocking", "sleep"]);
                self.diags.push(make_not_defined_diag(
                    name,
                    call.callee.span().clone(),
                    &candidates,
                    format!("Define `{name}` as a function or check the spelling."),
                    &format!(
                        "`{name}` is not defined as a function in this file or its imports. \
                         Add `function {name}(...)` or import it from another file."
                    ),
                ));
                for arg in &call.args {
                    self.infer_expr(arg, None);
                }
                Type::Error
            }
        };
        self.inside_wait = was_inside_wait;
        self.inside_background = was_inside_background;
        result
    }

    /// Typecheck a `channel<T>()` / `channel<T>(N)` construction (v0.3-M4 Phase 1).
    ///
    /// - Exactly one type argument (the element type `T`).
    /// - Zero args → default capacity 64 (the P0-locked constant); one arg → an `int` capacity.
    /// - A non-positive integer LITERAL capacity is rejected at compile time (bounded by
    ///   construction, no unbounded constructor — stdlib-design Rule 4). A dynamic (non-literal)
    ///   int capacity is allowed; the runtime checks it and stops with a named runtime error.
    ///   A literal above `ynz_abi::MAX_CHANNEL_CAPACITY` is rejected the same way.
    /// - Kernel-mode gate (R7): channel construction is a COMPILE ERROR under `--kernel` (the
    ///   scheduler runtime the channel needs does not run there), matching the `wait`/`background`
    ///   gates.
    ///
    /// Returns `Type::BuiltinChannel { elem }`. The suspending `.send()`/`.receive()` method
    /// surface is Phase 2 (FRAGO 004) — this Phase-1 path is construction only.
    /// v0.3-M4 Phase 2: mark `expr` (and its direct `wait` inner) as an allowed ROOT
    /// position for a suspending conduit-method call. Called by `check_stmts`/`check_let`
    /// for bare-expression statements and `let` values.
    fn record_conduit_root(&mut self, expr: &Expr) {
        let span = expr.span();
        self.conduit_root_spans.insert((span.start, span.end));
        if let Expr::Wait(inner, _) = expr {
            let ispan = inner.span();
            self.conduit_root_spans.insert((ispan.start, ispan.end));
        }
    }

    /// v0.3-M4 Phase 2: typecheck a suspending conduit-method call — `.send()`/`.receive()`
    /// on a `channel<T>` value or a background task handle (Lock 8: `.send()` is
    /// `-> nothing errors`; a dropped/closed receiver yields a TYPED channel-closed error).
    ///
    /// Enforced discipline (keeps the may-block fixpoint's syntactic resolver equivalent to
    /// this exact type-keyed view, and keeps the suspension codegen surface well-defined):
    /// - receiver must be a plain identifier (a named `let` binding or parameter);
    /// - the receiver binding's conduit-ness must be syntactically DERIVABLE — accumulated
    ///   in `derivable_conduits` via the shared `may_block::let_binds_derivable_conduit`
    ///   predicate (a channel from a shape field / collection element / loop variable /
    ///   cross-module call needs a `channel<T>` annotation on its binding);
    /// - the call must be its own statement (`ch.send(v)`) or a `let` value
    ///   (`let x = ch.receive()`) — never nested inside a larger expression.
    fn check_conduit_method_call(
        &mut self,
        receiver_ty: &Type,
        receiver: &Expr,
        method: &str,
        method_span: &SourceSpan,
        args: &[Expr],
        call_span: &SourceSpan,
    ) -> Type {
        let receiver_display = type_name(receiver_ty);

        // Kernel-mode gate (R7): matches the channel-construction gate. Construction is
        // already rejected under --kernel, but a `channel<T>` PARAMETER type-checks — the
        // method surface must not slip through.
        if self.kernel_mode {
            self.diags.push(Diagnostic::error(
                call_span.clone(),
                format!(
                    "`.{method}()` on a `{receiver_display}` is not available in --kernel mode."
                ),
                "Remove the channel operation, or build without `--kernel`.",
                "Channel operations suspend the calling task, which requires the thread-pool \
                 runtime started by `ynz_rt_init` — that runtime does not run in kernel mode. \
                 See `IMP-no-runtime-mode.md` for the kernel-mode contract.",
            ));
            return Type::Error;
        }

        // Method-name check first (unknown methods shouldn't trip the position rules).
        // The suspending-method set is threaded from `suspension_source` — never a
        // re-derived local list (authoritative-derivation.md). `close` (v0.3-M8 Phase 4) is
        // the first NON-suspending conduit method: it is unioned in explicitly HERE, for
        // channel receivers only (a task handle has no `close()` — a handle is a message
        // line to the child, not the channel's lifecycle; `commands.close()` is the act),
        // and stays OUT of `CHANNEL_SUSPENDING_METHODS` so the may-block fixpoint never
        // over-approximates a function that only closes a channel into a state machine.
        let is_channel = matches!(receiver_ty, Type::BuiltinChannel { .. });
        let suspending = crate::suspension_source::channel_method_suspends(true, method);
        let is_close = is_channel && method == "close";
        let known = match receiver_ty {
            Type::BuiltinChannel { .. } | Type::BackgroundHandle { .. } => suspending || is_close,
            _ => false,
        };
        if !known {
            // The available-methods list is split per receiver: a channel's names close(),
            // a handle's does not.
            let (what_instead, why): (&str, &str) = if is_channel {
                (
                    "Available methods: send(value), receive(), close().",
                    "A channel carries values between tasks: `send(value)` puts a value in \
                     (suspending when the buffer is full — backpressure), `receive()` takes \
                     the next value out (suspending until one arrives, or `none` once the \
                     channel is closed and empty), and `close()` marks the channel finished \
                     so a receiver knows when to stop.",
                )
            } else {
                (
                    "Available methods: send(value), receive().",
                    "A task handle carries values to and from one task: `send(value)` puts a \
                     value into the task's channel (suspending when the buffer is full — \
                     backpressure), `receive()` takes the next thing the task delivers \
                     (suspending until one arrives). A handle cannot close the task's \
                     channel — call `close()` on the channel binding you passed at the spawn.",
                )
            };
            self.diags.push(Diagnostic::error(
                method_span.clone(),
                format!("`{receiver_display}` does not have a method called `{method}`."),
                what_instead,
                why,
            ));
            return Type::Error;
        }

        // `close()` never suspends: the receiver/statement-position disciplines below exist
        // because a SUSPENDING operation needs its receiver held across the suspension and
        // must sit at a statement boundary — neither applies. Any `channel<T>`-typed
        // receiver expression is fine; it takes no arguments and returns `nothing`.
        if is_close {
            if !args.is_empty() {
                self.diags.push(Diagnostic::error(
                    call_span.clone(),
                    format!("`.close()` takes no arguments, but got {}.", args.len()),
                    "Call it bare: wire.close()",
                    "close() only marks the channel finished — there is nothing to pass in.",
                ));
                for a in args {
                    self.infer_expr(a, None);
                }
                return Type::Error;
            }
            return Type::Nothing;
        }

        // Receiver discipline: plain identifier only.
        let Expr::Ident(receiver_name, _) = receiver else {
            self.diags.push(Diagnostic::error(
                call_span.clone(),
                format!(
                    "`.{method}()` needs the {} held in a named binding.",
                    match receiver_ty {
                        Type::BackgroundHandle { .. } => "task handle",
                        _ => "channel",
                    }
                ),
                format!(
                    "Bind it first: `let ch = ...` then `ch.{method}(...)` as its own statement."
                ),
                "A channel operation can suspend this function and resume it later. The \
                 compiler saves named bindings across that suspension; an unnamed in-flight \
                 value has nowhere to live while the function is suspended.",
            ));
            return Type::Error;
        };

        // Receiver ORIGIN discipline: the binding's conduit-ness must be syntactically
        // derivable — i.e. present in `derivable_conduits`, which is accumulated with THE
        // same shared predicate the may-block resolver uses. Without this check, a channel
        // reaching a binding through a shape field, a collection element, a loop variable,
        // or a cross-module call type-checks here but never enters the resolver's conduit
        // set — the function misses the suspend set and codegen ICEs on the conduit call
        // ("unknown method `receive` on BuiltinChannel"). This rejection is what makes the
        // "fixpoint can never under-approximate what typeck accepted" invariant
        // (suspension_source.rs) actually hold.
        if !self.derivable_conduits.contains(receiver_name.as_str()) {
            match receiver_ty {
                Type::BackgroundHandle { .. } => {
                    self.diags.push(Diagnostic::error(
                        call_span.clone(),
                        format!(
                            "`.{method}()` can't trace `{receiver_name}` back to a `background` spawn."
                        ),
                        format!(
                            "Call `.{method}()` on the binding created at the spawn — \
                             `let h = background f(...)` — or on a direct alias of it \
                             (`let h2 = h`)."
                        ),
                        "A task-handle operation can suspend this function and resume it \
                         later. The compiler decides which functions need that \
                         suspend-and-resume support before the rest of type checking runs, \
                         by tracing each handle straight back to its `background` spawn — a \
                         handle that arrives any other way is invisible at that stage.",
                    ));
                }
                _ => {
                    self.diags.push(Diagnostic::error(
                        call_span.clone(),
                        format!(
                            "`.{method}()` can't see where `{receiver_name}` got its channel \
                             — its declaration doesn't show a channel type."
                        ),
                        format!(
                            "Bind it with the type written out — `let ch: Channel<T> = ...` \
                             — then call `ch.{method}(...)`."
                        ),
                        "A channel operation can suspend this function and resume it later. \
                         The compiler decides which functions need that suspend-and-resume \
                         support by reading each binding's declared type before the rest of \
                         type checking runs — a channel that arrives through a shape field, \
                         a collection element, a loop, or another module's function is \
                         invisible at that stage until the binding names its channel type.",
                    ));
                }
            }
            return Type::Error;
        }

        // Statement-position discipline: the call must be a statement root or a `let` value.
        let at_root = self
            .conduit_root_spans
            .contains(&(call_span.start, call_span.end));
        if !at_root {
            self.diags.push(Diagnostic::error(
                call_span.clone(),
                format!("`.{method}()` can suspend — it must be its own statement."),
                format!(
                    "Bind the value first:\n  let value = ch.{method}(...)\nthen use `value` in the larger expression."
                ),
                "A channel operation suspends this function when the channel is full (send) \
                 or empty (receive). The compiler resumes the function at a statement \
                 boundary, so the operation cannot sit inside a larger expression — the \
                 surrounding expression's partial results would not survive the suspension.",
            ));
            // Fall through to still return the correct type (limits error cascades).
        }

        match receiver_ty {
            Type::BuiltinChannel { elem } => match method {
                "send" => {
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::error(
                            call_span.clone(),
                            format!(
                                "`.send()` takes exactly one argument, but got {}.",
                                args.len()
                            ),
                            format!(
                                "Send one value: `ch.send(value)` where value is `{}`.",
                                type_name(elem)
                            ),
                            "Each `send` puts one value into the channel's bounded buffer.",
                        ));
                        for a in args {
                            self.infer_expr(a, None);
                        }
                        return Type::Error;
                    }
                    let arg_ty = self.infer_expr(&args[0], Some(elem));
                    if arg_ty != **elem && arg_ty != Type::Error {
                        self.diags.push(Diagnostic::error(
                            args[0].span().clone(),
                            format!(
                                "This channel carries `{}` values, but you're sending `{}`.",
                                type_name(elem),
                                type_name(&arg_ty)
                            ),
                            format!(
                                "Send a `{}` value, or create a `Channel<{}>` for this data.",
                                type_name(elem),
                                type_name(&arg_ty)
                            ),
                            "A channel's element type is fixed at construction so every \
                             receiver knows exactly what it gets. When the channel's buffer \
                             is full, `send` suspends this task until the receiver drains a \
                             slot — that is backpressure working, not a deadlock.",
                        ));
                    } else if channel_elem_drop(elem).is_some_and(|k| k.transfers_source()) {
                        // v0.3-M8 Phase 4: `send()` GIVES its payload for an owned-heap
                        // element kind (`array`/`map`) — the ONE transfer decision; the arm
                        // inspects no syntax of its own. `number` is copy-through (a fresh
                        // cell is minted at the send), `int`/`float`/`bool`/`string` are
                        // value bits or a string, which a store copies or takes by move — none reach here.
                        let sink = TransferSink::Send {
                            channel: receiver_name.as_str(),
                        };
                        self.check_transfer(&args[0], &sink);
                    }
                    // Lock 8: `.send()` is `-> nothing errors` — a dropped/closed receiver
                    // yields a typed channel-closed error, never a silent drop.
                    Type::ErrorsCapable {
                        inner: Box::new(Type::Nothing),
                    }
                }
                "receive" => {
                    if !args.is_empty() {
                        self.diags.push(Diagnostic::error(
                            call_span.clone(),
                            format!("`.receive()` takes no arguments, but got {}.", args.len()),
                            "Call it bare: `let value = ch.receive()`.",
                            "`receive()` takes the next value out of the channel, suspending \
                             until one arrives.",
                        ));
                        for a in args {
                            self.infer_expr(a, None);
                        }
                    }
                    // v0.3-M8 Phase 4: a bare channel's `receive()` is `maybe<T>` — `none`
                    // once the channel is closed and drained. The end of a stream is a
                    // normal value the consumer checks with `.exists()`/`.value`/`.or()`,
                    // never an error (running out is not failing) and never a hang. The
                    // handle's `receive()` stays `T errors` (its error arm carries the
                    // task's OWN failure) — the two are deliberately distinct.
                    Type::Maybe {
                        inner: elem.clone(),
                    }
                }
                _ => unreachable!("known-method check above"),
            },
            Type::BackgroundHandle { result, msg_elem } => match method {
                "receive" => {
                    if !args.is_empty() {
                        self.diags.push(Diagnostic::error(
                            call_span.clone(),
                            format!("`.receive()` takes no arguments, but got {}.", args.len()),
                            "Call it bare: `let value = h.receive()`.",
                            "`receive()` delivers the next thing from the task — a message \
                             reply, or the task's own completion value once it finishes.",
                        ));
                        for a in args {
                            self.infer_expr(a, None);
                        }
                    }
                    // ONE `.receive()` surface — typed `T errors`: the ok arm is the next
                    // delivery (message reply or completion value); the error arm is the
                    // task's own error, or task-already-finished.
                    Type::ErrorsCapable {
                        inner: result.clone(),
                    }
                }
                "send" => {
                    let Some(elem) = msg_elem else {
                        self.diags.push(Diagnostic::error(
                            call_span.clone(),
                            "This task takes no channel — it has no way to receive messages.",
                            "Add a `Channel<T>` parameter to the task's function and pass a \
                             channel at the spawn: `let h = background worker(commands)` — \
                             `h.send(v)` then feeds that channel.",
                            "`h.send(v)` delivers into the FIRST `Channel<T>` parameter of the \
                             spawned function, so the task can read messages with \
                             `commands.receive()` inside its own loop. A task whose function \
                             takes no channel never looks for messages, so sending to it \
                             would silently pile up values nobody reads.",
                        ));
                        for a in args {
                            self.infer_expr(a, None);
                        }
                        return Type::Error;
                    };
                    if args.len() != 1 {
                        self.diags.push(Diagnostic::error(
                            call_span.clone(),
                            format!(
                                "`.send()` takes exactly one argument, but got {}.",
                                args.len()
                            ),
                            format!(
                                "Send one value: `h.send(value)` where value is `{}`.",
                                type_name(elem)
                            ),
                            "Each `send` puts one value into the task's channel.",
                        ));
                        for a in args {
                            self.infer_expr(a, None);
                        }
                        return Type::Error;
                    }
                    let arg_ty = self.infer_expr(&args[0], Some(elem));
                    if arg_ty != **elem && arg_ty != Type::Error {
                        self.diags.push(Diagnostic::error(
                            args[0].span().clone(),
                            format!(
                                "This task's channel carries `{}` values, but you're sending `{}`.",
                                type_name(elem),
                                type_name(&arg_ty)
                            ),
                            format!("Send a `{}` value.", type_name(elem)),
                            "`h.send(v)` feeds the task function's first `Channel<T>` \
                             parameter, so the value's type must match that channel's \
                             element type.",
                        ));
                    } else if channel_elem_drop(elem).is_some_and(|k| k.transfers_source()) {
                        // `h.send` funnels into the SAME send core as `ch.send` (the child's
                        // channel takes the payload and will free it) — same transfer sink.
                        let sink = TransferSink::Send {
                            channel: receiver_name.as_str(),
                        };
                        self.check_transfer(&args[0], &sink);
                    }
                    Type::ErrorsCapable {
                        inner: Box::new(Type::Nothing),
                    }
                }
                _ => unreachable!("known-method check above"),
            },
            _ => unreachable!("caller dispatches only conduit receivers"),
        }
    }

    fn check_channel_construction(&mut self, call: &CallExpr) -> Type {
        // Resolve the element type from the required single type argument.
        let elem = match &call.type_args {
            Some(args) if args.len() == 1 => self.ast_type_to_type(&args[0]),
            Some(args) => {
                self.diags.push(Diagnostic::error(
                    call.span.clone(),
                    format!(
                        "`Channel<T>` takes exactly one type argument — the element type — but got {}.",
                        args.len()
                    ),
                    "Write `Channel<Int>()` or `Channel<Order>(32)`.",
                    "A channel carries values of a single element type `T` between tasks.",
                ));
                for a in args {
                    let _ = self.ast_type_to_type(a);
                }
                Type::Error
            }
            None => {
                self.diags.push(Diagnostic::error(
                    call.span.clone(),
                    "`Channel` needs an element type — write `Channel<Int>()`.",
                    format!("Add the element type in angle brackets: `Channel<Int>()` (default capacity {DEFAULT_CHANNEL_CAPACITY}) or `Channel<Int>(32)`."),
                    "A channel carries values of a single element type `T`; the compiler needs to know `T` to check `send`/`receive` later.",
                ));
                Type::Error
            }
        };

        // v0.3-M4 Phase 2: the element type must survive crossing a task boundary. Values
        // travel through the channel as one 64-bit slot: scalars by value (int, float,
        // boolean), heap-stable pointers (string, array, map), and — since v0.3-M8 (fr12) —
        // a `number` as a 16-byte cell the send mints. A `shape` value is backed by
        // SENDER-STACK storage that is gone by the time the receiver reads it — rejected
        // until per-type heap-upgrade ships (mirrors the UnsupportedCrossingLocalType
        // discipline: a clean teaching error, never a silent dangling read). The admitted
        // set is DERIVED from the ONE element-kind classification (`channel_elem_supported`
        // over `channel_elem_drop`) — never a third hand-maintained list.
        let elem_supported = elem == Type::Error || crate::types::channel_elem_supported(&elem);
        if !elem_supported {
            self.diags.push(Diagnostic::error(
                call.span.clone(),
                format!(
                    "`Channel<{}>` is not supported yet — this element type cannot cross a task boundary.",
                    type_name(&elem)
                ),
                format!(
                    "Use one of: {}. For a shape, send its fields as separate values or as \
                     an array, and rebuild the shape on the receiving side.",
                    crate::types::CHANNEL_ELEM_SUPPORTED_NAMES.join(", ")
                ),
                "Channel values travel between tasks as a single 64-bit slot: numbers-by-value \
                 or a pointer to heap memory that both tasks can safely read. A `shape` value \
                 lives in the SENDING task's stack frame, which can be freed while the value \
                 still sits in the channel — the receiver would read freed memory. Per-type \
                 heap-copying for shapes ships in a later version.",
            ));
            return Type::Error;
        }

        // Kernel-mode gate (R7): no scheduler runtime in --kernel, so channels cannot exist there.
        if self.kernel_mode {
            self.diags.push(Diagnostic::error(
                call.span.clone(),
                "`Channel<T>` is not available in --kernel mode.",
                "Remove the channel, or build without `--kernel`. Kernel-mode programs run without a scheduler runtime, so there are no tasks to communicate between.",
                "A `Channel<T>` suspends a task on `send()`-when-full and `receive()`-when-empty, which requires the thread-pool runtime started by `ynz_rt_init` — that runtime does not run in kernel mode. See `IMP-no-runtime-mode.md` for the kernel-mode contract.",
            ));
        }

        // Capacity argument: 0 → default 64; 1 → an int (non-positive literal rejected); >1 → error.
        match call.args.len() {
            0 => {}
            1 => {
                let cap_ty = self.infer_expr(&call.args[0], Some(&Type::Int));
                if cap_ty != Type::Int && cap_ty != Type::Error {
                    self.diags.push(Diagnostic::error(
                        call.args[0].span().clone(),
                        format!(
                            "A channel's capacity must be an `Int`, not `{}`.",
                            type_name(&cap_ty)
                        ),
                        "Pass a whole number of slots: `Channel<Int>(32)`.",
                        "The capacity is how many values the channel can hold before `send()` suspends the producer (backpressure), so it must be a count.",
                    ));
                }
                // Reject a non-positive literal capacity at compile time (no unbounded/empty
                // channel — stdlib-design Rule 4). Handles both `channel<int>(0)` (`IntLit`) and
                // `channel<int>(-5)` (unary-negated literal). A dynamic int capacity is allowed;
                // the runtime checks it (named runtime error, never a clamp).
                let literal_cap: Option<(i64, SourceSpan)> = match &call.args[0] {
                    Expr::IntLit(v, span) => Some((*v, span.clone())),
                    Expr::UnaryOp {
                        op: UnaryOpKind::Neg,
                        operand,
                        span,
                    } => match operand.as_ref() {
                        Expr::IntLit(v, _) => Some((v.wrapping_neg(), span.clone())),
                        _ => None,
                    },
                    _ => None,
                };
                if let Some((v, span)) = literal_cap {
                    if v < 1 {
                        self.diags.push(Diagnostic::error(
                            span,
                            format!("A channel's capacity must be at least 1, but got {v}."),
                            format!("Use a positive capacity: `Channel<Int>({DEFAULT_CHANNEL_CAPACITY})`. For very large buffering, pass a large explicit number — there is deliberately no unbounded channel."),
                            "A zero- or negative-capacity channel could never accept a value (or would be unbounded), so it is rejected. Bounded capacity is what makes `send()` apply backpressure instead of growing memory without limit.",
                        ));
                    } else if v > ynz_abi::MAX_CHANNEL_CAPACITY {
                        self.diags.push(Diagnostic::error(
                            span,
                            format!(
                                "A channel's capacity can be at most {}, but got {v}.",
                                ynz_abi::MAX_CHANNEL_CAPACITY
                            ),
                            format!("Use a smaller capacity, for example `Channel<Int>({DEFAULT_CHANNEL_CAPACITY})` or `Channel<Int>(1000000)`."),
                            "A channel counts its free slots in a number that cannot go past that limit, so a bigger capacity cannot be stored. A bounded channel is also what makes `send()` apply backpressure instead of growing memory without limit.",
                        ));
                    }
                }
            }
            n => {
                self.diags.push(Diagnostic::error(
                    call.span.clone(),
                    format!("`Channel<T>(...)` takes at most one argument — the capacity — but got {n}."),
                    format!("Write `Channel<Int>()` for the default capacity ({DEFAULT_CHANNEL_CAPACITY}) or `Channel<Int>(32)` for an explicit capacity."),
                    "A channel is constructed with just its bounded capacity; values are added later with `send()`.",
                ));
                for a in &call.args {
                    let _ = self.infer_expr(a, None);
                }
            }
        }

        if matches!(elem, Type::Error) {
            Type::Error
        } else {
            Type::BuiltinChannel {
                elem: Box::new(elem),
            }
        }
    }

    fn check_print_call(&mut self, call: &CallExpr) -> Type {
        if call.args.len() != 1 {
            self.diags.push(Diagnostic::error(
                call.span.clone(),
                format!(
                    "`print` takes 1 argument, but {} were given.",
                    call.args.len()
                ),
                "Call it with one value: `print(value)`",
                "To display multiple values, use multiple `print` calls on separate lines.",
            ));
            for arg in &call.args {
                self.infer_expr(arg, None);
            }
            return Type::Error;
        }
        let arg_ty = self.infer_expr(&call.args[0], None);
        // Shapes are printable — the compiler emits a default "ShapeName { field: val, ... }"
        // representation. User-defined toString() can override this.
        // M8 P4: sensitive values are printable (they emit [REDACTED]).
        // M8 P6: all number<N> precisions (including bignum) are printable.
        let is_printable = self.intrinsics.is_print_type(&arg_ty)
            || matches!(
                &arg_ty,
                Type::Shape { .. }
                    | Type::BuiltinArray { .. }
                    | Type::Sensitive { .. }
                    | Type::Number { .. }
            );
        if arg_ty != Type::Error && !is_printable {
            // M7 P3a: give a more helpful diagnostic for ErrorsCapable values.
            if let Type::ErrorsCapable { .. } = &arg_ty {
                self.diags.push(Diagnostic::error(
                    call.args[0].span().clone(),
                    "This function can fail, but the failure is not handled here.",
                    "Three options: (1) Mark this function `-> T errors` to pass failures up. (2) Use `.or(default)` for a fallback. (3) Check `.failed()` explicitly.",
                    "When a function can fail, the failure must be handled somewhere. The compiler enforces this so failures can't silently pass through.",
                ));
            } else {
                let what_instead = match &arg_ty {
                    Type::BuiltinArray { .. } | Type::BuiltinFixed { .. } => {
                        "Loop and print each element: `for (item in collection) { print(item) }`"
                            .to_string()
                    }
                    Type::BuiltinMap { .. } => {
                        "Loop and print each entry: `for ((k, v) in collection) { print(k) }`"
                            .to_string()
                    }
                    _ => "Convert it to a string first with `.toString()`.".to_string(),
                };
                self.diags.push(Diagnostic::error(
                    call.args[0].span().clone(),
                    format!(
                        "`print` cannot display a `{}` value directly.",
                        type_name(&arg_ty)
                    ),
                    what_instead,
                    "`print` works with: Int, Float, Number, Boolean, String, and any shape.",
                ));
            }
            return Type::Error;
        }
        Type::Nothing
    }

    fn check_range_call(&mut self, call: &CallExpr) -> Type {
        match call.args.len() {
            1 | 2 => {
                for (i, arg) in call.args.iter().enumerate() {
                    let ty = self.infer_expr(arg, Some(&Type::Int));
                    if ty != Type::Int && ty != Type::Error {
                        self.diags.push(Diagnostic::error(
                            arg.span().clone(),
                            format!("Argument {} of `range` must be `Int`, but got `{}`.", i + 1, type_name(&ty)),
                            "Pass an `Int` value, e.g. `range(0, 10)`.",
                            "`range` produces integer sequences — its start and end must both be `Int`.",
                        ));
                    }
                }
                Type::Range {
                    element: Box::new(Type::Int),
                    end_inclusive: false,
                }
            }
            n => {
                self.diags.push(Diagnostic::error(
                    call.span.clone(),
                    format!("`range` takes 1 or 2 arguments, but {} were given.", n),
                    "Use `range(end)` for 0..end or `range(start, end)` for start..end.",
                    "`range(end)` counts from 0 up to (but not including) end. `range(start, end)` starts at a specific value.",
                ));
                for arg in &call.args {
                    self.infer_expr(arg, None);
                }
                Type::Error
            }
        }
    }

    fn check_sleep_blocking_call(&mut self, call: &CallExpr) -> Type {
        // v0.3-M4 Phase 4: `prefer-yielding-sleep` Tier 3 lint — a dismissable
        // SUGGESTION, never an error (rare legitimate blocking-sleep uses exist and
        // explicit intent is respected, per auto-promotion.md "When NOT to auto-promote").
        // Fires only in NON-kernel programs: kernel mode has no scheduler to yield to,
        // so `sleepBlocking` is the RIGHT call there (the doc's kernel row steers the
        // opposite way — no kernel false positive). Text/severity/code come from the
        // `[[lint_rule]]` registry entry via the generic firing helper.
        if !self.kernel_mode {
            // Contextual WHAT-INSTEAD (Golden Rule 3): echo the user's own literal
            // milliseconds into `wait sleep({ms})` when the argument is a literal.
            let ms_text = match call.args.first() {
                Some(Expr::IntLit(n, _)) => n.to_string(),
                _ => "ms".to_string(),
            };
            let vars: std::collections::HashMap<&str, &str> =
                std::collections::HashMap::from([("ms", ms_text.as_str())]);
            let diag =
                crate::lints::lint_diagnostic("prefer-yielding-sleep", call.span.clone(), &vars)
                    .unwrap_or_else(|| {
                        panic!(
                            "[[lint_rule]] `prefer-yielding-sleep` missing from \
                     registry/features.toml — the firing site and the registry drifted"
                        )
                    });
            self.diags.push(diag);
        }

        if call.args.len() != 1 {
            self.diags.push(Diagnostic::error(
                call.span.clone(),
                format!(
                    "`sleepBlocking` takes exactly 1 argument, but {} were given.",
                    call.args.len()
                ),
                "Write `sleepBlocking(200)` — pass the number of milliseconds to sleep.",
                "`sleepBlocking` pauses the current thread for the given number of milliseconds. \
                 It takes one `Int` argument.",
            ));
            for arg in &call.args {
                self.infer_expr(arg, None);
            }
            return Type::Nothing;
        }
        let ty = self.infer_expr(&call.args[0], Some(&Type::Int));
        if ty != Type::Int && ty != Type::Error {
            self.diags.push(Diagnostic::error(
                call.args[0].span().clone(),
                format!("`sleepBlocking` requires an `Int` argument, but got `{}`.", type_name(&ty)),
                "Pass an integer number of milliseconds: `sleepBlocking(200)`.",
                "`sleepBlocking` converts the argument to a millisecond duration. Only `Int` is accepted.",
            ));
        }
        Type::Nothing
    }

    /// Validate `sleep(ms)` call argument shape — non-blocking sleep for `wait` expressions.
    ///
    /// Accepts exactly one `int` argument. Returns `nothing` (the sleep completes silently).
    /// The kernel-mode rejection is handled by the dispatch arm in `check_call` before this
    /// helper is called.
    fn check_sleep_call(&mut self, call: &CallExpr) -> Type {
        if call.args.len() != 1 {
            self.diags.push(Diagnostic::error(
                call.span.clone(),
                format!(
                    "`sleep` takes exactly 1 argument, but {} were given.",
                    call.args.len()
                ),
                "Write `wait sleep(200)` — pass the number of milliseconds to pause.",
                "`sleep` suspends the calling function for the given number of milliseconds \
                 without blocking the OS thread. It takes one `Int` argument.",
            ));
            for arg in &call.args {
                self.infer_expr(arg, None);
            }
            return Type::Nothing;
        }
        let ty = self.infer_expr(&call.args[0], Some(&Type::Int));
        if ty != Type::Int && ty != Type::Error {
            self.diags.push(Diagnostic::error(
                call.args[0].span().clone(),
                format!(
                    "`sleep` requires an `Int` argument, but got `{}`.",
                    type_name(&ty)
                ),
                "Pass an integer number of milliseconds: `wait sleep(200)`.",
                "`sleep` converts the argument to a millisecond duration. Only `Int` is accepted.",
            ));
        }
        Type::Nothing
    }

    // ── v0.3-M8 Phase 4: the transfer rule ──────────────────────────────────
    //
    // `IMP-ownership.md` "Transfer — Who Else Holds This Value". ONE emit site
    // (`check_transfer`) for the three transfer diagnostics, fed by ONE provenance
    // classification (`effective_ownership::provenance`, exhaustive over `Expr`) and the
    // binding-event rule (`binding_event_origin`, exhaustive over the statement forms that
    // bind a name). No sink inspects syntax; the closed sink list is: a channel/handle
    // `send` of an owned-heap payload, every declared-`give` (or fixpoint-`consumed`)
    // position of every call form, and — as an INFERENCE, not a call — the `background`
    // spawn liveness pass.

    /// THE provenance of an expression under typeck's full type knowledge (`expr_types`
    /// answers the oracle; the fixpoint's report answers `returns_fresh`).
    fn provenance_of(&self, expr: &Expr) -> Provenance {
        let type_of = |e: &Expr| -> Option<Type> {
            let s = e.span();
            self.expr_types.get(&(s.start, s.end)).cloned()
        };
        let ctx = ProvenanceCtx::from_report(
            self.ownership,
            &self.local_fn_names,
            self.imported_fn_names,
            &type_of,
        );
        provenance(expr, &ctx)
    }

    /// The initializer table (`IMP-ownership.md` "Binding events"): the origin and alias
    /// class a `let`/`const`/reassignment gives its name, from the bound value's provenance.
    /// `Fresh` → `Owned`, own class; `Whole(b)` → b's origin, JOINS b's class (two names, one
    /// value); `Reaches(roots)` → `Reaches`, joins every root's class (giving a root away
    /// consumes this name with it); `Unknown` → `Unknown`, own class.
    fn binding_event_origin(
        &mut self,
        value: &Expr,
        target: &str,
        annotation: Option<&AstType>,
        copy_template: &str,
    ) -> BindingEvent {
        // `let rows = makeBucket().rows`: the binding takes the field out of the temporary
        // (`ReadVerdict::Take`) and owns it, as it owns a fresh value.
        if matches!(self.provenance_of(value), Provenance::Reaches(ref roots) if roots.is_empty())
            && self.takes_a_piece_of_a_temporary(value, annotation)
        {
            return BindingEvent {
                origin: Origin::Owned,
                alias_class: self.scope.new_class(),
                joined: Vec::new(),
            };
        }
        match self.provenance_of(value) {
            Provenance::Fresh => {
                self.record_heap_move(value);
                BindingEvent {
                    origin: Origin::Owned,
                    alias_class: self.scope.new_class(),
                    joined: Vec::new(),
                }
            }
            // `let b = a`, `b = a`: the binding takes the value over (`store_value`), so `b` owns it
            // and `a` is gone. Bits are copied, so `b` is a fresh value of its own.
            Provenance::Whole(_) => {
                let admitted = self.store_value(value, &format!("`{target}`"), copy_template);
                BindingEvent {
                    // A refused store was reported at `a`; `b` must not be given away on top of it.
                    origin: if admitted {
                        Origin::Owned
                    } else {
                        Origin::Unknown
                    },
                    alias_class: self.scope.new_class(),
                    joined: Vec::new(),
                }
            }
            Provenance::Reaches(roots) => {
                let reason = self.reaches_reason(value);
                // Join EVERY root's class: a piece of a call result (`pick(a, c)`) may be held
                // by any of the roots, so giving or returning any one of them must reach this
                // name, and this name must reach them. (A container literal is not here: it
                // takes its named parts over, `hand_literal_parts_over`.)
                let root_entries: Vec<(u64, DeclKey)> = roots
                    .iter()
                    .filter_map(|root| {
                        self.scope
                            .lookup(root)
                            .map(|entry| (entry.alias_class, decl_key(&entry.defined_at, root)))
                    })
                    .collect();
                let alias_class = match root_entries.first() {
                    Some((kept, _)) => {
                        for (class, _) in &root_entries[1..] {
                            self.scope.merge_classes(*kept, *class);
                        }
                        *kept
                    }
                    None => self.scope.new_class(),
                };
                BindingEvent {
                    origin: Origin::Reaches(reason),
                    alias_class,
                    joined: root_entries.into_iter().map(|(_, key)| key).collect(),
                }
            }
            // Untraceable: the live scope gives it a class of its own (never transferable),
            // but the record must still assume the result may hold any named value the
            // expression mentions (an imported call can hand back a piece of its argument).
            Provenance::Unknown => BindingEvent {
                origin: Origin::Unknown,
                alias_class: self.scope.new_class(),
                joined: self.mentioned_declarations(value),
            },
        }
    }

    /// True when `value`, bound under `annotation`, takes a piece of a temporary
    /// (`non_owned_reads::is_taken_piece_of_a_temporary`).
    fn takes_a_piece_of_a_temporary(&self, value: &Expr, annotation: Option<&AstType>) -> bool {
        crate::non_owned_reads::is_taken_piece_of_a_temporary(
            value,
            annotation,
            &|expr| {
                let span = expr.span();
                self.expr_types.get(&(span.start, span.end)).cloned()
            },
            &|name| self.local_fn_names.contains(name) || self.imported_fn_names.contains(name),
        )
    }

    /// Every binding the expression names, as declarations. For the transfer record only.
    fn mentioned_declarations(&self, expr: &Expr) -> Vec<DeclKey> {
        mentioned_names(expr)
            .iter()
            .filter_map(|name| self.declaration_of(name))
            .collect()
    }

    /// The `{reason}` slot of `TransferNeedsCopy` for a `Reaches` expression: who still
    /// holds the value, said from the expression's own shape.
    fn reaches_reason(&self, expr: &Expr) -> String {
        match expr {
            Expr::FieldAccess { receiver, .. } => match root_binding_name(receiver) {
                Some(r) => format!("a field of `{r}`"),
                None => "a field of a value that is not held in a named binding".to_string(),
            },
            Expr::IndexAccess { receiver, .. } => match root_binding_name(receiver) {
                Some(r) => format!("an item inside `{r}`"),
                None => "an item inside a value that is not held in a named binding".to_string(),
            },
            Expr::Call(call) => match &call.callee {
                Expr::Ident(callee, _) => self.returns_piece_reason(callee),
                _ => "a value the compiler cannot trace to one owner".to_string(),
            },
            Expr::MethodCall { method, .. }
                if self.local_fn_names.contains(method)
                    || self.imported_fn_names.contains(method) =>
            {
                self.returns_piece_reason(method)
            }
            Expr::MethodCall { receiver, .. } => match root_binding_name(receiver) {
                Some(r) => format!("an item inside `{r}`"),
                None => "a value the compiler cannot trace to one owner".to_string(),
            },
            Expr::Wait(inner, _) => self.reaches_reason(inner),
            _ => "a value the compiler cannot trace to one owner".to_string(),
        }
    }

    fn returns_piece_reason(&self, callee: &str) -> String {
        match self.ownership.returns_fresh_of(callee) {
            Freshness::MayAlias { param: Some(p) } => format!(
                "what `{callee}` returns, and `{callee}` returns a piece of its `{p}` argument"
            ),
            _ => format!("what `{callee}` returns, and `{callee}` may return a piece of something someone else holds"),
        }
    }

    /// The first parameter in the alias class `class` (the binding itself, or an alias of a
    /// parameter) that is not declared `give`, as `(name, modifier, type)`: the caller keeps its
    /// value, so nothing in the class may be handed over or returned as owned.
    ///
    /// O(class size) time.
    fn non_give_param_in_class(
        &self,
        class: u64,
    ) -> Option<(String, Option<OwnershipModifier>, String)> {
        for member in self.scope.visible_members_of(class) {
            if let Some(entry) = self.scope.lookup(&member) {
                if let Origin::Param(modifier) = &entry.origin {
                    if *modifier != Some(OwnershipModifier::Give) {
                        return Some((member.clone(), modifier.clone(), type_name(&entry.ty)));
                    }
                }
            }
        }
        None
    }

    /// The ONE transfer decision (`IMP-ownership.md` "The transfer decision — ONE emit
    /// site"). Returns true when the transfer is admitted (the caller may proceed as if the
    /// value moved). Emits `ParamNeedsGive` / `TransferNeedsCopy` / the const refusal;
    /// consumes an admitted `Whole` binding's whole alias class with the sink's cause.
    ///
    /// A consumed `Whole` binding is reported here unless its read was reported already
    /// (`report_consumed_read`). Every call form, literal and store infers its operands first and
    /// only then decides, so an operand consumed by an EARLIER position of the same call
    /// (`eat2(rows, other)` with `other` a piece of `rows`) or by a LATER operand of the same
    /// statement (`eatBoth(rows, [rows])`, `[rows, eatBack(rows)]`) was inferred live, and this is the only
    /// site that sees the read.
    fn check_transfer(&mut self, expr: &Expr, sink: &TransferSink<'_>) -> bool {
        let span = expr.span().clone();
        let provenance = match self.provenance_of(expr) {
            Provenance::Fresh
                if matches!(sink, TransferSink::Give { .. }) && self.reads_a_text_element(expr) =>
            {
                Provenance::Reaches(Vec::new())
            }
            other => other,
        };
        match provenance {
            Provenance::Fresh => true,
            Provenance::Whole(name) => {
                let Some(entry) = self.scope.lookup(&name) else {
                    return false; // undefined — already diagnosed
                };
                if let Some(cause) = entry.consumed.clone() {
                    self.report_consumed_read(binding_read_span(expr), &name, &cause);
                    return false;
                }
                if entry.is_const {
                    let what_instead = match sink {
                        TransferSink::Send { channel } => format!(
                            "Send a copy instead: `{channel}.send({name}.copy())`. A `const` \
                             binding keeps its value for its whole life, so the copy is what \
                             the channel gets."
                        ),
                        TransferSink::Give { callee, .. } => format!(
                            "Declare `{name}` with `let` if you need to hand it over for good, \
                             or give `{callee}` a copy: `{name}.copy()`."
                        ),
                        TransferSink::Store {
                            place,
                            copy_template,
                        } => format!(
                            "Declare `{name}` with `let` if you need to hand it over for good, \
                             or store a copy in {place}: `{}`.",
                            copy_template.replace("{value}", &format!("{name}.copy()"))
                        ),
                    };
                    self.diags.push(Diagnostic::error(
                        span,
                        format!("`{name}` is `const` and cannot be given away."),
                        what_instead,
                        "`const` bindings are fully read-only — the compiler cannot transfer \
                         ownership of a value that may not change.",
                    ));
                    return false;
                }
                let ty = type_name(&entry.ty);
                let origin = entry.origin.clone();
                let class = entry.alias_class;
                // A parameter anywhere in the class (the name itself, or an alias of a
                // parameter) that is not declared `give` refuses the transfer: the caller
                // keeps the value.
                let non_give_param = self.non_give_param_in_class(class);
                if let Some((pname, modifier, ptype)) = non_give_param {
                    self.emit_param_needs_give(span, &pname, modifier.as_ref(), &ptype, sink);
                    return false;
                }
                match origin {
                    Origin::Owned | Origin::Param(Some(OwnershipModifier::Give)) => {
                        let cause = sink.cause(&name);
                        self.consume_binding(&name, cause, &span);
                        true
                    }
                    Origin::Param(_) => unreachable!("non-give parameter handled above"),
                    Origin::HandOverCell(_) => {
                        // The row is taken out of its list: only the loop variable is consumed
                        // (it has a class of its own), and codegen blanks the cell where this
                        // read hands the row over.
                        self.loop_row_handovers.insert_store(span.start, span.end);
                        let cause = sink.cause(&name);
                        self.consume_binding(&name, cause, &span);
                        true
                    }
                    Origin::Cell(reason) | Origin::Reaches(reason) => {
                        self.emit_transfer_needs_copy(
                            span,
                            &name,
                            &ty,
                            &reason,
                            &format!("{name}.copy()"),
                            sink,
                        );
                        false
                    }
                    Origin::Unknown => {
                        self.emit_transfer_needs_copy(
                            span,
                            &name,
                            &ty,
                            "a value the compiler cannot trace to one owner",
                            &format!("{name}.copy()"),
                            sink,
                        );
                        false
                    }
                }
            }
            Provenance::Reaches(_) => {
                let text = expr_source_text(expr);
                let ty = self.expr_type_name(expr);
                let reason = self.reaches_reason(expr);
                let fix = format!("{text}.copy()");
                self.emit_transfer_needs_copy(span, &text, &ty, &reason, &fix, sink);
                false
            }
            Provenance::Unknown => {
                let text = expr_source_text(expr);
                let ty = self.expr_type_name(expr);
                self.emit_transfer_needs_copy(
                    span,
                    &text,
                    &ty,
                    "a value the compiler cannot trace to one owner",
                    &format!("{text}.copy()"),
                    sink,
                );
                false
            }
        }
    }

    fn expr_type_name(&self, expr: &Expr) -> String {
        let s = expr.span();
        self.expr_types
            .get(&(s.start, s.end))
            .map(type_name)
            .unwrap_or_else(|| "value".to_string())
    }

    fn emit_param_needs_give(
        &mut self,
        span: SourceSpan,
        name: &str,
        modifier: Option<&OwnershipModifier>,
        ty: &str,
        sink: &TransferSink<'_>,
    ) {
        let modifier_text = match modifier {
            None => "has no ownership word".to_string(),
            Some(OwnershipModifier::Share) => "is declared `share`".to_string(),
            Some(OwnershipModifier::Lend) => "is declared `lend`".to_string(),
            Some(OwnershipModifier::Give) => "is declared `give`".to_string(),
        };
        let fn_name = self.current_fn_name.clone();
        let (act, copy_form) = sink.render(name);
        self.diags.push(registry_diag(
            span,
            DiagnosticKind::ParamNeedsGive,
            &[
                ("name", name),
                ("fn", &fn_name),
                ("type", ty),
                ("modifier", &modifier_text),
                ("act", &act),
                ("copy_form", &copy_form),
            ],
        ));
    }

    fn emit_transfer_needs_copy(
        &mut self,
        span: SourceSpan,
        expr_text: &str,
        ty: &str,
        reason: &str,
        fix: &str,
        sink: &TransferSink<'_>,
    ) {
        let (act, _) = sink.render(expr_text);
        self.diags.push(registry_diag(
            span,
            DiagnosticKind::TransferNeedsCopy,
            &[
                ("expr", expr_text),
                ("act", &act),
                ("type", ty),
                ("reason", reason),
                ("fix", fix),
            ],
        ));
    }

    /// Every declared-`give` (or fixpoint-`consumed`) position of one call form, over the
    /// ONE normalized argument list `[receiver?, args…]` — the plain call, the generic call,
    /// the UFCS dot-call (receiver AND non-receiver arguments), the `dynamic Contract`
    /// dispatch and the `background` spawn's inner call all reach the transfer decision here.
    /// `ownerships[i]` is the callee's declared modifier at position `i` of the normalized
    /// list; `param_names[i]` its parameter name (for the chain form of `{act}`).
    fn check_call_transfers(
        &mut self,
        callee: &str,
        normalized_args: &[&Expr],
        ownerships: &[Option<OwnershipModifier>],
        param_names: &[String],
    ) {
        for (i, arg) in normalized_args.iter().enumerate() {
            let declared = ownerships.get(i).and_then(|o| o.as_ref());
            match declared {
                Some(OwnershipModifier::Give) => {
                    let sink = TransferSink::Give {
                        callee,
                        chain_param: None,
                    };
                    self.check_transfer(arg, &sink);
                }
                _ if self.ownership.consumed_of(callee, i) => {
                    // Not declared `give`, but the callee's body gives this position away:
                    // report the caller's frame in the SAME compile, naming the callee's
                    // parameter (the chain form). The program is already rejected by the
                    // callee's own error; this only changes what is reported.
                    let chain = param_names.get(i).cloned();
                    let sink = TransferSink::Give {
                        callee,
                        chain_param: chain.as_deref(),
                    };
                    self.check_transfer(arg, &sink);
                }
                Some(OwnershipModifier::Lend) => {
                    if let Some(binding_name) = simple_ident_name(arg) {
                        self.check_lend_arg(binding_name, callee, arg.span());
                    }
                    self.check_read_of_same_call_consumed(arg);
                }
                // share or bare: no transfer, but the value is READ by the callee — a read of
                // a class-mate an earlier `give` position of this same call consumed
                // (`mix(rows, other)` with `mix(give a, share b)`) is a read after free.
                _ => self.check_read_of_same_call_consumed(arg),
            }
        }
    }

    /// A non-`give` position of a call whose argument names a binding consumed by another
    /// operand of the same statement (an earlier `give` position, a literal argument that stored
    /// it): the argument was inferred live, so this is the only place that read is reported.
    fn check_read_of_same_call_consumed(&mut self, arg: &Expr) {
        let Provenance::Whole(name) = self.provenance_of(arg) else {
            return;
        };
        let Some(entry) = self.scope.lookup(&name) else {
            return;
        };
        if let Some(cause) = entry.consumed.clone() {
            self.report_consumed_read(binding_read_span(arg), &name, &cause);
        }
    }

    /// The `lend` half of the old `check_arg_ownership` (unchanged): a `const` binding
    /// cannot be lent for mutation, and a `share` parameter cannot be escalated to `lend`.
    /// Called from every call form with the same wording (`p.heal(20)` and `heal(p, 20)`
    /// render byte-identical text — `design/ide-hints.md`'s shared-wording rule).
    fn check_lend_arg(&mut self, binding_name: &str, fn_name: &str, arg_span: &SourceSpan) {
        let Some(entry) = self.scope.lookup(binding_name) else {
            return;
        };
        if entry.is_const {
            self.diags.push(Diagnostic::error(
                arg_span.clone(),
                format!("`{binding_name}` is `const` — `{fn_name}` needs to mutate it but `const` blocks mutation."),
                format!("Declare `{binding_name}` with `let` if you need `{fn_name}` to modify it."),
                "`const` bindings cannot be lent for mutation. The `lend` modifier means the function will write to the value.",
            ));
        } else if entry.param_ownership == Some(OwnershipModifier::Share) {
            // share→lend escalation (`design/concurrency.md` line 651): a function
            // that receives a value as `share` (read-only) cannot lend it mutably
            // to a callee. This is the load-bearing auto-parallel soundness rule.
            self.diags.push(Diagnostic::error(
                arg_span.clone(),
                format!("`{binding_name}` is declared `share` (read-only); `{fn_name}` needs to modify it (`lend`)."),
                format!("Declare `{binding_name}` as `lend` to pass it here."),
                "A `share` parameter is a read-only borrow — the caller keeps ownership and trusts the value is unchanged after the call. Passing it where the value will be modified would break that promise; declare `lend` so the change is visible at every call site.",
            ));
        }
    }

    /// v0.3-M6 (Phase 1d boundary review; extended to ALL call forms in fix-loop
    /// round 2, to EVERY `number`-typed slot in round 3, and to the
    /// `errors`-wrapped return `-> number errors` in round 4): an int literal (or
    /// `-IntLit`) where a `number` is expected type-checks (via the literal-hint
    /// rule, or by a path that never checks the slot at all), but codegen has no
    /// int→number conversion yet — the compiled code would carry a raw i64 where
    /// a pointer-typed decimal128 belongs (an LLVM verifier reject or internal
    /// panic surfaced as "compiler bug" on valid code, a segfault, or a silently
    /// wrong bit-identity compare). Reject with a teaching error until the one
    /// int→number coercion ships for BOTH the store site and the call/slot sites
    /// (Future-Req #9/#14, routed to the int-literal-number hotfix plan).
    /// Mirrors the `channel<number>` gate: a clean compile error, never an ICE.
    ///
    /// The ONE gate shared by every slot the class reaches — the call forms
    /// (plain `f(5)` in `check_user_fn_call`, UFCS `p.f(5)` in
    /// `check_method_call`'s shape/UFCS arm, generic `f<T>(5, ...)` post-loop in
    /// `check_generic_fn_call`, built-in collection method args via the
    /// `builtin_method_argument_slots` position table) AND the construction /
    /// statement slots (shape fields, array/fixed/map literal elements, index
    /// and bracket assigns, map bracket keys, `return`, multi-case-if arm
    /// patterns) — so all render byte-identical core diagnostics per
    /// non-oop.md's identical-diagnostics-between-call-forms convention
    /// (authoritative-derivation: one gate, never per-slot twins). The store
    /// sites are ALSO gated now (v0.3-M6 store-site stopgap): the local binding
    /// (`let x: number = 5`, via `NumberSlotRole::StoreBinding` in `check_let`)
    /// AND the declaration-site hidden-field default (`hidden f: number = 5`, via
    /// `NumberSlotRole::Field` in the `ShapeDecl` arm of `check_module`) both
    /// route through this SAME gate and emit a teaching error instead of the raw
    /// codegen ICE they produced before. The int→number COERCION (which would
    /// route the raw i64 into the decimal128 slot rather than rejecting it)
    /// remains deferred to the 2026-07-04-v0-3-hotfix-int-literal-number stub
    /// plan — this stopgap uniformly REJECTS every facet; coercion replaces the
    /// rejection later. Rejection is now consistent across all slots.
    ///
    /// Returns `true` when the diagnostic fired (the caller skips further
    /// checks for this argument).
    fn reject_int_literal_number_arg(
        &mut self,
        name: &str,
        expected_ty: &Type,
        arg: &Expr,
    ) -> bool {
        self.reject_int_literal_number_slot(NumberSlotRole::CallArg { name }, expected_ty, arg)
    }

    /// The role-parameterized body of the int-literal→`number` gate: fires on a
    /// bare `IntLit` OR a negated one (`-5` — a `UnaryOp{Neg, IntLit}`, which
    /// always types `int` because the hint is not propagated into unary ops).
    /// The role varies ONLY the diagnostic's subject and the WHAT-INSTEAD
    /// closing clause; the core WHAT/WHY text stays byte-identical across every
    /// slot, mirroring the identical-diagnostics-between-call-forms convention.
    fn reject_int_literal_number_slot(
        &mut self,
        role: NumberSlotRole<'_>,
        expected_ty: &Type,
        arg: &Expr,
    ) -> bool {
        // A `-> number errors` return type carries the `number` inside an
        // `ErrorsCapable` wrapper, so `matches!(_, Type::Number)` is false
        // through it and an int-literal return would fall through to the
        // generic mismatch instead of this teaching error. Unwrap the wrapper
        // so the errors-return slot routes through the SAME gate — one
        // authoritative check, not a second parallel one (authoritative-derivation).
        let expected_ty = match expected_ty {
            Type::ErrorsCapable { inner } => inner.as_ref(),
            other => other,
        };
        if !matches!(expected_ty, Type::Number { .. }) {
            return false;
        }
        let lit = match arg {
            Expr::IntLit(n, _) => n.to_string(),
            Expr::UnaryOp {
                op: ynz_ast::nodes::UnaryOpKind::Neg,
                operand,
                ..
            } => match operand.as_ref() {
                Expr::IntLit(n, _) => format!("-{n}"),
                _ => return false,
            },
            _ => return false,
        };
        let (subject, noun, call_name) = match role {
            NumberSlotRole::CallArg { name } => (format!("`{name}`"), "parameter", Some(name)),
            NumberSlotRole::Field { name } => (format!("Field `{name}`"), "field", None),
            NumberSlotRole::Collection { container, noun } => {
                (format!("This {container}"), noun, None)
            }
            NumberSlotRole::Return => ("`return`".to_string(), "return value", None),
            NumberSlotRole::MatchArm => ("This arm pattern".to_string(), "match pattern", None),
            NumberSlotRole::StoreBinding { name } => (format!("`{name}`"), "variable", None),
        };
        let variable_use = match call_name {
            Some(name) => format!(" then `{name}(amount)`"),
            None => String::new(),
        };
        self.diags.push(Diagnostic::error(
            arg.span().clone(),
            format!(
                "{subject} expects a `Number` here, but `{lit}` is an int literal — \
                 passing an int literal to a `Number` {noun} is not supported yet."
            ),
            format!(
                "Write it as a decimal literal: `{lit}.0`. A decimal literal is \
                 already a `Number`, so no conversion is needed. A `Number`-typed \
                 variable works too: `let amount: Number = {lit}.0`{variable_use}."
            ),
            "The compiler does not yet convert an int literal to a `Number` \
             automatically. An `Int` and a `Number` are stored in different formats \
             (a `Number` is a 34-digit decimal), so the conversion needs its own \
             compile step, which ships in a later milestone.",
        ));
        true
    }

    /// THE recording of a value meeting a slot of declared type: when `value` is a plain value
    /// of one variant of an envelope union `slot_ty`, codegen must wrap it in the tagged
    /// envelope (`TypedModule::union_coercions`). Every slot kind calls this, once the value
    /// is known assignable: annotated `let`, argument (plain, dot-call, generic), `return`,
    /// shape field, and the fallback of `.or(...)`.
    ///
    /// Refuses, with a teaching diagnostic, a plain variant value no union envelope can hold:
    /// see `envelope_refusal`. Nothing is recorded for a refused value.
    ///
    /// Time: O(v) for v variants  Space: O(size of the slot type) per recorded value
    fn record_union_coercion(&mut self, value: &Expr, slot_ty: &Type, value_ty: &Type) {
        let Some(coercion) = union_coercion_for(slot_ty, value_ty) else {
            return;
        };
        if let Type::Union { variants } = slot_ty {
            let variant = &variants[coercion.tag];
            if let Some(refusal) = envelope_refusal(variant, value_ty, slot_ty) {
                self.diags.push(union_variant_refusal_diag(
                    value, value_ty, slot_ty, variant, refusal,
                ));
                return;
            }
        }
        let span = value.span();
        self.union_coercions
            .insert((span.start, span.end), coercion);
    }

    /// Refuse `let name: Union = <call that pauses and resumes>` (`wait count()`, or a bare
    /// call to a suspending function) once `record_union_coercion` recorded the value as
    /// entering the union. The state-machine lowering binds such a call's result without the
    /// one coercion point codegen wraps values at, so the raw result would become the union
    /// pointer. A plain `let got = ...` first, then `let name: Union = got`, wraps.
    ///
    /// Codegen keeps `refuse_unwrapped_suspending_let` as the guard behind this one: it asks
    /// its own effective suspend set, which adds functions the CPU-parallel promotion makes
    /// suspending after typeck ran. Time: O(1)  Space: O(1)
    fn refuse_suspending_result_into_union_let(
        &mut self,
        name: &str,
        value: &Expr,
        union_ty: &Type,
    ) {
        let span = value.span();
        if !self.union_coercions.contains_key(&(span.start, span.end)) {
            return;
        }
        let callee_suspends = |callee: &str| {
            !is_base_suspension_intrinsic(callee)
                && self
                    .sig_table
                    .fns
                    .get(callee)
                    .is_some_and(|signature| signature.suspends)
        };
        if let Some(diagnostic) = suspending_union_let_diagnostic(
            name,
            value,
            union_ty,
            &self.expr_types,
            &callee_suspends,
        ) {
            self.diags.push(diagnostic);
        }
    }

    /// Refuse `return <call that pauses and resumes>` (`return wait count()`, or a bare call to
    /// a suspending function) from a function that returns a union, once
    /// `record_union_coercion` recorded the value as entering the returned union. The
    /// state-machine lowering stores such a call's result in the return slot without the one
    /// coercion point codegen wraps values at, so the raw result would be read back as the
    /// union pointer. `let got = <call>`, then `return got`, wraps.
    ///
    /// Codegen asks the same question with the effective suspend set
    /// (`suspending_union_diagnostics`) and keeps an internal guard behind both.
    /// Time: O(1)  Space: O(1)
    fn refuse_suspending_result_into_union_return(&mut self, value: &Expr, union_ty: &Type) {
        let span = value.span();
        if !self.union_coercions.contains_key(&(span.start, span.end)) {
            return;
        }
        let callee_suspends = |callee: &str| {
            !is_base_suspension_intrinsic(callee)
                && self
                    .sig_table
                    .fns
                    .get(callee)
                    .is_some_and(|signature| signature.suspends)
        };
        if let Some(diagnostic) =
            suspending_union_return_diagnostic(value, union_ty, &self.expr_types, &callee_suspends)
        {
            self.diags.push(diagnostic);
        }
    }

    /// Compare one call argument with the type its parameter declares, and refuse a mismatch
    /// with the teaching diagnostic. THE comparison of the plain call form (`f(a, b)`) and the
    /// dot-call form (`a.f(b)`), so both render byte-identical text (non-oop.md's dual-style
    /// convention): an `errors` value for a plain parameter, a union where one of its variants
    /// is expected (`UnionWhereVariantExpected`), a concrete shape for a `dynamic Contract`
    /// parameter (accepted when it follows the contract), anything else not assignable.
    ///
    /// `name` is the callee as the call names it. An `Error` argument was already reported.
    /// Returns false when it refused the argument, so a caller that would hand the argument over
    /// (a store) can skip it: a mistyped value is never stored.
    /// O(size of the two types) time and space.
    fn check_argument_type(
        &mut self,
        name: &str,
        arg: &Expr,
        expected_ty: &Type,
        actual_ty: &Type,
    ) -> bool {
        self.check_argument_type_reporting(name, arg, expected_ty, actual_ty, true)
    }

    /// `check_argument_type`. `report_length` is false for a call to a function the program
    /// declares: `bind_call_lengths` states the length of its `fixed` arguments with the
    /// parameter's name, so a list refused only for its length is not reported twice.
    fn check_argument_type_reporting(
        &mut self,
        name: &str,
        arg: &Expr,
        expected_ty: &Type,
        actual_ty: &Type,
        report_length: bool,
    ) -> bool {
        let mut accepted = true;
        let actual_ty = actual_ty.clone();
        // M7 P3c: range values are first-class — can be passed as function arguments.
        if let Type::ErrorsCapable { .. } = &actual_ty {
            // M7 P3a: give a more helpful diagnostic for ErrorsCapable values passed
            // to a function expecting the success type.
            if !matches!(expected_ty, Type::ErrorsCapable { .. }) {
                accepted = false;
                self.diags.push(Diagnostic::error(
                        arg.span().clone(),
                        "This function can fail, but the failure is not handled here.",
                        "Three options: (1) Mark this function `-> T errors` to pass failures up. (2) Use `.or(default)` for a fallback. (3) Check `.failed()` explicitly.",
                        "When a function can fail, the failure must be handled somewhere. The compiler enforces this so failures can't silently pass through.",
                    ));
            }
        } else if actual_ty != Type::Error
            && !can_assign(expected_ty, &actual_ty)
            && differs_only_in_fixed_length(expected_ty, &actual_ty)
        {
            accepted = false;
            if report_length {
                let value_text = expr_source_text(arg);
                self.report_stored_length_mismatch(
                    arg.span(),
                    &value_text,
                    &format!("the argument of `{name}`"),
                    expected_ty,
                    &actual_ty,
                );
            }
        } else if actual_ty != Type::Error && !can_assign(expected_ty, &actual_ty) {
            // Accept a concrete shape as a `dynamic Contract` argument when the
            // shape's declaration includes `follows Contract`.
            //
            // Both shapes and `dynamic` values are plain pointers in the LLVM ABI —
            // the coerce is a type-level widening only; no runtime fat-pointer packing
            // is needed at this call site.  Method dispatch through `d` inside the
            // callee uses the vtable at the call site where the concrete type is known.
            let is_valid_dyn_coerce = match (expected_ty, &actual_ty) {
                (Type::Dynamic { contract }, Type::Shape { name: shape_name }) => self
                    .shape_table
                    .get(shape_name)
                    .map(|def| def.follows.contains(contract))
                    .unwrap_or(false),
                _ => false,
            };

            accepted = is_valid_dyn_coerce;
            if !is_valid_dyn_coerce && is_union_into_its_variant(expected_ty, &actual_ty) {
                self.diags.push(union_where_variant_expected_diag(
                    arg,
                    &actual_ty,
                    expected_ty,
                    &format!("`{name}` expects a `{}` here", type_name(expected_ty)),
                ));
            } else if !is_valid_dyn_coerce {
                self.diags.push(Diagnostic::error(
                        arg.span().clone(),
                        format!(
                            "This argument is `{}`, but `{name}` expects `{}` here.",
                            type_name(&actual_ty),
                            type_name(expected_ty)
                        ),
                        if let Type::Dynamic { contract } = expected_ty {
                            format!(
                                "Pass a shape that follows `{contract}` (add `follows {contract}` to the shape declaration)."
                            )
                        } else {
                            format!("Pass a `{}` value.", type_name(expected_ty))
                        },
                        if let Type::Dynamic { contract } = expected_ty {
                            format!(
                                "`{name}` declared this parameter as `dynamic {contract}`. Only shapes that declare `follows {contract}` can be passed here."
                            )
                        } else {
                            format!(
                                "`{name}` declared this parameter as `{}`. Passing a `{}` would be a type mismatch.",
                                type_name(expected_ty),
                                type_name(&actual_ty)
                            )
                        },
                    ));
            }
        } else if actual_ty != Type::Error {
            self.record_union_coercion(arg, expected_ty, &actual_ty);
        }
        accepted
    }

    fn check_user_fn_call(
        &mut self,
        call: &CallExpr,
        name: &str,
        params: &[(String, Type)],
        ownerships: &[Option<ynz_ast::nodes::OwnershipModifier>],
        ret: Type,
    ) -> Type {
        if call.args.len() != params.len() {
            self.diags.push(wrong_argument_count_diag(
                call.span.clone(),
                name,
                params.len(),
                call.args.len(),
                None,
            ));
            for arg in &call.args {
                self.infer_expr(arg, None);
            }
            return Type::Error;
        }
        // Ownership at every position, over the normalized argument list (a plain call's
        // list IS its argument list) — the transfer decision for `give`/consumed positions,
        // the lend checks for `lend` positions. Runs after every argument is inferred so
        // the provenance oracle sees each argument's type.
        let arg_refs: Vec<&Expr> = call.args.iter().collect();
        let param_names: Vec<String> = params.iter().map(|(n, _)| n.clone()).collect();
        let actual_tys: Vec<Type> = call
            .args
            .iter()
            .zip(params.iter())
            .map(|(arg, (_, expected_ty))| self.infer_expr(arg, Some(expected_ty)))
            .collect();
        self.check_call_transfers(name, &arg_refs, ownerships, &param_names);
        for (i, (arg, (_, expected_ty))) in call.args.iter().zip(params.iter()).enumerate() {
            let actual_ty = actual_tys[i].clone();

            if self.reject_int_literal_number_arg(name, expected_ty, arg) {
                continue;
            }

            // Can't-infer: UFCS free-fn form of dynamic dispatch. When the EXPECTED param
            // type is `dynamic Contract` (the function explicitly takes a dynamic receiver)
            // AND the actual argument is also `dynamic Contract`, this is the free-fn
            // equivalent of `handler.method(args)` — both call forms must emit the error.
            // Note: passing a CONCRETE shape to a `dynamic Contract` param is valid (widening
            // coerce at the call site); only passing an ALREADY-dynamic value triggers this.
            // Gate on current_fn_suspends: only a caller that independently reaches a
            // suspension point needs this error; non-suspending callers treat dynamic calls
            // as non-suspending leaves per design/no-function-coloring.md:75.
            if let (
                Type::Dynamic {
                    contract: expected_contract,
                },
                Type::Dynamic {
                    contract: actual_contract,
                },
            ) = (expected_ty, &actual_ty)
            {
                if expected_contract == actual_contract && self.current_fn_suspends {
                    self.diags.push(Diagnostic::error(
                        arg.span().clone(),
                        format!(
                            "Can't determine whether `{name}` suspends — it's called with a \
                             `dynamic {expected_contract}` value whose concrete type is unknown at compile time."
                        ),
                        format!(
                            "Use a concrete type instead of `dynamic {expected_contract}`, or restructure \
                             so the call is statically resolvable from inside a suspending function."
                        ),
                        "Dynamic dispatch resolves the callee at runtime — the compiler \
                         can't determine its suspension status at compile time. \
                         v0.3-M2 requires static resolution for calls from suspending \
                         functions; dynamic dispatch support for suspending callees \
                         ships in a future version.",
                    ));
                }
            }

            self.check_argument_type_reporting(name, arg, expected_ty, &actual_ty, false);
        }
        // The lengths of the `fixed` arguments (C1h): checked against a written length, bound to
        // the callee's length parameters, and recorded for the specialised versions.
        let arguments: Vec<(String, Type, SourceSpan)> = call
            .args
            .iter()
            .zip(actual_tys.iter())
            .map(|(arg, actual)| (expr_source_text(arg), actual.clone(), arg.span().clone()))
            .collect();
        let ret = self.bind_call_lengths(
            name,
            (call.span.start, call.span.end),
            params,
            &arguments,
            ret,
        );
        // Reject Range return values (shouldn't be in sig_table, but guard anyway)
        if matches!(ret, Type::Range { .. }) {
            return Type::Error;
        }
        ret
    }

    fn check_binop(&mut self, op: &BinOpKind, lhs: &Type, rhs: &Type, span: &SourceSpan) -> Type {
        if *lhs == Type::Error || *rhs == Type::Error {
            return Type::Error;
        }

        use BinOpKind::*;
        match op {
            Add | Sub | Mul | Div => match (lhs, rhs) {
                (Type::Int, Type::Int) => Type::Int,
                (Type::Float, Type::Float) => Type::Float,
                // M8 P6: mixed-precision promotion — result precision = max(lhs, rhs).
                (Type::Number { precision: pa }, Type::Number { precision: pb }) => Type::Number {
                    precision: (*pa).max(*pb),
                },
                _ => {
                    self.emit_binop_mismatch(op, lhs, rhs, span);
                    Type::Error
                }
            },

            Rem => match (lhs, rhs) {
                (Type::Int, Type::Int) => Type::Int,
                (Type::Float, Type::Float) => Type::Float,
                (Type::Number { .. }, Type::Number { .. }) => {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        "The `%` (remainder) operator on `Number` requires careful rounding semantics.",
                        "Use `Int` instead of `Number` if you want exact integer remainders, or write your own rounding-aware helper.",
                        "On decimal `Number`, `%` (remainder) depends on which rounding mode is in effect — IEEE 754-2008 §5.3.1 defines remainder as `a − (round(a/b) × b)`, and different rounding modes (half-even, truncation, etc.) produce different results for the same inputs. Yinz refuses `%` on `Number` to avoid the silent precision-loss class.",
                    ));
                    Type::Error
                }
                _ => {
                    self.emit_binop_mismatch(op, lhs, rhs, span);
                    Type::Error
                }
            },

            Lt | LtEq | Gt | GtEq => match (lhs, rhs) {
                (Type::Int, Type::Int)
                | (Type::Float, Type::Float)
                | (Type::Number { .. }, Type::Number { .. }) => Type::Bool,
                _ => {
                    self.emit_binop_mismatch(op, lhs, rhs, span);
                    Type::Error
                }
            },

            EqEq | NotEq => match (lhs, rhs) {
                (Type::Int, Type::Int)
                | (Type::Float, Type::Float)
                | (Type::Number { .. }, Type::Number { .. })
                | (Type::Bool, Type::Bool)
                | (Type::String, Type::String) => Type::Bool,
                // M6: same-options-type comparison is valid.
                (Type::Options { name: a }, Type::Options { name: b }) if a == b => Type::Bool,
                // M6: cross-options-type comparison is a compile error.
                (Type::Options { name: a }, Type::Options { name: b }) => {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!("Cannot compare `{a}` and `{b}` — they are different options types."),
                        "Compare values of the same options type, or convert both to the same type first.",
                        "Comparing values of different options types is almost always a bug — \
                         the tags have no shared meaning between types.",
                    ));
                    Type::Error
                }
                _ => {
                    self.emit_binop_mismatch(op, lhs, rhs, span);
                    Type::Error
                }
            },

            And | Or => match (lhs, rhs) {
                (Type::Bool, Type::Bool) => Type::Bool,
                _ => {
                    self.emit_binop_mismatch(op, lhs, rhs, span);
                    Type::Error
                }
            },

            BitAnd | BitOr | BitXor | Shl | Shr => match (lhs, rhs) {
                (Type::Int, Type::Int) => Type::Int,
                _ => {
                    self.emit_binop_mismatch(op, lhs, rhs, span);
                    Type::Error
                }
            },
        }
    }

    fn check_unaryop(&mut self, op: &UnaryOpKind, operand: &Type, span: &SourceSpan) -> Type {
        if *operand == Type::Error {
            return Type::Error;
        }
        match op {
            UnaryOpKind::Neg => {
                match operand {
                    Type::Int | Type::Float | Type::Number { .. } => operand.clone(),
                    other => {
                        self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!("Unary `-` cannot be used on a `{}` value.", type_name(other)),
                        "Unary `-` only works on `Int`, `Float`, and `Number`.",
                        "Negation flips the sign of a number — it doesn't apply to other types.",
                    ));
                        Type::Error
                    }
                }
            }
            UnaryOpKind::Not => match operand {
                Type::Bool => Type::Bool,
                other => {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!("`!` cannot be used on a `{}` value.", type_name(other)),
                        "Use `!` only with `Boolean` expressions.",
                        "`!` is the boolean NOT operator — it flips `true` to `false` and vice versa.",
                    ));
                    Type::Error
                }
            },
            UnaryOpKind::BitNot => match operand {
                Type::Int => Type::Int,
                other => {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!("`~` cannot be used on a `{}` value.", type_name(other)),
                        "Use `~` only with `Int` values.",
                        "`~` flips every bit in the integer — it only makes sense for `Int`.",
                    ));
                    Type::Error
                }
            },
        }
    }

    /// Type-check a call to a generic function, performing type inference and
    /// constraint checking, then recording the instantiation in the MonomorphizationTable.
    ///
    /// # Kernel-mode suspension
    ///
    /// No kernel-mode rejection guard here. `GenericFnSig` carries no `suspends` flag —
    /// Yinz generics currently cannot propagate suspension through type parameters because
    /// monomorphization is resolved at instantiation time, after the may-block fixpoint runs.
    /// The gap is vacuously safe today: no generic function in the current language surface
    /// can reach a suspension point through a type parameter.
    ///
    /// What: kernel-mode rejection for suspending generic instantiations.
    /// Why deferred: `GenericFnSig` has no `suspends` field; threading may-block analysis
    ///   through generic instantiation is a v0.4 generics-overhaul concern (~1 session of
    ///   work: add `pub suspends: bool` to `GenericFnSig`, propagate in may_block::analyze,
    ///   mirror the guard from the `Expr::Call name =>` arm at line ~2439 here).
    /// Cost if left unfixed: a generic function that reaches suspension would bypass the
    ///   kernel guard and reach codegen under --kernel; codegen would emit a runtime call
    ///   that panics because no scheduler is running.
    /// Trigger: any generic monomorphization where the instantiated call graph sets
    ///   `suspends=true` — requires v0.4 generic+suspension to be possible first.
    fn check_generic_fn_call(&mut self, call: &CallExpr, name: &str, sig: &GenericFnSig) -> Type {
        let non_self_params: Vec<(String, Type)> = sig
            .params
            .iter()
            .filter(|(p, _)| p != "self")
            .cloned()
            .collect();

        if call.args.len() != non_self_params.len() {
            self.diags.push(wrong_argument_count_diag(
                call.span.clone(),
                name,
                non_self_params.len(),
                call.args.len(),
                None,
            ));
            for arg in &call.args {
                self.infer_expr(arg, None);
            }
            return Type::Error;
        }

        let mut subst: Substitution = HashMap::new();

        // Explicit type args (e.g. `foo<int>(x)`) seed the substitution directly. The ones
        // given are kept as written for the conflict diagnostic (`same<Big>`).
        let mut explicit_type_args: Vec<String> = Vec::new();
        if let Some(type_args) = &call.type_args {
            for (tp_name, ast_ty) in sig.type_params.iter().zip(type_args.iter()) {
                let concrete = self.ast_type_to_type(ast_ty);
                explicit_type_args.push(type_name(&concrete));
                subst.insert(tp_name.clone(), concrete);
            }
        }

        // Infer remaining type params from argument types; enforce ownership rules.
        // Ownerships aligned with non_self_params (skip the `self` entry if present).
        let skip = sig.params.len() - non_self_params.len();
        let non_self_ownerships: Vec<Option<ynz_ast::nodes::OwnershipModifier>> =
            sig.param_ownerships.iter().skip(skip).cloned().collect();
        let mut arg_types = Vec::new();
        // The argument that first made each type parameter stand for a type, so a later
        // argument that disagrees can name it (`ArgumentConflictsWithTypeParameter`).
        let mut binding_argument: HashMap<String, usize> = HashMap::new();
        let mut unify_results: Vec<Result<(), String>> = vec![Ok(()); call.args.len()];
        for (index, (arg, (_, param_ty))) in
            call.args.iter().zip(non_self_params.iter()).enumerate()
        {
            let actual = self.infer_expr(arg, None);
            arg_types.push(actual.clone());

            if actual != Type::Error {
                let bound_before: Vec<&String> = sig
                    .type_params
                    .iter()
                    .filter(|type_param| subst.contains_key(*type_param))
                    .collect();
                // Kept: unify_param reports a structural disagreement (`T` already bound to
                // another type, a concrete parameter of another type). The comparison below
                // refuses it unless the types are legally assignable (C1g, #424 — the result
                // used to be discarded, so nothing compared arguments with parameters).
                unify_results[index] = unify_param(param_ty, &actual, &mut subst);
                for type_param in &sig.type_params {
                    if subst.contains_key(type_param) && !bound_before.contains(&type_param) {
                        binding_argument.insert(type_param.clone(), index);
                    }
                }
            }
        }
        // Ownership over the normalized argument list — the same transfer decision as
        // `check_user_fn_call` and the UFCS path (the generic call's list is its
        // non-`self` arguments; `consumed[callee]` is indexed the same way, since a generic
        // function's fixpoint row follows its declared parameter order minus `self`).
        let arg_refs: Vec<&Expr> = call.args.iter().collect();
        let non_self_names: Vec<String> = non_self_params.iter().map(|(n, _)| n.clone()).collect();
        self.check_call_transfers(name, &arg_refs, &non_self_ownerships, &non_self_names);

        // Int literal into a `number` param of a generic fn — CONCRETE
        // (`tag(`x`, 5)` with a declared `number` param), EXPLICIT
        // (`pass<number>(5)`), or SIBLING-BOUND (`pick(price, 5)` where T =
        // number from arg 0). One post-loop pass over the SUBSTITUTED param
        // types catches all three via the same shared gate (Future-Req #14):
        // an unresolved TypeParam stays a TypeParam and never matches
        // `Number`, so partial substitutions cannot false-fire. An argument this gate
        // refuses is not compared again below (one diagnostic per argument).
        let int_literal_refused: Vec<bool> = call
            .args
            .iter()
            .zip(non_self_params.iter())
            .map(|(arg, (_, param_ty))| {
                let resolved = apply_substitution(param_ty, &subst);
                self.reject_int_literal_number_arg(name, &resolved, arg)
            })
            .collect();
        // A union where the resolved parameter expects one of its variants (`pick(5, thing)`
        // with `b: Big`, `same(big, thing)` with `T = Big`, `useBig<int>(thing, 3)`): the
        // `unify_param` mismatch above is discarded, so without this the callee reads the
        // 16-byte tagged envelope as the variant (C1b, #409). Same teaching diagnostic as the
        // plain and UFCS call forms.
        // A plain variant into a parameter whose resolved type is an envelope union is recorded
        // below as a coercion (`record_union_coercion`).
        for (index, (arg, (_, param_ty))) in
            call.args.iter().zip(non_self_params.iter()).enumerate()
        {
            let actual_ty = arg_types[index].clone();
            if actual_ty == Type::Error {
                continue;
            }
            let resolved = apply_substitution(param_ty, &subst);
            if is_union_into_its_variant(&resolved, &actual_ty) {
                self.diags.push(union_where_variant_expected_diag(
                    arg,
                    &actual_ty,
                    &resolved,
                    &format!("`{name}` expects a `{}` here", type_name(&resolved)),
                ));
            } else if !int_literal_refused[index]
                && !mentions_type_param(&resolved)
                && unify_results[index].is_err()
                && !can_assign(&resolved, &actual_ty)
            {
                // Any other argument that is not the type its (substituted) parameter has: the
                // callee is built for `resolved` and would read the argument as it — a 1-byte
                // `Tiny` as a 16-byte `Big`, or an `int` where a `string` pointer belongs
                // (C1g, #424). When the parameter IS a type parameter, the text names what made
                // it that type; otherwise it is the plain call form's text.
                let binder = match param_ty {
                    Type::TypeParam { name: type_param } => {
                        let binding = binding_argument
                            .get(type_param)
                            .filter(|binding| **binding != index)
                            .map(|binding| TypeParamBinding::Argument {
                                parameter: &non_self_params[*binding].0,
                                value: &call.args[*binding],
                            })
                            .or_else(|| {
                                (!explicit_type_args.is_empty()).then_some(
                                    TypeParamBinding::ExplicitTypeArgs(&explicit_type_args),
                                )
                            });
                        binding.map(|binding| (type_param, binding))
                    }
                    _ => None,
                };
                match binder {
                    Some((type_param, binding)) => {
                        self.diags.push(argument_conflicts_with_type_parameter_diag(
                            ConflictingArgument {
                                callee: name,
                                parameter: &non_self_params[index].0,
                                value: arg,
                                actual: &actual_ty,
                            },
                            type_param,
                            sig,
                            &resolved,
                            binding,
                        ));
                    }
                    None => {
                        self.check_argument_type(name, arg, &resolved, &actual_ty);
                    }
                }
            } else {
                // A plain variant into a parameter whose resolved type is an envelope union
                // (declared, or a type parameter the call bound to one: `same(thing, big)`,
                // `T = Tiny | Big`, `first: T | nothing`): wrapped at the one coercion point,
                // through the substituted type (#421).
                self.record_union_coercion(arg, &resolved, &actual_ty);
            }
        }

        // Verify all type params were resolved — emit one consolidated error if multiple are missing.
        let unresolved: Vec<&String> = sig
            .type_params
            .iter()
            .filter(|tp| !subst.contains_key(*tp))
            .collect();
        if !unresolved.is_empty() {
            match unresolved.len() {
                1 => {
                    let tp_name = unresolved[0];
                    self.diags.push(Diagnostic::error(
                        call.span.clone(),
                        format!("Cannot work out the type parameter `{tp_name}` for function `{name}` — pass a value or annotate explicitly."),
                        format!("Examples: `{name}(5)` (T = int) or `{name}<Int>()`"),
                        "Yinz figures out type parameters from the argument types. If there are no arguments, specify the type explicitly.",
                    ));
                }
                n => {
                    let list = unresolved
                        .iter()
                        .map(|tp| format!("`{tp}`"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    self.diags.push(Diagnostic::error(
                        call.span.clone(),
                        format!("{n} type parameters could not be resolved for `{name}`: {list}."),
                        format!("Annotate the call explicitly: `{name}<Type1, Type2>(...)` or pass typed arguments."),
                        "Yinz figures out type parameters from the argument types. If there are no arguments, specify all types explicitly.",
                    ));
                }
            }
            return Type::Error;
        }

        // Verify follows constraints.
        for (tp_name, contracts) in &sig.constraints {
            let Some(concrete_ty) = subst.get(tp_name) else {
                continue;
            };
            let concrete_ty = concrete_ty.clone();
            for contract_name in contracts {
                match &concrete_ty {
                    Type::Shape { name: shape_name } => {
                        let satisfies = self
                            .shape_table
                            .get(shape_name)
                            .map(|def| def.follows.contains(contract_name))
                            .unwrap_or(false);
                        if !satisfies {
                            self.diags.push(Diagnostic::error(
                                call.span.clone(),
                                format!("Type `{shape_name}` does not follow contract `{contract_name}`."),
                                format!("To use `{shape_name}` here, add `follows {contract_name}` to its declaration AND implement the required methods."),
                                format!("`{name}<{tp_name} follows {contract_name}>` requires the concrete type to satisfy the `{contract_name}` contract."),
                            ));
                            return Type::Error;
                        }
                    }
                    other => {
                        self.diags.push(Diagnostic::error(
                            call.span.clone(),
                            format!("Type `{}` does not follow contract `{contract_name}` — only shapes can follow contracts.", type_name(other)),
                            format!("Use a shape type for `{tp_name}`, or remove the `follows {contract_name}` constraint."),
                            "`follows` constraints can only be satisfied by user-defined shapes.",
                        ));
                        return Type::Error;
                    }
                }
            }
        }

        // Compute concrete return type.
        let concrete_ret = apply_substitution(&sig.ret, &subst);
        if self.refuse_bound_union_out_of_slot_order(call, name, sig, &subst, &concrete_ret) {
            return Type::Error;
        }

        // Record the instantiation.
        let concrete_type_args: Vec<Type> = sig
            .type_params
            .iter()
            .map(|tp| subst.get(tp).cloned().unwrap_or(Type::Error))
            .collect();
        let concrete_params: Vec<Type> = non_self_params
            .iter()
            .map(|(_, ty)| apply_substitution(ty, &subst))
            .collect();
        self.generic_call_instances
            .record((call.span.start, call.span.end), concrete_type_args.clone());
        self.mono_table.record(
            name.to_string(),
            concrete_type_args,
            MonoSignature {
                param_types: concrete_params,
                ret_type: concrete_ret.clone(),
            },
        );

        concrete_ret
    }

    /// Refuse a generic call whose return type is a union written with a type parameter that the
    /// call binds to an envelope union placed anywhere but first (`nothing | T`, `Tiny | T`, with
    /// `T = Big | Tiny`). Returns true when it refused (pushed `GenericUnionBoundOutOfOrder`).
    ///
    /// The instance returns the value it was given as it is: a `Big | Tiny` box, tagged 0 for
    /// `Big` and 1 for `Tiny`. Its declared return union `nothing | Big | Tiny` numbers `nothing`
    /// first, so a reader of the returned union would take that box's tags for other variants
    /// (`main` took a `Big` for the `Tiny` of `Tiny | T`). No conversion between two unions' tags
    /// exists (a union value is not accepted where a wider union is declared,
    /// `let wide: nothing | Big | Tiny = choice`), so the call is refused here instead of codegen
    /// reaching its "compiler bug" guard. The shared question is `union_keeps_slot_tags`, which
    /// codegen's `Cg::coercion_at` asks too.
    ///
    /// Time: O(v squared) for v variants  Space: O(v)
    fn refuse_bound_union_out_of_slot_order(
        &mut self,
        call: &CallExpr,
        callee: &str,
        sig: &GenericFnSig,
        subst: &Substitution,
        concrete_ret: &Type,
    ) -> bool {
        let Type::Union {
            variants: declared_variants,
        } = &sig.ret
        else {
            return false;
        };
        if !is_envelope_union(concrete_ret) {
            return false;
        }
        let offending = declared_variants
            .iter()
            .enumerate()
            .find_map(|(position, variant)| {
                let Type::TypeParam { name } = variant else {
                    return None;
                };
                let bound = subst.get(name)?;
                (is_envelope_union(bound) && !union_keeps_slot_tags(bound, concrete_ret))
                    .then_some((position, name, bound))
            });
        let Some((
            position,
            type_param,
            bound @ Type::Union {
                variants: bound_variants,
            },
        )) = offending
        else {
            return false;
        };
        let join = |variants: Vec<&Type>| {
            variants
                .into_iter()
                .map(type_name)
                .collect::<Vec<_>>()
                .join(" | ")
        };
        let before = join(declared_variants[..position].iter().collect());
        let reordered = join(
            std::iter::once(&declared_variants[position])
                .chain(declared_variants[..position].iter())
                .chain(declared_variants[position + 1..].iter())
                .collect(),
        );
        let slots = [
            ("callee", callee.to_string()),
            ("typeParam", type_param.clone()),
            ("bound", type_name(bound)),
            ("declared", type_name(&sig.ret)),
            ("instance", type_name(concrete_ret)),
            ("before", before),
            ("reordered", reordered),
            ("first", type_name(&bound_variants[0])),
        ];
        let slots: Vec<(&str, &str)> = slots
            .iter()
            .map(|(slot_name, slot_value)| (*slot_name, slot_value.as_str()))
            .collect();
        self.diags.push(registry_diag(
            call.span.clone(),
            DiagnosticKind::GenericUnionBoundOutOfOrder,
            &slots,
        ));
        true
    }

    /// Type-check a UFCS dot-call expression: `receiver.method(args)`.
    ///
    /// `receiver_expr` carries the original receiver `Expr` so the ownership
    /// check can inspect the binding name and enforce `const` constraints on
    /// the first parameter.  `None` is used for synthetic calls where no
    /// source receiver expression is available (e.g., intrinsic dispatch helpers).
    ///
    /// Time: O(sig lookup) on cache miss.  Space: O(1).
    fn check_method_call(
        &mut self,
        receiver_ty: &Type,
        receiver_expr: Option<&Expr>,
        method: &str,
        method_span: &SourceSpan,
        args: &[Expr],
    ) -> Type {
        if *receiver_ty == Type::Error {
            return Type::Error;
        }

        // M6: reject `.toInt()` on bool — no silent 0/1 coercion.
        if *receiver_ty == Type::Bool && method == "toInt" {
            self.diags.push(Diagnostic::error(
                method_span.clone(),
                "`.toInt()` is not available on `Boolean`.",
                "Use an `if` expression instead: `if (b) { 1 } else { 0 }`",
                "Automatic bool-to-int coercion is a common source of bugs. \
                 Yinz requires an explicit conversion.",
            ));
            return Type::Error;
        }

        // Primitive intrinsic methods (M2/M3 — toString, toFloat, etc.)
        if let Some(ret_ty) = self.intrinsics.lookup_method(receiver_ty, method) {
            return ret_ty;
        }

        // Every typed argument of a built-in method against its parameter, with the plain call
        // form's two checks in its order: an int literal into a `number` slot (codegen has no
        // int→`number` conversion yet — Future-Req #14), then the argument's type
        // (`check_argument_type`). Codegen trusts these types: before this check
        // `xs.add(tiny)` on an `array<Big>` read the 1-byte `Tiny` as a 16-byte `Big` and
        // `secret.contains(5)` panicked (C1g rework r3, #424). ONE position table
        // (`builtin_method_argument_slots`, through `Checker::builtin_method_argument_slots`
        // for the registry's one-argument methods) — no per-arm twins (authoritative-derivation).
        let mut refused_positions: Vec<usize> = Vec::new();
        for (pos, slot_ty) in self.builtin_method_argument_slots(receiver_ty, method) {
            let Some(arg) = args.get(pos) else {
                continue;
            };
            if self.reject_int_literal_number_arg(method, &slot_ty, arg) {
                continue;
            }
            let argument_span = arg.span();
            let Some(actual_ty) = self
                .expr_types
                .get(&(argument_span.start, argument_span.end))
                .cloned()
            else {
                continue;
            };
            // `check_argument_type` also records the union coercion of a value entering a union
            // slot (the `.or(fallback)` fallback IS the result of an empty `maybe` or a failed
            // `errors` result, so it must be wrapped). It is the one record: a second call here
            // would push the envelope refusal twice. A union envelope STORED by `add`/`set` into
            // a container is the lifetime class of #423.
            if !self.check_argument_type(method, arg, &slot_ty, &actual_ty) {
                refused_positions.push(pos);
            }
        }

        // M8 P4: sensitive type method dispatch (after the argument check: a `sensitive T` has
        // the typed positions of `T`).
        if let Type::Sensitive { inner } = receiver_ty {
            let inner = inner.as_ref().clone();
            return sensitive_method_return(method, &inner, method_span, &mut self.diags);
        }

        // A heap value stored by an in-place collection method (`add`, `set`) is handed over to the
        // receiver, like a field or index store. A refused
        // (mistyped) argument is not stored: it is reported once, and a later read of it must still
        // get its own type error instead of a "handed over" one.
        if let Some(receiver) = receiver_expr {
            self.store_into_collection(
                receiver,
                method,
                args,
                &collection_store_positions(receiver_ty, method)
                    .iter()
                    .copied()
                    .filter(|position| !refused_positions.contains(position))
                    .collect::<Vec<_>>(),
            );
        }

        // M5 P3b: built-in collection method dispatch.
        if let Type::BuiltinArray { elem } = receiver_ty {
            let elem = elem.as_ref().clone();
            // An in-place mutator (`.add`/`.set`/`.remove`/…) writes the receiver — reject it
            // on a `share` parameter or `const` binding, the same as a direct element assign.
            if self.reject_mutating_collection_method(
                receiver_expr,
                method,
                "elements",
                array_method_is_mutating(method),
                method_span,
            ) {
                return Type::Nothing;
            }
            return if let Some(ret) = array_method_return(method, &elem) {
                ret
            } else {
                self.diags.push(Diagnostic::error(
                    method_span.clone(),
                    format!("`Array<{}>` does not have a method called `{method}`.", type_name(&elem)),
                    "Available methods: add, remove, get, set, count, first, last, contains, sort, filter, find, Map, concat.",
                    "These are the built-in methods on `Array<T>`. Check the spelling.",
                ));
                Type::Error
            };
        }
        if let Type::BuiltinFixed { elem, .. } = receiver_ty {
            let elem = elem.as_ref().clone();
            if self.reject_mutating_collection_method(
                receiver_expr,
                method,
                "elements",
                fixed_method_is_mutating(method),
                method_span,
            ) {
                return Type::Nothing;
            }
            return if let Some(ret) = fixed_method_return(method, &elem) {
                ret
            } else {
                self.diags.push(Diagnostic::error(
                    method_span.clone(),
                    format!("`Fixed<{}>` does not have a method called `{method}`.", type_name(&elem)),
                    "Available methods: get, set, count, first, last, contains, sort, filter, find, concat.",
                    "`Fixed<T>` is a size-locked array — it does not have `.add()` or `.remove()`. Use `Array<T>` for growable collections.",
                ));
                Type::Error
            };
        }
        if let Type::Maybe { inner } = receiver_ty {
            let inner = inner.as_ref().clone();
            return if let Some(ret) = maybe_method_return(method, &inner) {
                ret
            } else {
                self.diags.push(Diagnostic::error(
                    method_span.clone(),
                    format!("`Maybe<{}>` does not have a method called `{method}`.", type_name(&inner)),
                    "Available methods: exists(), or(default).",
                    "`Maybe<T>` values can only be checked with `.exists()` or given a default with `.or(default)`. Access the value with `.value` (after checking `.exists()`).",
                ));
                Type::Error
            };
        }
        if let Type::BuiltinMap { key, val } = receiver_ty {
            let key = key.as_ref().clone();
            let val = val.as_ref().clone();
            if self.reject_mutating_collection_method(
                receiver_expr,
                method,
                "entries",
                map_method_is_mutating(method),
                method_span,
            ) {
                return Type::Nothing;
            }
            return if let Some(ret) = map_method_return(method, &key, &val) {
                ret
            } else {
                self.diags.push(Diagnostic::error(
                    method_span.clone(),
                    format!(
                        "`Map<{}, {}>` does not have a method called `{method}`.",
                        type_name(&key),
                        type_name(&val)
                    ),
                    "Available methods: get, set, has, remove, count, keys, values, entries.",
                    "Check the spelling. Use `m[key]` for reads and `m[key] = value` for writes.",
                ));
                Type::Error
            };
        }
        if let Type::MapEntry { key, val } = receiver_ty {
            let key = key.as_ref().clone();
            let val = val.as_ref().clone();
            self.diags.push(Diagnostic::error(
                method_span.clone(),
                format!("`MapEntry<{}, {}>` does not have a method called `{method}`.", type_name(&key), type_name(&val)),
                "Use `entry.key` to get the key and `entry.value` to get the value.",
                "`MapEntry` values only have two fields: `.key` and `.value`. They have no methods.",
            ));
            return Type::Error;
        }

        // Shape or dynamic receiver — try UFCS.
        if let Type::Dynamic { contract } = receiver_ty {
            // Dynamic dispatch: look up the method on the contract shape's sigs.
            if let Some(shape_def) = self.shape_table.get(contract) {
                if let Some(sig) = shape_def.contract_sigs.iter().find(|s| s.name == method) {
                    // The contract lists its parameters without `self`; the receiver is the
                    // first argument of the call (same count and text as the shape path).
                    if args.len() != sig.param_tys.len() {
                        let receiver_text = receiver_expr.map(expr_source_text);
                        self.diags.push(wrong_argument_count_diag(
                            method_span.clone(),
                            method,
                            sig.param_tys.len() + 1,
                            args.len() + 1,
                            receiver_text.as_deref(),
                        ));
                        return Type::Error;
                    }
                    // Can't-infer: dynamic dispatch through a vtable from a suspending caller.
                    // The concrete callee is unknown at compile time so its suspension status
                    // cannot be determined. Gate on current_fn_suspends: only callers that
                    // independently reach a suspension point (intra-unit `sleep`) get the
                    // error; non-suspending callers treat this as a non-suspending leaf per
                    // design/no-function-coloring.md:75 (the M2 intentional under-approximation).
                    if self.current_fn_suspends {
                        self.diags.push(Diagnostic::error(
                            method_span.clone(),
                            format!(
                                "Can't determine whether `{method}` suspends — it's a \
                                 dynamic-dispatch call through a `dynamic {contract}` vtable."
                            ),
                            format!(
                                "Make the boundary explicit: use a concrete type instead of \
                                 `dynamic {contract}`, or restructure so the call is statically \
                                 resolvable from inside a suspending function."
                            ),
                            "Dynamic dispatch resolves the callee at runtime — the compiler \
                             can't determine its suspension status at compile time. \
                             v0.3-M2 requires static resolution for calls from suspending \
                             functions; dynamic dispatch support for suspending callees \
                             ships in a future version.",
                        ));
                    }
                    // v0.3-M8 Phase 4: ownership over the same normalized `[receiver,
                    // args…]` list, using the CONTRACT's declared modifiers — the only static
                    // truth for a runtime-resolved callee (`IMP-ownership.md` "`dynamic
                    // Contract` dispatch — covered by construction"). `follows` conformance
                    // checks the implementer's modifiers equal the contract's.
                    if let Some(recv_expr) = receiver_expr {
                        let sig = sig.clone();
                        let normalized: Vec<&Expr> =
                            std::iter::once(recv_expr).chain(args.iter()).collect();
                        let mut ownerships: Vec<Option<OwnershipModifier>> =
                            vec![sig.receiver.as_ref().map(receiver_kind_modifier)];
                        ownerships.extend(sig.param_ownerships.iter().cloned());
                        let mut names: Vec<String> = vec!["self".to_string()];
                        names.extend(sig.param_names.iter().cloned());
                        self.check_call_transfers(method, &normalized, &ownerships, &names);
                        return sig.ret_ty.clone();
                    }
                    return sig.ret_ty.clone();
                }
            }
            self.diags.push(Diagnostic::error(
                method_span.clone(),
                format!("Contract `{contract}` does not declare a method `{method}`."),
                format!("Add `{method}(share self) -> ...` to the `shape {contract}` body."),
                "Dynamic dispatch only routes calls to methods declared in the contract shape's body.",
            ));
            return Type::Error;
        }
        if let Type::Shape { name } = receiver_ty {
            if let Some(sig) = self.sig_table.fns.get(method) {
                // Check that first param type matches receiver
                if let Some((_, first_ty)) = sig.params.first() {
                    if first_ty == receiver_ty || *first_ty == Type::Error {
                        self.referenced_names.insert(method.to_string());
                        // `p.f(a)` is `f(p, a)`: the receiver counts as the first argument,
                        // so the function must declare exactly one parameter more than the
                        // dot-call has arguments. The zip below stops at the shorter list;
                        // without this count a missing argument was read from nowhere and an
                        // extra one was dropped, and LLVM refused the call as a compiler bug
                        // (C1g rework, #424). Same text as the plain call form.
                        if args.len() + 1 != sig.params.len() {
                            let receiver_text = receiver_expr.map(expr_source_text);
                            self.diags.push(wrong_argument_count_diag(
                                method_span.clone(),
                                method,
                                sig.params.len(),
                                args.len() + 1,
                                receiver_text.as_deref(),
                            ));
                            return Type::Error;
                        }
                        // Ownership over the ONE normalized argument list `[receiver,
                        // args…]` — the same transfer decision the plain call form runs,
                        // so `p.heal(20)` and `heal(p, 20)` render byte-identical text
                        // (design/ide-hints.md shared-wording rule), and a `give` position
                        // that is NOT the receiver (`bucket.stash(rows)`) is reached too —
                        // the round-3 probe hole that used to bypass ownership entirely.
                        if let Some(recv_expr) = receiver_expr {
                            let normalized: Vec<&Expr> =
                                std::iter::once(recv_expr).chain(args.iter()).collect();
                            let ownerships = sig.param_ownerships.clone();
                            let param_names: Vec<String> =
                                sig.params.iter().map(|(n, _)| n.clone()).collect();
                            self.check_call_transfers(
                                method,
                                &normalized,
                                &ownerships,
                                &param_names,
                            );
                        }
                        // Every non-receiver argument against its parameter (`p.f(a)` is
                        // sugar for `f(p, a)`; the receiver is the first parameter, so the
                        // arguments map to params[1..]). Two checks, in the plain call
                        // form's order and with its text (non-oop.md's dual-style
                        // convention): an int literal into a `number` parameter (the
                        // arguments were inferred with no hint upstream, so without this
                        // gate the program ICEs at codegen — Future-Req #14), then the
                        // argument's type against the parameter's (`check_argument_type`).
                        // Without the second, `a.useBig(tiny)` read a 1-byte `Tiny` as a
                        // 16-byte `Big` and `a.useBig(5)` failed LLVM verification (C1g,
                        // #424); only the union case was compared before (C1b, #409).
                        // The arguments' types are in `expr_types`.
                        for (arg, (_, expected_ty)) in args.iter().zip(sig.params.iter().skip(1)) {
                            if self.reject_int_literal_number_arg(method, expected_ty, arg) {
                                continue;
                            }
                            let argument_span = arg.span();
                            let Some(actual_ty) = self
                                .expr_types
                                .get(&(argument_span.start, argument_span.end))
                                .cloned()
                            else {
                                continue;
                            };
                            self.check_argument_type_reporting(
                                method,
                                arg,
                                expected_ty,
                                &actual_ty,
                                false,
                            );
                        }
                        // The lengths of the `fixed` arguments (C1h), as the plain call form binds
                        // them: `p.f(xs)` is `f(p, xs)`. Keyed by the method name's span.
                        let signature_params = sig.params.clone();
                        let arguments: Vec<(String, Type, SourceSpan)> = args
                            .iter()
                            .map(|arg| {
                                let argument_span = arg.span();
                                let actual = self
                                    .expr_types
                                    .get(&(argument_span.start, argument_span.end))
                                    .cloned()
                                    .unwrap_or(Type::Error);
                                (expr_source_text(arg), actual, argument_span.clone())
                            })
                            .collect();
                        let returned = self.seeded_return_type(method, &sig.ret);
                        let returned = self.bind_call_lengths(
                            method,
                            (method_span.start, method_span.end),
                            &signature_params[1..],
                            &arguments,
                            returned,
                        );
                        // Kernel-mode rejection for UFCS suspending method calls. The
                        // bare call-dispatch arm guards `Expr::Call name =>` at the call site;
                        // UFCS calls route through this path and need the same guard so that
                        // `player.longJob()` (sugar for `longJob(player)`) is also rejected
                        // under --kernel when the resolved function suspends.
                        if self.kernel_mode && sig.suspends {
                            self.diags.push(Diagnostic::error(
                                method_span.clone(),
                                format!("`{method}` suspends, which is not available in --kernel mode."),
                                format!("Remove the call to `{method}` or build without `--kernel`. Kernel-mode programs run without a scheduler runtime."),
                                "Suspension requires the thread-pool runtime, which does not run in kernel mode. See `design/no-runtime-mode.md` for the kernel-mode contract.",
                            ));
                            return returned;
                        }
                        return returned;
                    }
                }
                // Function exists but first param doesn't match
                self.diags.push(Diagnostic::error(
                    method_span.clone(),
                    format!("No function `{method}` takes a `{name}` as its first argument."),
                    format!("Define `function {method}(share self: {name}) -> ...` to call it as `value.{method}()`."),
                    "In Yinz, `value.method()` is sugar for `method(value)` — the function's first parameter must match the receiver's type.",
                ));
                return Type::Error;
            }
            // No function named `method` at all
            self.diags.push(Diagnostic::error(
                method_span.clone(),
                format!("No function `{method}` is defined for `{name}` values."),
                format!("Define `function {method}(share self: {name}) -> ...` then call it as `value.{method}()`."),
                "In Yinz, `value.method()` is sugar for `method(value)` (UFCS). Both call forms work — define the function first.",
            ));
            return Type::Error;
        }

        // M7 P3a: errors-capable value method dispatch.
        if let Type::ErrorsCapable { inner } = receiver_ty {
            let inner = inner.as_ref().clone();
            // `.or(fallback)`'s argument was checked and its union coercion recorded by the
            // built-in argument loop above (`builtin_method_argument_slots`).
            return self.check_errors_capable_method(receiver_expr, method, method_span, &inner);
        }

        // M6: options type method dispatch.
        if let Type::Options { name: opts_name } = receiver_ty {
            return match method {
                "toString" => Type::String,
                other => {
                    self.diags.push(Diagnostic::error(
                        method_span.clone(),
                        format!("`{opts_name}` does not have a method called `{other}`."),
                        "Options types only have `.toString()` as a built-in method.",
                        "Method calls are checked at compile time. Only `.toString()` exists on options values.",
                    ));
                    Type::Error
                }
            };
        }

        // M7 P3b: string method dispatch.
        if receiver_ty == &Type::String {
            return if let Some(ret) = string_method_return(method) {
                ret
            } else {
                let available_list = ynz_registry::primitive_intrinsics()
                    .filter(|e| e.receiver_type == Some("String"))
                    .map(|e| e.name)
                    .collect::<Vec<_>>()
                    .join(", ");
                self.diags.push(Diagnostic::error(
                    method_span.clone(),
                    format!("`String` does not have a method called `{method}`."),
                    format!("Available string methods: {available_list}."),
                    "Check the spelling. String methods are fixed built-ins — they cannot be extended.",
                ));
                Type::Error
            };
        }

        // Primitive type with unknown method
        let available = self.intrinsics.methods_for_type(receiver_ty);
        let what_instead = if available.is_empty() {
            format!("`{}` has no built-in methods.", type_name(receiver_ty))
        } else {
            format!(
                "Available on `{}`: {}",
                type_name(receiver_ty),
                available.join(", ")
            )
        };
        self.diags.push(Diagnostic::error(
            method_span.clone(),
            format!(
                "`{}` does not have a method called `{method}`.",
                type_name(receiver_ty)
            ),
            what_instead,
            "Method calls are checked at compile time. Only the listed methods exist on this type.",
        ));
        Type::Error
    }

    /// Restore the un-stripped `Type::ErrorsCapable` for EC member dispatch
    /// (`EC_MEMBER_NAMES`) when `resolve_ident`'s auto-propagation already narrowed a
    /// bare-ident receiver to its success type on THIS exact read (see `EC_MEMBER_NAMES`'s
    /// doc comment for why that happens). The scope entry's stored type is never mutated by
    /// that narrowing — only the read's return value and the `expr_types` cache are — so it
    /// stays the one authoritative source to restore from. Shared by `Expr::MethodCall` and
    /// `Expr::FieldAccess` dispatch so the two call forms answer "is this receiver still
    /// ErrorsCapable" the same way (authoritative-derivation.md).
    fn restore_ec_receiver_ty(&mut self, receiver: &Expr, receiver_ty: Type, member: &str) -> Type {
        if matches!(receiver_ty, Type::ErrorsCapable { .. }) || !EC_MEMBER_NAMES.contains(&member) {
            return receiver_ty;
        }
        let Expr::Ident(ident_name, ident_span) = receiver else {
            return receiver_ty;
        };
        let Some(entry) = self.scope.lookup(ident_name) else {
            return receiver_ty;
        };
        if !matches!(entry.ty, Type::ErrorsCapable { .. }) {
            return receiver_ty;
        }
        let ec_ty = entry.ty.clone();
        self.expr_types
            .insert((ident_span.start, ident_span.end), ec_ty.clone());
        ec_ty
    }

    /// v0.3-M8 Phase 4 fix round 3: compile-error gate for `REF-errors.md:171-175` —
    /// `.message`/`.suggestions`/`.trace`/`.source` require the receiver to have been
    /// checked with `.failed()` first. Shared by `check_errors_capable_method`
    /// (`Expr::MethodCall` dispatch — the parenthesized form) and `infer_field_access`
    /// (`Expr::FieldAccess` — the real dot-postfix form). Returns `true` (and pushes the
    /// diagnostic) when the read is refused; `false` when admitted — currently inside the
    /// receiver's own `if (name.failed()) { … }` true branch, per `errors_failed_true_branch`.
    /// A non-`Ident` receiver (e.g. a call result read without ever being bound) is never
    /// admitted: `extract_failed_binding` only recognizes bare-ident receivers too, so there
    /// is no way such a read could have been legally checked.
    ///
    /// v0.3 concurrency hardening Phase 3 (FRAGO 002 cluster C3): "checked" is now read by
    /// resolving `receiver` to its CURRENT binding identity (`ScopeEntry::alias_class`) and
    /// testing membership in `errors_failed_true_branch` by that identity, not by name. A
    /// shadowing inner `let x = ...` inside the guarded block mints its own alias class
    /// (`binding_event_origin`), so it is never a member here and is correctly refused — see
    /// `errors_success_narrowed`'s doc comment for why alias class is the binding-identity
    /// signal to thread rather than re-derive.
    fn check_errors_field_needs_failed_check(
        &mut self,
        receiver: Option<&Expr>,
        field: &str,
        field_span: &SourceSpan,
    ) -> bool {
        if crate::errors_fields::EcField::from_field_name(field).is_none() {
            return false;
        }
        let checked = match receiver {
            Some(Expr::Ident(name, _)) => self
                .scope
                .lookup(name)
                .map(|e| e.alias_class)
                .is_some_and(|class| self.errors_failed_true_branch.contains(&class)),
            _ => false,
        };
        if checked {
            return false;
        }
        let name = receiver
            .map(expr_source_text)
            .unwrap_or_else(|| "this value".to_string());
        self.diags.push(registry_diag(
            field_span.clone(),
            DiagnosticKind::MessageBeforeFailedCheck,
            &[("name", &name), ("field", field)],
        ));
        true
    }

    /// v0.3 concurrency hardening Phase 3 (FRAGO 002 singleton S1): compile-error gate for a
    /// field `check_errors_field_needs_failed_check` just admitted, but that codegen cannot
    /// build a value for yet (`ynz_typeck::errors_fields::ec_field_lowering`). Before this gate
    /// existed, `.trace`/`.suggestions`/`.source` compiled cleanly inside a correct guard and
    /// then reached codegen's `Type::ErrorsCapable` field arm, which has a real lowering only
    /// for `.message` and returned `"This is a compiler bug"` for the other three — a lie about
    /// a correct user program. Refusing here means codegen NEVER sees an unlowered field: the
    /// driver does not run codegen when typeck's diagnostics are non-empty
    /// (`crates/ynz-driver/src/build.rs`). Returns `true` (and pushes the diagnostic) when the
    /// field is refused; `false` when it has a real lowering.
    fn check_errors_field_is_lowered(&mut self, field: &str, field_span: &SourceSpan) -> bool {
        let Some(ec_field) = crate::errors_fields::EcField::from_field_name(field) else {
            return false;
        };
        if crate::errors_fields::ec_field_lowering(ec_field)
            != crate::errors_fields::EcFieldLowering::Refused
        {
            return false;
        }
        self.diags.push(registry_diag(
            field_span.clone(),
            DiagnosticKind::EcFieldNotYetAvailable,
            &[("field", field)],
        ));
        true
    }

    /// M7 P3a: type-check a method call on an `errors`-capable value.
    ///
    /// Available methods: `.failed()`, `.or(default)`, `.message`, `.suggestions`,
    /// `.trace`, `.source`. All other method names are a compile error.
    fn check_errors_capable_method(
        &mut self,
        receiver: Option<&Expr>,
        method: &str,
        method_span: &SourceSpan,
        inner: &Type,
    ) -> Type {
        match method {
            "failed" => {
                // .failed() returns bool. Records that the check happened.
                Type::Bool
            }
            "or" => {
                // .or(default) — returns the success type. Arg checking happens
                // at the call site where args are inferred; here return inner.
                inner.clone()
            }
            "message" | "suggestions" | "trace" | "source"
                if self.check_errors_field_needs_failed_check(receiver, method, method_span) =>
            {
                Type::Error
            }
            // v0.3 concurrency hardening Phase 3 (FRAGO 002 singleton S1): a field admitted by
            // the check above but with no real codegen lowering is refused HERE, at compile
            // time — never typed as if it were shippable. See
            // `check_errors_field_is_lowered`'s doc comment.
            "message" | "suggestions" | "trace" | "source"
                if self.check_errors_field_is_lowered(method, method_span) =>
            {
                Type::Error
            }
            "message" => Type::String,
            "suggestions" => Type::BuiltinArray {
                elem: Box::new(Type::String),
            },
            "trace" => {
                // trace returns array<Frame> — Frame is a compiler-synthesized shape.
                Type::BuiltinArray {
                    elem: Box::new(Type::Shape {
                        name: "Frame".into(),
                    }),
                }
            }
            "source" => {
                // source returns SourceLoc — a compiler-synthesized shape.
                Type::Shape {
                    name: "SourceLoc".into(),
                }
            }
            other => {
                self.diags.push(Diagnostic::error(
                    method_span.clone(),
                    format!("An `errors`-capable value does not have a method called `{other}`."),
                    "Available methods: failed(), or(default), message, suggestions, trace, source.",
                    "An `errors`-capable value is the output of a call that can fail. Check `.failed()` first, then use the success value directly.",
                ));
                Type::Error
            }
        }
    }

    /// M7 P3a: after calling a function that returns `ErrorsCapable`, return the
    /// `ErrorsCapable` type as-is regardless of context.
    ///
    /// The caller must handle the `ErrorsCapable` type — either by chaining `.or()` /
    /// `.failed()` immediately (method dispatch handles it), or by storing in a binding
    /// (the binding carries the `ErrorsCapable` type). When the binding is later used
    /// as a success value in a non-errors function, `resolve_ident` emits the diagnostic.
    fn handle_errors_capable_call_result(
        &mut self,
        result: Type,
        _fn_name: &str,
        _call_span: SourceSpan,
    ) -> Type {
        // Always return the ErrorsCapable type — method chaining (.or, .failed)
        // and resolve_ident (for binding uses) handle the diagnostic responsibility.
        result
    }

    /// Report a type annotation that gives type arguments to a name that is not a generic shape
    /// declared in this file: an unknown name (`Nope<int>`) or a known type that takes none (a
    /// plain shape such as `Big<int>`, `string<int>`, or a type parameter `T<int>`).
    ///
    /// Time: O(1)  Space: O(1)
    fn report_non_generic_type_name(&mut self, name: &str, name_span: &SourceSpan) {
        let is_plain_type = self.shape_table.contains(name)
            || self.options_table.contains(name)
            || self.union_aliases.contains_key(name)
            || self.type_param_scope.contains_key(name)
            || matches!(name, "String" | "Range" | "Frame" | "SourceLoc");
        if is_plain_type {
            self.diags.push(Diagnostic::error(
                name_span.clone(),
                format!("`{name}` does not take type arguments."),
                format!("Write `{name}` without the `<...>`."),
                format!("`{name}` is one fixed type with no type parameters; only a shape declared with type parameters, like `shape Pair<T> {{ ... }}`, takes type arguments."),
            ));
        } else {
            self.diags.push(Diagnostic::error(
                name_span.clone(),
                format!("`{name}` is not a known type."),
                format!("Declare `shape {name}<T> {{ ... }}` in this file, or use a built-in generic (`Array<T>`, `Fixed<T>`, `Map<K, V>`, `Channel<T>`)."),
                format!("`{name}` is not declared in this file as a generic shape, so `{name}<...>` names no type."),
            ).with_kind(ynz_diagnostics::DiagnosticKind::NotDefined));
        }
    }

    /// Refuse a union value spawned into a parameter a generic callee declares as a bare type
    /// parameter (`background eat(choice)` with `choice: Circle | Tag` and `function eat<T>(held:
    /// T)`). The task owns a slot for a union only when the callee declares the union type; a
    /// generic parameter gives it no slot to copy into, so the task would read the spawner's
    /// frame after it returned. Codegen's `reject_union_argument_without_slot` only asserts this.
    /// The receiver of a method-call spawn is argument 0, as in a call.
    ///
    /// Time: O(arguments)  Space: O(arguments)
    fn check_background_union_argument_for_generic_callee(
        &mut self,
        spawn: &Expr,
        callee_name: Option<&str>,
    ) {
        let Some(callee) = callee_name else { return };
        let Some(signature) = self.generic_fn_table.fns.get(callee) else {
            return;
        };
        let arguments: Vec<&Expr> = match spawn {
            Expr::Call(call) => call.args.iter().collect(),
            Expr::MethodCall { receiver, args, .. } => std::iter::once(receiver.as_ref())
                .chain(args.iter())
                .collect(),
            _ => return,
        };
        let refused: Vec<(SourceSpan, String, String)> = arguments
            .iter()
            .zip(signature.params.iter())
            .filter(|(_, (_, parameter_ty))| matches!(parameter_ty, Type::TypeParam { .. }))
            .filter_map(|(argument, (parameter_name, _))| {
                let span = argument.span();
                let argument_ty = self.expr_types.get(&(span.start, span.end))?;
                is_envelope_union(argument_ty)
                    .then(|| (span.clone(), parameter_name.clone(), type_name(argument_ty)))
            })
            .collect();
        for (span, parameter_name, union_name) in refused {
            self.diags.push(registry_diag(
                span,
                DiagnosticKind::BackgroundUnionToGenericParameter,
                &[
                    ("union", union_name.as_str()),
                    ("callee", callee),
                    ("parameter", parameter_name.as_str()),
                ],
            ));
        }
    }

    /// Report a `map` key type no key slot holds. A map keeps a key in a slot of 8 bytes (an
    /// `int`, a `boolean`, a `float`, or a `string` by its address, compared by its text) or of 16
    /// bytes (a `number` of up to 34 digits, `MAX_MAP_KEY_NUMBER_DIGITS`). A `number` of more digits
    /// is a variable-size heap object, a shape or an array is made of other values, so its slot
    /// would hold only an address and an equal key would be found at another one and miss. A
    /// `sensitive string` has the string's slot but is refused anyway: a map would release the key
    /// as an ordinary string and compare keys with a comparison that is not constant-time (Product
    /// Manager ruling A, C7 review r1). Codegen's `map_key_kind` mirrors this list and only asserts
    /// it. An `Error` key was reported where it was written, and a type parameter `K` is not known
    /// until an instance binds it, so neither is reported here.
    ///
    /// Time: O(1)  Space: O(1)
    fn check_map_key_type(&mut self, key: &Type, span: &SourceSpan) {
        let shown = match key {
            Type::Number { precision } => format!("Number<{precision}>"),
            Type::Sensitive { .. } => "sensitive String".to_string(),
            other => type_name(other),
        };
        let diagnostic = match key {
            Type::String
            | Type::Int
            | Type::Bool
            | Type::Float
            | Type::Error
            | Type::TypeParam { .. } => return,
            Type::Number { precision } if *precision <= MAX_MAP_KEY_NUMBER_DIGITS => return,
            Type::Sensitive { .. } => registry_diag_template(
                span.clone(),
                DiagnosticKind::MapKeyNotStorable,
                "MapKeyNotStorableSensitive",
                &[("key", shown.as_str())],
            ),
            Type::Number { precision } => {
                let digits = precision.to_string();
                registry_diag_template(
                    span.clone(),
                    DiagnosticKind::MapKeyNotStorable,
                    "MapKeyNotStorableWideNumber",
                    &[("key", shown.as_str()), ("digits", digits.as_str())],
                )
            }
            Type::Shape { .. } => {
                let recovery = format!(
                    "Key the map by one of its fields (an `Int` id or a `String` name) and keep \
                     the `{shown}` as the map's value: `Map<String, {shown}>`."
                );
                registry_diag(
                    span.clone(),
                    DiagnosticKind::MapKeyNotStorable,
                    &[
                        ("key", shown.as_str()),
                        (
                            "key_is",
                            "is a shape, which holds several fields rather than one value",
                        ),
                        ("recovery", recovery.as_str()),
                    ],
                )
            }
            _ => {
                let recovery = format!(
                    "Key the map by a `String` or an `Int` that stands for the `{shown}`, such as \
                     an id or a name."
                );
                registry_diag(
                    span.clone(),
                    DiagnosticKind::MapKeyNotStorable,
                    &[
                        ("key", shown.as_str()),
                        ("key_is", "is not a single value of 8 or 16 bytes"),
                        ("recovery", recovery.as_str()),
                    ],
                )
            }
        };
        self.diags.push(diagnostic);
    }

    /// Report a built-in generic written with fewer type arguments than it takes (`map<int>`).
    ///
    /// Time: O(1)  Space: O(1)
    fn report_missing_type_arguments(&mut self, name: &str, required: usize, span: &SourceSpan) {
        let example = if required == 2 {
            format!("{name}<String, Int>")
        } else {
            format!("{name}<Int>")
        };
        let plural = if required == 1 { "" } else { "s" };
        self.diags.push(Diagnostic::error(
            span.clone(),
            format!("`{name}` takes {required} type argument{plural}."),
            format!("Write every type argument, for example `{example}`."),
            format!("Without all {required} type argument{plural}, `{name}` does not say what it holds, so its values cannot be checked or laid out in memory."),
        ));
    }

    fn ast_type_to_type(&mut self, ast_ty: &AstType) -> Type {
        // True only for the whole type of a parameter or return value (`fixed_lengths`).
        let at_signature_top = std::mem::take(&mut self.signature_top_pending);
        match ast_ty {
            AstType::Nothing => Type::Nothing,
            AstType::Int => Type::Int,
            AstType::Float => Type::Float,
            AstType::Number { precision } => Type::Number {
                precision: *precision,
            },
            AstType::Bool => Type::Bool,
            AstType::Error => Type::Error,
            AstType::Named(n, _) if n == "String" => Type::String,
            // Type param names resolve to TypeParam when inside a generic context.
            AstType::Named(n, _) if self.type_param_scope.contains_key(n) => {
                Type::TypeParam { name: n.clone() }
            }
            // M6: union type aliases resolve to the full union type.
            AstType::Named(n, _) if self.union_aliases.contains_key(n) => {
                self.union_aliases[n].clone()
            }
            // M6: options type names resolve to Type::Options.
            AstType::Named(n, _) if self.options_table.contains(n) => {
                self.referenced_names.insert(n.clone());
                Type::Options { name: n.clone() }
            }
            AstType::Named(n, _) if self.shape_table.contains(n) => {
                self.referenced_names.insert(n.clone());
                Type::Shape { name: n.clone() }
            }
            // M7 P3c: built-in compiler-synthesized types — always recognized.
            AstType::Named(n, _) if matches!(n.as_str(), "Frame" | "SourceLoc") => {
                Type::Shape { name: n.clone() }
            }
            // M7 P3c: first-class range type — `range` as a type annotation.
            AstType::Named(n, _) if n == "Range" => Type::Range {
                element: Box::new(Type::Int),
                end_inclusive: false,
            },
            AstType::Named(n, span)
                if matches!(
                    n.as_str(),
                    "Array" | "Fixed" | "Maybe" | "Map" | "MapEntry" | "Channel"
                ) =>
            {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`{n}` requires type argument(s)."),
                    format!("Write `{n}<T>` — for example, `Map<String, Int>` or `Array<Int>`.", n = n),
                    format!("`{n}` is a built-in generic type. It must have the required type arguments.", n = n),
                ));
                Type::Error
            }
            AstType::Named(n, _) if self.generic_shape_table.contains(n) => {
                // Bare generic shape name without type args — invalid in non-generic context.
                Type::Error
            }
            AstType::Named(n, span) => {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`{n}` is not a known type."),
                    format!("Use a built-in (`Int`, `Float`, `Number`, `Boolean`, `String`) or declare `shape {n} {{ ... }}` in this file, or import it from another file."),
                    format!("`{n}` is not declared or imported. If it's defined in another file, add `import {{ {n} }} from \\`path/to/file\\`` at the top."),
                ).with_kind(ynz_diagnostics::DiagnosticKind::NotDefined));
                Type::Error
            }
            // A length is only meaningful as the second argument of `fixed<T, N>`, which the
            // `fixed` arm below reads; anywhere else it is not a type.
            AstType::Length { .. } => Type::Error,
            AstType::Range { .. } => Type::Error,
            AstType::SelfType { span } => match &self.current_shape {
                Some(name) => Type::Shape { name: name.clone() },
                None => {
                    self.diags.push(Diagnostic::error(
                            span.clone(),
                            "`Self` can only be used inside a function that operates on a shape.",
                            "Use the concrete shape name instead, e.g. `Player`.",
                            "`Self` refers to the type of the enclosing shape — it only makes sense inside functions with a `self` receiver parameter.",
                        ));
                    Type::Error
                }
            },
            AstType::Dynamic { contract, span } => {
                if self.shape_table.contains(contract) {
                    // Record the contract name as referenced so an import used exclusively
                    // in `dynamic Contract` type position is not flagged as unused.
                    self.referenced_names.insert(contract.clone());
                    Type::Dynamic {
                        contract: contract.clone(),
                    }
                } else {
                    self.diags.push(Diagnostic::error(
                        span.clone(),
                        format!("`{contract}` is not a known shape — cannot use it as a `dynamic` contract."),
                        format!("Declare `shape {contract} {{ ... }}` with bare method signatures first."),
                        "`dynamic Foo` requires `Foo` to be a contract shape with bare method signature declarations.",
                    ));
                    Type::Error
                }
            }
            AstType::TypeParam { name, .. } => {
                if self.type_param_scope.contains_key(name) {
                    Type::TypeParam { name: name.clone() }
                } else {
                    Type::Error
                }
            }
            AstType::Generic {
                name,
                args,
                name_span,
                span,
            } => {
                // `Fixed<T>` and `Fixed<T, N>` are read by one function (`fixed_length`), which
                // also says where a length may be written.
                if name == "Fixed" {
                    return self.resolve_written_fixed(ast_ty, args, span, at_signature_top);
                }
                if args
                    .iter()
                    .any(|argument| matches!(argument, AstType::Length { .. }))
                {
                    self.report_length_on_other_generic(ast_ty, name, args, span);
                }
                let resolved_args: Vec<Type> = args
                    .iter()
                    .filter(|argument| !matches!(argument, AstType::Length { .. }))
                    .map(|argument| self.ast_type_to_type(argument))
                    .collect();
                // The arms below fill a missing argument with `Error`. Report it here: callers
                // skip their checks on a type holding an `Error` as already reported (`channel`
                // reports its own count).
                let required_args = match name.as_str() {
                    "Array" | "Fixed" => 1,
                    "Map" | "MapEntry" => 2,
                    _ => 0,
                };
                if resolved_args.len() < required_args {
                    self.report_missing_type_arguments(name, required_args, span);
                }
                match name.as_str() {
                    "Array" => {
                        let elem = resolved_args.into_iter().next().unwrap_or(Type::Error);
                        Type::BuiltinArray {
                            elem: Box::new(elem),
                        }
                    }
                    "Map" => {
                        let mut args = resolved_args.into_iter();
                        let key = args.next().unwrap_or(Type::Error);
                        let val = args.next().unwrap_or(Type::Error);
                        self.check_map_key_type(&key, span);
                        Type::BuiltinMap {
                            key: Box::new(key),
                            val: Box::new(val),
                        }
                    }
                    "MapEntry" => {
                        let mut args = resolved_args.into_iter();
                        let key = args.next().unwrap_or(Type::Error);
                        let val = args.next().unwrap_or(Type::Error);
                        Type::MapEntry {
                            key: Box::new(key),
                            val: Box::new(val),
                        }
                    }
                    // v0.3-M4: `channel<T>` type annotation. One type argument (the element
                    // type). Construction (`channel<T>()` / `channel<T>(N)`) is a separate path
                    // handled in `check_channel_construction` (call position, not type position).
                    "Channel" => {
                        if resolved_args.len() != 1 {
                            self.diags.push(Diagnostic::error(
                                span.clone(),
                                "`Channel<T>` takes exactly one type argument — the element type.",
                                "Write `Channel<Int>` — for example, `Channel<Int>` or `Channel<Order>`.",
                                "A `Channel<T>` carries values of a single element type `T` between tasks.",
                            ));
                        }
                        let elem = resolved_args.into_iter().next().unwrap_or(Type::Error);
                        Type::BuiltinChannel {
                            elem: Box::new(elem),
                        }
                    }
                    _ => {
                        if self.generic_shape_table.contains(name) {
                            // Record the generic shape name as referenced so an import
                            // used exclusively in `Container<T>` type position is not
                            // flagged as unused.
                            self.referenced_names.insert(name.clone());
                            Type::Generic {
                                name: name.clone(),
                                args: resolved_args,
                            }
                        } else {
                            self.report_non_generic_type_name(name, name_span);
                            Type::Error
                        }
                    }
                }
            }
            AstType::Maybe { inner, .. } => {
                let inner_ty = self.ast_type_to_type(inner);
                Type::Maybe {
                    inner: Box::new(inner_ty),
                }
            }
            // M6: Union types — resolve each variant and return Type::Union.
            AstType::Union { variants, .. } => {
                let resolved: Vec<Type> =
                    variants.iter().map(|v| self.ast_type_to_type(v)).collect();
                // `T | none` is rewritten to `maybe<T>` per design/narrowing.md.
                if resolved.len() == 2 {
                    let none_idx = resolved.iter().position(|t| *t == Type::Error); // none resolves oddly
                    let _ = none_idx; // For now, leave `T | none` as Union; P3b note
                }
                // Single-variant union: typeck error (degenerate form).
                if resolved.len() < 2 {
                    Type::Error
                } else {
                    Type::Union { variants: resolved }
                }
            }
            // M7 P3a: `-> T errors` — resolve to ErrorsCapable wrapping the inner type.
            AstType::ErrorCapable { inner, .. } => {
                let inner_ty = self.ast_type_to_type(inner);
                Type::ErrorsCapable {
                    inner: Box::new(inner_ty),
                }
            }
            // M8 P4: `sensitive T` — resolve to Sensitive wrapping the inner type.
            AstType::Sensitive(inner) => {
                let inner_ty = self.ast_type_to_type(inner);
                // Only string is allowed as the inner type in v0.1. Other types
                // will produce type-mismatch errors downstream; no extra diagnostic needed.
                Type::Sensitive {
                    inner: Box::new(inner_ty),
                }
            }
            // AnonShape: hoisted to a synthetic named shape by collect_shapes.
            // Resolve to the same canonical name so the checker sees Type::Shape.
            AstType::AnonShape { fields, .. } => Type::Shape {
                name: crate::shapes::canonical_anon_name(fields),
            },
        }
    }

    /// Refuse every map key in a shape declaration's written type (a field, or a union alias's
    /// variants) that `check_map_key_type` refuses. The check pass never resolves a shape's types
    /// through `ast_type_to_type`, so without this walk a `map<sensitive string, V>` field
    /// compiled, and reached codegen as a "compiler bug" once used.
    ///
    /// Time: O(n)  Space: O(depth)  where n = nodes in the AST type tree
    fn check_map_keys_in_ast_type(&mut self, ast_ty: &AstType) {
        match ast_ty {
            AstType::Generic {
                name, args, span, ..
            } => {
                if name == "Map" {
                    if let Some(key_ast) = args.first() {
                        // A shape's type parameter resolves to `Error` here and is skipped by
                        // `check_map_key_type`. Nothing checks a `K` where an instance binds it
                        // either: `shape Box<K> { m: map<K, int> }` lets `Box<sensitive string>`
                        // compile as a field or parameter type. No program can build such a
                        // value: a generic shape literal is refused, and a generic function that
                        // builds the map reaches codegen's loud internal error (parked).
                        let key = self.shape_table.resolve_ast_type(key_ast);
                        self.check_map_key_type(&key, span);
                    }
                }
                for arg in args {
                    self.check_map_keys_in_ast_type(arg);
                }
            }
            AstType::Maybe { inner, .. }
            | AstType::ErrorCapable { inner, .. }
            | AstType::Sensitive(inner) => self.check_map_keys_in_ast_type(inner),
            AstType::Union { variants, .. } => {
                for variant in variants {
                    self.check_map_keys_in_ast_type(variant);
                }
            }
            AstType::AnonShape { fields, .. } => {
                for field in fields {
                    self.check_map_keys_in_ast_type(&field.ty);
                }
            }
            AstType::Nothing
            | AstType::Int
            | AstType::Float
            | AstType::Number { .. }
            | AstType::Bool
            | AstType::Length { .. }
            | AstType::Error
            | AstType::Range { .. }
            | AstType::SelfType { .. }
            | AstType::Named(..)
            | AstType::TypeParam { .. }
            | AstType::Dynamic { .. } => {}
        }
    }

    /// Walk an `AstType` tree and record every referenced user-defined name
    /// (shape, options, generic shape) in `self.referenced_names`.
    ///
    /// This is the non-diagnostic-emitting companion to `ast_type_to_type`. It
    /// exists so the unused-import pass can see names used only in type-annotation
    /// positions (shape fields, const type annotations, generic type arguments)
    /// without triggering spurious "T is not a known type" diagnostics for bare
    /// type-parameter names inside generic shapes.
    ///
    /// `type_params` is the set of type-parameter names in the enclosing generic
    /// context (e.g. `{"T", "U"}` for `shape Box<T, U>`). Names in this set are
    /// skipped — they are local placeholders, not imported symbols.
    ///
    /// Time: O(n)  Space: O(n)  where n = nodes in the AST type tree (recursion
    /// depth bounds the stack; generic args recurse).
    fn collect_referenced_names_in_ast_type(
        &mut self,
        ast_ty: &AstType,
        type_params: &HashSet<String>,
    ) {
        match ast_ty {
            // Primitives and keywords carry no user-defined symbol references.
            AstType::Nothing
            | AstType::Int
            | AstType::Float
            | AstType::Number { .. }
            | AstType::Bool
            | AstType::Length { .. }
            | AstType::Error
            | AstType::Range { .. }
            | AstType::SelfType { .. } => {}

            AstType::Named(n, _) => {
                // Skip bare type-parameter names — they are not imported symbols.
                if type_params.contains(n.as_str()) {
                    return;
                }
                if self.options_table.contains(n)
                    || self.shape_table.contains(n)
                    || self.union_aliases.contains_key(n)
                    || self.generic_shape_table.contains(n)
                {
                    self.referenced_names.insert(n.clone());
                }
            }

            // TypeParam is a resolved placeholder — the name is the param itself,
            // not an imported symbol, so there is nothing to record here.
            AstType::TypeParam { .. } => {}

            AstType::Dynamic { contract, .. } => {
                if self.shape_table.contains(contract) {
                    self.referenced_names.insert(contract.clone());
                }
            }

            AstType::Generic { name, args, .. } => {
                if self.generic_shape_table.contains(name) {
                    self.referenced_names.insert(name.clone());
                }
                for arg in args {
                    self.collect_referenced_names_in_ast_type(arg, type_params);
                }
            }

            AstType::Maybe { inner, .. } => {
                self.collect_referenced_names_in_ast_type(inner, type_params);
            }

            AstType::Union { variants, .. } => {
                for v in variants {
                    self.collect_referenced_names_in_ast_type(v, type_params);
                }
            }

            AstType::ErrorCapable { inner, .. } => {
                self.collect_referenced_names_in_ast_type(inner, type_params);
            }

            AstType::Sensitive(inner) => {
                self.collect_referenced_names_in_ast_type(inner, type_params);
            }

            AstType::AnonShape { fields, .. } => {
                for f in fields {
                    self.collect_referenced_names_in_ast_type(&f.ty, type_params);
                }
            }
        }
    }

    /// Walk an `Expr` tree and record every identifier that names a user-defined
    /// symbol (shape, options type, or any known function/binding) in
    /// `self.referenced_names`.
    ///
    /// This is the non-diagnostic-emitting companion to `infer_expr`. It exists
    /// so the unused-import pass can track names referenced in module-level const
    /// initializers without triggering type-checking diagnostics (which is
    /// `infer_expr`'s job and runs only inside function bodies or generic bodies).
    ///
    /// The walk mirrors `symbol_lookup::collect_use_sites_in_expr` in structure —
    /// full traversal, no leaves skipped — but instead of checking canonical
    /// resolution it simply inserts every `Ident` name that belongs to a known
    /// imported symbol table. For the module-level const case the universe of
    /// "imported names" is the union of shape_table, options_table, sig_table,
    /// generic_shape_table, and generic_fn_table; any ident in any of those is
    /// a candidate referenced name.
    ///
    /// Time: O(n)  Space: O(n)  where n = nodes in the expression tree (recursion
    /// depth bounds the stack).
    fn collect_referenced_names_in_expr(&mut self, expr: &Expr) {
        match expr {
            Expr::Ident(n, _) => {
                // An identifier in expression position references an imported
                // name when it is a known shape, options type, or function.
                // sig_table covers user-defined functions (including imported ones).
                if self.shape_table.contains(n)
                    || self.options_table.contains(n)
                    || self.sig_table.fns.contains_key(n)
                    || self.generic_shape_table.contains(n)
                    || self.generic_fn_table.fns.contains_key(n)
                {
                    self.referenced_names.insert(n.clone());
                }
            }
            Expr::Call(call) => {
                self.collect_referenced_names_in_expr(&call.callee);
                for arg in &call.args {
                    self.collect_referenced_names_in_expr(arg);
                }
            }
            Expr::MethodCall { receiver, args, .. } => {
                self.collect_referenced_names_in_expr(receiver);
                for arg in args {
                    self.collect_referenced_names_in_expr(arg);
                }
            }
            Expr::FieldAccess { receiver, .. } => {
                self.collect_referenced_names_in_expr(receiver);
            }
            Expr::BinOp { lhs, rhs, .. } => {
                self.collect_referenced_names_in_expr(lhs);
                self.collect_referenced_names_in_expr(rhs);
            }
            Expr::UnaryOp { operand, .. } => {
                self.collect_referenced_names_in_expr(operand);
            }
            Expr::StructLit { fields, .. } => {
                for f in fields {
                    self.collect_referenced_names_in_expr(&f.value);
                }
            }
            Expr::PostfixOp { receiver, .. } => {
                self.collect_referenced_names_in_expr(receiver);
            }
            Expr::IndexAccess {
                receiver, index, ..
            } => {
                self.collect_referenced_names_in_expr(receiver);
                self.collect_referenced_names_in_expr(index);
            }
            Expr::ArrayLit { elements, .. } => {
                for e in elements {
                    self.collect_referenced_names_in_expr(e);
                }
            }
            Expr::MapLit { entries, .. } => {
                for (k, v) in entries {
                    self.collect_referenced_names_in_expr(k);
                    self.collect_referenced_names_in_expr(v);
                }
            }
            Expr::Is { expr, .. } => {
                self.collect_referenced_names_in_expr(expr);
            }
            Expr::InterpolatedString(parts, _) => {
                for part in parts {
                    if let ynz_ast::nodes::StringPart::Expr(e, _) = part {
                        self.collect_referenced_names_in_expr(e);
                    }
                }
            }
            Expr::Wait(inner, _) | Expr::Background(inner, _) => {
                self.collect_referenced_names_in_expr(inner);
            }
            // Leaves that carry no sub-expressions referencing imported names.
            Expr::StringLit(..)
            | Expr::IntLit(..)
            | Expr::NumberLit(..)
            | Expr::BoolLit(..)
            | Expr::NoneLit { .. }
            | Expr::SelfValue { .. }
            | Expr::Error(..) => {}
        }
    }

    fn emit_binop_mismatch(&mut self, op: &BinOpKind, lhs: &Type, rhs: &Type, span: &SourceSpan) {
        let what = format!(
            "`{}` cannot be used with `{}` and `{}`.",
            binop_display(op),
            type_name(lhs),
            type_name(rhs)
        );
        let what_instead = suggest_conversion(lhs, rhs);
        self.diags.push(Diagnostic::error(
            span.clone(),
            what,
            what_instead,
            "Yinz does not convert between types automatically. Both sides of an expression must have the same type.",
        ));
    }

    // ── M4 P3b: inheritance + follows contract verification ──────────────────

    /// Verify every `shape X follows Y` declaration.
    ///
    /// For each contract sig `method(self, params...) -> Ret` in Y, there must be
    /// a standalone function `method` in `sig_table` whose first param is
    /// `Type::Shape { name: X }` and whose return type matches.
    fn check_follows_contracts(&mut self) {
        // Collect (shape_name, follows_list) to avoid borrow conflicts.
        let follows_list: Vec<(String, Vec<String>, Vec<crate::shapes::ContractSigDef>)> = self
            .shape_table
            .shapes
            .iter()
            .filter(|(_, def)| !def.follows.is_empty())
            .map(|(name, def)| (name.clone(), def.follows.clone(), def.contract_sigs.clone()))
            .collect();

        for (shape_name, contracts, _own_sigs) in &follows_list {
            let shape_ty = Type::Shape {
                name: shape_name.clone(),
            };
            // Record all `follows` contract names as referenced. An import used
            // only as `shape X follows ImportedContract` would otherwise go unseen
            // by the check pass (shapes are pre-resolved in shapes.rs before
            // referenced_names exists). This is the single chokepoint for follows
            // because check_follows_contracts already iterates every shape that
            // has at least one follows contract. The extends case is handled in
            // the ShapeDecl arm of check_module, which sees ALL shape decls.
            for contract_name in contracts.iter() {
                self.referenced_names.insert(contract_name.clone());
            }
            for contract_name in contracts {
                let Some(contract_def) = self.shape_table.get(contract_name) else {
                    continue; // already errored in collect_shapes
                };
                let contract_sigs = contract_def.contract_sigs.clone();
                let shape_def_span = self
                    .shape_table
                    .get(shape_name)
                    .map(|s| s.defined_at.clone())
                    .unwrap_or_else(|| SourceSpan::new("", 0, 0));

                for sig in &contract_sigs {
                    match self.sig_table.fns.get(&sig.name) {
                        None => {
                            self.diags.push(Diagnostic::error(
                                shape_def_span.clone(),
                                format!("`{shape_name}` follows `{contract_name}` but is missing function `{}`.", sig.name),
                                format!("Add `function {}(share self: {shape_name}) -> ...` to this file.", sig.name),
                                format!("`{contract_name}` requires a function named `{}` — define it as a standalone function whose first parameter is `self: {shape_name}`.", sig.name),
                            ));
                        }
                        Some(fn_sig) => {
                            // Check first param matches the implementing shape.
                            match fn_sig.params.first() {
                                Some((_, first_ty)) if *first_ty == shape_ty => {
                                    // v0.3-M8 Phase 4: ownership PARITY between the contract
                                    // and its implementer — the dispatch site trusts the
                                    // contract's declared modifiers, so an implementer that
                                    // takes `give` where the contract is bare (or the
                                    // reverse) would make the vtable promise one thing and
                                    // the body do another. Non-receiver positions match
                                    // exactly; the receiver: an explicit contract modifier
                                    // must match exactly, and a bare contract receiver is
                                    // never a give position (the parser folds a bare `self`
                                    // into `receiver: None`, the same value as "no self", so
                                    // the safety-relevant half is what can be checked there).
                                    let impl_recv =
                                        fn_sig.param_ownerships.first().cloned().flatten();
                                    let recv_mismatch = match &sig.receiver {
                                        Some(k) => {
                                            impl_recv.as_ref() != Some(&receiver_kind_modifier(k))
                                        }
                                        None => impl_recv == Some(OwnershipModifier::Give),
                                    };
                                    let params_mismatch = fn_sig
                                        .param_ownerships
                                        .iter()
                                        .skip(1)
                                        .zip(sig.param_ownerships.iter())
                                        .any(|(i, c)| i != c);
                                    if recv_mismatch || params_mismatch {
                                        self.diags.push(Diagnostic::error(
                                            shape_def_span.clone(),
                                            format!("Function `{}` for `{shape_name}` does not use the same ownership words as `{contract_name}` declares for `{}`.", sig.name, sig.name),
                                            format!("Write `{}`'s parameters with exactly the `share`/`lend`/`give` words the contract uses — a bare position in the contract stays bare in the function.", sig.name),
                                            "A value called through the contract is handed over the way the contract says: only a `give` position in the contract makes the caller give the value up. If the function took ownership where the contract does not say so, the caller would keep using a value the function had already freed.",
                                        ));
                                    }
                                    // Return type must match.
                                    if fn_sig.ret != sig.ret_ty
                                        && fn_sig.ret != Type::Error
                                        && sig.ret_ty != Type::Error
                                    {
                                        self.diags.push(Diagnostic::error(
                                            shape_def_span.clone(),
                                            format!("Function `{}` for `{shape_name}` returns `{}`, but `{contract_name}` requires `{}`.", sig.name, type_name(&fn_sig.ret), type_name(&sig.ret_ty)),
                                            format!("Change the return type to `{}` to satisfy `{contract_name}`.", type_name(&sig.ret_ty)),
                                            "Functions that satisfy a contract must return exactly the type the contract declares.",
                                        ));
                                    }
                                }
                                Some((_, first_ty)) => {
                                    self.diags.push(Diagnostic::error(
                                        shape_def_span.clone(),
                                        format!("Function `{}` cannot satisfy `{contract_name}` for `{shape_name}` — its first parameter is `{}`, not `{shape_name}`.", sig.name, type_name(first_ty)),
                                        format!("Change the first parameter to `share self: {shape_name}`."),
                                        "Contract satisfaction requires the function's first parameter to be the implementing shape.",
                                    ));
                                }
                                None => {
                                    self.diags.push(Diagnostic::error(
                                        shape_def_span.clone(),
                                        format!("Function `{}` has no parameters but `{contract_name}` requires a `self: {shape_name}` receiver.", sig.name),
                                        format!("Add `share self: {shape_name}` as the first parameter."),
                                        "Contract functions must have the implementing shape as their first parameter.",
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ── M4 P3a: shape type-checking ──────────────────────────────────────────

    /// Infer the type of a field access `receiver.field`.
    fn infer_field_access(
        &mut self,
        receiver: &Expr,
        field: &str,
        field_span: &SourceSpan,
    ) -> Type {
        let receiver_ty = self.infer_expr(receiver, None);
        // `resolve_ident`'s auto-propagation may already have stripped ErrorsCapable → inner
        // on this exact read (inside an `errors` function, on the binding's first use — see
        // `EC_MEMBER_NAMES`'s doc comment). Restore it before dispatch, exactly as the
        // `Expr::MethodCall` arm does for `.failed()`/`.or()`.
        let receiver_ty = self.restore_ec_receiver_ty(receiver, receiver_ty, field);

        // M7 P3a: errors-capable value property access (message, suggestions, trace, source).
        // These are dot-property accesses (no parens) per the Yinz dot-postfix rule.
        if let Type::ErrorsCapable { inner } = &receiver_ty {
            let inner = inner.as_ref().clone();
            // v0.3-M8 Phase 4 fix round 3: REF-errors.md:171-175 — these four fields require
            // a `.failed()` check first. Gate before returning a type so a not-yet-checked
            // read is a compile error, not a silently-typed `string`/`array`/etc.
            if self.check_errors_field_needs_failed_check(Some(receiver), field, field_span) {
                return Type::Error;
            }
            // v0.3 concurrency hardening Phase 3 (FRAGO 002 singleton S1): refuse a checked
            // read of a field with no real codegen lowering, at compile time — see
            // `check_errors_field_is_lowered`'s doc comment.
            if self.check_errors_field_is_lowered(field, field_span) {
                return Type::Error;
            }
            return match field {
                "message" => Type::String,
                "suggestions" => Type::BuiltinArray {
                    elem: Box::new(Type::String),
                },
                "trace" => Type::BuiltinArray {
                    elem: Box::new(Type::Shape {
                        name: "Frame".into(),
                    }),
                },
                "source" => Type::Shape {
                    name: "SourceLoc".into(),
                },
                other => {
                    // Not an error-property — check if it's a field on the inner type.
                    // Recurse by pretending the receiver has the inner type.
                    let _ = inner;
                    self.diags.push(Diagnostic::error(
                        field_span.clone(),
                        format!("An `errors`-capable value does not have a field called `{other}`."),
                        "Available properties: message, suggestions, trace, source. Call `.failed()` first to check, or `.or(default)` for a fallback.",
                        "An `errors`-capable value is the output of a call that can fail. Check `.failed()` first, then access the success value directly.",
                    ));
                    Type::Error
                }
            };
        }

        // M5 P3c: `MapEntry<K,V>.key` / `.value` field access.
        if let Type::MapEntry { key, val } = &receiver_ty {
            return match field {
                "key" => key.as_ref().clone(),
                "value" => val.as_ref().clone(),
                other => {
                    self.diags.push(Diagnostic::error(
                        field_span.clone(),
                        format!("`MapEntry` does not have a field called `{other}`."),
                        "Use `.key` to get the key and `.value` to get the value.",
                        "`MapEntry<K, V>` has exactly two fields: `key: K` and `value: V`.",
                    ));
                    Type::Error
                }
            };
        }

        // M5 P3c: dot access on map — emit "use bracket syntax" error.
        if let Type::BuiltinMap { key, val } = &receiver_ty {
            self.diags.push(Diagnostic::error(
                field_span.clone(),
                format!("Cannot use `.{field}` to look up a map key."),
                format!("Map keys are runtime values — use `m[\"{field}\"]` to look up a key. For checking existence, use `m.has(\"{field}\")`.",),
                "Dot access is for shape fields with compile-time-known names. Map keys are dynamic — use bracket syntax.",
            ));
            let _ = (key, val);
            return Type::Error;
        }

        // M5 P3b: `maybe<T>.value` — flow-sensitive field access.
        if let Type::Maybe { inner } = &receiver_ty {
            if field == "value" {
                let inner = inner.as_ref().clone();
                // Check if the binding is known-non-none from a prior .exists() check.
                let is_safe = if let Expr::Ident(name, _) = receiver {
                    self.maybe_non_none.contains(name.as_str())
                } else {
                    false
                };
                if !is_safe {
                    self.diags.push(Diagnostic::error(
                        field_span.clone(),
                        "`Maybe.value` requires you to first check `m.exists()`.",
                        "Add a check: `if (m.exists()) { print(m.value) }`. Or use a default: `m.or(0)`.",
                        "The compiler cannot prove this `Maybe` has a value here. `.value` without a prior `.exists()` check is a compile error.",
                    ));
                    return Type::Error;
                }
                return inner;
            } else {
                self.diags.push(Diagnostic::error(
                    field_span.clone(),
                    format!("`Maybe<{}>` does not have a field called `{field}`.", type_name(inner.as_ref())),
                    "Use `.value` to get the value (after `.exists()` check), `.exists()` to check, or `.or(default)` for a safe fallback.",
                    "`Maybe<T>` only has the virtual field `.value` (requires prior `.exists()` guard) and the methods `.exists()` and `.or()`.",
                ));
                return Type::Error;
            }
        }

        // Generic shape field access: `p.first` where `p: Pair<int, string>`.
        if let Type::Generic { name, args } = &receiver_ty {
            let name = name.clone();
            let args = args.clone();
            if let Some(generic_def) = self.generic_shape_table.get(&name) {
                let subst = generic_def.make_substitution(&args);
                return match generic_def.field_type(field, &subst) {
                    Some(ty) => ty,
                    None => {
                        let available = generic_def.field_names();
                        self.emit_unknown_field_error(
                            &name,
                            field,
                            &available,
                            field_span.clone(),
                            false,
                        );
                        Type::Error
                    }
                };
            }
        }

        // Dynamic dispatch: treat the contract shape as the lookup target.
        let shape_name = match &receiver_ty {
            Type::Shape { name } => name.clone(),
            Type::Dynamic { contract } => contract.clone(),
            Type::Error => return Type::Error,
            other => {
                self.diags.push(Diagnostic::error(
                    field_span.clone(),
                    format!("`{}` values do not have fields.", type_name(other)),
                    "Field access is only available on shape values.",
                    "Shapes are the only Yinz types with named fields. Primitive types like `Int` and `String` use methods instead.",
                ));
                return Type::Error;
            }
        };
        let shape_name = shape_name.clone();

        // M7 P3c: built-in compiler-synthesized shapes — Frame and SourceLoc.
        // These are never user-declared in source; their fields are hardcoded here.
        if shape_name == "Frame" {
            return match field {
                "file" => Type::String,
                "line" => Type::Maybe {
                    inner: Box::new(Type::Int),
                },
                "function" => Type::String,
                other => {
                    self.diags.push(Diagnostic::error(
                        field_span.clone(),
                        format!("`Frame` does not have a field called `{other}`."),
                        "Frame has three fields: `file: String`, `line: Maybe<Int>`, `function: String`.",
                        "`Frame` is a compiler-synthesized shape that represents one stack frame in an error trace.",
                    ));
                    Type::Error
                }
            };
        }
        if shape_name == "SourceLoc" {
            return match field {
                "file" => Type::String,
                "line" => Type::Maybe {
                    inner: Box::new(Type::Int),
                },
                other => {
                    self.diags.push(Diagnostic::error(
                        field_span.clone(),
                        format!("`SourceLoc` does not have a field called `{other}`."),
                        "SourceLoc has two fields: `file: String`, `line: Maybe<Int>`.",
                        "`SourceLoc` is a compiler-synthesized shape that records the source position of an error.",
                    ));
                    Type::Error
                }
            };
        }

        let Some(shape_def) = self.shape_table.get(&shape_name) else {
            return Type::Error; // shape not in table — already errored at pre-pass
        };
        let Some(field_def) = shape_def.field(field) else {
            let available: Vec<&str> = shape_def.fields.iter().map(|f| f.name.as_str()).collect();
            self.emit_unknown_field_error(
                &shape_name,
                field,
                &available,
                field_span.clone(),
                false,
            );
            return Type::Error;
        };
        // Hidden field visibility: only accessible inside the declaring shape's functions.
        if field_def.is_hidden {
            let inside_shape = self.current_shape.as_deref() == Some(&shape_name);
            if !inside_shape {
                self.diags.push(Diagnostic::error(
                    field_span.clone(),
                    format!("`{field}` is a hidden field of `{shape_name}` and cannot be read here."),
                    format!("Move this access inside a function whose first parameter is `self: {shape_name}`."),
                    "Hidden fields are only accessible to functions that explicitly operate on that shape — they cannot be read by outside code.",
                ));
                return Type::Error;
            }
        }
        field_def.ty.clone()
    }

    /// Emit a "shape X does not have a field called Y" diagnostic.
    ///
    /// Shared by field access on concrete/generic shapes and struct-literal unknown-field
    /// checks.  The `why` wording differs slightly between access (reading a field that
    /// doesn't exist) and literal construction (writing a field that doesn't exist).
    fn emit_unknown_field_error(
        &mut self,
        shape_name: &str,
        field: &str,
        available: &[&str],
        span: SourceSpan,
        is_struct_literal: bool,
    ) {
        let display_name = if shape_name.starts_with("__anon__") {
            type_name(&Type::Shape {
                name: shape_name.to_string(),
            })
        } else {
            shape_name.to_string()
        };
        let suggestion = find_closest_name(field, available);
        let what_instead = match suggestion {
            Some(close) => format!("Did you mean `{close}`?"),
            None => format!(
                "`{display_name}` has these fields: {}",
                available.join(", ")
            ),
        };
        let why = if is_struct_literal {
            "Shape values can only set fields declared on the shape."
        } else {
            "Field names must match exactly what was declared in the `shape` body."
        };
        self.diags.push(Diagnostic::error(
            span,
            format!("`{display_name}` does not have a field called `{field}`."),
            what_instead,
            why,
        ));
    }

    /// Type-check a struct literal `{ name: "x", health: 100 }` against the hint type.
    fn check_struct_lit(
        &mut self,
        fields: &[StructLitField],
        hint: Option<&Type>,
        span: &SourceSpan,
    ) -> Type {
        // When the hint is a map (or a union containing a map), accept identifier-key syntax.
        // `{ name: value }` works the same as `{ "name": value }` when the type context says map.
        // Quoted keys remain valid too; this just removes the friction of requiring them.
        let map_hint = match hint {
            Some(Type::BuiltinMap { key, val }) => Some((key, val)),
            Some(Type::Union { variants }) => variants.iter().find_map(|v| {
                if let Type::BuiltinMap { key, val } = v {
                    Some((key, val))
                } else {
                    None
                }
            }),
            _ => None,
        };
        if let Some((key, val)) = map_hint {
            let val = val.as_ref().clone();
            for f in fields {
                let actual = self.infer_expr(&f.value, Some(&val));
                // Int literal as a `number` map value through the identifier-key
                // struct-lit form — the hinted infer silently types it `number`
                // and ICEs at codegen (Future-Req #14, shared gate).
                if self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: "map",
                        noun: "value",
                    },
                    &val,
                    &f.value,
                ) {
                    continue;
                }
                if actual != Type::Error && val != Type::Error && actual != val {
                    self.diags.push(Diagnostic::error(
                        f.value.span().clone(),
                        format!(
                            "Map value for key `{}` is `{}`, but this map holds `{}`.",
                            f.name,
                            type_name(&actual),
                            type_name(&val)
                        ),
                        format!("Pass a `{}` value.", type_name(&val)),
                        "All values in a map must be the same type.",
                    ));
                }
            }
            return Type::BuiltinMap {
                key: key.clone(),
                val: Box::new(val),
            };
        }

        let shape_name = match hint {
            Some(Type::Shape { name }) => name.clone(),
            // `let x: array<Symbol> = { ... }` — they wrote a shape value where an array goes.
            // Specific suggestion: wrap in brackets.
            Some(Type::BuiltinArray { elem }) => {
                let elem_name = type_name(elem);
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`{{ ... }}` creates a single `{elem_name}` value, not an `Array<{elem_name}>`."),
                    "Put it inside `[...]` to make an array: `[{ ... }]`",
                    format!("`{{ ... }}` creates one value. `[...]` creates a collection. \
                             Use `Array<{elem_name}>` when you need multiple values."),
                ));
                for f in fields {
                    self.infer_expr(&f.value, None);
                }
                return Type::Error;
            }
            Some(Type::BuiltinFixed { elem, .. }) => {
                let elem_name = type_name(elem);
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`{{ ... }}` creates a single `{elem_name}` value, not a `Fixed<{elem_name}>`."),
                    "Put it inside `[...]` to make a fixed array: `[{ ... }]`",
                    "`{ ... }` creates one value. `[...]` creates a collection.",
                ));
                for f in fields {
                    self.infer_expr(&f.value, None);
                }
                return Type::Error;
            }
            Some(other) if *other != Type::Error => {
                let what_instead = match other {
                    Type::BuiltinMap { .. } =>
                        "For a map literal, use quoted string keys: `{ \"key\": value, \"key2\": value2 }`".to_string(),
                    Type::Union { .. } =>
                        "Check the union type — if one variant is a `shape`, annotate with its name; if it's a `Map`, use quoted string keys.".to_string(),
                    _ =>
                        "Annotate the binding with a `shape` name: `let p: Player = { ... }`".to_string(),
                };
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!(
                        "A shape value `{{ ... }}` cannot produce a `{}` value.",
                        type_name(other)
                    ),
                    what_instead,
                    "Shape values use identifier field names (`name: value`). Map literals use quoted string keys (`\"name\": value`).",
                ));
                for f in fields {
                    self.infer_expr(&f.value, None);
                }
                return Type::Error;
            }
            Some(Type::Error) => {
                // Hint is Type::Error — an upstream diagnostic already explained the problem.
                // Don't cascade with a confusing "needs a type annotation" message.
                for f in fields {
                    self.infer_expr(&f.value, None);
                }
                return Type::Error;
            }
            _ => {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    "This shape value needs a type annotation — the compiler needs to know which `shape` to create.",
                    "Add a type annotation: `let p: Player = { ... }`",
                    "Shape values are anonymous — the `shape` type comes from the annotation on the left. Without it, the compiler cannot check field names or types.",
                ));
                for f in fields {
                    self.infer_expr(&f.value, None);
                }
                return Type::Error;
            }
        };

        let Some(shape_def) = self.shape_table.get(&shape_name) else {
            for f in fields {
                self.infer_expr(&f.value, None);
            }
            return Type::Error;
        };

        let display_name = if shape_name.starts_with("__anon__") {
            type_name(&Type::Shape {
                name: shape_name.clone(),
            })
        } else {
            shape_name.clone()
        };

        // base shapes cannot be instantiated
        if shape_def.is_base {
            self.diags.push(Diagnostic::error(
                span.clone(),
                format!("`{display_name}` is a `base shape` and cannot be constructed directly."),
                format!("Create a shape that extends `{display_name}`, then construct that instead."),
                "`base shape` declarations are meant to be extended — they provide shared fields for child shapes but cannot be instantiated on their own.",
            ));
            for f in fields {
                self.infer_expr(&f.value, None);
            }
            return Type::Error;
        }

        // Collect all missing required fields, then emit one consolidated diagnostic.
        let missing: Vec<&str> = shape_def
            .fields
            .iter()
            .filter(|sf| !sf.is_hidden && !fields.iter().any(|f| f.name == sf.name))
            .map(|sf| sf.name.as_str())
            .collect();
        match missing.len() {
            0 => {}
            1 => {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("Missing field `{}` in `{display_name}` construction.", missing[0]),
                    format!("Add `{}: value` to the shape value.", missing[0]),
                    "Every visible field of a shape must be provided when constructing a value — the compiler cannot fill them in for you.",
                ));
            }
            n => {
                let list = missing
                    .iter()
                    .map(|name| format!("`{name}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                let add = missing
                    .iter()
                    .map(|name| format!("`{name}: value`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("{n} fields are missing from this `{display_name}` value: {list}."),
                    format!("Add the missing fields: {add}."),
                    "Every visible field of a shape must be provided when constructing a value — the compiler cannot fill them in for you.",
                ));
            }
        }

        // Check each provided field: name must exist and value type must match.
        for lit_field in fields {
            let found_field = shape_def.fields.iter().find(|f| f.name == lit_field.name);
            match found_field {
                None => {
                    let available: Vec<&str> = shape_def
                        .fields
                        .iter()
                        .filter(|f| !f.is_hidden)
                        .map(|f| f.name.as_str())
                        .collect();
                    self.emit_unknown_field_error(
                        &shape_name,
                        &lit_field.name,
                        &available,
                        lit_field.name_span.clone(),
                        true,
                    );
                    self.infer_expr(&lit_field.value, None);
                }
                Some(field_def)
                    if field_def.is_hidden
                        && lit_field.name_span.file != shape_def.defined_at.file =>
                {
                    // External file is trying to set a hidden field at construction time.
                    let declaring_file = std::path::Path::new(&shape_def.defined_at.file)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(&shape_def.defined_at.file);
                    let setter_name = {
                        let mut chars = lit_field.name.chars();
                        match chars.next() {
                            Some(first) if first.is_alphabetic() => {
                                format!("with{}{}", first.to_uppercase(), chars.as_str())
                            }
                            _ => format!("with_{}", lit_field.name),
                        }
                    };
                    let field_ty_name = type_name(&field_def.ty);
                    self.diags.push(Diagnostic::error(
                        lit_field.name_span.clone(),
                        format!(
                            "`{}` is hidden — code in this file cannot set it at construction.",
                            lit_field.name
                        ),
                        format!(
                            "Remove `{}: <value>` from the shape value. \
                             The default from `{declaring_file}` will be used. \
                             To customize the value, expose a setter from the declaring file: \
                             `function {setter_name}(lend self: {shape_name}, v: {field_ty_name}) -> Nothing {{ self.{} = v }}`\
                             — then call that function instead.",
                            lit_field.name, lit_field.name
                        ),
                        "Hidden fields are file-private (the spec calls this `visibility, not mutability`). \
                         Allowing external construction to set them would bypass whatever invariants \
                         the declaring file's functions maintain.",
                    ));
                    self.infer_expr(&lit_field.value, None);
                }
                Some(field_def) => {
                    let expected = field_def.ty.clone();
                    let actual = self.infer_expr(&lit_field.value, Some(&expected));
                    // Int literal into a `number`-typed field at construction —
                    // the hinted infer silently types it `number` and ICEs at
                    // codegen (Future-Req #14, shared gate).
                    if self.reject_int_literal_number_slot(
                        NumberSlotRole::Field {
                            name: &lit_field.name,
                        },
                        &expected,
                        &lit_field.value,
                    ) {
                        continue;
                    }
                    if actual != Type::Error
                        && expected != Type::Error
                        && !can_assign(&expected, &actual)
                        && is_union_into_its_variant(&expected, &actual)
                    {
                        self.diags.push(union_where_variant_expected_diag(
                            &lit_field.value,
                            &actual,
                            &expected,
                            &format!(
                                "`{shape_name}.{}` is declared as a `{}`",
                                lit_field.name,
                                type_name(&expected)
                            ),
                        ));
                    } else if actual != Type::Error
                        && expected != Type::Error
                        && !can_assign(&expected, &actual)
                        && differs_only_in_fixed_length(&expected, &actual)
                    {
                        let value_text = expr_source_text(&lit_field.value);
                        self.report_stored_length_mismatch(
                            lit_field.value.span(),
                            &value_text,
                            &format!("field `{}`", lit_field.name),
                            &expected,
                            &actual,
                        );
                    } else if actual != Type::Error
                        && expected != Type::Error
                        && !can_assign(&expected, &actual)
                    {
                        self.diags.push(Diagnostic::error(
                            lit_field.name_span.clone(),
                            format!(
                                "Field `{}` expects `{}`, but got `{}`.",
                                lit_field.name,
                                type_name(&expected),
                                type_name(&actual)
                            ),
                            format!(
                                "Pass a `{}` value for `{}`.",
                                type_name(&expected),
                                lit_field.name
                            ),
                            format!(
                                "`{shape_name}.{}` was declared as `{}`.",
                                lit_field.name,
                                type_name(&expected)
                            ),
                        ));
                    } else if actual != Type::Error {
                        self.record_union_coercion(&lit_field.value, &expected, &actual);
                    }
                }
            }
        }

        Type::Shape { name: shape_name }
    }

    /// Type-check a field assignment `target.field = value`.
    /// Reject a write through a `share`-declared parameter.
    ///
    /// `design/ownership.md` (line 41) requires the compiler to verify that an explicit
    /// ownership modifier matches the body's use of the parameter. A `share` parameter is a
    /// read-only borrow — the caller keeps ownership and trusts the value is unchanged after
    /// the call (`design/concurrency.md` line 651 makes this the auto-parallel soundness
    /// premise). Mutating a field or element of a `share` parameter contradicts that promise.
    ///
    /// A *bare* parameter (no explicit modifier) that the body mutates is LEGAL — the compiler
    /// figures out the effective modifier (`lend`) from the body. Only an explicitly-declared
    /// `share` parameter (including `share self`) is the contradiction.
    ///
    /// Returns `true` when a diagnostic was emitted (the caller skips downstream type-checking
    /// of the assignment, mirroring the `const` reject); `false` otherwise.
    ///
    /// `kind` is the word for what is being changed (`"fields"` for field writes, `"elements"`
    /// for index/element writes) so the diagnostic reads accurately at each call site.
    fn reject_share_param_mutation(
        &mut self,
        root_name: &str,
        kind: &str,
        span: &SourceSpan,
    ) -> bool {
        let Some(entry) = self.scope.lookup(root_name) else {
            return false;
        };
        if entry.param_ownership != Some(ynz_ast::nodes::OwnershipModifier::Share) {
            return false;
        }
        let value_ty = type_name(&entry.ty);
        self.diags.push(Diagnostic::error(
            span.clone(),
            format!("`{root_name}` is declared `share` — read-only — so its {kind} cannot be changed."),
            format!("Change the parameter to `lend {root_name}: {value_ty}` if this function needs to modify it."),
            "A `share` parameter is a read-only borrow: the caller keeps ownership and trusts the value is unchanged after the call. When a function modifies a value, declare `lend` so the change is visible at every call site.",
        ));
        true
    }

    /// How many arguments (the receiver not counted) the built-in method `method` takes on
    /// `receiver_ty`, or `None` when no table knows it. Asks the collection/`maybe`/string table
    /// first (`builtin_method_argument_count`), then the registry-backed primitive intrinsics
    /// (`method` entries take none, `method_1arg` entries take one) — one source per method,
    /// never a second copy of the registry's counts.
    fn builtin_method_argument_count(&self, receiver_ty: &Type, method: &str) -> Option<usize> {
        if let Some(count) = builtin_method_argument_count(receiver_ty, method) {
            return Some(count);
        }
        // `sensitive string` has the methods of `string`: the registry entries are keyed by the
        // inner type.
        let registry_receiver_ty = match receiver_ty {
            Type::Sensitive { inner } => inner.as_ref(),
            other => other,
        };
        if self
            .intrinsics
            .lookup_method(registry_receiver_ty, method)
            .is_some()
        {
            return Some(0);
        }
        if self
            .intrinsics
            .lookup_method_1arg(registry_receiver_ty, method)
            .is_some()
        {
            return Some(1);
        }
        None
    }

    /// The typed argument positions of the built-in method `method` on `receiver_ty` and the type
    /// each must have: `builtin_method_argument_slots` first, then the registry's one-argument
    /// entry (`method_1arg`) for the receiver with `sensitive` peeled (`secret.contains(x)` has
    /// the parameter of `string.contains`). The same two sources, in the same order, as
    /// `builtin_method_argument_count`. O(registry entries).
    fn builtin_method_argument_slots(
        &self,
        receiver_ty: &Type,
        method: &str,
    ) -> Vec<(usize, Type)> {
        let slots = builtin_method_argument_slots(receiver_ty, method);
        if !slots.is_empty() {
            return slots;
        }
        let registry_receiver_ty = match receiver_ty {
            Type::Sensitive { inner } => inner.as_ref(),
            other => other,
        };
        match self
            .intrinsics
            .lookup_method_1arg(registry_receiver_ty, method)
        {
            Some((argument_ty, _)) => vec![(0, argument_ty.clone())],
            None => Vec::new(),
        }
    }

    /// Infer a built-in method call's arguments, each with its parameter's type as the hint
    /// (`builtin_method_argument_slots`), as the plain call form infers each argument with its
    /// parameter's type: `xs.add(1.5)` on an `array<float>` types the literal `float`, and
    /// `m.set(`k`, none)` knows which `maybe` the `none` is. A position with no typed parameter
    /// (a closure, an unknown method) is inferred with no hint. O(arguments + registry entries).
    fn infer_builtin_method_arguments(&mut self, receiver_ty: &Type, method: &str, args: &[Expr]) {
        let slots = self.builtin_method_argument_slots(receiver_ty, method);
        for (position, arg) in args.iter().enumerate() {
            let hint = slots
                .iter()
                .find(|(slot_position, _)| *slot_position == position)
                .map(|(_, slot_ty)| slot_ty);
            self.infer_expr(arg, hint);
        }
    }

    /// Refuse a built-in method (`xs.add()`, `m.set(`a`)`, `n.toString(1, 2)`) called with a
    /// different number of arguments than it takes, with the shared arity teaching text; the
    /// receiver counts as the first argument, like for a function of your own. The arguments are
    /// still inferred so their own errors are reported. Returns `true` when it refused.
    fn reject_wrong_builtin_method_argument_count(
        &mut self,
        receiver_ty: &Type,
        receiver_expr: &Expr,
        method: &str,
        method_span: &SourceSpan,
        args: &[Expr],
    ) -> bool {
        let Some(expected) = self.builtin_method_argument_count(receiver_ty, method) else {
            return false;
        };
        if args.len() == expected {
            return false;
        }
        self.diags.push(wrong_argument_count_diag(
            method_span.clone(),
            method,
            expected + 1,
            args.len() + 1,
            Some(&expr_source_text(receiver_expr)),
        ));
        for arg in args {
            self.infer_expr(arg, None);
        }
        true
    }

    /// Reject an in-place collection mutator (`array.add`/`map.set`/`fixed.set`/…) called on a
    /// receiver whose binding cannot be mutated — a `const` binding or a `share`-declared
    /// parameter (including `share self`).
    ///
    /// A mutating method writes its receiver in place, exactly like a field or element assign.
    /// The pure-named-method contract (`stdlib-design.md` Rule 1) guarantees that only the
    /// methods named in `*_method_is_mutating` change the receiver; read methods (`.get`,
    /// `.count`, `.contains`) leave it unchanged and are never rejected here. `kind` is the word
    /// for what is being changed (`"elements"` for arrays/fixed, `"entries"` for maps) so the
    /// reused `share` diagnostic reads accurately.
    ///
    /// Returns `true` when a diagnostic was emitted (the caller returns `Type::Nothing` without
    /// running the rest of the method dispatch); `false` otherwise.
    fn reject_mutating_collection_method(
        &mut self,
        receiver_expr: Option<&Expr>,
        method: &str,
        kind: &str,
        is_mutating: bool,
        span: &SourceSpan,
    ) -> bool {
        if !is_mutating {
            return false;
        }
        let Some(recv) = receiver_expr else {
            return false;
        };
        let Some(root_name) = root_binding_name(recv) else {
            return false;
        };
        let Some(entry) = self.scope.lookup(root_name) else {
            return false;
        };
        if entry.is_const {
            self.diags.push(Diagnostic::error(
                span.clone(),
                format!("`{root_name}` is `const` so `.{method}()` cannot change its {kind}."),
                format!("Declare it with `let` instead: `let {root_name} = ...`"),
                "`const` bindings are fully read-only — no reassignment, no field changes, no element writes. A method that adds, removes, or replaces items writes the value in place, which `const` does not permit. Use `let` for collections that need to change.",
            ));
            return true;
        }
        self.reject_share_param_mutation(root_name, kind, span)
    }

    fn check_field_assign(&mut self, target: &Expr, value: &Expr, span: &SourceSpan) {
        let Expr::FieldAccess {
            receiver,
            field,
            field_span,
            ..
        } = target
        else {
            // Parser only produces FieldAssign when target is a FieldAccess, but be defensive.
            self.infer_expr(target, None);
            self.infer_expr(value, None);
            return;
        };

        // The receiver must be a mutable (let-bound, non-const) shape value.
        // Walk the receiver chain to find the root binding and check it.
        if let Some(root_name) = root_binding_name(receiver) {
            let is_const = self
                .scope
                .lookup(root_name)
                .is_some_and(|entry| entry.is_const);
            if is_const {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`{root_name}` is `const` and its fields cannot be changed."),
                    format!("Declare it with `let` instead: `let {root_name}: ShapeType = {{ ... }}`"),
                    "`const` bindings are fully read-only — no reassignment, no field mutation. Use `let` for values that need to change.",
                ));
                self.infer_expr(value, None);
                return;
            }
            // A `share` parameter is a read-only borrow — mutating a field contradicts the
            // ownership promise the caller relies on (`design/ownership.md` line 41).
            if self.reject_share_param_mutation(root_name, "fields", span) {
                self.infer_expr(value, None);
                return;
            }
        }

        // Resolve the field and check the value type.
        let field_ty = self.infer_field_access(receiver, field, field_span);
        let value_ty = self.infer_expr(value, Some(&field_ty));
        let place_text = format!("{}.{field}", expr_source_text(receiver));
        self.store_value(
            value,
            &format!("`{place_text}`"),
            &format!("{place_text} = {{value}}"),
        );

        // Int literal assigned to a `number`-typed field — the hinted infer
        // silently types it `number` and ICEs at codegen (Future-Req #14).
        if self.reject_int_literal_number_slot(
            NumberSlotRole::Field { name: field },
            &field_ty,
            value,
        ) {
            return;
        }

        if field_ty != Type::Error && value_ty != Type::Error && field_ty != value_ty {
            if differs_only_in_fixed_length(&field_ty, &value_ty) {
                let value_text = expr_source_text(value);
                self.report_stored_length_mismatch(
                    value.span(),
                    &value_text,
                    &format!("field `{field}`"),
                    &field_ty,
                    &value_ty,
                );
                return;
            }
            let (field_name, value_name) = type_names_for_mismatch(&field_ty, &value_ty);
            self.diags.push(Diagnostic::error(
                span.clone(),
                format!("Cannot assign `{value_name}` to field `{field}` which has type `{field_name}`."),
                format!("Pass a `{field_name}` value."),
                format!("The field `{field}` was declared as `{field_name}`."),
            ));
        }
    }

    /// Type-check a dot-postfix body operation (`.copy()` or `.freeze()`).
    fn check_postfix_op(&mut self, receiver: &Expr, op: &PostfixOpKind, span: &SourceSpan) -> Type {
        let receiver_ty = self.infer_expr(receiver, None);
        match op {
            PostfixOpKind::Copy => {
                if receiver_ty == Type::Error {
                    return Type::Error;
                }
                // THE refusal gate (v0.3 concurrency hardening Phase 3, FRAGO 002 cluster C2).
                // `.copy()` either produces a genuinely independent value or says out loud
                // that it cannot — there is no third answer where it hands the receiver back
                // while claiming to have copied it. The decision is read from the ONE
                // owned-copy table (`owned_copy_plan`), the same table codegen's `.copy()`
                // lowering and its `background`-argument path consume; nothing here re-derives
                // it (`.claude/rules/authoritative-derivation.md`).
                //
                // A type parameter is exempt: it is not a real type until the call site fills
                // it in, and the body is checked before that happens. The refusal that matters
                // fires where the concrete type is known.
                if !matches!(receiver_ty, Type::TypeParam { .. }) {
                    if let crate::owned_copy::OwnedCopy::Refused(refusal) =
                        crate::owned_copy::owned_copy_plan(&receiver_ty)
                    {
                        self.diags.push(registry_diag(
                            span.clone(),
                            DiagnosticKind::CopyNotIndependent,
                            &[
                                ("type", &type_name(&receiver_ty)),
                                ("detail", &refusal.detail),
                                ("fix", &refusal.fix),
                                ("why", &refusal.why),
                            ],
                        ));
                        return Type::Error;
                    }
                }
                receiver_ty
            }
            PostfixOpKind::Freeze => {
                // P3c will flip the binding's mutability.
                // P3a: no-op semantically, returns nothing.
                let _ = span;
                Type::Nothing
            }
        }
    }

    /// Type-check an array or fixed literal `[e1, e2, ...]`.
    fn check_array_lit(
        &mut self,
        elements: &[Expr],
        hint: Option<&Type>,
        span: &SourceSpan,
    ) -> Type {
        // Determine element type and whether this is a fixed literal from the hint.
        let (hint_elem, is_fixed) = match hint {
            Some(Type::BuiltinArray { elem }) => (Some(elem.as_ref().clone()), false),
            Some(Type::BuiltinFixed { elem, .. }) => (Some(elem.as_ref().clone()), true),
            Some(Type::Maybe { inner }) => {
                // maybe<array<T>> — the inner array has an element type.
                if let Type::BuiltinArray { elem } = inner.as_ref() {
                    (Some(elem.as_ref().clone()), false)
                } else {
                    (None, false)
                }
            }
            Some(Type::Shape { name }) => {
                // `let x: SomeShape = [...]` — shape is a single value, not a collection.
                // Emit one targeted error and return Type::Error to suppress the downstream
                // let-binding type mismatch, which would just be noise.
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`[]` is an array literal, but `{name}` is a shape — a single value, not a collection."),
                    format!("Use `Array<{name}>` if you want a list: `let ... : Array<{name}> = []`"),
                    format!("`{name}` holds one value. To store multiple `{name}` values, use `Array<{name}>`."),
                ));
                return Type::Error;
            }
            _ => (None, false),
        };

        let mut elem_ty = hint_elem.clone().unwrap_or(Type::Error);
        for (i, elem) in elements.iter().enumerate() {
            let ty = self.infer_expr(elem, hint_elem.as_ref());
            // Int literal as a `number` collection-literal element — the hinted
            // infer silently types it `number` and ICEs at codegen (#14).
            if let Some(h) = hint_elem.as_ref() {
                if self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: if is_fixed { "fixed array" } else { "array" },
                        noun: "element",
                    },
                    h,
                    elem,
                ) {
                    continue;
                }
            }
            if i == 0 && elem_ty == Type::Error {
                elem_ty = ty.clone();
            } else if ty != Type::Error && elem_ty != Type::Error && ty != elem_ty {
                self.diags.push(Diagnostic::error(
                    elem.span().clone(),
                    format!(
                        "Element {} has type `{}`, but the array expects `{}`.",
                        i + 1,
                        type_name(&ty),
                        type_name(&elem_ty)
                    ),
                    format!(
                        "Use a `{}` value here, or change the annotation.",
                        type_name(&elem_ty)
                    ),
                    "All elements of an array or fixed literal must have the same type.",
                ));
            }
        }

        let hint_is_error = matches!(hint, Some(Type::Error));
        if elem_ty == Type::Error && elements.is_empty() && !hint_is_error {
            // Only emit the "cannot work out element type" diagnostic when there's no
            // hint at all (bare `let arr = []`). When hint is Type::Error, an upstream
            // diagnostic already captured the annotation problem — don't cascade.
            self.diags.push(Diagnostic::error(
                span.clone(),
                "Cannot work out the element type of this empty array literal.",
                "Add a type annotation: `let arr: Array<Int> = []`.",
                "Without an annotation, the compiler cannot determine what type of elements this array holds.",
            ));
        }

        let size = elements.len();
        if is_fixed {
            Type::BuiltinFixed {
                elem: Box::new(elem_ty),
                size: crate::types::FixedLength::Known(size),
            }
        } else {
            Type::BuiltinArray {
                elem: Box::new(elem_ty),
            }
        }
    }

    /// Type-check an index assignment `receiver[index] = value`.
    fn check_index_assign(
        &mut self,
        receiver: &Expr,
        index: &Expr,
        value: &Expr,
        span: &SourceSpan,
    ) {
        self.check_index_assign_types(receiver, index, value, span);
        // The value is inferred by now on every path, so its provenance is answerable.
        let place_text = format!(
            "{}[{}]",
            expr_source_text(receiver),
            expr_source_text(index)
        );
        self.store_value(
            value,
            &format!("`{place_text}`"),
            &format!("{place_text} = {{value}}"),
        );
    }

    fn check_index_assign_types(
        &mut self,
        receiver: &Expr,
        index: &Expr,
        value: &Expr,
        span: &SourceSpan,
    ) {
        // const-deep-immutability: reject element writes on const-bound collections,
        // mirroring the same guard in check_field_assign.
        if let Some(root_name) = root_binding_name(receiver) {
            let is_const = self
                .scope
                .lookup(root_name)
                .is_some_and(|entry| entry.is_const);
            if is_const {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`{root_name}` is `const` and its elements cannot be changed."),
                    format!("Declare it with `let` instead: `let {root_name}: Array<...> = [...]`"),
                    "`const` bindings are fully read-only — no reassignment, no field changes, no element writes. Use `let` for values that need to change.",
                ));
                self.infer_expr(value, None);
                return;
            }
            // A `share` parameter is a read-only borrow — writing an element contradicts the
            // ownership promise the caller relies on (`design/ownership.md` line 41).
            if self.reject_share_param_mutation(root_name, "elements", span) {
                self.infer_expr(value, None);
                return;
            }
        }

        let recv_ty = self.infer_expr(receiver, None);
        let _idx_ty = self.infer_expr(index, Some(&Type::Int));
        match &recv_ty {
            Type::BuiltinArray { elem } => {
                let expected = elem.as_ref().clone();
                let val_ty = self.infer_expr(value, Some(&expected));
                // Int literal index-assigned into a `number` element — the
                // hinted infer silently types it `number`, ICE at codegen (#14).
                if self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: "array",
                        noun: "element",
                    },
                    &expected,
                    value,
                ) {
                    return;
                }
                if val_ty != Type::Error && expected != Type::Error && val_ty != expected {
                    self.diags.push(Diagnostic::error(
                        value.span().clone(),
                        format!(
                            "This value is `{}`, but the array holds `{}`.",
                            type_name(&val_ty),
                            type_name(&expected)
                        ),
                        format!("Assign a `{}` value.", type_name(&expected)),
                        "Index assignment must match the array's element type.",
                    ));
                }
            }
            Type::BuiltinFixed { elem, .. } => {
                let expected = elem.as_ref().clone();
                let val_ty = self.infer_expr(value, Some(&expected));
                if self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: "fixed array",
                        noun: "element",
                    },
                    &expected,
                    value,
                ) {
                    return;
                }
                if val_ty != Type::Error && expected != Type::Error && val_ty != expected {
                    self.diags.push(Diagnostic::error(
                        value.span().clone(),
                        format!(
                            "This value is `{}`, but the fixed array holds `{}`.",
                            type_name(&val_ty),
                            type_name(&expected)
                        ),
                        format!("Assign a `{}` value.", type_name(&expected)),
                        "Index assignment must match the fixed array's element type.",
                    ));
                }
            }
            Type::BuiltinMap {
                key: map_key,
                val: map_val,
            } => {
                let expected = map_val.as_ref().clone();
                let val_ty = self.infer_expr(value, Some(&expected));
                // Int literal as a `number` bracket KEY (`names[5] = ...` on a
                // `map<number, V>`) — the index expr is inferred with an
                // unconditional `int` hint and never checked against the map's
                // key type, so raw i64 bits land where a decimal128 pointer
                // belongs (silent bit-identity corruption; Future-Req #14).
                self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: "map",
                        noun: "key",
                    },
                    map_key.as_ref(),
                    index,
                );
                if self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: "map",
                        noun: "value",
                    },
                    &expected,
                    value,
                ) {
                    return;
                }
                if val_ty != Type::Error && expected != Type::Error && val_ty != expected {
                    self.diags.push(Diagnostic::error(
                        value.span().clone(),
                        format!(
                            "This value has type `{}`, but the map holds `{}` values.",
                            type_name(&val_ty),
                            type_name(&expected)
                        ),
                        format!("Assign a `{}` value.", type_name(&expected)),
                        "Map value assignment must match the map's value type.",
                    ));
                }
            }
            Type::Error => {
                self.infer_expr(value, None);
            }
            other => {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`{}` does not support index assignment.", type_name(other)),
                    "Index assignment works on `Array<T>`, `Fixed<T>`, and `Map<K, V>`.",
                    "Only built-in collection types support `collection[index] = value` syntax.",
                ));
                self.infer_expr(value, None);
            }
        }
    }

    /// Type-check a map literal `{ "alice": 90, "bob": 85 }`.
    fn check_map_lit(
        &mut self,
        entries: &[(Expr, Expr)],
        hint: Option<&Type>,
        span: &SourceSpan,
    ) -> Type {
        let (hint_key, hint_val) = match hint {
            Some(Type::BuiltinMap { key, val }) => {
                (Some(key.as_ref().clone()), Some(val.as_ref().clone()))
            }
            _ => (None, None),
        };

        let mut key_ty = hint_key.clone().unwrap_or(Type::Error);
        let mut val_ty = hint_val.clone().unwrap_or(Type::Error);
        let mut seen_keys: std::collections::HashMap<String, ynz_diagnostics::SourceSpan> =
            std::collections::HashMap::new();

        for (key_expr, val_expr) in entries {
            let k = self.infer_expr(key_expr, hint_key.as_ref());
            let v = self.infer_expr(val_expr, hint_val.as_ref());

            // Int literal as a `number` map-literal key/value — the hinted
            // infer silently types it `number` and ICEs at codegen (#14).
            if let Some(hk) = hint_key.as_ref() {
                self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: "map",
                        noun: "key",
                    },
                    hk,
                    key_expr,
                );
            }
            if let Some(hv) = hint_val.as_ref() {
                if self.reject_int_literal_number_slot(
                    NumberSlotRole::Collection {
                        container: "map",
                        noun: "value",
                    },
                    hv,
                    val_expr,
                ) {
                    continue;
                }
            }

            if key_ty == Type::Error {
                key_ty = k.clone();
            }
            if val_ty == Type::Error {
                val_ty = v.clone();
            }

            if k != Type::Error && key_ty != Type::Error && k != key_ty {
                self.diags.push(Diagnostic::error(
                    key_expr.span().clone(),
                    format!(
                        "This key has type `{}`, but the map uses `{}` keys.",
                        type_name(&k),
                        type_name(&key_ty)
                    ),
                    format!(
                        "Use a `{}` key, or change the map annotation.",
                        type_name(&key_ty)
                    ),
                    "All keys in a map literal must have the same type.",
                ));
            }
            if v != Type::Error && val_ty != Type::Error && v != val_ty {
                self.diags.push(Diagnostic::error(
                    val_expr.span().clone(),
                    format!(
                        "This value has type `{}`, but the map holds `{}` values.",
                        type_name(&v),
                        type_name(&val_ty)
                    ),
                    format!(
                        "Use a `{}` value, or change the map annotation.",
                        type_name(&val_ty)
                    ),
                    "All values in a map literal must have the same type.",
                ));
            }

            // Duplicate-key detection for literal string/int keys.
            let key_repr = match key_expr {
                Expr::StringLit(bytes, _) => Some(String::from_utf8_lossy(bytes).to_string()),
                Expr::IntLit(n, _) => Some(n.to_string()),
                // M7: backtick strings with no interpolation are pure literals — check for duplicates.
                Expr::InterpolatedString(parts, _) => {
                    if parts.len() == 1 {
                        if let ynz_ast::nodes::StringPart::Lit(bytes, _) = &parts[0] {
                            Some(String::from_utf8_lossy(bytes).to_string())
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(key_str) = key_repr {
                if let Some(first_span) = seen_keys.get(&key_str) {
                    self.diags.push(
                        Diagnostic::error(
                            key_expr.span().clone(),
                            format!("Duplicate key `\"{key_str}\"` in this map literal — the key is listed twice."),
                            "Remove or rename one of the two entries so each key is unique.",
                            "The compiler refuses to silently pick one — duplicate keys in a map literal are always a mistake.",
                        ).with_related(first_span.clone(), "first occurrence here"),
                    );
                } else {
                    seen_keys.insert(key_str, key_expr.span().clone());
                }
            }
        }

        if (key_ty == Type::Error || val_ty == Type::Error) && entries.is_empty() {
            self.diags.push(Diagnostic::error(
                span.clone(),
                "Cannot work out the key and value types of this empty map literal.",
                "Add a type annotation: `let m: Map<String, Int> = {}`.",
                "Without an annotation, the compiler cannot determine what type of keys and values this map holds.",
            ));
        }

        // A hinted key type was checked where its annotation was written.
        if hint_key.is_none() {
            self.check_map_key_type(&key_ty, span);
        }

        Type::BuiltinMap {
            key: Box::new(key_ty),
            val: Box::new(val_ty),
        }
    }

    // ── M6: union + narrowing typeck ──────────────────────────────────────────

    /// Validate an `Is(TypePath)` arm pattern in a multi-case block.
    /// Emits a diagnostic if the named type is not a variant of the scrutinee's union.
    fn check_is_arm_pattern(
        &mut self,
        scrutinee_ty: &Type,
        type_path: &ynz_ast::nodes::TypePath,
        span: &SourceSpan,
    ) {
        match scrutinee_ty {
            Type::Union { variants } => {
                let valid: Vec<String> = variants
                    .iter()
                    .filter_map(|v| {
                        if let Type::Shape { name } = v {
                            Some(name.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                // Record the variant name as referenced so an import used exclusively
                // via `is TypeName` arm pattern is not flagged as unused.
                if !type_path.name.is_empty() {
                    self.referenced_names.insert(type_path.name.clone());
                }
                if !type_path.name.is_empty() && !valid.contains(&type_path.name) {
                    self.diags.push(Diagnostic::error(
                        type_path.span.clone(),
                        format!("`{}` is not a variant of this union.", type_path.name),
                        format!("Valid variants are: {}", valid.join(", ")),
                        "The `is TypeName` arm must name one of the union's declared variants.",
                    ));
                }
            }
            Type::Error => {} // suppress cascades
            other => {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("`is {}` used on `{}` which is not a union type.", type_path.name, type_name(other)),
                    "The `is TypeName =>` arm form is for union types: `shape S = A | B`.",
                    "Union types have multiple variants — `is` checks which variant a value is at runtime. \
                     Use `variantName =>` for options types.",
                ));
            }
        }
    }

    // ── M6: options typeck helpers ────────────────────────────────────────────

    /// Typecheck `x is Foo` type-narrowing predicate expression.
    ///
    /// Returns `Type::Bool`. Validates that the scrutinee is a union type AND
    /// that the type name is a declared variant of that union.
    ///
    /// For the condition-form narrowing (`if (x is Foo) { ... }`), the
    /// actual narrowing fact is applied in `check_stmt_if` when it detects
    /// an `Expr::Is` condition. This method just produces the bool type.
    fn check_is_expr(
        &mut self,
        inner: &Expr,
        type_path: &ynz_ast::nodes::TypePath,
        _span: &SourceSpan,
    ) -> Type {
        let scrutinee_ty = self.infer_expr(inner, None);
        if type_path.name.is_empty() {
            return Type::Bool; // parse error already emitted
        }
        // Record the variant type name as referenced so an import used exclusively
        // via `is TypeName` expression is not flagged as unused.
        self.referenced_names.insert(type_path.name.clone());
        match &scrutinee_ty {
            Type::Union { variants } => {
                let variant_names: Vec<String> = variants
                    .iter()
                    .filter_map(|v| {
                        if let Type::Shape { name } = v {
                            Some(name.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                if !variant_names.contains(&type_path.name) {
                    self.diags.push(Diagnostic::error(
                        type_path.span.clone(),
                        format!("`{}` is not a variant of this union.", type_path.name),
                        format!("Valid variants are: {}", variant_names.join(", ")),
                        "The `is` check must name one of the union's declared variants.",
                    ));
                }
            }
            Type::Error => {}
            other => {
                // INFO-level: is-check on non-union (always true or wrong).
                // For now emit a regular error for structural correctness.
                self.diags.push(Diagnostic::error(
                    type_path.span.clone(),
                    format!("`is {}` used on `{}` which is not a union type.", type_path.name, type_name(other)),
                    "The `is TypeName` check is for union types: `shape S = A | B`.",
                    "Union types have multiple variants — `is` checks which variant a value is at runtime.",
                ));
            }
        }
        Type::Bool
    }

    // ── M6: options typeck helpers ────────────────────────────────────────────

    /// Typecheck an options value access: `OptionsTypeName.variantName`.
    ///
    /// Called from the `Expr::FieldAccess` handler when the receiver is an identifier
    /// that names an options type. Returns `Type::Options { name }` on success.
    fn check_options_value(&mut self, type_name: &str, variant: &str, span: &SourceSpan) -> Type {
        let entry = self.options_table.get(type_name).unwrap(); // caller verified contains()
                                                                // Record the options type name as referenced so an import used exclusively
                                                                // via variant access (`Timeframe.fiveMinute`) is not flagged as unused.
        self.referenced_names.insert(type_name.to_string());
        if entry.variants.contains(&variant.to_string()) {
            Type::Options {
                name: type_name.to_string(),
            }
        } else {
            let valid: Vec<&str> = entry.variants.iter().map(String::as_str).collect();
            self.diags.push(Diagnostic::error(
                span.clone(),
                format!("`{type_name}` has no variant named `{variant}`."),
                format!("Valid variants are: {}", valid.join(", ")),
                "Options variants must be declared in the `options` type body.",
            ));
            Type::Error
        }
    }

    /// Typecheck an `OptionName` arm in a multi-case `if`.
    ///
    /// Validates: scrutinee is an options type; variant name is valid for that type.
    /// Resolve an AST type annotation to a typeck `Type` for the crossing-local guard.
    ///
    /// Handles union aliases, maybe, dynamic, and inline union types. Returns `None` for
    /// types that cannot be classified without mutating the checker (e.g., unknown type names
    /// that would push an error). Callers use the result only for the
    /// UnsupportedCrossingLocalType guard; unresolved annotations are silently skipped.
    fn resolve_type_for_guard(&self, ast_ty: &AstType) -> Option<Type> {
        resolve_type_for_guard_free(ast_ty, &self.union_aliases)
    }

    fn check_option_name_arm(
        &mut self,
        scrutinee_ty: &Type,
        variant_name: &str,
        span: &SourceSpan,
    ) {
        match scrutinee_ty {
            Type::Options { name: opts_name } => {
                if let Some(entry) = self.options_table.get(opts_name) {
                    if !entry.variants.contains(&variant_name.to_string()) {
                        let valid: Vec<&str> = entry.variants.iter().map(String::as_str).collect();
                        self.diags.push(Diagnostic::error(
                            span.clone(),
                            format!("`{opts_name}` has no variant `{variant_name}`."),
                            format!("Valid variants are: {}", valid.join(", ")),
                            "Each arm in a multi-case `if` over an options type must name one of the declared variants.",
                        ));
                    }
                }
            }
            Type::Error => {} // already reported upstream
            other => {
                self.diags.push(Diagnostic::error(
                    span.clone(),
                    format!("Cannot use variant-name arm `{variant_name}` on a `{}` value.", type_name(other)),
                    "Variant-name arms are for options types: `options Status { active, inactive }`.",
                    "The `variantName =>` arm form matches against named options variants. \
                     Use `is TypeName =>` to narrow a union, or a value pattern for other types.",
                ));
            }
        }
    }
}

/// Can a value of type `source` be assigned to a slot of type `target`?
///
/// The check is **directional**: `target` is what the slot (annotation, parameter, return
/// type, field) declares, `source` is what the value is. Argument order is the assignment
/// order, `target` first, and swapping them changes the answer.
///
/// This is mostly structural equality, with these exceptions:
/// - A `fixed` slot with no written length (`let f: fixed<int> = [1, 2, 3]`, an unsized
///   parameter) takes a list of any length. A slot with a written length (`fixed<int, 3>` in a
///   field or a signature) takes a list of exactly that length: the code compiled for it reads
///   that many items, so a shorter list is read past its end.
/// - A concrete variant widens into a union that lists it (`Big` into `Tiny | Big`,
///   `map<string,string>` into `map<string,string> | nothing`). The reverse never holds: a
///   union is a tagged envelope, and a slot that expects one variant reads the envelope's
///   bytes as that variant — wrong data, or memory past the 16-byte envelope. Narrow it with
///   an `is Variant` arm first.
/// - Any `number<A>` is assignable to any `number<B>` (the narrowing warning is emitted in
///   `check_let_stmt`).
/// - Element and payload types of containers (`array`, `fixed`, `maybe`, `errors`, union
///   variants) must agree in BOTH directions: a container of variants and a container of
///   unions have different memory layouts, so neither converts to the other.
///
/// O(size of the types) time and space.
fn can_assign(target: &Type, source: &Type) -> bool {
    match (target, source) {
        (
            Type::BuiltinFixed {
                elem: target_elem,
                size: target_size,
            },
            Type::BuiltinFixed {
                elem: source_elem,
                size: source_size,
            },
        ) => same_layout(target_elem, source_elem) && fixed_length_fits(target_size, source_size),
        (Type::BuiltinArray { elem: target_elem }, Type::BuiltinArray { elem: source_elem })
        | (Type::Maybe { inner: target_elem }, Type::Maybe { inner: source_elem })
        | (
            Type::ErrorsCapable { inner: target_elem },
            Type::ErrorsCapable { inner: source_elem },
        ) => same_layout(target_elem, source_elem),
        // M6: a union is assignable to a union with the same variants in the same order.
        (
            Type::Union {
                variants: target_variants,
            },
            Type::Union {
                variants: source_variants,
            },
        ) => {
            target_variants.len() == source_variants.len()
                && target_variants.iter().zip(source_variants.iter()).all(
                    |(target_variant, source_variant)| same_layout(target_variant, source_variant),
                )
        }
        // A concrete variant widens into a union that lists it, e.g. `let s: Circle | Square =
        // { radius: 5.0 }` or `map<string,string>` for `map<string,string> | nothing`.
        (Type::Union { variants }, concrete_source) => variants
            .iter()
            .any(|variant| can_assign(variant, concrete_source)),
        // M8 P6: mixed-precision number compatibility.
        // Any number<A> is compatible with any number<B> — widening always succeeds;
        // narrowing (A > B) will emit a warning at the call site. Here we just
        // allow the assignment so the program can type-check. The narrowing warning
        // is emitted in check_let_stmt when we detect precision shrinkage.
        (Type::Number { .. }, Type::Number { .. }) => true,
        // A union source into a non-union target (a variant slot) falls through to here and
        // is refused: `Type::Union != <anything that is not a union>`.
        _ => target == source,
    }
}

/// Do two element or payload types have the same memory layout, so a container of one is a
/// container of the other? True when each is assignable to the other.
fn same_layout(first: &Type, second: &Type) -> bool {
    match (first, second) {
        // Two lists inside a container agree on length when one of them accepts the other
        // (`fixed<int, 4>` and `fixed<int>`); two written lengths must be the same.
        (
            Type::BuiltinFixed {
                elem: first_elem,
                size: first_size,
            },
            Type::BuiltinFixed {
                elem: second_elem,
                size: second_size,
            },
        ) => {
            same_layout(first_elem, second_elem)
                && (fixed_length_fits(first_size, second_size)
                    || fixed_length_fits(second_size, first_size))
        }
        _ => can_assign(first, second) && can_assign(second, first),
    }
}

/// The success type of an `errors` type (`T` of `T errors`), else the type itself. O(1).
fn peel_errors(ty: &Type) -> &Type {
    match ty {
        Type::ErrorsCapable { inner } => inner,
        other => other,
    }
}

/// True when `value` is a `fixed` list that `slot` refuses only because of its length: the item
/// types agree. It only picks the diagnostic: `can_assign` decides whether a list is refused, and a
/// site asks this after `can_assign` said no. O(size of the item types).
fn differs_only_in_fixed_length(slot: &Type, value: &Type) -> bool {
    match (slot, value) {
        (
            Type::BuiltinFixed {
                elem: slot_elem,
                size: slot_size,
            },
            Type::BuiltinFixed {
                elem: value_elem,
                size: value_size,
            },
        ) => same_layout(slot_elem, value_elem) && !fixed_length_fits(slot_size, value_size),
        _ => false,
    }
}

/// Why a plain value cannot enter the tagged envelope of a union slot, when it cannot: the
/// envelope keeps ONE 64-bit payload word next to the tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeRefusal {
    /// The variant does not fit one payload word (`number` up to 34 digits, `maybe`, `fixed`,
    /// `dynamic`, `range`, an `options` type, ...).
    VariantNotStorable,
    /// The variant is a `number` of more than 34 digits (a pointer to a wide decimal) and the
    /// value is a shorter `number` (a 128-bit decimal slot): typeck assigns one to the other,
    /// but the payload words differ and nothing converts them.
    NumberPrecision,
}

/// THE decision whether `value_ty` can be stored in the union `variant` it was matched to.
/// Typeck refuses with a teaching diagnostic (`union_variant_refusal_diag`); codegen's
/// `wrap_into_union_envelope` asks this same function before it lowers, so the two never keep
/// separate lists (authoritative-derivation.md). The refusals are the variants codegen has no
/// payload lowering for; a type parameter or an unresolved generic is not refused here (its
/// concrete type is only known after monomorphization).
///
/// Time: O(1)  Space: O(1)
pub fn envelope_refusal(variant: &Type, value_ty: &Type, slot: &Type) -> Option<EnvelopeRefusal> {
    // A channel is a counted reference the slot owns and releases (`ynz_channel_free`): only a
    // union of heap variants with no shape variant (`string | channel<int>`) holds one. A union
    // with a shape variant keeps its channel variant refused.
    let slot_has_shape_variant = matches!(slot, Type::Union { variants }
        if variants.iter().any(|variant| matches!(variant, Type::Shape { .. })));
    if matches!(variant, Type::BuiltinChannel { .. }) && !slot_has_shape_variant {
        return None;
    }
    match variant {
        Type::Number { precision: 35.. } => match value_ty {
            Type::Number { precision: 35.. } => None,
            Type::Number { .. } => Some(EnvelopeRefusal::NumberPrecision),
            _ => None,
        },
        Type::Number { .. }
        | Type::Maybe { .. }
        | Type::BuiltinFixed { .. }
        | Type::Dynamic { .. }
        | Type::Range { .. }
        | Type::Options { .. }
        | Type::MapEntry { .. }
        | Type::BuiltinChannel { .. }
        | Type::BackgroundHandle { .. } => Some(EnvelopeRefusal::VariantNotStorable),
        _ => None,
    }
}

/// True when `value` is a call that pauses and resumes: `wait count()`, or a bare call to a
/// function `callee_suspends` names (a plain call or a dot-call). The state-machine lowering
/// binds such a call's result without the one coercion point codegen wraps values at.
///
/// Time: O(1)  Space: O(1)
fn is_suspending_call_value(
    value: &Expr,
    expr_types: &HashMap<(usize, usize), Type>,
    callee_suspends: &dyn Fn(&str) -> bool,
) -> bool {
    let call = match value {
        Expr::Wait(inner, _) => inner.as_ref(),
        other => other,
    };
    match call {
        Expr::Call(call_expr) => {
            matches!(&call_expr.callee, Expr::Ident(callee, _) if callee_suspends(callee))
        }
        _ => expr_is_ufcs_suspending_call(call, expr_types, callee_suspends),
    }
}

/// The teaching diagnostic for `let name: Union = <value>` when `value` is a call that pauses
/// and resumes (`is_suspending_call_value`), `None` otherwise. The state-machine lowering
/// binds such a call's result without the one coercion point codegen wraps values at, so the
/// raw result would become the union pointer.
///
/// Typeck asks it per annotated `let` with its own suspending-function set; the codegen query
/// asks it again over the whole module (`suspending_union_diagnostics`) with the effective
/// suspend set, which also holds the callees the CPU-parallel promotion makes suspending after
/// typeck ran. One predicate, two sets.
///
/// Time: O(1)  Space: O(size of the call's source text)
fn suspending_union_let_diagnostic(
    name: &str,
    value: &Expr,
    union_ty: &Type,
    expr_types: &HashMap<(usize, usize), Type>,
    callee_suspends: &dyn Fn(&str) -> bool,
) -> Option<Diagnostic> {
    if !is_suspending_call_value(value, expr_types, callee_suspends) {
        return None;
    }
    let slots = [
        ("name", name.to_string()),
        ("call", expr_source_text(value)),
        ("union", type_name(union_ty)),
    ];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    Some(registry_diag(
        value.span().clone(),
        DiagnosticKind::SuspendingResultIntoUnionLet,
        &slots,
    ))
}

/// The teaching diagnostic for `return <value>` from a function that returns the union
/// `union_ty` when `value` is a call that pauses and resumes, `None` otherwise: the `return`
/// face of `suspending_union_let_diagnostic`, asked by typeck and by the codegen query the same
/// way, with the same two suspend sets.
///
/// Time: O(1)  Space: O(size of the call's source text)
fn suspending_union_return_diagnostic(
    value: &Expr,
    union_ty: &Type,
    expr_types: &HashMap<(usize, usize), Type>,
    callee_suspends: &dyn Fn(&str) -> bool,
) -> Option<Diagnostic> {
    if !is_suspending_call_value(value, expr_types, callee_suspends) {
        return None;
    }
    let slots = [
        ("call", expr_source_text(value)),
        ("union", type_name(union_ty)),
    ];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    Some(registry_diag(
        value.span().clone(),
        DiagnosticKind::SuspendingResultIntoUnionReturn,
        &slots,
    ))
}

/// Every `let` and `return` of `typed` that binds a suspending call's result into a union slot,
/// as the teaching diagnostic, judged by `callee_suspends`. Typeck refuses these as it checks
/// each `let` and `return`; this is the same refusal for a call only the codegen query can see is suspending (a
/// function the CPU-parallel promotion turns into a state machine: `cpu_promotion_query` depends
/// on typeck's result, so typeck cannot ask it). Without it such a program reached codegen's
/// "compiler bug" guard.
///
/// Time: O(n) for n statements  Space: O(r) for r refusals
pub fn suspending_union_diagnostics(
    typed: &TypedModule,
    callee_suspends: &dyn Fn(&str) -> bool,
) -> Vec<Diagnostic> {
    fn walk_block(
        block: &Block,
        typed: &TypedModule,
        callee_suspends: &dyn Fn(&str) -> bool,
        out: &mut Vec<Diagnostic>,
    ) {
        for stmt in &block.stmts {
            match stmt {
                Stmt::Let { name, value, .. } => {
                    let span = value.span();
                    if let Some(coercion) = typed.union_coercions.get(&(span.start, span.end)) {
                        out.extend(suspending_union_let_diagnostic(
                            name,
                            value,
                            &coercion.slot,
                            &typed.expr_types,
                            callee_suspends,
                        ));
                    }
                }
                Stmt::Return {
                    value: Some(value), ..
                } => {
                    let span = value.span();
                    if let Some(coercion) = typed.union_coercions.get(&(span.start, span.end)) {
                        out.extend(suspending_union_return_diagnostic(
                            value,
                            &coercion.slot,
                            &typed.expr_types,
                            callee_suspends,
                        ));
                    }
                }
                Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => {
                    walk_block(body, typed, callee_suspends, out)
                }
                Stmt::Match { arms, else_arm, .. } => {
                    for arm in arms {
                        walk_block(&arm.body, typed, callee_suspends, out);
                    }
                    if let Some(else_block) = else_arm {
                        walk_block(else_block, typed, callee_suspends, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for item in &typed.module.items {
        if let Item::Function(function) = item {
            walk_block(&function.body, typed, callee_suspends, &mut out);
        }
    }
    out
}

/// `type_name` with a `number` of a non-default precision spelled `number<10>` (it prints plain
/// `number` for every precision), so a refusal that is about two precisions can tell them apart.
///
/// Time: O(v) for v variants  Space: O(size of the type name)
fn number_precision_name(ty: &Type) -> String {
    match ty {
        Type::Number { precision } if *precision != 34 => format!("Number<{precision}>"),
        Type::Union { variants } => variants
            .iter()
            .map(number_precision_name)
            .collect::<Vec<_>>()
            .join(" | "),
        other => type_name(other),
    }
}

/// The teaching diagnostic for a plain `value` of `value_ty` that `refusal` keeps out of the
/// `variant` of `slot_ty` it was matched to.
fn union_variant_refusal_diag(
    value: &Expr,
    value_ty: &Type,
    slot_ty: &Type,
    variant: &Type,
    refusal: EnvelopeRefusal,
) -> Diagnostic {
    let slots = [
        ("value", expr_source_text(value)),
        ("value_ty", number_precision_name(value_ty)),
        ("union", number_precision_name(slot_ty)),
        ("variant", number_precision_name(variant)),
    ];
    let slots: Vec<(&str, &str)> = slots.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let span = value.span().clone();
    match refusal {
        EnvelopeRefusal::VariantNotStorable => {
            registry_diag(span, DiagnosticKind::UnionVariantNotStorable, &slots)
        }
        EnvelopeRefusal::NumberPrecision => registry_diag_template(
            span,
            DiagnosticKind::UnionVariantNotStorable,
            "UnionVariantNotStorableNumberPrecision",
            &slots,
        ),
    }
}

/// The coercion a value of type `value_ty` needs to enter a slot of type `slot_ty`: `Some` when
/// the slot is an envelope union (or may become one, `may_become_envelope_union`) and the value
/// is one of its variants but not itself a union, `None` otherwise (a union value already is an
/// envelope; `nothing` is the null pointer; a union with no shape variant is the raw pointer, and
/// has no envelope to build).
///
/// The tag is the variant the value IS: an exact type match first, then the first variant the
/// value is assignable to (`number<A>` into `number<B>`).
///
/// Time: O(v) for v variants  Space: O(size of the slot type)
fn union_coercion_for(slot_ty: &Type, value_ty: &Type) -> Option<UnionCoercion> {
    if !may_become_envelope_union(slot_ty) {
        return None;
    }
    let Type::Union { variants } = slot_ty else {
        return None;
    };
    if matches!(
        value_ty,
        Type::Union { .. } | Type::Nothing | Type::Error | Type::ErrorsCapable { .. }
    ) {
        return None;
    }
    let tag = variants
        .iter()
        .position(|variant| variant == value_ty)
        .or_else(|| {
            variants
                .iter()
                .position(|variant| can_assign(variant, value_ty))
        })?;
    if matches!(variants[tag], Type::Nothing) {
        return None;
    }
    Some(UnionCoercion {
        slot: slot_ty.clone(),
        tag,
    })
}

/// Is `candidate` the result of receiving a background task that returned a `fixed` list
/// (`fixed<T, N> errors`)? Codegen copies the cells into a block on the receiving resume
/// function's stack, which no frame region holds across a `wait` (C1h, #433). O(1).
fn is_errors_of_fixed(candidate: &Type) -> bool {
    matches!(
        candidate,
        Type::ErrorsCapable { inner } if matches!(inner.as_ref(), Type::BuiltinFixed { .. })
    )
}

/// `is_errors_of_fixed` for a list whose items own heap, which a release must free: a list of
/// plain values has nothing to release, so a local that crosses only through its release is safe.
fn is_errors_of_fixed_with_heap_items(candidate: &Type) -> bool {
    match candidate {
        Type::ErrorsCapable { inner } => match inner.as_ref() {
            Type::BuiltinFixed { elem, .. } => crate::fixed_length_use::items_own_heap(elem),
            _ => false,
        },
        _ => false,
    }
}

/// An `errors` result whose success value is a `maybe` of an envelope union
/// (`maybe<Thing> errors`). Its `ok` word views a slot on the stack of the function that bound it,
/// and no frame region holds that slot across a `wait` (a `maybe<Thing>` binding is refused the
/// same way), so such a binding cannot yet cross one.
fn is_errors_maybe_of_envelope_union(candidate: &Type) -> bool {
    match candidate {
        Type::ErrorsCapable { inner } => match inner.as_ref() {
            Type::Maybe { inner: maybe_inner } => is_envelope_union(maybe_inner),
            _ => false,
        },
        _ => false,
    }
}

/// The variant a union that is NOT an envelope union ([`is_envelope_union`]) holds as its raw
/// pointer or bits (`map<..> | nothing` holds the map pointer, null for `nothing`): its one
/// variant beside `nothing`. `None` when no variant is held that way: a union of two or more
/// value variants (`int | float`) owns no heap, and `nothing` alone owns none.
///
/// THE answer to "what does a raw union slot hold" that codegen's release table reads
/// (`release_step`). The release plan classifies the same variant (`heap_class_of`,
/// `slot_held_type`), and the codegen test
/// `a_union_without_a_tag_releases_as_the_variant_the_release_plan_classifies` holds the two
/// together. Meaningful only for a union that is not an envelope union.
///
/// Time: O(v) for v variants  Space: O(1)
pub fn raw_union_variant(variants: &[Type]) -> Option<&Type> {
    let mut present = variants
        .iter()
        .filter(|variant| !matches!(variant, Type::Nothing));
    match (present.next(), present.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

/// A union with a shape variant (`Tiny | Big`, `Circle | nothing`), or one with no shape variant
/// that holds heap beside at least one other variant (`string | array<int>`, `string | channel<int>`,
/// `string | int`), is a pointer to a tagged `{tag, data}` envelope and is stored as a tagged slot
/// (`UnionLayout`, one tag word beside the payload, as a Rust `enum`): the tag is what says which
/// variant a scope exit releases. Any other union (`map<..> | nothing`, `int | float`) is the
/// variant's raw pointer or bits, null for `nothing`, and has no envelope to build: it owns at most
/// one heap value, whose kind its type names.
pub fn is_envelope_union(candidate: &Type) -> bool {
    match candidate {
        Type::Union { variants } => {
            variants
                .iter()
                .any(|variant| matches!(variant, Type::Shape { .. }))
                || is_tagged_union_of_heap(variants)
        }
        _ => false,
    }
}

/// Does the envelope union `held` (what a type parameter was bound to, `Big | Tiny`) already carry
/// the tags of the flat union `flat_slot` an instance's declared union becomes? True when `held`'s
/// variants are the first of `flat_slot`'s, in the same order (`Big | Tiny` in `Big | Tiny |
/// nothing`): the box `held` is numbers its variants as `flat_slot` does, so it is used as it is.
/// False for a `held` that sits elsewhere in the flat order (`nothing | Big | Tiny`, `Tiny | Big`)
/// or is not an envelope union: no conversion between two boxes' tags exists.
///
/// THE one answer to "does the bound union keep the slot's tags": typeck refuses a generic call
/// where it is false (`check_generic_fn_call`), and codegen's `Cg::coercion_at` asks it to skip
/// the coercion where it is true, so the two never disagree (authoritative-derivation.md).
///
/// Time: O(v) for v variants  Space: O(1)
pub fn union_keeps_slot_tags(held: &Type, flat_slot: &Type) -> bool {
    match (held, flat_slot) {
        (
            Type::Union {
                variants: held_variants,
            },
            Type::Union {
                variants: slot_variants,
            },
        ) => is_envelope_union(held) && slot_variants.starts_with(held_variants),
        _ => false,
    }
}

/// Is `candidate` an envelope union ([`is_envelope_union`]) now, or a union a generic body writes
/// with a variant a type argument decides (`T | nothing`, `Box<T> | nothing`), which is an
/// envelope union in the instances whose argument is a shape? A generic body is checked once, with
/// its type parameters abstract, so a coercion typeck does not record there is one no instance
/// can wrap; codegen asks `is_envelope_union` of each instance's resolved slot
/// (`Cg::coercion_at`) and wraps only where it holds.
///
/// Time: O(v) for v variants  Space: O(1)
fn may_become_envelope_union(candidate: &Type) -> bool {
    is_envelope_union(candidate)
        || matches!(candidate, Type::Union { variants } if variants
            .iter()
            .any(|variant| matches!(variant, Type::TypeParam { .. } | Type::Generic { .. })))
}

/// True for the variants of a union with NO shape variant that needs a tag to be released: two or
/// more variants that are not `nothing`, one of which may own heap. With one such variant the
/// slot is that variant's raw pointer (null for `nothing`) and its own type says how to release it.
fn is_tagged_union_of_heap(variants: &[Type]) -> bool {
    let mut present = variants
        .iter()
        .filter(|variant| !matches!(variant, Type::Nothing));
    let count = present.clone().count();
    count >= 2 && present.any(type_may_own_heap)
}

/// Whether a value of `ty` may own heap memory, judged by the type's form alone (a shape is
/// assumed to; a type parameter may be instantiated with heap).
fn type_may_own_heap(ty: &Type) -> bool {
    match ty {
        Type::String
        | Type::BuiltinArray { .. }
        | Type::BuiltinMap { .. }
        | Type::BuiltinChannel { .. }
        | Type::BackgroundHandle { .. }
        | Type::Shape { .. }
        | Type::Generic { .. }
        | Type::TypeParam { .. }
        | Type::Dynamic { .. }
        | Type::MapEntry { .. }
        | Type::ErrorsCapable { .. } => true,
        Type::Maybe { inner } | Type::Sensitive { inner } => type_may_own_heap(inner),
        Type::BuiltinFixed { elem, .. } => type_may_own_heap(elem),
        Type::Union { variants } => variants.iter().any(type_may_own_heap),
        Type::Nothing
        | Type::Error
        | Type::Int
        | Type::Float
        | Type::Bool
        | Type::Number { .. }
        | Type::Range { .. }
        | Type::Options { .. } => false,
    }
}

/// Whether `ty` is, or holds anywhere inside it, the `Error` placeholder an unresolvable type
/// name leaves behind. Callers use it to skip a check whose slot type is already reported.
///
/// Time: O(size of the type)  Space: O(depth of the type)
fn type_contains_error(ty: &Type) -> bool {
    match ty {
        Type::Error => true,
        Type::Union { variants } => variants.iter().any(type_contains_error),
        Type::Generic { args, .. } => args.iter().any(type_contains_error),
        Type::BuiltinArray { elem }
        | Type::BuiltinFixed { elem, .. }
        | Type::BuiltinChannel { elem }
        | Type::Maybe { inner: elem }
        | Type::ErrorsCapable { inner: elem }
        | Type::Sensitive { inner: elem } => type_contains_error(elem),
        Type::BuiltinMap { key, val } | Type::MapEntry { key, val } => {
            type_contains_error(key) || type_contains_error(val)
        }
        _ => false,
    }
}

/// `source` is a union that lists `target` as one of its variants, and `target` is not itself a
/// union: the shape of the bug where a tagged envelope reaches a slot that expects the bare
/// variant. Used to pick the teaching diagnostic over the generic type mismatch.
fn is_union_into_its_variant(target: &Type, source: &Type) -> bool {
    match (target, source) {
        (Type::Union { .. }, _) => false,
        (_, Type::Union { variants }) => variants.iter().any(|variant| can_assign(target, variant)),
        _ => false,
    }
}

/// Return whether `ty` can appear inside a string interpolation `${}`.
///
/// Primitive types are always stringifiable (they have implicit `.toString()`).
/// Shape types are stringifiable when a standalone `toString` function exists
/// whose first parameter is that shape type. All other types are not stringifiable.
fn is_stringifiable(ty: &Type, sig_table: &crate::signatures::SignatureTable) -> bool {
    match ty {
        Type::String | Type::Int | Type::Float | Type::Bool => true,
        Type::Number { .. } => true,
        Type::Error => true, // suppress cascade errors from upstream type failures
        Type::Options { .. } => true, // .toString() built-in on options types
        Type::Shape { name } => {
            // A shape is stringifiable if there's a standalone `toString` function
            // whose first parameter type is `Shape { name }`.
            if let Some(sig) = sig_table.fns.get("toString") {
                if let Some((_, first_ty)) = sig.params.first() {
                    return first_ty == &Type::Shape { name: name.clone() };
                }
            }
            false
        }
        _ => false,
    }
}

/// Return the typeck `Type` for a type-attached constant like `int.max` or `number.epsilon`.
///
/// Returns `None` if the (type_name, const_name) pair is not a known constant.
/// All data lives in registry/features.toml — edit that file to add new constants.
pub fn type_attached_const_type(type_name: &str, const_name: &str) -> Option<Type> {
    let entry = ynz_registry::type_attached_constant_lookup(type_name, const_name)?;
    Some(match entry.value_type {
        "Int" => Type::Int,
        "Float" => Type::Float,
        "Number" => Type::Number { precision: 34 },
        other => panic!(
            "type_attached_const_type: unknown value_type {other:?} for {type_name}.{const_name}"
        ),
    })
}

// ── Option-B deferral checks (v0.3-M2 scope boundary) ────────────────────────
//
// v0.3-M2 supports `wait` at the top level of a function and inside `if` blocks.
// Two patterns require the full coroutine-locals transform that lands in M3:
//
//   1. `wait` inside a `while`/`for`/`match` body — the loop counter must survive
//      the pause point, which needs frame-backed mutable locals (M3 machinery).
//   2. A local binding (`let`/`const`) declared before a `wait` and read after it —
//      the binding would need a frame slot and flush-before-suspend discipline,
//      also M3 machinery.
//
// Function parameters are exempt from (2): they ARE frame-backed (slot-loaded at
// each resume point), so a param read after a `wait` is correct and accepted.
//
// These helpers run as a pre-pass in `check_function` for functions that contain
// any `wait`, and emit clean teaching errors instead of letting the codegen no-op
// or crash.

/// Returns true if the block contains any `wait` expression anywhere in its tree.
pub(crate) fn block_contains_wait(block: &Block) -> bool {
    block.stmts.iter().any(stmt_contains_wait_anywhere)
}

fn stmt_contains_wait_anywhere(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Expr(e) => expr_contains_wait_anywhere(e),
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => expr_contains_wait_anywhere(value),
        Stmt::If { cond, body, .. } => {
            expr_contains_wait_anywhere(cond) || block_contains_wait(body)
        }
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            expr_contains_wait_anywhere(scrutinee)
                || arms.iter().any(|a| block_contains_wait(&a.body))
                || else_arm.as_ref().is_some_and(block_contains_wait)
        }
        Stmt::While { cond, body, .. }
        | Stmt::For {
            iter: cond, body, ..
        } => expr_contains_wait_anywhere(cond) || block_contains_wait(body),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(expr_contains_wait_anywhere),
        Stmt::FieldAssign { target, value, .. } => {
            expr_contains_wait_anywhere(target) || expr_contains_wait_anywhere(value)
        }
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => {
            expr_contains_wait_anywhere(receiver)
                || expr_contains_wait_anywhere(index)
                || expr_contains_wait_anywhere(value)
        }
    }
}

fn expr_contains_wait_anywhere(expr: &Expr) -> bool {
    match expr {
        Expr::Wait(_, _) => true,
        Expr::Background(inner, _) => expr_contains_wait_anywhere(inner),
        Expr::Call(c) => {
            expr_contains_wait_anywhere(&c.callee) || c.args.iter().any(expr_contains_wait_anywhere)
        }
        Expr::BinOp { lhs, rhs, .. } => {
            expr_contains_wait_anywhere(lhs) || expr_contains_wait_anywhere(rhs)
        }
        Expr::UnaryOp { operand, .. } => expr_contains_wait_anywhere(operand),
        Expr::MethodCall { receiver, args, .. } => {
            expr_contains_wait_anywhere(receiver) || args.iter().any(expr_contains_wait_anywhere)
        }
        Expr::FieldAccess { receiver, .. } => expr_contains_wait_anywhere(receiver),
        Expr::IndexAccess {
            receiver, index, ..
        } => expr_contains_wait_anywhere(receiver) || expr_contains_wait_anywhere(index),
        Expr::StructLit { fields, .. } => {
            fields.iter().any(|f| expr_contains_wait_anywhere(&f.value))
        }
        Expr::ArrayLit { elements, .. } => elements.iter().any(expr_contains_wait_anywhere),
        Expr::MapLit { entries, .. } => entries
            .iter()
            .any(|(k, v)| expr_contains_wait_anywhere(k) || expr_contains_wait_anywhere(v)),
        Expr::PostfixOp { receiver, .. } => expr_contains_wait_anywhere(receiver),
        Expr::Is { expr: inner, .. } => expr_contains_wait_anywhere(inner),
        Expr::InterpolatedString(parts, _) => parts.iter().any(|p| match p {
            ynz_ast::nodes::StringPart::Expr(e, _) => expr_contains_wait_anywhere(e),
            ynz_ast::nodes::StringPart::Lit(_, _) => false,
        }),
        // Leaf nodes — no wait nested here.
        Expr::Ident(_, _)
        | Expr::StringLit(_, _)
        | Expr::IntLit(_, _)
        | Expr::NumberLit(_, _)
        | Expr::BoolLit(_, _)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. }
        | Expr::Error(_) => false,
    }
}

/// Returns `true` if any statement in `block` is a statement-position inferred-suspension
/// call — i.e., a bare `Stmt::Expr(Expr::Call)` or `Stmt::Let { value: Expr::Call, .. }`
/// where `is_suspending_call` is true.
///
/// Used by `collect_crossings_in_stmts` to decide whether an `if`-body contains a
/// suspension point when no explicit `wait` token is present.
fn block_contains_inferred_suspension(
    block: &Block,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    block.stmts.iter().any(|stmt| match stmt {
        Stmt::Expr(Expr::Call(c)) => is_suspending_call(c, suspending),
        Stmt::Let {
            value: Expr::Call(c),
            ..
        } => is_suspending_call(c, suspending),
        // `return suspendingCall()` suspends before the return's scope-exit release runs, so a
        // branch holding one suspends: the crossing scan must enter it to see that release read.
        Stmt::Return {
            value: Some(Expr::Call(c)),
            ..
        } => is_suspending_call(c, suspending),
        // v0.3-M4: a suspending conduit-method statement (`ch.send(v)` / `let x = ch.receive()`).
        Stmt::Expr(e) | Stmt::Let { value: e, .. } if expr_is_conduit_suspend(e, expr_types) => {
            true
        }
        // Recurse into nested `if` bodies — a branch inside a branch can suspend.
        Stmt::If { body, .. } => {
            block_contains_wait(body)
                || block_contains_inferred_suspension(body, suspending, expr_types)
        }
        _ => false,
    })
}

/// v0.3-M4 Phase 2: true when `expr` is a suspending conduit-method call at its ROOT —
/// `ch.send(v)` / `ch.receive()` / `h.send(v)` / `h.receive()` (optionally under an explicit
/// `wait`) on a plain-ident receiver whose typeck-resolved type is `channel<T>` or a
/// background task handle.
///
/// Receiver-type classification threads the ONE authoritative
/// [`crate::suspension_source::channel_method_suspends`] — never a second list. Typeck's
/// receiver/statement-position discipline (see `check_conduit_method_call`) guarantees every
/// conduit-method suspension in a well-typed program matches this ROOT-shape predicate.
pub fn expr_is_conduit_suspend(expr: &Expr, expr_types: &HashMap<(usize, usize), Type>) -> bool {
    let inner = match expr {
        Expr::Wait(inner, _) => inner.as_ref(),
        other => other,
    };
    let Expr::MethodCall {
        receiver, method, ..
    } = inner
    else {
        return false;
    };
    let Expr::Ident(_, rspan) = receiver.as_ref() else {
        return false;
    };
    let receiver_is_conduit = matches!(
        expr_types.get(&(rspan.start, rspan.end)),
        Some(Type::BuiltinChannel { .. } | Type::BackgroundHandle { .. })
    );
    crate::suspension_source::channel_method_suspends(receiver_is_conduit, method)
}

/// v0.3-M6 P1-1: true when `expr` is a UFCS suspending method call at its ROOT —
/// `value.method(args)` (optionally under an explicit `wait`) where the receiver's
/// typeck-resolved type is a shape and the function named `method` transitively suspends.
///
/// Classification threads the ONE authoritative
/// [`crate::suspension_source::ufcs_method_call_suspends`] arm — never a second name-keyed
/// derivation. Unlike the conduit predicate, the receiver is NOT restricted to a plain
/// identifier: any shape-typed receiver expression is legal UFCS.
///
/// `suspends` is the consumer's transitive suspend lookup (codegen closes over its
/// `suspend_set`; typeck closes over its `suspending_fns` set).
pub fn expr_is_ufcs_suspending_call(
    expr: &Expr,
    expr_types: &HashMap<(usize, usize), Type>,
    suspends: &dyn Fn(&str) -> bool,
) -> bool {
    let inner = match expr {
        Expr::Wait(inner, _) => inner.as_ref(),
        other => other,
    };
    let Expr::MethodCall {
        receiver, method, ..
    } = inner
    else {
        return false;
    };
    let rspan = receiver.span();
    let receiver_is_shape = matches!(
        expr_types.get(&(rspan.start, rspan.end)),
        Some(Type::Shape { .. })
    );
    crate::suspension_source::ufcs_method_call_suspends(receiver_is_shape, method, suspends)
}

/// v0.3-M4 Phase 2: true when `stmt` is a suspending conduit-method statement — a bare
/// `ch.send(v)` / `ch.receive()` expression statement or a `let x = ch.receive()` binding.
pub fn stmt_is_conduit_suspend(stmt: &Stmt, expr_types: &HashMap<(usize, usize), Type>) -> bool {
    match stmt {
        Stmt::Expr(e) | Stmt::Let { value: e, .. } => expr_is_conduit_suspend(e, expr_types),
        _ => false,
    }
}

/// v0.3-M4 Phase 2: true when `stmt` CONTAINS a suspending conduit-method statement at any
/// nesting depth (the statement itself, or inside an `if`/`while`/`for`/`match` body).
/// The SM-lowering router uses this the same way it uses `stmt_contains_wait` — a statement
/// containing a conduit suspension must route through the SM walker so the nested suspension
/// consumes its continuation state.
pub fn stmt_contains_conduit_suspend(
    stmt: &Stmt,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    if stmt_is_conduit_suspend(stmt, expr_types) {
        return true;
    }
    let block_contains = |b: &Block| {
        b.stmts
            .iter()
            .any(|s| stmt_contains_conduit_suspend(s, expr_types))
    };
    match stmt {
        Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => {
            block_contains(body)
        }
        Stmt::Match { arms, else_arm, .. } => {
            arms.iter().any(|a| block_contains(&a.body))
                || else_arm.as_ref().is_some_and(block_contains)
        }
        _ => false,
    }
}

/// Look up the typeck-resolved `Type` for a `let` or `const` binding named `target`
/// by scanning `stmts` and reading the resolved type from the typed module's expr_types.
///
/// Used by the nested-shape crossing guard (Check 2) to get the authoritative type
/// for a crossing local, including inferred types that may differ from the annotation.
pub fn find_crossing_local_typeck_type(
    stmts: &[Stmt],
    target: &str,
    typed: &TypedModule,
) -> Option<Type> {
    find_crossing_local_typeck_type_in_map(stmts, target, &typed.expr_types)
}

/// Implementation of type lookup using an expr_types map directly.
/// Called from Check 2 after check_stmts runs (where self.expr_types is populated)
/// and from the public helper above.
pub(crate) fn find_crossing_local_typeck_type_in_map(
    stmts: &[Stmt],
    target: &str,
    expr_types: &HashMap<(usize, usize), Type>,
) -> Option<Type> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, value, .. } if name == target => {
                let key = (value.span().start, value.span().end);
                return expr_types.get(&key).cloned();
            }
            Stmt::If { body, .. } => {
                if let Some(t) =
                    find_crossing_local_typeck_type_in_map(&body.stmts, target, expr_types)
                {
                    return Some(t);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(t) =
                    find_crossing_local_typeck_type_in_map(&body.stmts, target, expr_types)
                {
                    return Some(t);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(t) =
                        find_crossing_local_typeck_type_in_map(&arm.body.stmts, target, expr_types)
                    {
                        return Some(t);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(t) =
                        find_crossing_local_typeck_type_in_map(&eb.stmts, target, expr_types)
                    {
                        return Some(t);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Scan `stmts` for a `for` loop whose variable name is `target` and return the
/// element type of its iterator, derived from `expr_types`.
///
/// For-loop variables are bound by the iteration mechanism, not via `Stmt::Let`, so
/// neither `find_crossing_local_typeck_type_in_map` nor `find_let_annotation_type_in_stmts`
/// can find their type. This function fills that gap for Check 2b
/// (UnsupportedCrossingLocalType), which needs to know when a for-loop var over a map
/// (yielding `MapEntry`) or a fixed array crosses a `wait`.
///
/// Returns the ITERATOR's element type (e.g. `Type::MapEntry{..}` for a map iter,
/// `elem` for an array iter), or `None` if the target name is not a for-loop var.
pub(crate) fn find_for_loop_var_type_in_stmts(
    stmts: &[Stmt],
    target: &str,
    expr_types: &HashMap<(usize, usize), Type>,
) -> Option<Type> {
    for stmt in stmts {
        match stmt {
            Stmt::For {
                var, iter, body, ..
            } if var == target => {
                let key = (iter.span().start, iter.span().end);
                let iter_ty = expr_types.get(&key)?;
                return match iter_ty {
                    Type::BuiltinArray { elem } | Type::BuiltinFixed { elem, .. } => {
                        Some(*elem.clone())
                    }
                    Type::BuiltinMap { key: k, val: v } => Some(Type::MapEntry {
                        key: k.clone(),
                        val: v.clone(),
                    }),
                    Type::Range { .. } => Some(Type::Int),
                    _ => None,
                };
            }
            Stmt::If { body, .. } => {
                if let Some(t) = find_for_loop_var_type_in_stmts(&body.stmts, target, expr_types) {
                    return Some(t);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(t) = find_for_loop_var_type_in_stmts(&body.stmts, target, expr_types) {
                    return Some(t);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(t) =
                        find_for_loop_var_type_in_stmts(&arm.body.stmts, target, expr_types)
                    {
                        return Some(t);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(t) = find_for_loop_var_type_in_stmts(&eb.stmts, target, expr_types)
                    {
                        return Some(t);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Scan `stmts` for the first `let`/`const` binding named `target` and return its
/// annotation AST type (the `ty` field), if any.
///
/// Used by Check 2b (UnsupportedCrossingLocalType) to read the annotation type of a
/// crossing local without going through the mutating `ast_type_to_type` path, and by
/// codegen's crossing-local classification loop (v0.3-M6 Phase 1c step 3c) to apply
/// the union annotation override — the ONE annotation finder for both consumers, so
/// the guards and the classifier can never scan differently
/// (authoritative-derivation.md).
pub fn find_let_annotation_type_in_stmts(stmts: &[Stmt], target: &str) -> Option<AstType> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, ty, .. } if name == target => {
                return ty.clone();
            }
            Stmt::If { body, .. } => {
                if let Some(t) = find_let_annotation_type_in_stmts(&body.stmts, target) {
                    return Some(t);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(t) = find_let_annotation_type_in_stmts(&body.stmts, target) {
                    return Some(t);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(t) = find_let_annotation_type_in_stmts(&arm.body.stmts, target) {
                        return Some(t);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(t) = find_let_annotation_type_in_stmts(&eb.stmts, target) {
                        return Some(t);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Find the span of a `let`/`const` binding or for-loop header named `target` in `stmts`.
/// Returns `None` if the binding is not found (should not happen for valid crossings).
fn find_crossing_local_span(stmts: &[Stmt], target: &str) -> Option<SourceSpan> {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, span, .. } if name == target => {
                return Some(span.clone());
            }
            // For-loop variables are bound by the for header, not a Stmt::Let.
            // Point the error at the for statement itself so the user sees the loop.
            Stmt::For { var, span, .. } if var == target => {
                return Some(span.clone());
            }
            Stmt::If { body, .. } => {
                if let Some(s) = find_crossing_local_span(&body.stmts, target) {
                    return Some(s);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(s) = find_crossing_local_span(&body.stmts, target) {
                    return Some(s);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(s) = find_crossing_local_span(&arm.body.stmts, target) {
                        return Some(s);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(s) = find_crossing_local_span(&eb.stmts, target) {
                        return Some(s);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Returns `true` if `target` has a `let` declaration at the TOP LEVEL of `stmts`
/// that appears BEFORE any suspension point (explicit `wait` or inferred-suspension
/// call). Used to guard shadow detection: a crossing local that is only defined inside
/// a nested block, or whose top-level `let` appears AFTER all suspensions, cannot be
/// shadowed by the same name elsewhere — the outer `let` is not itself a crossing local.
fn has_top_level_let_before_suspension(
    stmts: &[Stmt],
    target: &str,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    for stmt in stmts {
        match stmt {
            // A suspension point before any top-level `let target` → the target is inner-only.
            Stmt::Expr(Expr::Wait(_, _)) => return false,
            Stmt::Expr(Expr::Call(c)) if is_suspending_call(c, suspending) => return false,
            // v0.3-M4: a bare conduit-method suspension (`ch.send(v)` / `ch.receive()`).
            Stmt::Expr(e) if expr_is_conduit_suspend(e, expr_types) => return false,
            // v0.3-M4: a conduit-suspend result binding — target's own producing suspension
            // makes it a top-level crossing candidate; a different binding's is a suspension.
            Stmt::Let { name, value, .. } if expr_is_conduit_suspend(value, expr_types) => {
                return name == target;
            }
            Stmt::Let {
                name,
                value: Expr::Wait(_, _),
                ..
            } if name == target => {
                // The target itself is a result-binding of a wait — it crosses by its OWN
                // wait, so it's a top-level crossing candidate.
                return true;
            }
            Stmt::Let {
                name,
                value: Expr::Wait(_, _),
                ..
            } => {
                // A DIFFERENT result-binding wait — counts as a suspension point.
                let _ = name;
                return false;
            }
            Stmt::Let {
                name,
                value: Expr::Call(c),
                ..
            } if is_suspending_call(c, suspending) && name != target => {
                // A different result-binding via suspending call — suspension point.
                return false;
            }
            // An `if` body containing a wait is a suspension point for the outer sequence.
            Stmt::If { body, .. }
                if block_contains_wait(body)
                    || block_contains_inferred_suspension(body, suspending, expr_types) =>
            {
                return false;
            }
            // A `while` or `for` body containing a wait is equally a suspension point for
            // the outer sequence — the loop may suspend and resume, so any `let target`
            // appearing AFTER the loop is past a suspension boundary, not before it.
            Stmt::While { body, .. } | Stmt::For { body, .. }
                if block_contains_wait(body)
                    || block_contains_inferred_suspension(body, suspending, expr_types) =>
            {
                return false;
            }
            // A `match` arm containing a wait is also a suspension point for the outer
            // sequence.
            Stmt::Match { arms, else_arm, .. }
                if arms.iter().any(|a| {
                    block_contains_wait(&a.body)
                        || block_contains_inferred_suspension(&a.body, suspending, expr_types)
                }) || else_arm.as_ref().is_some_and(|eb| {
                    block_contains_wait(eb)
                        || block_contains_inferred_suspension(eb, suspending, expr_types)
                }) =>
            {
                return false;
            }
            // A top-level `let target` found before any suspension.
            Stmt::Let { name, .. } if name == target => return true,
            _ => {}
        }
    }
    false
}

/// Returns `true` if `target` is re-declared with a `let` inside any nested scope
/// (if/while/for/match body) within `stmts`, AND there is also an outer `let target`
/// at the top level of `stmts` that establishes the crossing local.
///
/// This distinguishes two cases:
///   (a) Shadow: outer `let x = 10` at top level, inner `let x = 99` in nested scope.
///       Both exist → this is a shadow. Return true.
///   (b) Sole nested definition: crossing local `let inner = 42` is ONLY defined inside
///       a nested scope, no outer `let inner` exists at top level.
///       Only inner exists → NOT a shadow. Return false.
///
/// Case (a) is rejected at typeck (ambiguous name across suspension boundary).
/// Case (b) is handled by codegen: the sm_entry alloca is reused regardless of depth.
fn find_shadow_in_stmts(stmts: &[Stmt], target: &str) -> bool {
    // Check: is there an outer top-level `let target` definition?
    let has_outer_def = stmts
        .iter()
        .any(|stmt| matches!(stmt, Stmt::Let { name, .. } if name == target));
    if !has_outer_def {
        // No outer definition at this level — any nested `let target` is the SOLE
        // definition of this crossing local, not a shadow.
        return false;
    }
    // Outer definition exists: now check if there's also a re-declaration inside
    // any nested scope.
    for stmt in stmts {
        match stmt {
            Stmt::If { body, .. } if let_in_stmts_at_top_or_nested(&body.stmts, target) => {
                return true;
            }
            Stmt::While { body, .. } | Stmt::For { body, .. }
                if let_in_stmts_at_top_or_nested(&body.stmts, target) =>
            {
                return true;
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let_in_stmts_at_top_or_nested(&arm.body.stmts, target) {
                        return true;
                    }
                }
                if let Some(eb) = else_arm {
                    if let_in_stmts_at_top_or_nested(&eb.stmts, target) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Returns `true` if a `let target = ...` appears anywhere in `stmts` (at top level
/// of this list or in any nested scope within it).
fn let_in_stmts_at_top_or_nested(stmts: &[Stmt], target: &str) -> bool {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, .. } if name == target => return true,
            Stmt::If { body, .. } if let_in_stmts_at_top_or_nested(&body.stmts, target) => {
                return true;
            }
            Stmt::While { body, .. } | Stmt::For { body, .. }
                if let_in_stmts_at_top_or_nested(&body.stmts, target) =>
            {
                return true;
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let_in_stmts_at_top_or_nested(&arm.body.stmts, target) {
                        return true;
                    }
                }
                if let Some(eb) = else_arm {
                    if let_in_stmts_at_top_or_nested(&eb.stmts, target) {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// Returns `true` if a `let target = ...` appears at the TOP LEVEL of `stmts` — not
/// inside any nested block. Used by Check 3b to detect top-level parameter shadowing.
///
/// Time: O(n) where n = len(stmts).
fn has_top_level_let_in_stmts(stmts: &[Stmt], target: &str) -> bool {
    stmts
        .iter()
        .any(|stmt| matches!(stmt, Stmt::Let { name, .. } if name == target))
}

/// Returns `true` if a `let target = ...` appears at the TOP LEVEL of `stmts` AFTER the
/// first suspension point.
///
/// Used by Check 3 shape (b): a crossing local (pre-wait binding exists) that is also
/// re-declared at the top level after a suspension has a guaranteed frame-slot collision
/// regardless of whether any read resolves to the outer or redeclared binding.
///
/// Time: O(n) where n = len(stmts).
fn has_top_level_let_after_suspension(
    stmts: &[Stmt],
    target: &str,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    let Some(susp_idx) = first_top_level_suspension_idx(stmts, suspending, expr_types) else {
        return false;
    };
    stmts[susp_idx + 1..]
        .iter()
        .any(|stmt| matches!(stmt, Stmt::Let { name, .. } if name == target))
}

/// Returns the index of the FIRST top-level suspension point in `stmts`, or `None`
/// if there is no suspension at the top level.
///
/// A "top-level suspension" is one of:
/// - An explicit `wait expr` statement
/// - A direct suspending-call statement
/// - A `let name = wait expr` or `let name = suspending_call(...)` binding
/// - An `if` body that itself contains a wait (the if is therefore a suspension point
///   for the enclosing sequence, because the resume_switch must be able to jump into it)
///
/// Used by `outer_is_genuine_crossing_local` to identify the slice of statements that
/// follow the first suspension — the slice that must be scanned for outer-binding reads
/// via `stmts_ref_target_non_shadowed_sequential`.
fn first_top_level_suspension_idx(
    stmts: &[Stmt],
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
) -> Option<usize> {
    for (i, stmt) in stmts.iter().enumerate() {
        match stmt {
            Stmt::Expr(Expr::Wait(_, _)) => return Some(i),
            Stmt::Expr(Expr::Call(c)) if is_suspending_call(c, suspending) => return Some(i),
            // v0.3-M4: conduit-method suspension statements (`ch.send(v)` / `let x = ch.receive()`).
            s if stmt_is_conduit_suspend(s, expr_types) => return Some(i),
            Stmt::Let {
                value: Expr::Wait(_, _),
                ..
            } => return Some(i),
            Stmt::Let {
                value: Expr::Call(c),
                ..
            } if is_suspending_call(c, suspending) => return Some(i),
            Stmt::If { body, .. }
                if block_contains_wait(body)
                    || block_contains_inferred_suspension(body, suspending, expr_types) =>
            {
                return Some(i);
            }
            // A `while` or `for` body that contains a suspension is itself a suspension
            // point at the top level — each iteration may suspend, so any local declared
            // before the loop and read after it (or via the back-edge condition) crosses
            // a suspension boundary.
            Stmt::While { body, .. } | Stmt::For { body, .. }
                if block_contains_wait(body)
                    || block_contains_inferred_suspension(body, suspending, expr_types) =>
            {
                return Some(i);
            }
            // A `match` arm body that contains a suspension is also a top-level suspension
            // point — any local declared before the `match` and read after it crosses.
            Stmt::Match { arms, else_arm, .. }
                if arms.iter().any(|a| {
                    block_contains_wait(&a.body)
                        || block_contains_inferred_suspension(&a.body, suspending, expr_types)
                }) || else_arm.as_ref().is_some_and(|eb| {
                    block_contains_wait(eb)
                        || block_contains_inferred_suspension(eb, suspending, expr_types)
                }) =>
            {
                return Some(i);
            }
            _ => {}
        }
    }
    None
}

/// Returns `true` when `target` is a GENUINE top-level crossing local, gating the shadow
/// and top-level-redeclaration checks in Check 3.
///
/// Two cases both return `true` (either triggers the subsequent collision checks):
///
/// - **Unmasked post-wait read**: outer `let target` before suspension AND `target` is
///   read after a top-level suspension in a context where the read lexically resolves to
///   the outer binding (not masked by a same-level re-declaration).
///
/// - **Top-level redeclaration after suspension**: outer `let target` before suspension
///   AND another `let target` at the TOP LEVEL of `stmts` after the suspension. Even
///   when all post-wait reads resolve to the re-declared binding (not the outer one),
///   both bindings share the same name-keyed frame slot — the redeclaration clobbers the
///   outer value, producing a silent wrong answer. The caller (Check 3) emits a distinct
///   error for this shape via `has_top_level_let_after_suspension`.
///
/// Contrasting cases:
///   GENUINE (error, unmasked read): `let x=10; wait; print(x)` → outer x read after wait
///   GENUINE (error, deep shadow): `let x=10; wait; if{ if{let x=99}; print(x) }` →
///     `print(x)` at the outer if-body level resolves to outer x → error
///   GENUINE (error, top-level redecl): `let x=10; wait; let x=99; if{print(x)}` →
///     top-level `let x=99` after wait → slot collision → error (shape b in Check 3)
///   FALSE POSITIVE (outer read-only before wait): `let x=hi; print(x); if{let x=42;
///     wait; print(x)}` — outer x has NO read and NO redeclaration after any top-level
///     suspension → must NOT fire
fn outer_is_genuine_crossing_local(
    stmts: &[Stmt],
    target: &str,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    // Precondition: outer `let target` must exist before a top-level suspension.
    if !has_top_level_let_before_suspension(stmts, target, suspending, expr_types) {
        return false;
    }
    let Some(susp_idx) = first_top_level_suspension_idx(stmts, suspending, expr_types) else {
        return false;
    };
    let post_wait = &stmts[susp_idx + 1..];
    // Case 1: unmasked post-wait read resolving to the outer binding.
    if stmts_ref_target_non_shadowed_sequential(post_wait, target) {
        return true;
    }
    // Case 2: top-level re-declaration after the suspension (slot collision even when
    // all reads are masked). The sequential walker stops at `let target` and returns
    // false for reads, but the slot collision exists regardless.
    if post_wait
        .iter()
        .any(|stmt| matches!(stmt, Stmt::Let { name, .. } if name == target))
    {
        return true;
    }
    // Case 3: the first top-level suspension is a suspending loop (`while` or `for`) or a
    // suspending `match`. Both exhibit the back-edge problem:
    //
    // For loops — the condition/iter expression is re-evaluated on each iteration AFTER
    // the previous iteration's `wait` completes. A local read in the condition appears
    // textually before the `wait` in the source but is a post-suspension read at runtime.
    // A purely post-stmt scan (Cases 1-2) misses it because the back-edge read lives
    // inside the loop node, not in the statements that follow it.
    //
    // For match — any arm body containing a `wait` can reference outer locals. If the
    // match is the first top-level suspension and all post-match reads are masked, Cases
    // 1-2 miss those arm-internal reads.
    //
    // `stmt_refs_target_non_shadowed` handles `Stmt::While`, `Stmt::For`, AND
    // `Stmt::Match` — it scans the iter/cond and all arm bodies with correct inner-shadow
    // semantics — so one call covers any of these suspension nodes.
    if matches!(
        &stmts[susp_idx],
        Stmt::While { .. } | Stmt::For { .. } | Stmt::Match { .. }
    ) && stmt_refs_target_non_shadowed(&stmts[susp_idx], target)
    {
        return true;
    }
    false
}

/// Returns `true` when any nested block inside `stmts` (if/while/for/match body)
/// contains a `let target` declaration anywhere within it (at any depth).
///
/// Used by Check 3b Shape (a) to conservatively reject any nested param shadow in a
/// suspending function. The conservative guard is necessary because the frame-slot system
/// keys every crossing local and parameter by NAME — a nested `let pname` shares the
/// parameter's name-keyed slot, and every continuation state's `reload_params_from_frame`
/// overwrites `cg.locals[pname]` with the current slot pointer. Even a non-crossing
/// inner shadow would cause the reload to install the inner alloca into `cg.locals`,
/// corrupting the parameter across the next suspension.
///
/// The precise per-binding-ID lifting path (one slot per binding ID, keyed by span or
/// monotonic counter rather than by name) is tracked as roadmap M3c
/// (`v0-3-m3c-shadow-parity`). Until then, same-name reuse in a nested scope is a
/// safe-conservative compile error for all suspending functions.
///
/// Time: O(n) where n = total statement count in `stmts` (recursive).
pub(crate) fn param_has_nested_let_shadow(stmts: &[Stmt], target: &str) -> bool {
    for stmt in stmts {
        let bodies: Vec<&[Stmt]> = match stmt {
            Stmt::If { body, .. } => vec![&body.stmts],
            Stmt::While { body, .. } | Stmt::For { body, .. } => vec![&body.stmts],
            Stmt::Match { arms, else_arm, .. } => {
                let mut bs: Vec<&[Stmt]> = arms.iter().map(|a| a.body.stmts.as_slice()).collect();
                if let Some(eb) = else_arm {
                    bs.push(&eb.stmts);
                }
                bs
            }
            _ => continue,
        };
        for body in bodies {
            if let_in_stmts_at_top_or_nested(body, target) {
                return true;
            }
        }
    }
    false
}

/// Does `stmt` contain a `return` at any nesting depth? An Auto-Arc group boundary: the
/// caller-side transient is released by straight-line code after the last spawn, and an
/// early exit between two spawns would skip that release (a leaked count, never a free-early).
/// The end of the source range a task parked in `stmts[index]` may have run: the statement itself,
/// and, when it is a call statement, the run of call statements after it. Codegen overlaps such a
/// run as one group (independent I/O, CPU or fused) that parks once for all its members, so a read
/// inside any of them may have handed a value over before the park
/// (`ReleasePlan::suspension_edge`). O(run length) time.
fn group_reach_end(stmts: &[Stmt], index: usize) -> usize {
    let mut end = crate::release_plan::stmt_span(&stmts[index]).1;
    if !stmt_is_call_statement(&stmts[index]) {
        return end;
    }
    for next in &stmts[index + 1..] {
        if !stmt_is_call_statement(next) {
            break;
        }
        end = crate::release_plan::stmt_span(next).1;
    }
    end
}

/// True for `callee(args)` and `let name = callee(args)`: the statements a group is made of.
fn stmt_is_call_statement(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::Expr(Expr::Call(_))
            | Stmt::Let {
                value: Expr::Call(_),
                ..
            }
    )
}

fn collect_reassigned_names(stmts: &[Stmt], out: &mut HashSet<String>) {
    for stmt in stmts {
        if let Stmt::Assign { target, .. } = stmt {
            out.insert(target.clone());
        }
        for nested in crate::release_plan::nested_blocks(stmt) {
            collect_reassigned_names(&nested.stmts, out);
        }
    }
}

fn loop_body_of(stmt: &Stmt) -> Option<&Block> {
    match stmt {
        Stmt::While { body, .. } | Stmt::For { body, .. } => Some(body),
        _ => None,
    }
}

fn collect_spawn_statements<'s>(block: &'s Block, out: &mut Vec<&'s Stmt>) {
    for stmt in &block.stmts {
        if matches!(
            stmt,
            Stmt::Expr(Expr::Background(..))
                | Stmt::Let {
                    value: Expr::Background(..),
                    ..
                }
        ) {
            out.push(stmt);
        }
        for nested in crate::release_plan::nested_blocks(stmt) {
            collect_spawn_statements(nested, out);
        }
    }
}

fn stmt_contains_return(stmt: &Stmt) -> bool {
    let block = |b: &Block| b.stmts.iter().any(stmt_contains_return);
    match stmt {
        Stmt::Return { .. } => true,
        Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => block(body),
        Stmt::Match { arms, else_arm, .. } => {
            arms.iter().any(|a| block(&a.body)) || else_arm.as_ref().is_some_and(block)
        }
        Stmt::Expr(_)
        | Stmt::Let { .. }
        | Stmt::Assign { .. }
        | Stmt::FieldAssign { .. }
        | Stmt::IndexAssign { .. } => false,
    }
}

/// May `stmt` suspend the enclosing function? CONSERVATIVE and purely syntactic — an
/// Auto-Arc group boundary (`admit_arc_group_for` item 1), judged over statements whose
/// expression types are not yet inferred, so it cannot use `stmt_is_conduit_suspend`'s
/// `expr_types` view. Anything that COULD be a suspension point counts: an explicit `wait`,
/// a call to a function the may-block fixpoint marked `suspends` or to a base suspension
/// intrinsic, a call through a non-identifier callee, or a `send`/`receive` method call on
/// ANY receiver (a conduit's suspending methods, by name). A `background` spawn is never a
/// suspension of the parent. Over-approximating only declines a group to the shipped copy
/// path; under-approximating would hand a straight-line transient across a frame boundary.
fn stmt_may_suspend_conservative(stmt: &Stmt, sigs: &SignatureTable) -> bool {
    let expr = |e: &Expr| expr_may_suspend_conservative(e, sigs);
    let block = |b: &Block| {
        b.stmts
            .iter()
            .any(|s| stmt_may_suspend_conservative(s, sigs))
    };
    match stmt {
        Stmt::Expr(e) => expr(e),
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => expr(value),
        Stmt::If { cond, body, .. } => expr(cond) || block(body),
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            expr(scrutinee)
                || arms.iter().any(|a| block(&a.body))
                || else_arm.as_ref().is_some_and(block)
        }
        Stmt::While { cond, body, .. } => expr(cond) || block(body),
        Stmt::For { iter, body, .. } => expr(iter) || block(body),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(expr),
        Stmt::FieldAssign { target, value, .. } => expr(target) || expr(value),
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => expr(receiver) || expr(index) || expr(value),
    }
}

fn expr_may_suspend_conservative(expr: &Expr, sigs: &SignatureTable) -> bool {
    let r = |e: &Expr| expr_may_suspend_conservative(e, sigs);
    let fn_suspends = |name: &str| {
        sigs.fns.get(name).is_some_and(|s| s.suspends) || is_base_suspension_intrinsic(name)
    };
    match expr {
        Expr::Wait(..) => true,
        // A spawn is not a suspension of the parent: the spawned CALLEE's suspension belongs
        // to the task. Its ARGUMENTS are evaluated by the parent — typeck rejects a suspending
        // call there, but walking them anyway keeps this predicate a true over-approximation of
        // the may-block fixpoint on EVERY input (`suspends_parity_tests`), not only on accepted
        // programs; on an accepted program the walk returns `false` exactly as before.
        Expr::Background(inner, _) => match inner.as_ref() {
            Expr::Call(c) => c.args.iter().any(r),
            Expr::MethodCall { receiver, args, .. } => r(receiver) || args.iter().any(r),
            other => r(other),
        },
        Expr::Call(c) => match &c.callee {
            Expr::Ident(name, _) => fn_suspends(name) || c.args.iter().any(r),
            _ => true,
        },
        Expr::MethodCall {
            receiver,
            method,
            args,
            ..
        } => {
            CHANNEL_SUSPENDING_METHODS.contains(&method.as_str())
                || fn_suspends(method)
                || r(receiver)
                || args.iter().any(r)
        }
        Expr::BinOp { lhs, rhs, .. } => r(lhs) || r(rhs),
        Expr::UnaryOp { operand, .. } => r(operand),
        Expr::FieldAccess { receiver, .. } | Expr::PostfixOp { receiver, .. } => r(receiver),
        Expr::IndexAccess {
            receiver, index, ..
        } => r(receiver) || r(index),
        Expr::StructLit { fields, .. } => fields.iter().any(|f| r(&f.value)),
        Expr::ArrayLit { elements, .. } => elements.iter().any(r),
        Expr::MapLit { entries, .. } => entries.iter().any(|(k, v)| r(k) || r(v)),
        Expr::Is { expr: inner, .. } => r(inner),
        Expr::InterpolatedString(parts, _) => parts.iter().any(|p| match p {
            ynz_ast::nodes::StringPart::Expr(e, _) => r(e),
            ynz_ast::nodes::StringPart::Lit(_, _) => false,
        }),
        Expr::Ident(_, _)
        | Expr::StringLit(_, _)
        | Expr::IntLit(_, _)
        | Expr::NumberLit(_, _)
        | Expr::BoolLit(_, _)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. }
        | Expr::Error(_) => false,
    }
}

fn ident_read_in_stmt(stmt: &Stmt, name: &str) -> bool {
    let mut found = false;
    visit_ident_reads_in_stmt(stmt, name, &mut |_| found = true);
    found
}

/// Call `visit` with the span of every read of `name` in `stmt`, nested blocks included, in no
/// particular order. THE walk `ident_read_in_stmt` and the last-read lookup of a hand-over loop
/// row (`last_ident_read_in_stmts`) share. O(size of `stmt`) time, O(1) memory.
fn visit_ident_reads_in_stmt(stmt: &Stmt, name: &str, visit: &mut dyn FnMut(&SourceSpan)) {
    match stmt {
        Stmt::Expr(e) => visit_ident_reads_in_expr(e, name, visit),
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
            visit_ident_reads_in_expr(value, name, visit)
        }
        Stmt::Return { value, .. } => {
            if let Some(e) = value {
                visit_ident_reads_in_expr(e, name, visit);
            }
        }
        Stmt::FieldAssign { target, value, .. } => {
            visit_ident_reads_in_expr(target, name, visit);
            visit_ident_reads_in_expr(value, name, visit);
        }
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => {
            visit_ident_reads_in_expr(receiver, name, visit);
            visit_ident_reads_in_expr(index, name, visit);
            visit_ident_reads_in_expr(value, name, visit);
        }
        Stmt::If { cond, body, .. } | Stmt::While { cond, body, .. } => {
            visit_ident_reads_in_expr(cond, name, visit);
            for inner in &body.stmts {
                visit_ident_reads_in_stmt(inner, name, visit);
            }
        }
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            visit_ident_reads_in_expr(scrutinee, name, visit);
            for arm in arms {
                for inner in &arm.body.stmts {
                    visit_ident_reads_in_stmt(inner, name, visit);
                }
            }
            if let Some(block) = else_arm {
                for inner in &block.stmts {
                    visit_ident_reads_in_stmt(inner, name, visit);
                }
            }
        }
        Stmt::For { iter, body, .. } => {
            visit_ident_reads_in_expr(iter, name, visit);
            for inner in &body.stmts {
                visit_ident_reads_in_stmt(inner, name, visit);
            }
        }
    }
}

/// True when `stmt`, at any nesting depth, assigns `name` or declares a binding of that name
/// (a shadowing `let` makes the name denote a new value). THE writer walk of
/// `Checker::loop_hands_rows_over`; reads are `ident_read_in_stmt`'s.
/// O(size of `stmt`) time, O(depth) memory.
fn stmt_writes_binding(stmt: &Stmt, name: &str) -> bool {
    let any_in = |block: &Block| {
        block
            .stmts
            .iter()
            .any(|inner| stmt_writes_binding(inner, name))
    };
    match stmt {
        Stmt::Assign { target, .. } => target == name,
        Stmt::Let { name: declared, .. } => declared == name,
        Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => any_in(body),
        Stmt::Match { arms, else_arm, .. } => {
            arms.iter().any(|arm| any_in(&arm.body)) || else_arm.as_ref().is_some_and(any_in)
        }
        Stmt::Expr(_)
        | Stmt::Return { .. }
        | Stmt::FieldAssign { .. }
        | Stmt::IndexAssign { .. } => false,
    }
}

/// The span of the read of `name` that sits last in the source of `stmts`, or `None` when
/// nothing reads it. O(size of `stmts`) time, O(1) memory.
fn last_ident_read_in_stmts(stmts: &[Stmt], name: &str) -> Option<SourceSpan> {
    let mut last: Option<SourceSpan> = None;
    for stmt in stmts {
        visit_ident_reads_in_stmt(stmt, name, &mut |read| {
            if last.as_ref().map_or(true, |kept| read.start > kept.start) {
                last = Some(read.clone());
            }
        });
    }
    last
}

/// Returns `true` if `stmt` references `target` in a context where the reference
/// lexically resolves to an OUTER declaration — i.e., the nearest enclosing `let target`
/// at the point of the read is the outer binding, not an inner shadow.
///
/// Lexical resolution rule: a `let target` only shadows `target` within its own scope
/// (the block it is declared in) from its declaration point forward. It does NOT shadow
/// `target` in statements at the SAME level before the inner `let target` appears, and it
/// does NOT shadow `target` in statements AFTER a nested block whose INTERIOR declares
/// `target` (the inner scope has closed by then).
///
/// Correct examples:
///   `if { if { let x=99 }; print(x) }` — the `print(x)` is at the outer if-body level;
///     the inner `let x=99` is inside a deeper nested scope that has closed before `print`.
///     `print(x)` lexically resolves to the outer `x` → returns true.
///   `if { let x=42; print(x) }` — `let x=42` is at THIS level; `print(x)` after it
///     resolves to the INNER binding, not the outer → returns false.
///
/// Used by `outer_is_genuine_crossing_local`.
fn stmt_refs_target_non_shadowed(stmt: &Stmt, target: &str) -> bool {
    match stmt {
        Stmt::Expr(e) => expr_refs_ident(e, target),
        Stmt::Let { value, .. } => {
            // The RHS is evaluated before the new binding takes effect; even if this
            // stmt re-declares `target`, the RHS read resolves to the outer binding.
            expr_refs_ident(value, target)
        }
        Stmt::Assign { value, .. } => expr_refs_ident(value, target),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(|e| expr_refs_ident(e, target)),
        Stmt::FieldAssign {
            target: recv,
            value,
            ..
        } => expr_refs_ident(recv, target) || expr_refs_ident(value, target),
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => {
            expr_refs_ident(receiver, target)
                || expr_refs_ident(index, target)
                || expr_refs_ident(value, target)
        }
        Stmt::If { cond, body, .. } => {
            if expr_refs_ident(cond, target) {
                return true;
            }
            stmts_ref_target_non_shadowed_sequential(&body.stmts, target)
        }
        Stmt::While { cond, body, .. }
        | Stmt::For {
            iter: cond, body, ..
        } => {
            if expr_refs_ident(cond, target) {
                return true;
            }
            stmts_ref_target_non_shadowed_sequential(&body.stmts, target)
        }
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            if expr_refs_ident(scrutinee, target) {
                return true;
            }
            for arm in arms {
                if stmts_ref_target_non_shadowed_sequential(&arm.body.stmts, target) {
                    return true;
                }
            }
            if let Some(eb) = else_arm {
                if stmts_ref_target_non_shadowed_sequential(&eb.stmts, target) {
                    return true;
                }
            }
            false
        }
    }
}

/// Walks `stmts` sequentially, returning `true` if any statement references `target`
/// where the reference lexically resolves to an outer binding (not an inner shadow
/// declared at THIS scope level).
///
/// A `let target` at the top level of `stmts` creates a shadow from its declaration
/// point forward within THIS scope. Statements before that `let` still resolve to the
/// outer binding. Statements after it at THIS level resolve to the inner binding and
/// are NOT counted. A `let target` inside a nested sub-block (e.g., `if { let target }`)
/// only shadows within that sub-block — it has NO effect on sibling statements at THIS
/// level, even those appearing AFTER the sub-block.
///
/// Time: O(n × d) where n = stmts count, d = nesting depth.
fn stmts_ref_target_non_shadowed_sequential(stmts: &[Stmt], target: &str) -> bool {
    for stmt in stmts {
        match stmt {
            // A `let target` AT THIS SCOPE LEVEL: the RHS resolves to the outer binding,
            // but all subsequent statements at this level now see the inner binding.
            // Return based only on the RHS, then stop (remaining stmts shadow the outer).
            Stmt::Let { name, value, .. } if name == target => {
                return expr_refs_ident(value, target);
            }
            // Any other statement: check if it references `target` resolving to the outer.
            s => {
                if stmt_refs_target_non_shadowed(s, target) {
                    return true;
                }
            }
        }
    }
    false
}

/// The span of the binding read in `expr` that `provenance` classifies `Whole`: the expression
/// itself, or the operand of a `wait` (whose provenance is its operand's). It is the span the
/// read check reported, so the sinks do not report one read twice. O(depth) time, O(1) memory.
fn binding_read_span(expr: &Expr) -> &SourceSpan {
    match expr {
        Expr::Wait(inner, _) => binding_read_span(inner),
        _ => expr.span(),
    }
}

/// Returns `true` if `expr` reads the binding `target`: an `Expr::Ident` of that name, or `self`
/// when `target` is `self` (the `self` parameter is a binding like any other).
fn expr_refs_ident(expr: &Expr, target: &str) -> bool {
    let mut found = false;
    visit_ident_reads_in_expr(expr, target, &mut |_| found = true);
    found
}

/// Call `visit` with the span of every read of `target` in `expr` (`expr_refs_ident`'s walk).
/// O(size of `expr`) time, O(1) memory.
fn visit_ident_reads_in_expr(expr: &Expr, target: &str, visit: &mut dyn FnMut(&SourceSpan)) {
    match expr {
        Expr::Ident(name, span) => {
            if name == target {
                visit(span);
            }
        }
        Expr::SelfValue { span } => {
            if target == "self" {
                visit(span);
            }
        }
        Expr::Wait(inner, _) | Expr::Background(inner, _) => {
            visit_ident_reads_in_expr(inner, target, visit)
        }
        Expr::Call(c) => {
            visit_ident_reads_in_expr(&c.callee, target, visit);
            for arg in &c.args {
                visit_ident_reads_in_expr(arg, target, visit);
            }
        }
        Expr::BinOp { lhs, rhs, .. } => {
            visit_ident_reads_in_expr(lhs, target, visit);
            visit_ident_reads_in_expr(rhs, target, visit);
        }
        Expr::UnaryOp { operand, .. } => visit_ident_reads_in_expr(operand, target, visit),
        Expr::MethodCall { receiver, args, .. } => {
            visit_ident_reads_in_expr(receiver, target, visit);
            for arg in args {
                visit_ident_reads_in_expr(arg, target, visit);
            }
        }
        Expr::FieldAccess { receiver, .. } | Expr::PostfixOp { receiver, .. } => {
            visit_ident_reads_in_expr(receiver, target, visit)
        }
        Expr::IndexAccess {
            receiver, index, ..
        } => {
            visit_ident_reads_in_expr(receiver, target, visit);
            visit_ident_reads_in_expr(index, target, visit);
        }
        Expr::StructLit { fields, .. } => {
            for field in fields {
                visit_ident_reads_in_expr(&field.value, target, visit);
            }
        }
        Expr::ArrayLit { elements, .. } => {
            for element in elements {
                visit_ident_reads_in_expr(element, target, visit);
            }
        }
        Expr::MapLit { entries, .. } => {
            for (key, value) in entries {
                visit_ident_reads_in_expr(key, target, visit);
                visit_ident_reads_in_expr(value, target, visit);
            }
        }
        Expr::Is { expr: inner, .. } => visit_ident_reads_in_expr(inner, target, visit),
        Expr::InterpolatedString(parts, _) => {
            for part in parts {
                if let ynz_ast::nodes::StringPart::Expr(inner, _) = part {
                    visit_ident_reads_in_expr(inner, target, visit);
                }
            }
        }
        Expr::StringLit(_, _)
        | Expr::IntLit(_, _)
        | Expr::NumberLit(_, _)
        | Expr::BoolLit(_, _)
        | Expr::NoneLit { .. }
        | Expr::Error(_) => {}
    }
}

/// Describes a local binding declared before a `wait` in a function body that is
/// also referenced after that wait.
pub struct LocalCrossesWait {
    /// Name of the local binding.
    pub name: String,
    /// Span of the usage AFTER the wait (for error reporting).
    pub use_span: SourceSpan,
}

/// Return the deduplicated set of local binding NAMES that cross a suspension
/// boundary in `f` — the subset that codegen must frame-back.
///
/// Excludes parameters (they already have frame slots). The result is a sorted,
/// deduplicated `Vec<String>` suitable for deterministic slot index assignment.
///
/// `expr_types` is required to detect map-iterator for-loops. For map loops the
/// loop variable (e.g. `entry`) is NOT added to crossing_names because the SM map
/// codegen re-creates the entry struct on each body-bb entry from ynz_map_iter_get —
/// it does not need a frame slot. Passing `None` disables this detection and falls
/// back to the old behaviour (adding the var for all non-destructure for-loops).
/// v0.3-M7 Phase 6 — THE back-edge poll-yield qualifying predicate (one definition).
///
/// Inside an ADMITTED state-machine function (see [`back_edge_yield_admission`]), a loop
/// statement's back edge becomes one poll-yield suspension point iff this returns true:
///
///   - `while` — always qualifies.
///   - `for` over a LITERAL `range(...)` call, an `array<T>`, or a `map<K, V>` — the
///     iteration forms whose SM loop arms hold their cursor in a frame slot, so the loop
///     can resume at its header after a yield.
///   - `for` over `fixed<T>` — EXCLUDED: fixed arrays are stack-allocated in the resume
///     function's stack frame, which dies on Pending; a yield mid-iteration would leave
///     the header re-reading a dangling alloca (the same hazard Check 1b
///     FixedArrayIterWithWait rejects for explicit waits).
///   - `for` over a string / shape-iterable / stored-range variable — EXCLUDED: these
///     forms lower through the SM walker's non-frame-backed fallback and cannot host a
///     suspension point. Both exclusions are named residuals in
///     IMP-no-function-coloring.md's Scheduler Preemption Model, never silent.
///
/// Consumed by: the crossing-local walk here (via its `back_edge_yield` flag), the
/// admission gate below, codegen's `count_suspension_points`, and codegen's SM-walker
/// routing + loop-arm emission. NEVER re-derive an "equivalent" per-consumer copy
/// (authoritative-derivation.md — this is exactly R8's twin-derivation hazard).
///
/// Time: O(1)  Space: O(1)
pub fn loop_stmt_back_edge_yields(stmt: &Stmt, expr_types: &HashMap<(usize, usize), Type>) -> bool {
    match stmt {
        Stmt::While { .. } => true,
        Stmt::For { iter, .. } => {
            let key = (iter.span().start, iter.span().end);
            match expr_types.get(&key) {
                // Stored-range variables (`let r = range(..); for (i in r)`) are the SM
                // fallback form — only a literal `range(...)` call qualifies (the SM
                // range arm re-evaluates the literal bounds at its header).
                Some(Type::Range { .. }) => matches!(
                    iter,
                    Expr::Call(c) if matches!(&c.callee, Expr::Ident(n, _) if n == "range")
                ),
                Some(Type::BuiltinArray { .. } | Type::BuiltinMap { .. }) => true,
                _ => false,
            }
        }
        _ => false,
    }
}

/// True iff `stmt` IS a qualifying back-edge-yield loop or CONTAINS one anywhere in its
/// sub-tree — the recursive containment form of [`loop_stmt_back_edge_yields`], used by
/// codegen's SM-walker routing (an `if` wrapping a qualifying loop must route through the
/// SM walker so the nested loop reaches its SM arm) and by the synthetic for-idx slot
/// collector's routing-parity guard.
///
/// Time: O(N) where N = AST nodes in `stmt`  Space: O(D) recursion depth
pub fn stmt_contains_back_edge_yield(
    stmt: &Stmt,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    if loop_stmt_back_edge_yields(stmt, expr_types) {
        return true;
    }
    match stmt {
        Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => {
            block_contains_back_edge_yield(body, expr_types)
        }
        Stmt::Match { arms, else_arm, .. } => {
            arms.iter()
                .any(|a| block_contains_back_edge_yield(&a.body, expr_types))
                || else_arm
                    .as_ref()
                    .is_some_and(|eb| block_contains_back_edge_yield(eb, expr_types))
        }
        _ => false,
    }
}

/// Block-level form of [`stmt_contains_back_edge_yield`].
///
/// Time: O(N) where N = AST nodes in `block`  Space: O(D) recursion depth
pub fn block_contains_back_edge_yield(
    block: &Block,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    block
        .stmts
        .iter()
        .any(|s| stmt_contains_back_edge_yield(s, expr_types))
}

/// D3 admission decline: a NON-qualifying `for` form (fixed / string / shape-iter /
/// stored-range) whose body contains a qualifying loop. Routing such a `for` through the
/// SM walker would either drag the nested loop through the non-frame-backed fallback
/// (string/shape/stored-range — the nested loop would silently lose its yield) or let a
/// nested yield dangle the outer fixed array's stack storage (fixed<T>). Declining the
/// whole function keeps its behavior byte-identical to pre-Phase-6.
///
/// Time: O(N²) worst case over nested loops (N = AST nodes; real bodies are tiny)
/// Space: O(D) recursion depth
fn exists_non_qualifying_loop_containing_yield(
    stmts: &[Stmt],
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    stmts.iter().any(|stmt| match stmt {
        Stmt::For { body, .. } => {
            (!loop_stmt_back_edge_yields(stmt, expr_types)
                && block_contains_back_edge_yield(body, expr_types))
                || exists_non_qualifying_loop_containing_yield(&body.stmts, expr_types)
        }
        Stmt::If { body, .. } | Stmt::While { body, .. } => {
            exists_non_qualifying_loop_containing_yield(&body.stmts, expr_types)
        }
        Stmt::Match { arms, else_arm, .. } => {
            arms.iter()
                .any(|a| exists_non_qualifying_loop_containing_yield(&a.body.stmts, expr_types))
                || else_arm.as_ref().is_some_and(|eb| {
                    exists_non_qualifying_loop_containing_yield(&eb.stmts, expr_types)
                })
        }
        _ => false,
    })
}

/// D5 admission decline: two `for` loops in the same function share a loop-variable
/// NAME while iterating elements of DIFFERENT types. The crossing-local frame-slot
/// machinery is name-keyed (one slot per name, classified once from the first loop's
/// element type via `find_for_loop_var_type_in_stmts`), so routing both loops through
/// the SM arms would flush/reload the second loop's differently-typed variable through
/// a slot sized and classified for the first — live-reproduced as heap corruption
/// ("corrupted size vs. prev_size", SIGABRT) on `m5_p5_soa_copy_wait_bg.ynz`, where
/// `for (p in pts /* Point */)` and `for (p in parts /* Part */)` share `p`; renaming
/// the second variable eliminates the crash. Same-name/same-type sharing is safe (each
/// loop rebinds the shared slot before reading it) and stays admitted.
///
/// NOTE this hazard PRE-EXISTS Phase 6 for loops whose bodies suspend (they were
/// already routed and name-collided the same way); this decline only prevents Phase 6
/// from WIDENING the exposure. The pre-existing sibling is surfaced to the plan seam,
/// not silently fixed here.
///
/// Time: O(N) where N = AST nodes  Space: O(V) distinct loop-var names
fn for_var_elem_type_conflict(
    stmts: &[Stmt],
    expr_types: &HashMap<(usize, usize), Type>,
    seen: &mut HashMap<String, Type>,
) -> bool {
    fn elem_of(iter: &Expr, expr_types: &HashMap<(usize, usize), Type>) -> Type {
        let key = (iter.span().start, iter.span().end);
        match expr_types.get(&key) {
            Some(Type::BuiltinArray { elem } | Type::BuiltinFixed { elem, .. }) => {
                elem.as_ref().clone()
            }
            Some(Type::Range { .. }) => Type::Int,
            // Map / string / shape-iter / unknown: compare the iterator type itself —
            // exact-type sharing stays admitted, anything else conflicts conservatively.
            Some(other) => other.clone(),
            None => Type::Nothing,
        }
    }
    for stmt in stmts {
        match stmt {
            Stmt::For {
                var, iter, body, ..
            } => {
                let ty = elem_of(iter, expr_types);
                if let Some(prev) = seen.get(var.as_str()) {
                    if prev != &ty {
                        return true;
                    }
                } else {
                    seen.insert(var.clone(), ty);
                }
                if for_var_elem_type_conflict(&body.stmts, expr_types, seen) {
                    return true;
                }
            }
            Stmt::If { body, .. } | Stmt::While { body, .. } => {
                if for_var_elem_type_conflict(&body.stmts, expr_types, seen) {
                    return true;
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                let arm_conflicts = arms
                    .iter()
                    .any(|a| for_var_elem_type_conflict(&a.body.stmts, expr_types, seen));
                if arm_conflicts {
                    return true;
                }
                let else_conflicts = else_arm
                    .as_ref()
                    .is_some_and(|eb| for_var_elem_type_conflict(&eb.stmts, expr_types, seen));
                if else_conflicts {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// v0.3-M7 Phase 6 — the per-function back-edge poll-yield ADMISSION gate (safe default:
/// decline keeps pre-Phase-6 behavior byte-identically; admission is granted only when
/// every hazard probe passes). The ONE producer of the verdict every consumer reads via
/// `TypedModule::back_edge_yield_admitted`.
///
/// Admission requires ALL of:
///   1. Not kernel mode (no scheduler → no yield target; mirrors Check 2's own gate).
///   2. The function is a state-machine function (caller-supplied `is_sm` — explicit
///      waits or a transitively-suspending call graph; a plain function has no frame,
///      cannot return Pending, and is the DOCUMENTED non-SM residual).
///   3. At least one qualifying loop exists (otherwise the flag would widen nothing).
///   4. No non-qualifying `for` form contains a qualifying loop (D3 — see
///      [`exists_non_qualifying_loop_containing_yield`]).
///   5. No two `for` loops share a loop-variable name across DIFFERENT element types
///      (D5 — see [`for_var_elem_type_conflict`]; the name-keyed frame-slot collision).
///   6. The suspension guards do NOT fire over the WIDENED crossing set
///      ([`suspension_guards_fire_for_fn`] with `back_edge_yield = true`): making loop
///      back edges suspension points must not force any local whose type cannot be
///      frame-backed (fixed<T> / maybe / union / dynamic / range / nested-shape shape)
///      to cross a suspension. A function where it would is DECLINED — the user program
///      stays legal and byte-identical, and its loops are a named residual, never a new
///      compile error and never a silent miscompile.
///
/// Time: O(N²) worst case (dominated by the D3 scan + one widened crossing collection)
/// Space: O(C) crossing names
#[allow(clippy::too_many_arguments)]
pub(crate) fn back_edge_yield_admission(
    f: &ynz_ast::nodes::FunctionDecl,
    ret_ty: &Type,
    is_sm: bool,
    suspending_fns: &std::collections::HashSet<&str>,
    shape_table: &ShapeTable,
    union_aliases: &HashMap<String, Type>,
    expr_types: &HashMap<(usize, usize), Type>,
    kernel_mode: bool,
    release_reads: &ReleaseReads,
) -> bool {
    if kernel_mode || !is_sm {
        return false;
    }
    if !block_contains_back_edge_yield(&f.body, expr_types) {
        return false;
    }
    if exists_non_qualifying_loop_containing_yield(&f.body.stmts, expr_types) {
        return false;
    }
    // D5: shared loop-var name across differently-typed for-loops (see
    // for_var_elem_type_conflict — the name-keyed frame-slot collision class).
    if for_var_elem_type_conflict(&f.body.stmts, expr_types, &mut HashMap::new()) {
        return false;
    }
    !suspension_guards_fire_for_fn(
        f,
        ret_ty,
        suspending_fns,
        shape_table,
        union_aliases,
        expr_types,
        kernel_mode,
        true, // back_edge_yield: probe the WIDENED crossing set
        release_reads,
    )
}

pub fn crossing_local_names(
    stmts: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    release_reads: &ReleaseReads,
) -> Vec<String> {
    crossing_local_names_with_cpu_spike(
        stmts,
        param_names,
        suspending,
        &std::collections::HashSet::new(),
        expr_types,
        false,
        release_reads,
    )
}

/// Crossing-local collection that additionally treats a CPU spike group's join as a
/// suspension point.
///
/// A pure-CPU parallel group (an adjacent pair of `let x = callee(...)` whose callees are
/// non-suspending and in `cpu_supported`) is spawned-and-join-polled by the M3d codegen,
/// and that join is a real suspension boundary: a local declared before the pair and read
/// after the join must survive across it via a frame slot, exactly like a local crossing a
/// `wait`. The plain [`crossing_local_names`] entry point passes an empty `cpu_supported`
/// set, so its behavior is unchanged for every caller that is not collecting slots for a
/// spike host.
///
/// `cpu_supported` is the set of callee names whose return class fits the CPU-result ABI —
/// the codegen spike-host's eligibility filter — and is non-empty ONLY when collecting for a
/// function the codegen will actually spike-host. This keeps the typeck crossing set and the
/// codegen frame reservation in lock-step: both recognize the same pair as the same
/// suspension. Polluting `suspending` with the CPU callees instead would make the codegen's
/// `!suspend_set.contains(callee)` eligibility filter drop the pair (the callees would look
/// like state machines), so the join would NOT fire while the crossing slot was reserved —
/// the divergence that corrupts. The join, not the callees, is the suspension.
///
/// Time: O(N log N) where N = AST nodes (one crossing scan + a final name sort)  Space: O(C)
/// where C = crossing local names collected
pub fn crossing_local_names_with_cpu_spike(
    stmts: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    back_edge_yield: bool,
    release_reads: &ReleaseReads,
) -> Vec<String> {
    crossing_local_names_with_provenance(
        stmts,
        param_names,
        suspending,
        cpu_supported,
        expr_types,
        back_edge_yield,
        release_reads,
    )
    .names
}

/// Crossing-local names plus provenance (v0.3-M6 Phase 1c, FRAGOs 013/014).
///
/// `arg_escape_only` is the subset of `names` whose SOLE crossing evidence is the
/// arg-escape collector ([`collect_aggregate_args_to_suspending_calls`]): the value is
/// passed by pointer as an argument / UFCS receiver to a suspending callee, but is never
/// read after a suspension lexically, is not a conduit, and is not a for-loop synthetic.
/// Check 2/2b (and the M3d decline-to-promote probe that mirrors them) consume this to
/// permit types whose arg-escape crossing is handled by bind-time heap-cell promotion
/// (`maybe`, and `union` from Phase 1c step 3c) while still rejecting the same types when
/// they lexically cross a `wait` — a read-after-wait reload the promotion does not cover.
///
/// The split is by SPAN, not by a second scan and not by collector order: the arg-escape
/// collector records the exact `Ident` span of every argument position it qualifies
/// ([`ArgEscapeSink`]), and a name is `arg_escape_only` when every crossing read the ONE
/// lexical scan recorded for it lands on one of those spans (names with no lexical
/// crossing at all qualify vacuously, which is the original case). For-loop synthetics are
/// appended afterwards and have no spans, so they are never arg-escape-only. One producer,
/// provenance threaded to every consumer — never a re-derived twin
/// (authoritative-derivation.md).
pub struct CrossingNames {
    /// Sorted, deduplicated crossing-local names — byte-identical to what
    /// [`crossing_local_names_with_cpu_spike`] returns for the same inputs.
    pub names: Vec<String>,
    /// Names whose only crossing provenance is the arg-escape collector.
    pub arg_escape_only: std::collections::HashSet<String>,
    /// Names that cross ONLY because a scope-exit release is a read after a suspension: every
    /// crossing span the one lexical scan recorded for the name is a release read
    /// (`ReleaseReads::synthetic_read_spans`), and no arg-escape or conduit collector marked it.
    /// The user never reads such a local after a `wait`, so the guards that reject a read after a
    /// `wait` (Check 2, Check 2b, the M3d probe, back-edge admission) skip it; codegen gives it a
    /// frame home so its release reads live bytes. ONE fact, read by every guard.
    pub release_only: std::collections::HashSet<String>,
}

/// Provenance-returning core behind [`crossing_local_names`] /
/// [`crossing_local_names_with_cpu_spike`] — the ONE producer of the crossing set.
///
/// Time: O(N log N) where N = AST nodes (one crossing scan + a final name sort)  Space: O(C)
/// where C = crossing local names collected
pub fn crossing_local_names_with_provenance(
    stmts: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    back_edge_yield: bool,
    release_reads: &ReleaseReads,
) -> CrossingNames {
    // A scope-exit release is a read at its edge: scan the statements with those reads added,
    // so an owner declared before a suspension that precedes its release crosses it, by the
    // ONE suspension detection. Every other collector below reads the statements as written.
    let with_reads;
    let scanned: &[Stmt] = if release_reads.is_empty() {
        stmts
    } else {
        with_reads = release_reads.with_reads(stmts);
        &with_reads
    };
    let crossings = locals_crossing_wait(
        scanned,
        param_names,
        suspending,
        cpu_supported,
        expr_types,
        back_edge_yield,
    );
    let mut seen = std::collections::HashSet::new();
    let mut names: Vec<String> = crossings
        .iter()
        .filter_map(|c| {
            if seen.insert(c.name.clone()) {
                Some(c.name.clone())
            } else {
                None
            }
        })
        .collect();
    let lexical_names = names.len();
    // A crossing recorded at a release read is not the user reading the local after a suspension.
    let synthetic_spans = release_reads.synthetic_read_spans();
    let release_only: std::collections::HashSet<String> = names[..lexical_names]
        .iter()
        .filter(|name| {
            crossings
                .iter()
                .filter(|c| c.name == **name)
                .all(|c| synthetic_spans.contains(&(c.use_span.start, c.use_span.end)))
        })
        .cloned()
        .collect();
    // v0.3-M4: every conduit-typed local (`channel<T>` / background task handle) is marked
    // crossing — a SOUND over-approximation (recorded in the plan). The conduit local IS the
    // receiver at its own suspension point: when `ch.send(v)` suspends, the resume path
    // re-polls through `ch`'s frame slot, so the binding must be frame-backed even when no
    // read appears lexically after the suspension (the natural read-after-suspension scan
    // above would miss exactly that case).
    collect_conduit_locals(stmts, param_names, expr_types, &mut seen, &mut names);
    // v0.3-M6 Phase 1b/1c (FRAGOs 004/005/006/007/013): a shape / fixed<T> / number /
    // maybe value passed BY POINTER as an argument (or UFCS receiver) to a suspending
    // callee crosses that callee's suspension even when no read appears lexically after
    // it — the callee holds the pointer in its own frame and reads it after its own
    // suspend point, while the parent's resume fn returns Pending and its stack (holding
    // the staged value) dies. Marking the local crossing routes a shape into the existing
    // frame-embed machinery, a fixed<T> into the existing Check 2b teaching error, a
    // number (decimal128) into the existing 2-slot frame-backing, and a maybe into
    // bind-time promotion to a counted heap cell (its alloca then holds a stable heap
    // pointer, so the default pointer flush stays correct across suspension).
    //
    // Provenance split, by SPAN rather than by collector order (see `ArgEscapeSink`).
    // A name is arg-escape-only when the collector qualified at least one of its
    // argument positions AND every crossing read the lexical scan recorded for it sits
    // at one of those qualified positions — i.e. the value escapes through a suspending
    // callee's frame and is never additionally read after a suspension in this function,
    // which is precisely the case bind-time heap-cell promotion covers.
    //
    // Ordering alone used to stand in for this ("appended after the lexical names, so it
    // must be arg-escape-only"), which held only while the lexical scan could not see an
    // arg-position read. Once that scan was corrected to visit a suspending statement's
    // own operands (FRAGO 002 cluster C1), the two collectors began describing ONE event
    // for the same span, and the order-based split silently withdrew the `maybe`/`union`
    // skip from programs it had always covered — `v0_3_m6_maybe_arg_pure_call.ynz` and
    // `v0_3_m6_union_arg_pure_call.ynz` turned from correct programs into
    // `UnsupportedCrossingLocalType` errors. The span comparison asks the question the
    // ordering was proxying for, so the two facts cannot drift apart again.
    let before_arg_escape = names.len();
    let mut sink = ArgEscapeSink {
        seen: &mut seen,
        names: &mut names,
        arg_spans: std::collections::HashSet::new(),
    };
    collect_aggregate_args_to_suspending_calls(
        stmts,
        param_names,
        suspending,
        expr_types,
        &mut sink,
    );
    let arg_spans = sink.arg_spans;
    let arg_escape_qualified: std::collections::HashSet<&str> = crossings
        .iter()
        .filter(|c| arg_spans.contains(&(c.use_span.start, c.use_span.end)))
        .map(|c| c.name.as_str())
        .chain(names[before_arg_escape..].iter().map(String::as_str))
        .collect();
    let arg_escape_only: std::collections::HashSet<String> = arg_escape_qualified
        .into_iter()
        .filter(|name| {
            crossings.iter().filter(|c| c.name == *name).all(|c| {
                // A release read is not a read by the user (`release_only`).
                let span = (c.use_span.start, c.use_span.end);
                arg_spans.contains(&span) || synthetic_spans.contains(&span)
            })
        })
        .map(str::to_string)
        .collect();
    // Collect synthetic frame slots for for-loops whose bodies contain a suspension.
    // For-loop iteration requires an internal index counter that must survive suspension;
    // giving it a named frame slot (prefixed `__ynz_for_idx_`) integrates it with the
    // existing crossing-local slot machinery. The name is deterministic and collision-free
    // (user code cannot declare names starting with `__ynz_`).
    // Only `wait`/may-block loop bodies suspend here: a CPU spike-group inside a loop body
    // DECLINES to sequential lowering (the codegen `spike_nested_blocks` excludes loop
    // bodies), so it is never a suspension point and needs no synthetic iteration slot.
    collect_for_loop_synthetic_crossings(
        stmts,
        suspending,
        &mut seen,
        &mut names,
        expr_types,
        back_edge_yield,
    );
    names.sort();
    CrossingNames {
        names,
        arg_escape_only,
        release_only,
    }
}

/// v0.3-M4: recursively collect every local whose binding type is a conduit
/// (`channel<T>` or a background task handle) into the crossing-name set.
///
/// Detection: the `let` value expression's typeck-resolved type (covers construction,
/// aliasing, and channel-returning calls) — the same span-keyed `expr_types` the rest of
/// the crossing analysis uses. Parameters are excluded (they always have frame slots).
///
/// Time: O(N) where N = AST nodes  Space: O(D) recursion depth
fn collect_conduit_locals(
    stmts: &[Stmt],
    param_names: &[&str],
    expr_types: &HashMap<(usize, usize), Type>,
    seen: &mut std::collections::HashSet<String>,
    names: &mut Vec<String>,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, value, .. } => {
                let vspan = value.span();
                let is_conduit = matches!(
                    expr_types.get(&(vspan.start, vspan.end)),
                    Some(Type::BuiltinChannel { .. } | Type::BackgroundHandle { .. })
                );
                if is_conduit && !param_names.contains(&name.as_str()) && seen.insert(name.clone())
                {
                    names.push(name.clone());
                }
            }
            Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => {
                collect_conduit_locals(&body.stmts, param_names, expr_types, seen, names);
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    collect_conduit_locals(&arm.body.stmts, param_names, expr_types, seen, names);
                }
                if let Some(eb) = else_arm {
                    collect_conduit_locals(&eb.stmts, param_names, expr_types, seen, names);
                }
            }
            _ => {}
        }
    }
}

/// v0.3-M6 Phase 1b: recursively collect every LET-bound local of stack-backed type
/// (`shape` / `fixed<T>` / decimal128 `number`) that is passed as an argument — or UFCS
/// receiver — to a suspending call, into the crossing-name set.
///
/// The arg is staged by pointer (`value_to_i64_bits` stores a `ptr_to_int` of the value
/// pointer into the child frame), so the callee reads it AFTER its own suspend point:
/// the value crosses the suspension through the CALLEE's frame, which the lexical
/// read-after-suspension scan cannot see. This is a SOUND over-approximation in the same
/// register as [`collect_conduit_locals`]: a shape arg to a suspending callee that never
/// actually suspends before the read is merely frame-backed unnecessarily.
///
/// Exclusions (each deliberate):
///   - Parameters — they already have frame slots (stable heap storage).
///   - `Expr::Background` subtrees — background args are independently staged (safe).
///   - Non-`Ident` args (literals, field accesses, index accesses) — no name to mark;
///     recorded as a residual to probe, not silently widened here.
///   - For-loop vars — not LET-bound (`find_crossing_local_typeck_type_in_map` returns
///     `None`); loop-var-as-arg is a recorded residual with its own frame-slot hazards.
///
/// Time: O(N) where N = AST nodes  Space: O(D) recursion depth
fn collect_aggregate_args_to_suspending_calls(
    stmts_topmost: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    sink: &mut ArgEscapeSink<'_>,
) {
    collect_aggregate_args_in_stmts(
        stmts_topmost,
        stmts_topmost,
        param_names,
        suspending,
        expr_types,
        sink,
    );
}

/// Output sink for the arg-escape collector: the shared crossing-name accumulator it
/// appends to, PLUS the exact `Ident` spans it qualified.
///
/// The spans are what make the provenance split in
/// [`crossing_local_names_with_provenance`] independent of collector ORDER. A local
/// passed by pointer to a suspending callee is read at that argument position, and the
/// lexical scan in [`collect_crossings_in_stmts`] sees that same read once a prior
/// suspension has happened in the enclosing sequence — the two collectors then describe
/// ONE event, not two. Splitting provenance by "who saw the name first" misfiles that
/// single event as a lexical crossing and withdraws the arg-escape skip that
/// bind-time heap-cell promotion earns (`maybe`, `union`). Comparing SPANS asks the
/// real question instead: is every crossing read of this name an arg-escape read?
struct ArgEscapeSink<'a> {
    /// Shared name-dedupe set (already holds every lexically-crossing name).
    seen: &'a mut std::collections::HashSet<String>,
    /// Shared crossing-name accumulator.
    names: &'a mut Vec<String>,
    /// Every `Ident` span this collector qualified as an arg escape — recorded even when
    /// the name was already in `seen`, because that is exactly the overlap case the
    /// provenance split has to recognize.
    arg_spans: std::collections::HashSet<(usize, usize)>,
}

/// Statement-level walker for [`collect_aggregate_args_to_suspending_calls`].
/// `stmts_topmost` is threaded unchanged for the LET-bound lookup.
///
/// Time: O(N) where N = AST nodes  Space: O(D) recursion depth
fn collect_aggregate_args_in_stmts(
    stmts: &[Stmt],
    stmts_topmost: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    sink: &mut ArgEscapeSink<'_>,
) {
    let walk_block = |block: &Block, sink: &mut ArgEscapeSink<'_>| {
        collect_aggregate_args_in_stmts(
            &block.stmts,
            stmts_topmost,
            param_names,
            suspending,
            expr_types,
            sink,
        );
    };
    let walk_expr = |e: &Expr, sink: &mut ArgEscapeSink<'_>| {
        collect_aggregate_args_in_expr(e, stmts_topmost, param_names, suspending, expr_types, sink);
    };
    for stmt in stmts {
        match stmt {
            Stmt::Expr(e) => walk_expr(e, sink),
            Stmt::Let { value, .. } | Stmt::Assign { value, .. } => walk_expr(value, sink),
            Stmt::If { cond, body, .. } | Stmt::While { cond, body, .. } => {
                walk_expr(cond, sink);
                walk_block(body, sink);
            }
            Stmt::For { iter, body, .. } => {
                walk_expr(iter, sink);
                walk_block(body, sink);
            }
            Stmt::Match {
                scrutinee,
                arms,
                else_arm,
                ..
            } => {
                walk_expr(scrutinee, sink);
                for arm in arms {
                    walk_block(&arm.body, sink);
                }
                if let Some(eb) = else_arm {
                    walk_block(eb, sink);
                }
            }
            Stmt::Return { value, .. } => {
                if let Some(v) = value {
                    walk_expr(v, sink);
                }
            }
            Stmt::FieldAssign { target, value, .. } => {
                walk_expr(target, sink);
                walk_expr(value, sink);
            }
            Stmt::IndexAssign {
                receiver,
                index,
                value,
                ..
            } => {
                walk_expr(receiver, sink);
                walk_expr(index, sink);
                walk_expr(value, sink);
            }
        }
    }
}

/// Expression-level walker for [`collect_aggregate_args_to_suspending_calls`]: find every
/// suspending call (bare `Call` via [`is_suspending_call`], UFCS `MethodCall` via the ONE
/// authoritative [`expr_is_ufcs_suspending_call`] arm) and mark its aggregate `Ident`
/// args as crossing. Recurses into subexpressions so nested calls are covered; does NOT
/// recurse into `Expr::Background` (separately-staged, safe).
///
/// Time: O(N) where N = expression nodes  Space: O(D) recursion depth
fn collect_aggregate_args_in_expr(
    expr: &Expr,
    stmts_topmost: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    sink: &mut ArgEscapeSink<'_>,
) {
    let walk = |e: &Expr, sink: &mut ArgEscapeSink<'_>| {
        collect_aggregate_args_in_expr(e, stmts_topmost, param_names, suspending, expr_types, sink);
    };
    match expr {
        Expr::Wait(inner, _) => walk(inner, sink),
        // Background args are independently staged by the spawn path — safe, and
        // deliberately NOT a crossing source (matching the pre-fix passing fixture).
        Expr::Background(_, _) => {}
        Expr::Call(c) => {
            if is_suspending_call(c, suspending) {
                for arg in &c.args {
                    mark_aggregate_arg(arg, stmts_topmost, param_names, expr_types, sink);
                }
            }
            walk(&c.callee, sink);
            for arg in &c.args {
                walk(arg, sink);
            }
        }
        Expr::MethodCall { receiver, args, .. } => {
            if expr_is_ufcs_suspending_call(expr, expr_types, &|n| suspending.contains(n)) {
                // UFCS: the receiver is arg 0 of the desugared call.
                mark_aggregate_arg(receiver, stmts_topmost, param_names, expr_types, sink);
                for arg in args {
                    mark_aggregate_arg(arg, stmts_topmost, param_names, expr_types, sink);
                }
            }
            walk(receiver, sink);
            for arg in args {
                walk(arg, sink);
            }
        }
        Expr::BinOp { lhs, rhs, .. } => {
            walk(lhs, sink);
            walk(rhs, sink);
        }
        Expr::UnaryOp { operand, .. } => walk(operand, sink),
        Expr::FieldAccess { receiver, .. } | Expr::PostfixOp { receiver, .. } => {
            walk(receiver, sink);
        }
        Expr::StructLit { fields, .. } => {
            for field in fields {
                walk(&field.value, sink);
            }
        }
        Expr::IndexAccess {
            receiver, index, ..
        } => {
            walk(receiver, sink);
            walk(index, sink);
        }
        Expr::ArrayLit { elements, .. } => {
            for el in elements {
                walk(el, sink);
            }
        }
        Expr::MapLit { entries, .. } => {
            for (k, v) in entries {
                walk(k, sink);
                walk(v, sink);
            }
        }
        Expr::Is { expr: inner, .. } => walk(inner, sink),
        Expr::InterpolatedString(parts, _) => {
            for part in parts {
                if let ynz_ast::nodes::StringPart::Expr(e, _) = part {
                    walk(e, sink);
                }
            }
        }
        // Leaf nodes — no calls.
        Expr::Ident(_, _)
        | Expr::StringLit(_, _)
        | Expr::IntLit(_, _)
        | Expr::NumberLit(_, _)
        | Expr::BoolLit(_, _)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. }
        | Expr::Error(_) => {}
    }
}

/// Mark `arg` as a crossing local when it is a LET-bound `Ident` of stack-backed type —
/// `shape` / `fixed<T>` (aggregates staged by pointer), `number` with precision ≤ 34
/// (decimal128: the arg-staging path copies the i128 bits into a resume-fn stack temp and
/// stages a pointer to it — the same dying-stack class, FRAGOs 006/007 / signed R14), or
/// `maybe<T>` (v0.3-M6 Phase 1c / FRAGO 013: the alloca points at a {flag,payload}
/// envelope on the resume fn's stack; marking it crossing routes the binding into
/// bind-time promotion to a counted heap cell, giving the default pointer flush a stable
/// heap pointee), or a `union` (v0.3-M6 Phase 1c step 3c / FRAGO 014: bind-time
/// it is kept in a frame region of its own via `flush_crossing_union`); the codegen classification loop overrides the
/// RHS variant type with the resolved Union ANNOTATION so the binding never lands in
/// the shape-embed path — this widen and that override are load-bearing coupled).
/// Bignum (`number` with precision > 34) is deliberately excluded: its slot stores a
/// pointer to a heap-resident decimal string (stable across suspension).
/// The candidate filter for [`collect_aggregate_args_to_suspending_calls`].
fn mark_aggregate_arg(
    arg: &Expr,
    stmts_topmost: &[Stmt],
    param_names: &[&str],
    expr_types: &HashMap<(usize, usize), Type>,
    sink: &mut ArgEscapeSink<'_>,
) {
    let Expr::Ident(name, span) = arg else {
        return;
    };
    if param_names.contains(&name.as_str()) {
        return;
    }
    let arg_ty = expr_types.get(&(span.start, span.end));
    let is_stack_backed_aggregate = matches!(
        arg_ty,
        Some(
            Type::Shape { .. }
                | Type::BuiltinFixed { .. }
                | Type::Maybe { .. }
                | Type::Union { .. }
        )
    ) || matches!(
        arg_ty,
        Some(Type::Number { precision }) if *precision <= 34
    );
    if is_stack_backed_aggregate
        && find_crossing_local_typeck_type_in_map(stmts_topmost, name, expr_types).is_some()
    {
        // Record the span FIRST and unconditionally: a name the lexical scan already
        // collected still escapes through THIS argument position, and that overlap is
        // exactly what the provenance split needs to see (see `ArgEscapeSink`).
        sink.arg_spans.insert((span.start, span.end));
        if sink.seen.insert(name.clone()) {
            sink.names.push(name.clone());
        }
    }
}

/// Recursively scan `stmts` for `for` loops whose bodies contain a suspension, and
/// add a synthetic crossing-local name for their internal index counter.
///
/// Each suspending for-loop gets one slot named `__ynz_for_idx_N` (N is a per-function
/// counter threaded through the recursion). This slot holds the iteration index across
/// suspension boundaries — the same mechanism user-declared crossing locals use.
///
/// The synthetic name is guaranteed not to alias user code because Yinz identifiers
/// may not start with `__ynz_` (reserved prefix).
///
/// Time: O(N) where N = AST nodes in `stmts`  Space: O(D) recursion depth + O(F) synthetic
/// names where F = suspending for-loops
fn collect_for_loop_synthetic_crossings(
    stmts: &[Stmt],
    suspending: &std::collections::HashSet<&str>,
    seen: &mut std::collections::HashSet<String>,
    names: &mut Vec<String>,
    expr_types: &HashMap<(usize, usize), Type>,
    back_edge_yield: bool,
) {
    collect_for_loop_synthetic_crossings_inner(
        stmts,
        suspending,
        seen,
        names,
        &mut 0,
        expr_types,
        back_edge_yield,
    );
}

/// Time: O(N) where N = AST nodes in `stmts`  Space: O(D) recursion depth
#[allow(clippy::too_many_arguments)]
fn collect_for_loop_synthetic_crossings_inner(
    stmts: &[Stmt],
    suspending: &std::collections::HashSet<&str>,
    seen: &mut std::collections::HashSet<String>,
    names: &mut Vec<String>,
    counter: &mut usize,
    expr_types: &HashMap<(usize, usize), Type>,
    back_edge_yield: bool,
) {
    for stmt in stmts {
        match stmt {
            Stmt::For {
                var,
                iter,
                body,
                map_destructure_pattern,
                ..
            } if block_contains_wait(body)
                || block_contains_inferred_suspension(body, suspending, expr_types)
                // v0.3-M7 Phase 6: under the admitted widening, a for-loop ALSO routes
                // through lower_sm_for (which claims the next __ynz_for_idx_N counter
                // unconditionally at its top) when it qualifies for a back-edge yield
                // OR wraps a qualifying loop anywhere in its sub-tree — the collector
                // must allocate in exact lock-step with codegen's stmt_needs_sm_walker
                // widening (THE one containment predicate; never a re-derived twin).
                || (back_edge_yield && stmt_contains_back_edge_yield(stmt, expr_types)) =>
            {
                let iter_ty = expr_types.get(&(iter.span().start, iter.span().end));
                for syn_name in
                    crate::frame_home::suspending_for_slot_names(*counter, iter, body, iter_ty)
                {
                    if seen.insert(syn_name.clone()) {
                        names.push(syn_name);
                    }
                }
                *counter += 1;
                // Add the loop variable as a crossing local so it survives suspension,
                // UNLESS the iterator is a map type. Map loops create a fresh {key,value}
                // entry struct on each body-bb entry from ynz_map_iter_get — the entry
                // var does NOT need a frame slot because it is rebound from the runtime
                // on each resume-call's body-bb pass. Adding `var` to crossing_names for
                // map loops causes a conflicting alloca: codegen pre-creates an i64 alloca
                // (misclassified from the Int fallback), then the SM map body creates a
                // fresh {i64,i64} struct alloca and overwrites cg.locals[var] — the
                // reload then writes to the wrong alloca with the wrong type. Map-entry
                // field accesses after a wait are caught separately by UnsupportedCrossingLocalType.
                //
                // Destructure loops (`for ((k,v) in m)`) use the synthetic `__entry` var,
                // which has the same {i64,i64} struct issue and is also excluded.
                let is_map_destructure = map_destructure_pattern.is_some();
                let is_map_iter = {
                    let key = (iter.span().start, iter.span().end);
                    matches!(expr_types.get(&key), Some(Type::BuiltinMap { .. }))
                };
                if !is_map_destructure && !is_map_iter && seen.insert(var.clone()) {
                    names.push(var.clone());
                }
                // Recurse into body for nested suspending for-loops.
                collect_for_loop_synthetic_crossings_inner(
                    &body.stmts,
                    suspending,
                    seen,
                    names,
                    counter,
                    expr_types,
                    back_edge_yield,
                );
            }
            Stmt::If { body, .. } => {
                collect_for_loop_synthetic_crossings_inner(
                    &body.stmts,
                    suspending,
                    seen,
                    names,
                    counter,
                    expr_types,
                    back_edge_yield,
                );
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                collect_for_loop_synthetic_crossings_inner(
                    &body.stmts,
                    suspending,
                    seen,
                    names,
                    counter,
                    expr_types,
                    back_edge_yield,
                );
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    collect_for_loop_synthetic_crossings_inner(
                        &arm.body.stmts,
                        suspending,
                        seen,
                        names,
                        counter,
                        expr_types,
                        back_edge_yield,
                    );
                }
                if let Some(eb) = else_arm {
                    collect_for_loop_synthetic_crossings_inner(
                        &eb.stmts,
                        suspending,
                        seen,
                        names,
                        counter,
                        expr_types,
                        back_edge_yield,
                    );
                }
            }
            _ => {}
        }
    }
}

/// Scan `stmts` for `for` loops whose body contains an explicit `wait` AND whose
/// iterator resolves to a `fixed<T>` array (an `Expr::Ident` with `Type::BuiltinFixed`).
///
/// `fixed<T>` arrays are stack-allocated in the resume function's stack frame. After
/// suspension the stack frame is freed; the pointer stored in the crossing-local frame
/// slot becomes dangling. Returns the span of the first such `for`, or `None`.
pub(crate) fn find_fixed_array_iter_wait_in_for(
    stmts: &[Stmt],
    expr_types: &std::collections::HashMap<(usize, usize), Type>,
) -> Option<SourceSpan> {
    for stmt in stmts {
        match stmt {
            Stmt::For {
                iter, body, span, ..
            } if block_contains_wait(body) => {
                // A fixed-array iterator is an identifier whose expr_types entry is BuiltinFixed.
                if let Expr::Ident(_, ident_span) = iter {
                    let key = (ident_span.start, ident_span.end);
                    if matches!(expr_types.get(&key), Some(Type::BuiltinFixed { .. })) {
                        return Some(span.clone());
                    }
                }
                // An inline literal `[...]` annotated as fixed<T> is also a BuiltinFixed.
                // Check the array literal's own span.
                if let Expr::ArrayLit { span: lit_span, .. } = iter {
                    let key = (lit_span.start, lit_span.end);
                    if matches!(expr_types.get(&key), Some(Type::BuiltinFixed { .. })) {
                        return Some(span.clone());
                    }
                }
                if let Some(s) = find_fixed_array_iter_wait_in_for(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::If { body, .. } => {
                if let Some(s) = find_fixed_array_iter_wait_in_for(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(s) = find_fixed_array_iter_wait_in_for(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(s) = find_fixed_array_iter_wait_in_for(&arm.body.stmts, expr_types)
                    {
                        return Some(s);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(s) = find_fixed_array_iter_wait_in_for(&eb.stmts, expr_types) {
                        return Some(s);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Scan `stmts` for `for` loops whose body contains an explicit `wait` AND whose
/// iterator is a stored range variable (an `Expr::Ident` with `Type::Range`).
///
/// Returns the span of the first such `for` statement found, or `None`.
/// The caller emits `StoredRangeWithWait` when `Some`.
pub(crate) fn find_stored_range_wait_in_for(
    stmts: &[Stmt],
    expr_types: &std::collections::HashMap<(usize, usize), Type>,
) -> Option<SourceSpan> {
    for stmt in stmts {
        match stmt {
            Stmt::For {
                iter, body, span, ..
            } if block_contains_wait(body) => {
                // A stored range variable is an `Ident` whose expr_types entry is Range.
                if let Expr::Ident(_, ident_span) = iter {
                    let key = (ident_span.start, ident_span.end);
                    if matches!(expr_types.get(&key), Some(Type::Range { .. })) {
                        return Some(span.clone());
                    }
                }
                // Recurse into body.
                if let Some(s) = find_stored_range_wait_in_for(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::If { body, .. } => {
                if let Some(s) = find_stored_range_wait_in_for(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(s) = find_stored_range_wait_in_for(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(s) = find_stored_range_wait_in_for(&arm.body.stmts, expr_types) {
                        return Some(s);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(s) = find_stored_range_wait_in_for(&eb.stmts, expr_types) {
                        return Some(s);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Scan `stmts` for `for` loops whose body contains an explicit `wait` AND whose
/// iterator is a call expression (not a plain identifier).
///
/// A call-expression iterator is re-evaluated by the SM codegen on every loop header
/// visit, producing N+1 evaluations instead of 1. Returns the span of the first such
/// `for` statement found, or `None`. The caller emits `ExpressionIterWithWait`.
pub(crate) fn find_expr_iter_wait_in_for(stmts: &[Stmt]) -> Option<SourceSpan> {
    for stmt in stmts {
        match stmt {
            Stmt::For {
                iter, body, span, ..
            } if block_contains_wait(body) => {
                // An expression iterator is anything other than a plain identifier or a
                // literal `range(...)` call. Plain identifiers are frame-backed crossing
                // locals — stable across resumes. Stored range idents are caught by
                // `find_stored_range_wait_in_for`. Inline `range(...)` calls ARE supported
                // by the SM codegen (extract_range_bounds handles them directly).
                let is_unsupported_call_expr = if let Expr::Call(c) = iter {
                    // Exclude `range(...)` — handled by extract_range_bounds in SM codegen.
                    !matches!(&c.callee, Expr::Ident(name, _) if name == "range")
                } else {
                    false
                };
                if is_unsupported_call_expr {
                    return Some(span.clone());
                }
                // Recurse into body.
                if let Some(s) = find_expr_iter_wait_in_for(&body.stmts) {
                    return Some(s);
                }
            }
            Stmt::If { body, .. } => {
                if let Some(s) = find_expr_iter_wait_in_for(&body.stmts) {
                    return Some(s);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(s) = find_expr_iter_wait_in_for(&body.stmts) {
                    return Some(s);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(s) = find_expr_iter_wait_in_for(&arm.body.stmts) {
                        return Some(s);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(s) = find_expr_iter_wait_in_for(&eb.stmts) {
                        return Some(s);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Scan `stmts` for `for (entry in map)` loops whose body contains a `wait` AND
/// reads `entry.key` or `entry.value` AFTER the wait.
///
/// Map-iteration loop variables are bound fresh on each body-bb entry from
/// ynz_map_iter_get and do NOT have a crossing-local frame slot. If a `wait`
/// suspends the function mid-body, the entry struct lives on the now-freed resume
/// function's stack — reading entry fields after resume is a dangling-pointer
/// access (SIGSEGV). Returns the span of the offending `for` statement, or `None`.
fn find_map_entry_field_after_wait(
    stmts: &[Stmt],
    expr_types: &HashMap<(usize, usize), Type>,
) -> Option<SourceSpan> {
    for stmt in stmts {
        match stmt {
            Stmt::For {
                var,
                iter,
                body,
                map_destructure_pattern,
                span,
                ..
            } if map_destructure_pattern.is_none() && block_contains_wait(body) => {
                // Check if the iterator is a map type.
                let iter_key = (iter.span().start, iter.span().end);
                let is_map = matches!(expr_types.get(&iter_key), Some(Type::BuiltinMap { .. }));
                if is_map && body_reads_field_after_wait(&body.stmts, var.as_str()) {
                    return Some(span.clone());
                }
                // Recurse into body for nested for-loops.
                if let Some(s) = find_map_entry_field_after_wait(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::If { body, .. } => {
                if let Some(s) = find_map_entry_field_after_wait(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                if let Some(s) = find_map_entry_field_after_wait(&body.stmts, expr_types) {
                    return Some(s);
                }
            }
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    if let Some(s) = find_map_entry_field_after_wait(&arm.body.stmts, expr_types) {
                        return Some(s);
                    }
                }
                if let Some(eb) = else_arm {
                    if let Some(s) = find_map_entry_field_after_wait(&eb.stmts, expr_types) {
                        return Some(s);
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Returns `true` if `stmts` (a for-loop body) contains a `wait` followed by a
/// field access of `entry_var` (i.e., `entry_var.key` or `entry_var.value`).
/// A wait appears before a field-access if at least one `wait` statement precedes
/// any statement that reads from `entry_var` via field access.
fn body_reads_field_after_wait(stmts: &[Stmt], entry_var: &str) -> bool {
    // stmt_contains_wait_anywhere recurses through if/while/match/for bodies, so a
    // `wait` nested inside `if (c) { wait sleep(5) }` is correctly detected. A flat
    // Stmt::Expr(Wait) match would miss nested waits and allow the SIGSEGV path.
    let mut seen_wait = false;
    for stmt in stmts {
        if !seen_wait && stmt_contains_wait_anywhere(stmt) {
            seen_wait = true;
        }
        if seen_wait && stmt_reads_field_of(stmt, entry_var) {
            return true;
        }
    }
    false
}

/// Returns `true` if `stmt` (or any sub-expression) reads a field of `target`.
/// Detects `target.key` and `target.value` — any FieldAccess on an Ident matching
/// `target`.
fn stmt_reads_field_of(stmt: &Stmt, target: &str) -> bool {
    match stmt {
        Stmt::Expr(e) => expr_reads_field_of(e, target),
        Stmt::Return { value: Some(e), .. } => expr_reads_field_of(e, target),
        Stmt::Return { value: None, .. } => false,
        Stmt::Let { value, .. } => expr_reads_field_of(value, target),
        Stmt::Assign { value, .. } => expr_reads_field_of(value, target),
        Stmt::If { cond, body, .. } => {
            expr_reads_field_of(cond, target)
                || body.stmts.iter().any(|s| stmt_reads_field_of(s, target))
        }
        Stmt::While { cond, body, .. } => {
            expr_reads_field_of(cond, target)
                || body.stmts.iter().any(|s| stmt_reads_field_of(s, target))
        }
        Stmt::For { body, .. } => body.stmts.iter().any(|s| stmt_reads_field_of(s, target)),
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            expr_reads_field_of(scrutinee, target)
                || arms
                    .iter()
                    .any(|a| a.body.stmts.iter().any(|s| stmt_reads_field_of(s, target)))
                || else_arm
                    .as_ref()
                    .is_some_and(|eb| eb.stmts.iter().any(|s| stmt_reads_field_of(s, target)))
        }
        _ => false,
    }
}

/// Returns `true` if `expr` contains a `target.field` field-access at any depth.
fn expr_reads_field_of(expr: &Expr, target: &str) -> bool {
    match expr {
        Expr::FieldAccess { receiver, .. } => {
            // Direct: `entry.key` — receiver is an Ident matching target.
            if let Expr::Ident(name, _) = receiver.as_ref() {
                if name == target {
                    return true;
                }
            }
            expr_reads_field_of(receiver, target)
        }
        Expr::Wait(inner, _) => expr_reads_field_of(inner, target),
        Expr::PostfixOp { receiver, .. } => expr_reads_field_of(receiver, target),
        Expr::BinOp { lhs, rhs, .. } => {
            expr_reads_field_of(lhs, target) || expr_reads_field_of(rhs, target)
        }
        Expr::UnaryOp { operand, .. } => expr_reads_field_of(operand, target),
        Expr::Call(c) => {
            expr_reads_field_of(&c.callee, target)
                || c.args.iter().any(|a| expr_reads_field_of(a, target))
        }
        Expr::MethodCall { receiver, args, .. } => {
            expr_reads_field_of(receiver, target)
                || args.iter().any(|a| expr_reads_field_of(a, target))
        }
        Expr::IndexAccess {
            receiver, index, ..
        } => expr_reads_field_of(receiver, target) || expr_reads_field_of(index, target),
        Expr::StructLit { fields, .. } => {
            fields.iter().any(|f| expr_reads_field_of(&f.value, target))
        }
        Expr::ArrayLit { elements, .. } => elements.iter().any(|e| expr_reads_field_of(e, target)),
        Expr::MapLit { entries, .. } => entries
            .iter()
            .any(|(k, v)| expr_reads_field_of(k, target) || expr_reads_field_of(v, target)),
        Expr::InterpolatedString(parts, _) => parts.iter().any(|p| {
            if let ynz_ast::nodes::StringPart::Expr(e, _) = p {
                expr_reads_field_of(e, target)
            } else {
                false
            }
        }),
        _ => false,
    }
}

/// Scan `stmts` for local (`let`/`const`) bindings declared before any reachable
/// suspension point that are then referenced after it.
///
/// Suspension points include both explicit `wait` AST nodes AND inferred-suspension
/// calls — bare calls to functions whose `suspends` flag is set by the may-block
/// fixpoint (or to M2 may-block intrinsics like `sleep`). Both forms compile to
/// state-machine resume steps in M2 codegen; without a frame slot the local's value
/// is undefined after the step, producing an LLVM SSA dominance failure.
///
/// Concrete suspend-point forms detected:
/// - `Stmt::Expr(Expr::Wait(...))` — top-level bare explicit wait
/// - `Stmt::Let { value: Expr::Wait(...), .. }` — top-level let with explicit wait
/// - `Stmt::Expr(Expr::Call(c))` where `is_suspending_call(c, suspending)` is true
/// - `Stmt::Let { value: Expr::Call(c), .. }` where `is_suspending_call(c, …)` is true
/// - An `if` branch whose body contains any of the above forms
///
/// `wait`-in-`for`/`while`/`match` are all now supported (P2 lifted `while`, P3 lifts
/// `for`/`match`). Loops are handled by recursing into the loop body during analysis;
/// back-edge reads of outer locals are caught by the per-type scan in
/// `collect_crossings_in_stmts`.
///
/// Function parameters are excluded: the SM codegen gives every parameter a frame
/// slot and reloads it at each resume point, so they are always safe.
///
/// Time: O(N) where N = AST nodes scanned  Space: O(C) where C = crossing locals collected
pub fn locals_crossing_wait(
    stmts: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    back_edge_yield: bool,
) -> Vec<LocalCrossesWait> {
    let mut problems = Vec::new();
    collect_crossings_in_stmts(
        stmts,
        param_names,
        suspending,
        cpu_supported,
        expr_types,
        back_edge_yield,
        &mut Vec::new(),
        &mut problems,
    );
    problems
}

/// Whether `stmt` binds a non-suspending CPU-result-ABI call — the statement shape that
/// can be one member of an M3d CPU spike group.
///
/// A spike group member is `let x = callee(...)` (or a bare `callee(...)`) where `callee`
/// is NOT in `suspending` (it is pure CPU, not a state machine) and IS in `cpu_supported`
/// (its return class fits the join's 16-byte result ABI). Mirrors the codegen eligibility
/// filter in `spike_pair_in_block` so the two sides recognize the same members.
///
/// Time: O(1)  Space: O(1)
fn stmt_is_cpu_spike_member(
    stmt: &Stmt,
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
) -> bool {
    let c = match stmt {
        Stmt::Let {
            value: Expr::Call(c),
            ..
        }
        | Stmt::Expr(Expr::Call(c)) => c,
        _ => return false,
    };
    match call_name(c) {
        Some(name) => !suspending.contains(name.as_str()) && cpu_supported.contains(name.as_str()),
        None => false,
    }
}

/// Index of the first member of an adjacent CPU spike pair in `stmts`, or `None`.
///
/// The M3d codegen spike-hosts the FIRST adjacent pair of eligible CPU members in a block
/// (`spike_pair_in_block`); the join after that pair is the block's suspension point. Returns
/// the index of the first member so the crossing analysis can mark every prior local as
/// crossing and treat the two member binds as result-bindings (safe across their own join).
///
/// Time: O(n) where n = stmts length  Space: O(1).
fn cpu_spike_pair_first_index(
    stmts: &[Stmt],
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
) -> Option<usize> {
    if cpu_supported.is_empty() {
        return None;
    }
    stmts.windows(2).position(|w| {
        stmt_is_cpu_spike_member(&w[0], suspending, cpu_supported)
            && stmt_is_cpu_spike_member(&w[1], suspending, cpu_supported)
    })
}

/// Whether `block` contains an adjacent CPU spike pair (at its top level, or inside a nested
/// `if` body), making the block a suspension point for outer crossing analysis.
///
/// Parallels [`block_contains_inferred_suspension`] for the CPU-join suspension class. Loop
/// and match bodies are scanned by the caller's own recursion in `collect_crossings_in_stmts`;
/// this helper covers the `if`-body shape the inferred-suspension predicate also handles.
///
/// Time: O(N) where N = AST nodes in `block` (recurses through nested `if` bodies)  Space: O(D)
/// recursion depth
fn block_contains_cpu_spike_pair(
    block: &Block,
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
) -> bool {
    if cpu_supported.is_empty() {
        return false;
    }
    if cpu_spike_pair_first_index(&block.stmts, suspending, cpu_supported).is_some() {
        return true;
    }
    block.stmts.iter().any(|stmt| match stmt {
        Stmt::If { body, .. } => block_contains_cpu_spike_pair(body, suspending, cpu_supported),
        _ => false,
    })
}

/// Whether `block` suspends through any M3d-recognized boundary: an explicit `wait`, an
/// inferred-suspension call, OR a CPU spike-group join.
///
/// Time: O(N) where N = AST nodes in `block`  Space: O(D) recursion depth
fn block_suspends_m3d(
    block: &Block,
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    back_edge_yield: bool,
) -> bool {
    block_contains_wait(block)
        || block_contains_inferred_suspension(block, suspending, expr_types)
        || block_contains_cpu_spike_pair(block, suspending, cpu_supported)
        // v0.3-M7 Phase 6: under the admitted back-edge poll-yield widening, a block
        // containing a qualifying loop contains a suspension point (the loop's back
        // edge) — THE one predicate, threaded, never re-derived.
        || (back_edge_yield && block_contains_back_edge_yield(block, expr_types))
}

/// Whether a statement is a suspension point for its enclosing statement sequence, and
/// WHERE inside the statement that suspension sits.
///
/// The distinction decides one thing and one thing only: whether the statement's own
/// operands are evaluated strictly before the suspension it carries (`AtRoot`) or can
/// also be evaluated after it (`InControlFlow` — a loop back edge re-runs the condition
/// after the body suspends; a branch body's later statements run after its inner
/// suspension). It is derived ONCE, by the single `match` in
/// [`collect_crossings_in_stmts`], and read from there — never re-derived
/// (`.claude/rules/authoritative-derivation.md`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum SuspensionSite {
    /// The suspending call / `wait` / conduit method IS the statement's root form
    /// (`f()`, `let x = f()`, `wait f()`, `ch.send(v)`, `let x = ch.receive()`).
    /// Every operand of such a statement is evaluated before it suspends, and typeck
    /// Check 3 (`suspending_calls_in_subexpr_position`, in [`Checker::check_function`])
    /// rejects any program that nests a second suspending call inside those operands —
    /// so "before the root suspension" means "before EVERY suspension in this statement."
    AtRoot,
    /// The suspension is inside a control-flow statement's body (`if` / `while` / `for`
    /// / `match`). Operand evaluation is NOT confined to before it.
    InControlFlow,
}

/// Recursive crossing-analysis kernel.
///
/// `declared` holds exactly the local names whose declaration is separated from the
/// current scan position by AT LEAST ONE suspension point — that separation IS the
/// crossing precondition, so a read of a `declared` name is a crossing and a read of
/// anything else is not. Names bound since the most recent suspension live in the
/// local `declared_since_suspension` staging list instead, and move into `declared`
/// at the one flush point (see that binding's comment and [`SuspensionSite`]).
///
/// Time: O(N) where N = AST nodes scanned  Space: O(D) recursion depth + O(L) declared locals
#[allow(clippy::too_many_arguments)]
fn collect_crossings_in_stmts(
    stmts: &[Stmt],
    param_names: &[&str],
    suspending: &std::collections::HashSet<&str>,
    cpu_supported: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    back_edge_yield: bool,
    declared: &mut Vec<String>,
    out: &mut Vec<LocalCrossesWait>,
) {
    // Index of the first member of an adjacent CPU spike pair in THIS statement list, if any.
    // The join after that pair is a suspension point: locals declared before it cross it, and
    // the two member binds are result-bindings safe across their own join. Empty `cpu_supported`
    // (every non-spike-host caller) makes this `None`, preserving the original behavior.
    let spike_first_idx = cpu_spike_pair_first_index(stmts, suspending, cpu_supported);
    // Whether a reachable suspension point has been seen in this statement list.
    let mut past_wait = false;
    // Every local bound since the most-recent suspension point, not yet flushed into
    // `declared`. NOTHING in this list can be a crossing yet: no suspension separates
    // its declaration from the current position, which is the crossing precondition.
    // It flushes into `declared` at exactly one place — the next suspension point —
    // after which its names ARE separated by a suspension and become crossings on any
    // later read.
    //
    // ROOT-CAUSE FIX (v0.3 concurrency hardening, FRAGO 002 review round 1): this list
    // used to hold ONLY suspension result-bindings (`let x = wait f()`), while a plain
    // `let` appearing after a suspension was pushed straight into `declared`. Nothing
    // then asked whether a suspension actually fell between that declaration and a
    // later read, so every read of such a local was reported as a crossing — rejecting
    // correct programs. `wait sleep(1)  let m: maybe<int> = ...  print(m.or(0))` failed
    // with "a `maybe<int>` value cannot yet cross a `wait`" although `m` crosses
    // nothing; deleting the leading `wait` compiled the identical read. Result-bindings
    // were always handled correctly BECAUSE they were staged here — the fix is to stage
    // every post-suspension binding the same way, so one list answers one question
    // ("has a suspension happened since this name was bound?") for both.
    // Pinned by `crates/ynz-driver/tests/fixtures/v0_3_hardening_c1_*.ynz`.
    let mut declared_since_suspension: Vec<String> = Vec::new();

    for (idx, stmt) in stmts.iter().enumerate() {
        // CPU spike-group join: the first member of the adjacent pair marks the suspension.
        // Before the pair, mark `past_wait` so every prior `declared` local is checked against
        // post-join reads (the accumulator bug). The two member binds are deferred into
        // `declared_since_suspension` (safe across their own join, crossing candidates only for a
        // LATER suspension), and the second member is consumed here so it is not re-processed as
        // a plain `let` that would push it into `declared` prematurely.
        if spike_first_idx == Some(idx) {
            if past_wait {
                for member_idx in [idx, idx + 1] {
                    collect_ident_refs_in_stmt(&stmts[member_idx], declared, out);
                }
                for name in declared_since_suspension.drain(..) {
                    if !declared.contains(&name) {
                        declared.push(name);
                    }
                }
            }
            past_wait = true;
            for member_idx in [idx, idx + 1] {
                if let Stmt::Let { name, .. } = &stmts[member_idx] {
                    if !param_names.contains(&name.as_str())
                        && !declared_since_suspension.contains(name)
                    {
                        declared_since_suspension.push(name.clone());
                    }
                }
            }
            continue;
        }
        // Consume the second member of the spike pair (already handled above).
        if spike_first_idx == Some(idx.wrapping_sub(1)) {
            continue;
        }
        if past_wait {
            // Classify this statement first. Names staged in
            // `declared_since_suspension` become crossing candidates only once a
            // suspension separates them from the read being scanned, so WHERE this
            // statement's suspension sits decides whether the flush happens before or
            // after the scan (see [`SuspensionSite`] and the `if let Some(site)` arm).
            //
            // ROOT-CAUSE FIX (v0.3-M3g): a control-flow statement (`if`/`while`/`for`/`match`)
            // whose BODY suspends is ITSELF a reachable suspension point for THIS statement
            // sequence — exactly like a direct top-level `wait`/suspending-call statement. The
            // three extra arms below were MISSING, so a group's pending result-binding names
            // (or any earlier-suspension's) never flushed into `declared` before such a nested
            // suspension, and a read after it (e.g. `print(a)` following
            // `if (flag > 0) { wait sleep(0) }`) was silently never marked crossing — codegen
            // then emitted an alloca that does not dominate the read (LLVM SSA verification
            // failure, "Instruction does not dominate all uses"). Reproduced and root-caused via
            // a minimized fixture (a top-level 2-member CPU group followed by
            // `if (flag > 0) { wait sleep(0) }` then reads of both group members) and the
            // pre-existing corpus fixture `v0_3_m3d_spike_n_nested_wait.ynz`. `admitted_cpu_group`
            // used to carry a narrow residual decline for this shape
            // (`stmt_control_flow_body_suspends`); that decline is removed now that the real
            // crossing-analysis gap is fixed here directly.
            //
            // The match yields WHERE the suspension sits, not merely whether one exists
            // ([`SuspensionSite`]) — the two cases order the operand scan and the
            // `declared_since_suspension` flush differently, and this is the ONE place
            // that classification is derived.
            let stmt_suspension: Option<SuspensionSite> = match stmt {
                Stmt::Expr(Expr::Wait(_, _)) => Some(SuspensionSite::AtRoot),
                Stmt::Expr(Expr::Call(c)) if is_suspending_call(c, suspending) => {
                    Some(SuspensionSite::AtRoot)
                }
                // v0.3-M4: conduit-method suspension statements.
                s if stmt_is_conduit_suspend(s, expr_types) => Some(SuspensionSite::AtRoot),
                Stmt::Let {
                    value: Expr::Wait(_, _),
                    ..
                } => Some(SuspensionSite::AtRoot),
                Stmt::Let {
                    value: Expr::Call(c),
                    ..
                } if is_suspending_call(c, suspending) => Some(SuspensionSite::AtRoot),
                // `return suspendingCall()` suspends inside the return statement; the scope-exit
                // release at that return reads the open locals after the suspension.
                Stmt::Return {
                    value: Some(Expr::Call(c)),
                    ..
                } if is_suspending_call(c, suspending) => Some(SuspensionSite::AtRoot),
                Stmt::If { body, .. }
                    if block_suspends_m3d(
                        body,
                        suspending,
                        cpu_supported,
                        expr_types,
                        back_edge_yield,
                    ) =>
                {
                    Some(SuspensionSite::InControlFlow)
                }
                // v0.3-M7 Phase 6: under the admitted widening, a QUALIFYING loop is a
                // suspension point in its own right (its back edge yields) even when its
                // body contains no wait — THE one predicate, threaded, never re-derived.
                Stmt::While { body, .. } | Stmt::For { body, .. }
                    if (back_edge_yield && loop_stmt_back_edge_yields(stmt, expr_types))
                        || block_suspends_m3d(
                            body,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                        ) =>
                {
                    Some(SuspensionSite::InControlFlow)
                }
                Stmt::Match { arms, else_arm, .. }
                    if arms.iter().any(|a| {
                        block_suspends_m3d(
                            &a.body,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                        )
                    }) || else_arm.as_ref().is_some_and(|eb| {
                        block_suspends_m3d(
                            eb,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                        )
                    }) =>
                {
                    Some(SuspensionSite::InControlFlow)
                }
                _ => None,
            };
            if let Some(site) = stmt_suspension {
                // Scan and flush, in the order this statement's evaluation demands.
                //
                // `AtRoot` — the suspending call IS the statement (`useRows(rows)`,
                // `let v = wait consume(x)`, `ch.send(v)`). Its operands all run before
                // it suspends, and typeck Check 3 forbids a second suspending call
                // nested inside them, so a read here is separated from a declaration
                // made since the last suspension by NOTHING: scan against `declared`
                // BEFORE the flush, then flush.
                //
                // `InControlFlow` — the suspension is inside the body. A `while`/`for`
                // back edge re-evaluates the condition after that body suspends, and
                // `collect_ident_refs_in_stmt` walks the body as well as the condition,
                // so reads here can genuinely follow the inner suspension: flush FIRST
                // and scan against the widened set. Conservative by construction (it
                // can over-report a body read that textually precedes the inner
                // suspension), which is the safe direction — see this arm's ROOT-CAUSE
                // note below and the `Stmt::If` sub-case (b) recursion, which is what
                // actually catches the after-inner-suspension reads precisely.
                let flush = |declared_since_suspension: &mut Vec<String>,
                             declared: &mut Vec<String>| {
                    for name in declared_since_suspension.drain(..) {
                        if !declared.contains(&name) {
                            declared.push(name);
                        }
                    }
                };
                if site == SuspensionSite::InControlFlow {
                    flush(&mut declared_since_suspension, declared);
                }
                // ROOT-CAUSE FIX (v0.3 concurrency hardening, FRAGO 002 cluster C1):
                // scan THIS statement's own operands against `declared` — for EVERY
                // suspending statement shape, not just the control-flow ones.
                //
                // A suspending statement's operands are evaluated strictly AFTER the
                // prior suspension in this sequence (that is the only way execution
                // reaches this arm), so a read of a pre-suspension local in them is a
                // real crossing, identical in kind to a read in a non-suspending
                // statement (the `else` branch below, which has always scanned). Until
                // this fix only the `If`/`While`/`For`/`Match` arms below called
                // `collect_ident_refs_in_stmt`; the DIRECT suspending forms —
                // `Stmt::Expr(conduit send)`, `Stmt::Expr(suspending call)`,
                // `Stmt::Let { value: Call | Wait | MethodCall }` — recorded their
                // result-binding and then fell through `_ => {}` with their own
                // operands never visited. A local read ONLY by such a statement never
                // entered the crossing set, got no frame slot, and the resumed
                // continuation read an uninitialised alloca: silent wrong output at
                // exit 0 in the default optimized mode (`useRows(rows)` after a
                // `wait`, no channel involved), a misaligned-pointer SIGABRT for an
                // `array` payload, and raw heap addresses out of a capacity-blocked
                // `ch.send(local)`. Pinned by
                // `crates/ynz-driver/tests/frago002_c1_c2_planned_red.rs` (probes A, D,
                // G, J); diagnosis in this plan's `audit.md` FRAGO 002 cluster C1.
                //
                // Hoisted here rather than added arm-by-arm on purpose: one scan for
                // the one question ("does this statement read a local that a suspension
                // separates from its declaration?") per
                // `.claude/rules/authoritative-derivation.md`. The three per-arm calls
                // that used to live below are gone — a fourth shape added to
                // `stmt_suspension` can no longer arrive without its scan.
                collect_ident_refs_in_stmt(stmt, declared, out);
                if site == SuspensionSite::AtRoot {
                    // Post-scan flush: the names bound since the last suspension were
                    // NOT crossings for the operands just scanned (those run first), but
                    // this statement's own suspension does separate them from everything
                    // after it.
                    flush(&mut declared_since_suspension, declared);
                }
                match stmt {
                    // Collect the new result-binding (if any) into pending.
                    // The MethodCall arm covers v0.3-M4 conduit-suspend bindings
                    // (`let x = ch.receive()`) — reachable here only when
                    // `stmt_suspension` already classified the statement.
                    Stmt::Let {
                        name,
                        value: Expr::Wait(_, _),
                        ..
                    }
                    | Stmt::Let {
                        name,
                        value: Expr::Call(_),
                        ..
                    }
                    | Stmt::Let {
                        name,
                        value: Expr::MethodCall { .. },
                        ..
                    } if !param_names.contains(&name.as_str())
                        && !declared_since_suspension.contains(name) =>
                    {
                        declared_since_suspension.push(name.clone());
                    }
                    // A control-flow statement whose body suspends. Its condition was
                    // already scanned by the hoisted `collect_ident_refs_in_stmt` above —
                    // unlike the not-yet-suspended top-level `Stmt::If` handling below
                    // (which deliberately skips that scan because NOTHING has suspended yet
                    // at that point, so no read there could possibly be crossing), we are
                    // HERE only because an EARLIER suspension already happened in this
                    // sequence, so the condition genuinely runs strictly after that prior
                    // suspension and a read of a pre-suspension local in it IS a real
                    // crossing (caught by a real regression in v0.3-M3g:
                    // `v0_3_m3a_p1_disjoint_sibling_scope_shadow.ynz`'s second `if (flag2)`,
                    // where `flag2` is declared before the FIRST if's wait and read only in
                    // the SECOND if's condition — the codegen-emitted alloca for `flag2`
                    // correctly disappeared from the frame and the second if-arm's print
                    // silently never ran until this scan was added back). Mirrors the
                    // pre-existing "else" (not-yet-suspended) branch, which unconditionally
                    // calls `collect_ident_refs_in_stmt` on every statement type. What
                    // remains arm-specific is only the recursion into the suspending
                    // sub-block with the now-FLUSHED `declared` (sub-case (b) — a local
                    // declared INSIDE the branch, before the branch's OWN inner suspension,
                    // still needs its own crossing detection).
                    Stmt::If { body, .. } => {
                        let mut branch_declared = declared.clone();
                        collect_crossings_in_stmts(
                            &body.stmts,
                            param_names,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                            &mut branch_declared,
                            out,
                        );
                    }
                    Stmt::While { body, .. } | Stmt::For { body, .. } => {
                        let mut branch_declared = declared.clone();
                        collect_crossings_in_stmts(
                            &body.stmts,
                            param_names,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                            &mut branch_declared,
                            out,
                        );
                    }
                    Stmt::Match { arms, else_arm, .. } => {
                        for arm in arms {
                            if block_suspends_m3d(
                                &arm.body,
                                suspending,
                                cpu_supported,
                                expr_types,
                                back_edge_yield,
                            ) {
                                let mut branch_declared = declared.clone();
                                collect_crossings_in_stmts(
                                    &arm.body.stmts,
                                    param_names,
                                    suspending,
                                    cpu_supported,
                                    expr_types,
                                    back_edge_yield,
                                    &mut branch_declared,
                                    out,
                                );
                            }
                        }
                        if let Some(eb) = else_arm {
                            if block_suspends_m3d(
                                eb,
                                suspending,
                                cpu_supported,
                                expr_types,
                                back_edge_yield,
                            ) {
                                let mut branch_declared = declared.clone();
                                collect_crossings_in_stmts(
                                    &eb.stmts,
                                    param_names,
                                    suspending,
                                    cpu_supported,
                                    expr_types,
                                    back_edge_yield,
                                    &mut branch_declared,
                                    out,
                                );
                            }
                        }
                    }
                    _ => {}
                }
            } else {
                // Non-suspension statement after a prior suspension: scan for references to
                // already-declared (pre-suspension) locals. Pending result-bindings are NOT
                // yet in `declared`, so reads of the just-produced binding are not flagged.
                collect_ident_refs_in_stmt(stmt, declared, out);
                // A new `let` binding introduced BETWEEN two suspension points is a
                // crossing candidate for any suspension that FOLLOWS it, and for no
                // earlier one — no suspension separates it from a read before the next
                // suspension. Stage it in `declared_since_suspension`, which the next
                // suspension point flushes into `declared`; pushing it straight into
                // `declared` here is the false-positive producer this fix removed (see
                // that binding's ROOT-CAUSE note). A name already in `declared` (a
                // shadowing re-`let` of a pre-suspension binding) stays there: codegen
                // frame slots are keyed by name, so the conservative reading is the
                // correct one for a re-used name.
                if let Stmt::Let { name, .. } = stmt {
                    if !declared.contains(name)
                        && !declared_since_suspension.contains(name)
                        && !param_names.contains(&name.as_str())
                    {
                        declared_since_suspension.push(name.clone());
                    }
                }
                // NOTE: a control-flow statement (`if`/`while`/`for`/`match`) only reaches
                // this branch when its body does NOT suspend (`block_suspends_m3d` is false)
                // — every suspending-body case is now caught by `this_stmt_suspends` above,
                // so no nested-suspension recursion is needed here (see that arm's doc
                // comment for the root-cause history).
            }
        } else {
            match stmt {
                // Explicit bare top-level wait — all currently-declared locals cross.
                Stmt::Expr(Expr::Wait(_, _)) => {
                    past_wait = true;
                }
                // Inferred-suspension bare call (no `wait` keyword) at statement position.
                // Under M2 inference this lowers to the same state-machine step as an
                // explicit `wait`, so locals declared before it must not be read after.
                Stmt::Expr(Expr::Call(c)) if is_suspending_call(c, suspending) => {
                    past_wait = true;
                }
                // `return suspendingCall()`: the return's own release reads the locals after the suspension.
                Stmt::Return {
                    value: Some(Expr::Call(c)),
                    ..
                } if is_suspending_call(c, suspending) => {
                    past_wait = true;
                }
                // v0.3-M4: bare conduit-method suspension (`ch.send(v)` / `ch.receive()`).
                Stmt::Expr(e) if expr_is_conduit_suspend(e, expr_types) => {
                    past_wait = true;
                }
                // v0.3-M4: conduit-suspend result binding (`let x = ch.receive()`) — safe
                // across its OWN producing suspension; a crossing candidate for later ones.
                Stmt::Let { name, value, .. } if expr_is_conduit_suspend(value, expr_types) => {
                    past_wait = true;
                    if !declared.contains(name)
                        && !param_names.contains(&name.as_str())
                        && !declared_since_suspension.contains(name)
                    {
                        declared_since_suspension.push(name.clone());
                    }
                }
                // `let name = wait expr` — name is safe across its OWN producing suspension
                // (the state machine writes it to the frame, resumes with it available), but
                // is a crossing candidate for every LATER suspension. Defer tracking to
                // `declared_since_suspension`; it flushes into `declared` when the next
                // suspension is encountered, making it catchable only then.
                Stmt::Let {
                    name,
                    value: Expr::Wait(_, _),
                    ..
                } => {
                    past_wait = true;
                    if !declared.contains(name)
                        && !param_names.contains(&name.as_str())
                        && !declared_since_suspension.contains(name)
                    {
                        declared_since_suspension.push(name.clone());
                    }
                }
                // `let name = suspending_call()` — same semantics as the explicit-wait form.
                // Safe across its OWN producing suspension; a crossing candidate only for
                // subsequent suspensions. Defer into `declared_since_suspension` for the same
                // reason as the `wait` arm above.
                Stmt::Let {
                    name,
                    value: Expr::Call(c),
                    ..
                } if is_suspending_call(c, suspending) => {
                    past_wait = true;
                    if !declared.contains(name)
                        && !param_names.contains(&name.as_str())
                        && !declared_since_suspension.contains(name)
                    {
                        declared_since_suspension.push(name.clone());
                    }
                }
                Stmt::Let { name, value, .. } => {
                    if !declared.contains(name) && !param_names.contains(&name.as_str()) {
                        declared.push(name.clone());
                    }
                    // The RHS could contain an `if`-nested wait in theory (rare), recurse.
                    // In practice the parser rejects `wait` used as an expression nested
                    // under `let`; this is a conservative safety net.
                    if expr_contains_wait_anywhere(value) {
                        past_wait = true;
                    }
                }
                Stmt::Assign { target: name, .. }
                    if !declared.contains(name) && !param_names.contains(&name.as_str()) =>
                {
                    declared.push(name.clone());
                }
                // An `if` block that contains a suspension point (explicit or inferred)
                // is itself a reachable suspension point for the outer statement sequence.
                // Two sub-cases:
                //   (a) Locals declared BEFORE this `if` and read AFTER it cross the
                //       potential suspension inside the branch.
                //   (b) Locals declared INSIDE the branch, before the suspension, and
                //       read after it IN THE SAME BRANCH — handled via recursive call.
                Stmt::If { body, .. }
                    if block_suspends_m3d(
                        body,
                        suspending,
                        cpu_supported,
                        expr_types,
                        back_edge_yield,
                    ) =>
                {
                    // Sub-case (b): recurse into the branch, seeding with the outer
                    // `declared` set so outer-scope names are also tracked inside.
                    let mut branch_declared = declared.clone();
                    collect_crossings_in_stmts(
                        &body.stmts,
                        param_names,
                        suspending,
                        cpu_supported,
                        expr_types,
                        back_edge_yield,
                        &mut branch_declared,
                        out,
                    );
                    // Sub-case (a): mark suspension seen for the outer sequence so
                    // post-if statements are checked against pre-if declared locals.
                    past_wait = true;
                }
                // A `while` body that contains a suspension is also a reachable suspension
                // point from the outer sequence — the same two sub-cases apply:
                //   (a) Locals declared BEFORE the while and read AFTER it are crossing
                //       locals (the while loop may suspend and resume between them).
                //   (b) Locals declared INSIDE the body, before the inner suspension, and
                //       read after it WITHIN THE SAME BODY — found by recursive call.
                //
                // Back-edge crossing: any outer-declared local referenced in the condition
                // OR anywhere in the body must be treated as a crossing local immediately,
                // even if textually the write/read precedes the `wait` inside the body.
                // On every iteration after the first, the condition re-reads the local
                // AFTER the prior iteration's suspension has completed — so the value must
                // survive each `wait` via the frame slot. A purely forward textual scan
                // misses this because the write and the condition-read both appear before
                // the `wait` in textual order, yet execution cycles back through them.
                // v0.3-M7 Phase 6: under the admitted widening every `while` back edge
                // is a suspension point, so the arm fires for wait-free bodies too — the
                // same back-edge-crossing scan below is exactly what a poll-yield needs.
                Stmt::While { body, .. }
                    if back_edge_yield
                        || block_suspends_m3d(
                            body,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                        ) =>
                {
                    // Scan the condition and body for reads of outer-declared locals.
                    // This catches the back-edge case: counter/accumulator locals are
                    // read by the condition on each iteration, which comes AFTER the
                    // suspension from the previous iteration's `wait`.
                    collect_ident_refs_in_stmt(stmt, declared, out);
                    let mut branch_declared = declared.clone();
                    collect_crossings_in_stmts(
                        &body.stmts,
                        param_names,
                        suspending,
                        cpu_supported,
                        expr_types,
                        back_edge_yield,
                        &mut branch_declared,
                        out,
                    );
                    past_wait = true;
                }
                // A `for` body that contains a suspension: same two sub-cases as `while`.
                // The iterator expression (`for (x in iter)`) is re-evaluated structurally
                // on each iteration but iter itself is not a back-edge read in the same sense
                // (the collection pointer/count is stable). Outer locals READ inside the body
                // are still crossing locals — a forward scan seeded with the outer `declared`
                // set catches them. Mark past_wait so post-for statements are scanned.
                // v0.3-M7 Phase 6: a QUALIFYING `for` form's back edge is a suspension
                // point under the admitted widening (fixed / fallback forms stay out —
                // THE one predicate decides, never a per-site re-derivation).
                Stmt::For { body, iter, .. }
                    if (back_edge_yield && loop_stmt_back_edge_yields(stmt, expr_types))
                        || block_suspends_m3d(
                            body,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                        ) =>
                {
                    // Scan the iter expression and body for reads of outer-declared locals.
                    // The iter expression may reference an outer local (e.g., the collection
                    // variable itself) — treat it as a back-edge read like the while condition.
                    collect_ident_refs_in_stmt(stmt, declared, out);
                    let _ = iter; // already scanned via collect_ident_refs_in_stmt above
                    let mut branch_declared = declared.clone();
                    collect_crossings_in_stmts(
                        &body.stmts,
                        param_names,
                        suspending,
                        cpu_supported,
                        expr_types,
                        back_edge_yield,
                        &mut branch_declared,
                        out,
                    );
                    past_wait = true;
                }
                // A `match` arm containing a suspension: each arm with a wait is its own
                // sub-case. Outer locals read in the scrutinee or in any arm body are crossing.
                Stmt::Match {
                    arms,
                    else_arm,
                    scrutinee,
                    ..
                } if arms.iter().any(|a| {
                    block_suspends_m3d(
                        &a.body,
                        suspending,
                        cpu_supported,
                        expr_types,
                        back_edge_yield,
                    )
                }) || else_arm.as_ref().is_some_and(|eb| {
                    block_suspends_m3d(eb, suspending, cpu_supported, expr_types, back_edge_yield)
                }) =>
                {
                    // Scrutinee may reference outer-declared locals.
                    let _ = scrutinee; // scanned via collect_ident_refs_in_stmt
                    collect_ident_refs_in_stmt(stmt, declared, out);
                    for arm in arms {
                        if block_suspends_m3d(
                            &arm.body,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                        ) {
                            let mut arm_declared = declared.clone();
                            collect_crossings_in_stmts(
                                &arm.body.stmts,
                                param_names,
                                suspending,
                                cpu_supported,
                                expr_types,
                                back_edge_yield,
                                &mut arm_declared,
                                out,
                            );
                        }
                    }
                    if let Some(eb) = else_arm {
                        if block_suspends_m3d(
                            eb,
                            suspending,
                            cpu_supported,
                            expr_types,
                            back_edge_yield,
                        ) {
                            let mut eb_declared = declared.clone();
                            collect_crossings_in_stmts(
                                &eb.stmts,
                                param_names,
                                suspending,
                                cpu_supported,
                                expr_types,
                                back_edge_yield,
                                &mut eb_declared,
                                out,
                            );
                        }
                    }
                    past_wait = true;
                }
                _ => {}
            }
        }
    }
}

/// Recursively scan `stmt` and accumulate `LocalCrossesWait` entries for any
/// `Expr::Ident` whose name is in `targets`.
fn collect_ident_refs_in_stmt(stmt: &Stmt, targets: &[String], out: &mut Vec<LocalCrossesWait>) {
    match stmt {
        Stmt::Expr(e) => collect_ident_refs_in_expr(e, targets, out),
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
            collect_ident_refs_in_expr(value, targets, out);
        }
        Stmt::If { cond, body, .. } => {
            collect_ident_refs_in_expr(cond, targets, out);
            for s in &body.stmts {
                collect_ident_refs_in_stmt(s, targets, out);
            }
        }
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            collect_ident_refs_in_expr(scrutinee, targets, out);
            for arm in arms {
                for s in &arm.body.stmts {
                    collect_ident_refs_in_stmt(s, targets, out);
                }
            }
            if let Some(b) = else_arm {
                for s in &b.stmts {
                    collect_ident_refs_in_stmt(s, targets, out);
                }
            }
        }
        Stmt::While { cond, body, .. }
        | Stmt::For {
            iter: cond, body, ..
        } => {
            collect_ident_refs_in_expr(cond, targets, out);
            for s in &body.stmts {
                collect_ident_refs_in_stmt(s, targets, out);
            }
        }
        Stmt::Return { value, .. } => {
            if let Some(e) = value {
                collect_ident_refs_in_expr(e, targets, out);
            }
        }
        Stmt::FieldAssign { target, value, .. } => {
            collect_ident_refs_in_expr(target, targets, out);
            collect_ident_refs_in_expr(value, targets, out);
        }
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => {
            collect_ident_refs_in_expr(receiver, targets, out);
            collect_ident_refs_in_expr(index, targets, out);
            collect_ident_refs_in_expr(value, targets, out);
        }
    }
}

fn collect_ident_refs_in_expr(expr: &Expr, targets: &[String], out: &mut Vec<LocalCrossesWait>) {
    match expr {
        Expr::Ident(name, span) => {
            if targets.contains(name) {
                out.push(LocalCrossesWait {
                    name: name.clone(),
                    use_span: span.clone(),
                });
            }
        }
        Expr::Wait(inner, _) | Expr::Background(inner, _) => {
            collect_ident_refs_in_expr(inner, targets, out);
        }
        Expr::Call(c) => {
            collect_ident_refs_in_expr(&c.callee, targets, out);
            for a in &c.args {
                collect_ident_refs_in_expr(a, targets, out);
            }
        }
        Expr::BinOp { lhs, rhs, .. } => {
            collect_ident_refs_in_expr(lhs, targets, out);
            collect_ident_refs_in_expr(rhs, targets, out);
        }
        Expr::UnaryOp { operand, .. } => collect_ident_refs_in_expr(operand, targets, out),
        Expr::MethodCall { receiver, args, .. } => {
            collect_ident_refs_in_expr(receiver, targets, out);
            for a in args {
                collect_ident_refs_in_expr(a, targets, out);
            }
        }
        Expr::FieldAccess { receiver, .. } => collect_ident_refs_in_expr(receiver, targets, out),
        Expr::IndexAccess {
            receiver, index, ..
        } => {
            collect_ident_refs_in_expr(receiver, targets, out);
            collect_ident_refs_in_expr(index, targets, out);
        }
        Expr::StructLit { fields, .. } => {
            for f in fields {
                collect_ident_refs_in_expr(&f.value, targets, out);
            }
        }
        Expr::ArrayLit { elements, .. } => {
            for e in elements {
                collect_ident_refs_in_expr(e, targets, out);
            }
        }
        Expr::MapLit { entries, .. } => {
            for (k, v) in entries {
                collect_ident_refs_in_expr(k, targets, out);
                collect_ident_refs_in_expr(v, targets, out);
            }
        }
        Expr::PostfixOp { receiver, .. } => collect_ident_refs_in_expr(receiver, targets, out),
        Expr::Is { expr: inner, .. } => collect_ident_refs_in_expr(inner, targets, out),
        Expr::InterpolatedString(parts, _) => {
            for p in parts {
                if let ynz_ast::nodes::StringPart::Expr(e, _) = p {
                    collect_ident_refs_in_expr(e, targets, out);
                }
            }
        }
        // Leaf nodes — no identifiers to find other than Ident handled above.
        Expr::StringLit(_, _)
        | Expr::IntLit(_, _)
        | Expr::NumberLit(_, _)
        | Expr::BoolLit(_, _)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. }
        | Expr::Error(_) => {}
    }
}

// ── Check 3: suspending call in a sub-expression position ────────────────────
//
// v0.3-M2 codegen handles suspending calls only at the direct-statement level:
//   - `foo()`            (Stmt::Expr — bare call)
//   - `let x = foo()`   (Stmt::Let with call as entire RHS)
//   - `return foo()`    (Stmt::Return with call as the return value)
//   - the `wait`-wrapped forms of each of the above
//
// Any suspending call nested deeper in an expression is NOT handled: codegen
// falls through to the wrapper path (block_on) which panics on Tokio worker
// threads. Catching this at typeck emits a clean teaching error before the
// panic ever fires.

/// Describes a suspending call found in a sub-expression position.
struct SubExprSuspendViolation {
    /// Source span of the nested call.
    span: SourceSpan,
    /// The callee name (for the error message).
    callee_name: String,
}

/// Walk `stmts` and collect all suspending calls that appear in sub-expression
/// positions (not the direct-statement forms the M2 codegen handles).
///
/// `suspending` is the set of user-defined function names whose `suspends == true`
/// in the current compilation unit. Base suspension intrinsics (`sleep`,
/// `__testFallibleAsync`) are included via `is_base_suspension_intrinsic`.
pub(crate) fn suspending_calls_in_subexpr_position(
    stmts: &[Stmt],
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
) -> Vec<(SourceSpan, String)> {
    let mut out = Vec::new();
    collect_subexpr_violations_in_stmts(stmts, suspending, expr_types, &mut out);
    out.into_iter().map(|v| (v.span, v.callee_name)).collect()
}

/// Probe whether ANY state-machine suspension guard would fire on `f` if it were a
/// state machine, under the effective suspending-function set `suspending_fns`.
///
/// This is the v0.3-M3d **decline-to-promote** predicate (Decision Record item 8c):
/// the CPU-promotion query marks a candidate's whole transitive-SM closure as
/// suspending, then calls this on every newly-SM function. A `true` verdict means
/// promoting that function would turn previously-compiling code into a guard error,
/// so the promotion is rolled back (declines to sequential lowering — never a new
/// compile error).
///
/// It REUSES the exact guard predicates the diagnostic-emitting `check_function`
/// path runs (`suspending_calls_in_subexpr_position`, `crossing_local_names`,
/// `find_stored_range_wait_in_for`, `find_fixed_array_iter_wait_in_for`,
/// `find_expr_iter_wait_in_for`, `find_map_entry_field_after_wait`,
/// the wide-return classifier, the
/// nested-shape / unsupported-crossing-type / shadow checks). The gating mirrors
/// `check_function` exactly: the function is treated as `is_suspending_fn = true`,
/// and `has_explicit_waits` is read from its body. No guard logic is re-derived —
/// only the boolean verdict is consumed here instead of a formatted diagnostic.
///
/// `expr_types` MUST be the map from the baseline `check` pass (the guards read
/// resolved crossing-local types from it). `kernel_mode` short-circuits to `false`
/// because every guard above is `!kernel_mode`-gated in `check_function` (kernel
/// mode never promotes, so the probe is moot there, but the parameter keeps the
/// contract explicit).
///
/// Time: O(stmts · crossings)  Space: O(crossings)
#[allow(clippy::too_many_arguments)]
pub(crate) fn suspension_guards_fire_for_fn(
    f: &ynz_ast::nodes::FunctionDecl,
    ret_ty: &Type,
    suspending_fns: &std::collections::HashSet<&str>,
    shape_table: &ShapeTable,
    union_aliases: &HashMap<String, Type>,
    expr_types: &HashMap<(usize, usize), Type>,
    kernel_mode: bool,
    back_edge_yield: bool,
    release_reads: &ReleaseReads,
) -> bool {
    if kernel_mode {
        return false;
    }
    let has_explicit_waits = block_contains_wait(&f.body);

    // WideValueSuspendingReturn: a suspending fn returning a bare shape or `Shape errors`.
    let is_wide_return = match ret_ty {
        Type::Shape { .. } => true,
        Type::ErrorsCapable { inner } => matches!(inner.as_ref(), Type::Shape { .. }),
        _ => false,
    };
    if is_wide_return {
        return true;
    }

    // Suspending call in a sub-expression position.
    if !suspending_calls_in_subexpr_position(&f.body.stmts, suspending_fns, expr_types).is_empty() {
        return true;
    }

    // StoredRangeWithWait / FixedArrayIterWithWait / ExpressionIterWithWait — explicit-wait gated.
    if has_explicit_waits {
        if find_stored_range_wait_in_for(&f.body.stmts, expr_types).is_some() {
            return true;
        }
        if find_fixed_array_iter_wait_in_for(&f.body.stmts, expr_types).is_some() {
            return true;
        }
        if find_expr_iter_wait_in_for(&f.body.stmts).is_some() {
            return true;
        }
    }

    // Crossing-local guards (nested-shape, UnsupportedCrossingLocalType, shadow).
    // Provenance-aware (v0.3-M6 Phase 1c): the probe must mirror Check 2's
    // arg-escape-only union skip AND Check 2b's arg-escape-only maybe/union skips
    // below, or it would decline CPU promotion for hosts the real checker accepts —
    // the silent-envelope-narrowing drift class. Same ONE producer as
    // `check_function` (authoritative-derivation.md).
    let param_names_ref: Vec<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
    let CrossingNames {
        names: crossings,
        arg_escape_only,
        release_only,
    } = crossing_local_names_with_provenance(
        &f.body.stmts,
        &param_names_ref,
        suspending_fns,
        &std::collections::HashSet::new(),
        expr_types,
        // `back_edge_yield = true` ONLY when probing for Phase 6 admission
        // (back_edge_yield_admission): the probe then evaluates the guards over the
        // WIDENED crossing set, so a function whose loop yields would force an
        // un-frame-backable type to cross is DECLINED rather than miscompiled. Every
        // other caller (the M3d decline probe) passes false — baseline behavior.
        back_edge_yield,
        release_reads,
    );

    for crossing_name in &crossings {
        // Annotation type, resolved through union aliases — computed up front because
        // BOTH guards below consume it: the nested-shape guard's union skip and the
        // UnsupportedCrossingLocalType guard's [ann, rhs, for_var] preference order.
        let ann_ty = find_let_annotation_type_in_stmts(&f.body.stmts, crossing_name.as_str())
            .and_then(|ast_ty| resolve_type_for_guard_free(&ast_ty, union_aliases));
        // Arg-escape-only union: its frame region (`flush_crossing_union`) handles the
        // crossing — mirrors Check 2's AND Check 2b's union skips exactly (step 3c).
        let arg_escape_union_ok = arg_escape_only.contains(crossing_name.as_str())
            && matches!(ann_ty, Some(Type::Union { .. }));

        // Nested-shape crossing (skipped for the arg-escape-only union case, exactly
        // as Check 2 skips it: nothing is frame-embedded for a promoted union, and the
        // RHS of a union-annotated let types as the concrete variant shape).
        let resolved_ty = find_crossing_local_typeck_type_in_map(
            &f.body.stmts,
            crossing_name.as_str(),
            expr_types,
        )
        .or_else(|| {
            find_for_loop_var_type_in_stmts(&f.body.stmts, crossing_name.as_str(), expr_types)
        });
        if let Some(Type::Shape { name: shape_name }) = &resolved_ty {
            let has_nested_shape = shape_table
                .shapes
                .get(shape_name.as_str())
                .is_some_and(|def| {
                    def.fields
                        .iter()
                        .any(|field| matches!(&field.ty, Type::Shape { .. }))
                });
            if has_nested_shape
                && !arg_escape_union_ok
                && !release_only.contains(crossing_name.as_str())
            {
                return true;
            }
        }

        // UnsupportedCrossingLocalType: union/maybe/dynamic/fixed/range crossing.
        let rhs_ty = find_crossing_local_typeck_type_in_map(
            &f.body.stmts,
            crossing_name.as_str(),
            expr_types,
        );
        let for_var_ty =
            find_for_loop_var_type_in_stmts(&f.body.stmts, crossing_name.as_str(), expr_types);
        // Same first-match preference order ([ann, rhs, for_var]) and the same
        // arg-escape-only `maybe`/`union` skips as Check 2b — the two verdicts must
        // agree exactly (see the provenance comment above the crossing collection).
        let effective_ty = [&ann_ty, &rhs_ty, &for_var_ty].iter().find_map(|opt| {
            opt.as_ref().filter(|ty| {
                matches!(
                    ty,
                    Type::Union { .. }
                        | Type::Maybe { .. }
                        | Type::Dynamic { .. }
                        | Type::BuiltinFixed { .. }
                        | Type::Range { .. }
                )
            })
        });
        let arg_escape_maybe_ok = arg_escape_only.contains(crossing_name.as_str())
            && matches!(effective_ty, Some(Type::Maybe { .. }));
        if effective_ty.is_some()
            && !arg_escape_maybe_ok
            && !arg_escape_union_ok
            && !release_only.contains(crossing_name.as_str())
        {
            return true;
        }

        // ShadowsCrossingLocal: nested or top-level redeclaration of the crossing name.
        if outer_is_genuine_crossing_local(
            &f.body.stmts,
            crossing_name.as_str(),
            suspending_fns,
            expr_types,
        ) {
            if find_shadow_in_stmts(&f.body.stmts, crossing_name.as_str()) {
                return true;
            }
            if has_top_level_let_after_suspension(
                &f.body.stmts,
                crossing_name.as_str(),
                suspending_fns,
                expr_types,
            ) {
                return true;
            }
        }
    }

    // MapEntryFieldAfterWait.
    if find_map_entry_field_after_wait(&f.body.stmts, expr_types).is_some() {
        return true;
    }

    // ArrayShapeRuntimeFieldWithWait — LIFTED (v0.3-M5 Phase 3): by-value element
    // storage made runtime-field array<Shape> crossings safe, `check_function` no
    // longer rejects them, so the probe no longer declines those hosts.

    // Parameter-shadow guard — mirrors `check_function`'s Check 3b EXACTLY (the probe
    // must decline any host the real checker would later reject once it becomes SM).
    //   Shape (a): a nested `let <param>` in ANY block body fires unconditionally — the
    //     name-keyed frame slot is shared even when the inner binding does not itself
    //     cross a suspension. This is the case the CPU join exposes: a promoted host has
    //     no explicit top-level `wait`, so the suspension-gated shape (b) below would not
    //     run, but the slot collision is real once the host is a state machine.
    //   Shape (b): a top-level `let <param>` redeclaration, gated behind a top-level
    //     suspension (matches `check_function` line ~1049).
    for p in &f.params {
        if param_has_nested_let_shadow(&f.body.stmts, p.name.as_str()) {
            return true;
        }
    }
    if first_top_level_suspension_idx(&f.body.stmts, suspending_fns, expr_types).is_some() {
        for p in &f.params {
            if has_top_level_let_in_stmts(&f.body.stmts, p.name.as_str()) {
                return true;
            }
        }
    }

    false
}

/// Free-function form of `Checker::resolve_type_for_guard` — resolves a crossing
/// local's annotation type for the UnsupportedCrossingLocalType probe. Reuses the
/// same union-alias map the checker uses; no other checker state is consulted.
fn resolve_type_for_guard_free(
    ast_ty: &ynz_ast::nodes::Type,
    union_aliases: &HashMap<String, Type>,
) -> Option<Type> {
    use ynz_ast::nodes::Type as AstType;
    match ast_ty {
        AstType::Named(n, _) if union_aliases.contains_key(n) => Some(union_aliases[n].clone()),
        AstType::Union { variants, .. } if variants.len() >= 2 => Some(Type::Union {
            variants: vec![Type::Int; variants.len()],
        }),
        AstType::Maybe { .. } => Some(Type::Maybe {
            inner: Box::new(Type::Int),
        }),
        AstType::Dynamic { contract, .. } => Some(Type::Dynamic {
            contract: contract.clone(),
        }),
        _ => None,
    }
}

fn collect_subexpr_violations_in_stmts(
    stmts: &[Stmt],
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    out: &mut Vec<SubExprSuspendViolation>,
) {
    for stmt in stmts {
        collect_subexpr_violations_in_stmt(stmt, suspending, expr_types, out);
    }
}

/// v0.3-M6 P1-1 (site 9): true when `e` is a ROOT UFCS suspending method call —
/// the direct-statement Safe forms (`x.method()`, `let v = x.method()`,
/// `return x.method()`, each with or without `wait`) mirror the Call-form arms below.
/// Classified via the ONE authoritative `ufcs_method_call_suspends` arm through the
/// shared helper (which unwraps a leading `Expr::Wait`), never a second derivation.
fn is_root_ufcs_suspending(
    e: &Expr,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
) -> bool {
    expr_is_ufcs_suspending_call(e, expr_types, &|n| suspending.contains(n))
}

/// Scan a Safe-form UFCS method call's receiver + args for NESTED violations
/// (the root call itself is a legal direct-statement suspension form).
fn scan_ufcs_operands(
    e: &Expr,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    out: &mut Vec<SubExprSuspendViolation>,
) {
    if let Expr::MethodCall { receiver, args, .. } = e {
        collect_subexpr_violations_in_expr(receiver, suspending, expr_types, out);
        for arg in args {
            collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
        }
    }
}

fn collect_subexpr_violations_in_stmt(
    stmt: &Stmt,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    out: &mut Vec<SubExprSuspendViolation>,
) {
    match stmt {
        // Direct-statement call: `foo()` — the whole expression IS the call. Safe.
        Stmt::Expr(Expr::Call(c)) if is_suspending_call(c, suspending) => {
            // Allowed. But check the arguments for nested suspending calls.
            for arg in &c.args {
                collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
            }
        }
        // Direct-statement UFCS call: `x.method()` — Safe (site 9 UFCS parity).
        Stmt::Expr(e @ Expr::MethodCall { .. })
            if is_root_ufcs_suspending(e, suspending, expr_types) =>
        {
            scan_ufcs_operands(e, suspending, expr_types, out);
        }
        // Direct-statement wait-of-call: `wait foo()` — the whole expression is Wait(Call). Safe.
        Stmt::Expr(Expr::Wait(inner, _)) => {
            match inner.as_ref() {
                Expr::Call(c) if is_suspending_call(c, suspending) => {
                    // Allowed. Check args.
                    for arg in &c.args {
                        collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
                    }
                }
                // `wait x.method()` — Safe (site 9 UFCS parity).
                e @ Expr::MethodCall { .. }
                    if is_root_ufcs_suspending(e, suspending, expr_types) =>
                {
                    scan_ufcs_operands(e, suspending, expr_types, out);
                }
                // `wait expr` where inner is not a direct call — scan inner for violations.
                other => collect_subexpr_violations_in_expr(other, suspending, expr_types, out),
            }
        }
        // Non-wait bare expression: scan for nested suspending calls.
        Stmt::Expr(expr) => collect_subexpr_violations_in_expr(expr, suspending, expr_types, out),

        // `let x = foo()` — the whole RHS IS the call. Safe.
        Stmt::Let {
            value: Expr::Call(c),
            ..
        } if is_suspending_call(c, suspending) => {
            for arg in &c.args {
                collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
            }
        }
        // `let v = x.method()` — Safe (site 9 UFCS parity).
        Stmt::Let {
            value: e @ Expr::MethodCall { .. },
            ..
        } if is_root_ufcs_suspending(e, suspending, expr_types) => {
            scan_ufcs_operands(e, suspending, expr_types, out);
        }
        // `let x = wait foo()` — Safe.
        Stmt::Let {
            value: Expr::Wait(inner, _),
            ..
        } => match inner.as_ref() {
            Expr::Call(c) if is_suspending_call(c, suspending) => {
                for arg in &c.args {
                    collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
                }
            }
            // `let v = wait x.method()` — Safe (site 9 UFCS parity).
            e @ Expr::MethodCall { .. } if is_root_ufcs_suspending(e, suspending, expr_types) => {
                scan_ufcs_operands(e, suspending, expr_types, out);
            }
            other => collect_subexpr_violations_in_expr(other, suspending, expr_types, out),
        },
        // `let x = <complex expr>` — scan the RHS.
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => {
            collect_subexpr_violations_in_expr(value, suspending, expr_types, out);
        }

        // `return foo()` — Safe.
        Stmt::Return {
            value: Some(Expr::Call(c)),
            ..
        } if is_suspending_call(c, suspending) => {
            for arg in &c.args {
                collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
            }
        }
        // `return x.method()` — Safe (site 9 UFCS parity).
        Stmt::Return {
            value: Some(e @ Expr::MethodCall { .. }),
            ..
        } if is_root_ufcs_suspending(e, suspending, expr_types) => {
            scan_ufcs_operands(e, suspending, expr_types, out);
        }
        // `return wait foo()` — Safe.
        Stmt::Return {
            value: Some(Expr::Wait(inner, _)),
            ..
        } => match inner.as_ref() {
            Expr::Call(c) if is_suspending_call(c, suspending) => {
                for arg in &c.args {
                    collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
                }
            }
            // `return wait x.method()` — Safe (site 9 UFCS parity).
            e @ Expr::MethodCall { .. } if is_root_ufcs_suspending(e, suspending, expr_types) => {
                scan_ufcs_operands(e, suspending, expr_types, out);
            }
            other => collect_subexpr_violations_in_expr(other, suspending, expr_types, out),
        },
        // `return <complex>` — scan.
        Stmt::Return {
            value: Some(expr), ..
        } => {
            collect_subexpr_violations_in_expr(expr, suspending, expr_types, out);
        }
        Stmt::Return { value: None, .. } => {}

        // Control flow — recurse into bodies.
        Stmt::If { cond, body, .. } => {
            collect_subexpr_violations_in_expr(cond, suspending, expr_types, out);
            collect_subexpr_violations_in_stmts(&body.stmts, suspending, expr_types, out);
        }
        Stmt::While { cond, body, .. }
        | Stmt::For {
            iter: cond, body, ..
        } => {
            collect_subexpr_violations_in_expr(cond, suspending, expr_types, out);
            collect_subexpr_violations_in_stmts(&body.stmts, suspending, expr_types, out);
        }
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            collect_subexpr_violations_in_expr(scrutinee, suspending, expr_types, out);
            for arm in arms {
                collect_subexpr_violations_in_stmts(&arm.body.stmts, suspending, expr_types, out);
            }
            if let Some(b) = else_arm {
                collect_subexpr_violations_in_stmts(&b.stmts, suspending, expr_types, out);
            }
        }
        Stmt::FieldAssign { target, value, .. } => {
            collect_subexpr_violations_in_expr(target, suspending, expr_types, out);
            collect_subexpr_violations_in_expr(value, suspending, expr_types, out);
        }
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => {
            collect_subexpr_violations_in_expr(receiver, suspending, expr_types, out);
            collect_subexpr_violations_in_expr(index, suspending, expr_types, out);
            collect_subexpr_violations_in_expr(value, suspending, expr_types, out);
        }
    }
}

/// Scan an expression for suspending calls in ANY position (sub-expression).
///
/// Called when we are already inside a "disallowed" expression context — any
/// suspending call found here is a violation.
fn collect_subexpr_violations_in_expr(
    expr: &Expr,
    suspending: &std::collections::HashSet<&str>,
    expr_types: &HashMap<(usize, usize), Type>,
    out: &mut Vec<SubExprSuspendViolation>,
) {
    match expr {
        // A call here is in sub-expression position (the caller already established
        // we're NOT at the direct-statement level).
        Expr::Call(c) => {
            if is_suspending_call(c, suspending) {
                if let Some(name) = call_name(c) {
                    out.push(SubExprSuspendViolation {
                        span: c.span.clone(),
                        callee_name: name,
                    });
                    // Don't recurse into arguments of a reported call — one error per call site.
                    return;
                }
            }
            // Not suspending — but its arguments might be.
            collect_subexpr_violations_in_expr(&c.callee, suspending, expr_types, out);
            for arg in &c.args {
                collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
            }
        }
        // `wait expr` in sub-expression position: the inner is already inside the larger expr.
        Expr::Wait(inner, _) => {
            collect_subexpr_violations_in_expr(inner, suspending, expr_types, out)
        }
        // `background foo(a, b)`: the spawn target (`foo`) becomes its own state machine
        // and is a call-graph cut for suspension propagation.  BUT the arguments `a` and `b`
        // evaluate in the CALLING context before the spawn — exactly like the non-background
        // `foo(a, b)` form.  A suspending call nested inside an argument therefore runs on the
        // caller's thread in a sub-expression position, triggering the same nested-block_on
        // abort that this guard exists to prevent.
        //
        // Rule: scan the spawned call's arguments for violations; do NOT flag the direct
        // spawn callee itself (that is the legal route-to-I/O-pool pattern).
        Expr::Background(inner, _) => match inner.as_ref() {
            Expr::Call(c) => {
                // Direct-spawn callee is a graph cut — skip `c.callee`. Scan args only.
                for arg in &c.args {
                    collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
                }
            }
            Expr::MethodCall { receiver, args, .. } => {
                // Same reasoning: receiver + args evaluate in the caller.
                collect_subexpr_violations_in_expr(receiver, suspending, expr_types, out);
                for arg in args {
                    collect_subexpr_violations_in_expr(arg, suspending, expr_types, out);
                }
            }
            // Unexpected inner shape (rare — background is statement-position-only in M2).
            // Recurse conservatively to catch any nested violations.
            other => collect_subexpr_violations_in_expr(other, suspending, expr_types, out),
        },
        Expr::BinOp { lhs, rhs, .. } => {
            collect_subexpr_violations_in_expr(lhs, suspending, expr_types, out);
            collect_subexpr_violations_in_expr(rhs, suspending, expr_types, out);
        }
        Expr::UnaryOp { operand, .. } => {
            collect_subexpr_violations_in_expr(operand, suspending, expr_types, out)
        }
        Expr::MethodCall {
            receiver,
            method,
            method_span,
            args,
            ..
        } => {
            // v0.3-M6 P1-1 (site 9): a UFCS suspending call in sub-expression position is
            // the SAME violation as its Call-form twin — classified via the ONE
            // authoritative `ufcs_method_call_suspends` arm through the shared helper.
            // One error per call site; no operand recursion after reporting (mirrors the
            // Call arm above).
            if expr_is_ufcs_suspending_call(expr, expr_types, &|n| suspending.contains(n)) {
                out.push(SubExprSuspendViolation {
                    span: method_span.clone(),
                    callee_name: method.clone(),
                });
                return;
            }
            collect_subexpr_violations_in_expr(receiver, suspending, expr_types, out);
            for a in args {
                collect_subexpr_violations_in_expr(a, suspending, expr_types, out);
            }
        }
        Expr::FieldAccess { receiver, .. } => {
            collect_subexpr_violations_in_expr(receiver, suspending, expr_types, out)
        }
        Expr::IndexAccess {
            receiver, index, ..
        } => {
            collect_subexpr_violations_in_expr(receiver, suspending, expr_types, out);
            collect_subexpr_violations_in_expr(index, suspending, expr_types, out);
        }
        Expr::StructLit { fields, .. } => {
            for f in fields {
                collect_subexpr_violations_in_expr(&f.value, suspending, expr_types, out);
            }
        }
        Expr::ArrayLit { elements, .. } => {
            for e in elements {
                collect_subexpr_violations_in_expr(e, suspending, expr_types, out);
            }
        }
        Expr::MapLit { entries, .. } => {
            for (k, v) in entries {
                collect_subexpr_violations_in_expr(k, suspending, expr_types, out);
                collect_subexpr_violations_in_expr(v, suspending, expr_types, out);
            }
        }
        Expr::PostfixOp { receiver, .. } => {
            collect_subexpr_violations_in_expr(receiver, suspending, expr_types, out)
        }
        Expr::Is { expr: inner, .. } => {
            collect_subexpr_violations_in_expr(inner, suspending, expr_types, out)
        }
        Expr::InterpolatedString(parts, _) => {
            for p in parts {
                if let ynz_ast::nodes::StringPart::Expr(e, _) = p {
                    collect_subexpr_violations_in_expr(e, suspending, expr_types, out);
                }
            }
        }
        // Leaf nodes — no calls.
        Expr::Ident(_, _)
        | Expr::StringLit(_, _)
        | Expr::IntLit(_, _)
        | Expr::NumberLit(_, _)
        | Expr::BoolLit(_, _)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. }
        | Expr::Error(_) => {}
    }
}

/// Return true if `c` is a call to a suspending function or may-block intrinsic.
fn is_suspending_call(
    c: &ynz_ast::nodes::CallExpr,
    suspending: &std::collections::HashSet<&str>,
) -> bool {
    if let Some(name) = call_name(c) {
        return suspending.contains(name.as_str()) || is_base_suspension_intrinsic(name.as_str());
    }
    false
}

/// Extract the function name from a `CallExpr`'s callee, if it's a bare `Ident`.
fn call_name(c: &ynz_ast::nodes::CallExpr) -> Option<String> {
    if let Expr::Ident(name, _) = &c.callee {
        Some(name.clone())
    } else {
        None
    }
}

fn body_has_error_node(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Expr(e) => expr_has_error(e),
        Stmt::Let { value, .. } | Stmt::Assign { value, .. } => expr_has_error(value),
        Stmt::If { cond, body, .. } => expr_has_error(cond) || body_has_error_node(&body.stmts),
        Stmt::Match {
            scrutinee,
            arms,
            else_arm,
            ..
        } => {
            expr_has_error(scrutinee)
                || arms.iter().any(|arm| body_has_error_node(&arm.body.stmts))
                || else_arm
                    .as_ref()
                    .is_some_and(|b| body_has_error_node(&b.stmts))
        }
        Stmt::While { cond, body, .. }
        | Stmt::For {
            iter: cond, body, ..
        } => expr_has_error(cond) || body_has_error_node(&body.stmts),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(expr_has_error),
        // M4 P3a: field assignment — not yet type-checked.
        Stmt::FieldAssign { target, value, .. } => expr_has_error(target) || expr_has_error(value),
        // M5 P1: index assignment — parser does not construct in P1; reached only if
        // out-of-sequence change happens. Walk sub-expressions for safety.
        Stmt::IndexAssign {
            receiver,
            index,
            value,
            ..
        } => expr_has_error(receiver) || expr_has_error(index) || expr_has_error(value),
    })
}

fn expr_has_error(expr: &Expr) -> bool {
    match expr {
        Expr::Error(_) => true,
        Expr::Call(c) => expr_has_error(&c.callee) || c.args.iter().any(expr_has_error),
        Expr::BinOp { lhs, rhs, .. } => expr_has_error(lhs) || expr_has_error(rhs),
        Expr::UnaryOp { operand, .. } => expr_has_error(operand),
        Expr::MethodCall { receiver, args, .. } => {
            expr_has_error(receiver) || args.iter().any(expr_has_error)
        }
        Expr::Ident(_, _)
        | Expr::StringLit(_, _)
        | Expr::IntLit(_, _)
        | Expr::NumberLit(_, _)
        | Expr::BoolLit(_, _)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. } => false,
        // M4 P3a: shape expressions — propagate error check into sub-expressions.
        Expr::FieldAccess { receiver, .. } | Expr::PostfixOp { receiver, .. } => {
            expr_has_error(receiver)
        }
        Expr::StructLit { fields, .. } => fields.iter().any(|f| expr_has_error(&f.value)),
        // M5 P1: bracket-index — propagate error check into receiver + index.
        Expr::IndexAccess {
            receiver, index, ..
        } => expr_has_error(receiver) || expr_has_error(index),
        // M5 P3b: array literal — propagate error check into all elements.
        Expr::ArrayLit { elements, .. } => elements.iter().any(expr_has_error),
        // M5 P3c: map literal — propagate error check into all keys and values.
        Expr::MapLit { entries, .. } => entries
            .iter()
            .any(|(k, v)| expr_has_error(k) || expr_has_error(v)),
        // M6: is-expression — propagate into the scrutinee.
        Expr::Is { expr, .. } => expr_has_error(expr),
        // M7: interpolated string — propagate into each interpolated sub-expression.
        Expr::InterpolatedString(parts, _) => parts.iter().any(|p| match p {
            ynz_ast::nodes::StringPart::Lit(_, _) => false,
            ynz_ast::nodes::StringPart::Expr(e, _) => expr_has_error(e),
        }),
        // M8 P5: wait/background — propagate into inner expression.
        Expr::Wait(inner, _) | Expr::Background(inner, _) => expr_has_error(inner),
    }
}

fn binop_display(op: &BinOpKind) -> &'static str {
    use BinOpKind::*;
    match op {
        Add => "+",
        Sub => "-",
        Mul => "*",
        Div => "/",
        Rem => "%",
        Lt => "<",
        LtEq => "<=",
        Gt => ">",
        GtEq => ">=",
        EqEq => "==",
        NotEq => "!=",
        And => "&&",
        Or => "||",
        BitAnd => "&",
        BitOr => "|",
        BitXor => "^",
        Shl => "<<",
        Shr => ">>",
    }
}

fn suggest_conversion(lhs: &Type, rhs: &Type) -> String {
    match (lhs, rhs) {
        (Type::Int, Type::Number { .. }) => {
            "Convert the `Int` to `Number`: `myInt.toNumber() + myNumber`".to_string()
        }
        (Type::Number { .. }, Type::Int) => {
            "Convert the `Int` to `Number`: `myNumber + myInt.toNumber()`".to_string()
        }
        (Type::Int, Type::Float) => {
            "Convert the `Int` to `Float`: `myInt.toFloat() + myFloat`".to_string()
        }
        (Type::Float, Type::Int) => {
            "Convert the `Int` to `Float`: `myFloat + myInt.toFloat()`".to_string()
        }
        (Type::Number { .. }, Type::Float) | (Type::Float, Type::Number { .. }) => {
            "Converting between `Number` and `Float` can lose precision either way. \
             Use `.toFloat()` to convert `Number` → `Float` (loses decimal precision), \
             or `.toNumber()` to convert `Float` → `Number` (may lose binary precision)."
                .to_string()
        }
        _ => "Check that both sides have the same type.".to_string(),
    }
}

/// Build a "not defined" diagnostic.
///
/// Searches `candidates` for a Levenshtein-close alternative.  When one is
/// found the `what_instead` reads "Did you mean `close`?"; otherwise
/// `fallback_what_instead` is used.
/// Tier 3 lint: emit a Warning at each use site when the same inline shape
/// appears 2 or more times in the module. Suggests extracting to a named `shape`.
///
/// Per `.claude/rules/auto-promotion.md`: threshold = 2+ uses, Warning severity,
/// emit at EVERY use site so the IDE underlines each one.
///
/// Synthetic compiler-generated shapes (non-`__anon__*`) are skipped — only
/// user-written inline shapes trigger the lint.
///
/// Time: O(n) where n = number of type-annotation nodes in the module.
/// Space: O(k) where k = number of distinct inline shapes.
fn lint_repeated_inline_shapes(module: &Module, diags: &mut DiagnosticBucket) {
    use crate::shapes::canonical_anon_name;

    // Collect (canonical_name, rendered_fields, span) for every AnonShape in the module.
    let mut uses: Vec<(String, String, SourceSpan)> = Vec::new();

    collect_anon_uses_in_module(module, &mut uses, &canonical_anon_name);

    // Count occurrences per canonical name.
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (name, _, _) in &uses {
        *counts.entry(name.clone()).or_insert(0) += 1;
    }

    // Emit a Warning at each use site for shapes that appear 2+ times.
    for (canonical, rendered, span) in &uses {
        let n = *counts.get(canonical).unwrap_or(&0);
        if n < 2 {
            continue;
        }
        let fields_block = render_fields_block(rendered);
        diags.push(Diagnostic::warning(
            span.clone(),
            format!("Inline shape `{rendered}` is used in {n} places."),
            format!(
                "Consider extracting to a named shape:\nshape SuggestedName {{\n{fields_block}\n}}\n\
                 Then reference `SuggestedName` at each of the {n} use sites."
            ),
            "Inline shapes are the right tool for one-off types — they keep the type definition \
             next to its only use. Repeated identical inline shapes duplicate the definition, so \
             a future change has to be made in multiple places. A named shape gives one source \
             of truth and a meaningful identifier in diagnostics.".to_string(),
        ));
    }
}

/// Walk a module and collect `(canonical_name, rendered, span)` for each `AnonShape`.
fn collect_anon_uses_in_module(
    module: &Module,
    out: &mut Vec<(String, String, SourceSpan)>,
    canonical: &impl Fn(&[ynz_ast::nodes::FieldDecl]) -> String,
) {
    for item in &module.items {
        match item {
            Item::Function(f) => {
                collect_anon_uses_in_type(&f.return_type, out, canonical);
                for param in &f.params {
                    collect_anon_uses_in_type(&param.ty, out, canonical);
                }
                collect_anon_uses_in_stmts(&f.body.stmts, out, canonical);
            }
            Item::ShapeDecl(s) => {
                for field in &s.fields {
                    collect_anon_uses_in_type(&field.ty, out, canonical);
                }
            }
            Item::ConstDecl(c) => {
                if let Some(ty) = &c.ty {
                    collect_anon_uses_in_type(ty, out, canonical);
                }
            }
            Item::ImportDecl(_) | Item::OptionsDecl(_) | Item::ReExport(_) => {}
        }
    }
}

fn collect_anon_uses_in_type(
    ty: &ynz_ast::nodes::Type,
    out: &mut Vec<(String, String, SourceSpan)>,
    canonical: &impl Fn(&[ynz_ast::nodes::FieldDecl]) -> String,
) {
    use ynz_ast::nodes::Type as AstType;
    match ty {
        AstType::AnonShape { fields, span } => {
            let name = canonical(fields);
            let rendered = render_inline_shape(fields);
            out.push((name, rendered, span.clone()));
            for field in fields {
                collect_anon_uses_in_type(&field.ty, out, canonical);
            }
        }
        AstType::Maybe { inner, .. } => collect_anon_uses_in_type(inner, out, canonical),
        AstType::Union { variants, .. } => {
            for v in variants {
                collect_anon_uses_in_type(v, out, canonical);
            }
        }
        AstType::Generic { args, .. } => {
            for a in args {
                collect_anon_uses_in_type(a, out, canonical);
            }
        }
        AstType::ErrorCapable { inner, .. } => collect_anon_uses_in_type(inner, out, canonical),
        AstType::Sensitive(inner) => collect_anon_uses_in_type(inner, out, canonical),
        _ => {}
    }
}

fn collect_anon_uses_in_stmts(
    stmts: &[Stmt],
    out: &mut Vec<(String, String, SourceSpan)>,
    canonical: &impl Fn(&[ynz_ast::nodes::FieldDecl]) -> String,
) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { ty: Some(ty), .. } => collect_anon_uses_in_type(ty, out, canonical),
            Stmt::Let { .. }
            | Stmt::Assign { .. }
            | Stmt::Return { .. }
            | Stmt::Expr(_)
            | Stmt::If { .. }
            | Stmt::Match { .. }
            | Stmt::While { .. }
            | Stmt::For { .. }
            | Stmt::FieldAssign { .. }
            | Stmt::IndexAssign { .. } => {}
        }
    }
}

/// Render an `AnonShape`'s fields as `{ field: type, ... }` for the WHAT message.
fn render_inline_shape(fields: &[ynz_ast::nodes::FieldDecl]) -> String {
    let mut sorted: Vec<_> = fields.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let parts: Vec<String> = sorted
        .iter()
        .map(|f| format!("{}: {}", f.name, render_ast_type(&f.ty)))
        .collect();
    format!("{{ {} }}", parts.join(", "))
}

/// Render an `AnonShape`'s fields as a `shape` body block (2-space indent per field).
fn render_fields_block(rendered: &str) -> String {
    // `rendered` is like `{ a: Int, b: String }` — strip outer braces, split on `, `.
    let inner = rendered.trim_start_matches("{ ").trim_end_matches(" }");
    inner
        .split(", ")
        .map(|f| format!("  {f}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn render_ast_type(ty: &ynz_ast::nodes::Type) -> String {
    use ynz_ast::nodes::Type as AstType;
    match ty {
        AstType::Int => "Int".to_string(),
        AstType::Float => "Float".to_string(),
        AstType::Number { .. } => "Number".to_string(),
        AstType::Bool => "Boolean".to_string(),
        AstType::Nothing => "Nothing".to_string(),
        AstType::Named(n, _) => n.clone(),
        AstType::Maybe { inner, .. } => format!("Maybe<{}>", render_ast_type(inner)),
        AstType::AnonShape { fields, .. } => render_inline_shape(fields),
        AstType::Generic { name, args, .. } => {
            let arg_str: Vec<_> = args.iter().map(render_ast_type).collect();
            format!("{}<{}>", name, arg_str.join(", "))
        }
        AstType::Union { variants, .. } => {
            let parts: Vec<_> = variants.iter().map(render_ast_type).collect();
            parts.join(" | ")
        }
        AstType::ErrorCapable { inner, .. } => format!("{} errors", render_ast_type(inner)),
        AstType::Sensitive(inner) => format!("sensitive {}", render_ast_type(inner)),
        AstType::Length { value, .. } => value.to_string(),
        _ => "?".to_string(),
    }
}

fn make_not_defined_diag(
    name: &str,
    span: SourceSpan,
    candidates: &[&str],
    fallback_what_instead: String,
    why: &str,
) -> Diagnostic {
    let suggestion = find_closest_name(name, candidates);
    let what_instead = match suggestion {
        Some(close) => format!("Did you mean `{close}`?"),
        None => fallback_what_instead,
    };
    Diagnostic::error(span, format!("`{name}` is not defined."), what_instead, why)
        .with_kind(ynz_diagnostics::DiagnosticKind::NotDefined)
}

/// Find the closest name using Levenshtein distance — for "did you mean?" suggestions.
pub fn find_closest_name<'a>(target: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let threshold = match target.len() {
        0..=2 => 0,
        3..=4 => 1,
        _ => 2,
    };
    candidates
        .iter()
        .filter_map(|&c| {
            let dist = levenshtein(target, c);
            if dist <= threshold {
                Some((dist, c))
            } else {
                None
            }
        })
        .min_by_key(|(d, _)| *d)
        .map(|(_, c)| c)
}

/// Levenshtein distance between two strings.
///
/// Time: O(m×n) where m, n = string lengths. Space: O(min(m, n)) — two-row
/// rolling DP instead of an m×n matrix. Operates on bytes (identifiers are ASCII).
fn levenshtein(a: &str, b: &str) -> usize {
    let a = a.as_bytes();
    let b = b.as_bytes();
    let (m, n) = (a.len(), b.len());
    // Early exit when length difference already exceeds any useful threshold.
    if m.abs_diff(n) > 2 {
        return m.abs_diff(n);
    }
    // Keep the shorter string in `b` so the inner row is as small as possible.
    let (a, b, m, n) = if m < n { (b, a, n, m) } else { (a, b, m, n) };
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            curr[j] = if a[i - 1] == b[j - 1] {
                prev[j - 1]
            } else {
                1 + prev[j].min(curr[j - 1]).min(prev[j - 1])
            };
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

/// Return the identifier name if `expr` is a bare `Ident` or `SelfValue`.
///
/// Used for ownership checking: ownership enforcement only applies to direct
/// binding references, not to computed expressions like `foo()` or `a + b`.
/// Where an int literal met a `number`-typed slot — consumed by
/// `reject_int_literal_number_slot`. The role varies ONLY the diagnostic's
/// subject and the WHAT-INSTEAD closing clause; the core WHAT/WHY text stays
/// byte-identical across every slot (non-oop.md's
/// identical-diagnostics-between-call-forms convention, lifted to all slots).
enum NumberSlotRole<'a> {
    /// A call argument — plain `f(5)`, UFCS `p.f(5)`, generic `f<T>(5, ...)`,
    /// or a built-in collection method arg. `name` = the function/method name.
    CallArg { name: &'a str },
    /// A shape field at construction (`{ total: 5 }`) or assignment
    /// (`o.total = 5`). `name` = the field name.
    Field { name: &'a str },
    /// A collection literal element / index-assign / bracket slot.
    /// `container` = "array" | "fixed array" | "map";
    /// `noun` = "element" | "key" | "value".
    Collection { container: &'a str, noun: &'a str },
    /// `return 5` from a `-> number` function.
    Return,
    /// A multi-case-if arm value pattern against a `number` scrutinee.
    MatchArm,
    /// A `let`/`const` binding store site with a `number` annotation
    /// (`let x: number = 5`). `name` = the binding name. v0.3-M6 store-site
    /// stopgap: typeck previously admitted this (the hinted int literal types
    /// `number`) and codegen ICE'd storing a raw i64 into the decimal128 pointer
    /// slot; the gate now rejects it with a teaching error. The int→number
    /// COERCION remains deferred (2026-07-04-v0-3-hotfix-int-literal-number).
    StoreBinding { name: &'a str },
}

pub fn simple_ident_name(expr: &Expr) -> Option<&str> {
    match expr {
        Expr::Ident(name, _) => Some(name.as_str()),
        Expr::SelfValue { .. } => Some("self"),
        _ => None,
    }
}

// `root_binding_name` is THE one in `effective_ownership` (v0.3-M8 Phase 4 collapsed the
// twin that lived here — it lacked the `IndexAccess` arm; parked item 27).
use crate::effective_ownership::root_binding_name;

/// v0.3-M8 Phase 5 (fix round 2) — the compile-time link between the may-block fixpoint and
/// the Auto-Arc admission's conservative suspension boundary (`authoritative-derivation.md`
/// "If two predicates genuinely must live apart, give them a compile-time link").
///
/// `may_block::analyze` is THE producer of "which functions suspend"; `stmt_may_suspend_
/// conservative` is a syntactic OVER-approximation of "does this statement contain a
/// suspension" that the admission consults before expression types exist. The one direction
/// that matters for soundness: every function the fixpoint marks suspending must contain at
/// least one statement the conservative predicate flags — otherwise a group could be admitted
/// across a real suspension the boundary test did not see (R2's hazard: the caller-side
/// transient crossing a frame). The other direction (the predicate flags a statement the
/// fixpoint does not) is the intended over-approximation and is not asserted.
#[cfg(test)]
mod suspends_parity_tests {
    use super::*;
    use std::collections::HashSet;

    /// Every single-file fixture the driver suite ships, parsed standalone. Files that do not
    /// parse alone or import another module are skipped (their suspends set depends on a unit
    /// this test does not assemble); the non-vacuity floor below keeps the skip honest.
    // bug: a function the may-block fixpoint marks suspending has no statement the conservative predicate flags, so Auto-Arc admits a group across a real suspension (a transient crosses a frame) | tier: High
    #[test]
    fn every_suspending_fn_has_a_stmt_the_conservative_predicate_flags() {
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../ynz-driver/tests/fixtures");
        let mut paths: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("fixture dir {}: {e}", dir.display()))
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "ynz"))
            .collect();
        paths.sort();
        let mut checked_fns = 0usize;
        let mut checked_files = 0usize;
        let mut failures: Vec<String> = Vec::new();
        for path in &paths {
            let src = std::fs::read_to_string(path).expect("fixture readable");
            let db = ynz_parser::CompilerDb::default();
            let sf = ynz_parser::SourceFile::new(
                &db,
                path.file_name().unwrap().to_string_lossy().into_owned(),
                src,
            );
            let parsed = ynz_parser::parse_query(&db, sf);
            if parsed.diagnostics.iter().next().is_some() {
                continue;
            }
            let module = parsed.module.clone();
            if module
                .items
                .iter()
                .any(|i| matches!(i, Item::ImportDecl(_)))
            {
                continue;
            }
            let no_imports: HashSet<String> = HashSet::new();
            let suspends = crate::may_block::analyze(&module, &no_imports, &no_imports).suspends;
            let shape_table = crate::shapes::collect_shapes(
                &module,
                &Default::default(),
                &Default::default(),
                &mut DiagnosticBucket::new(),
            );
            let mut sigs = crate::signatures::collect_signatures(
                &module,
                &mut DiagnosticBucket::new(),
                &shape_table,
            );
            // Mirror `check_query`: the fixpoint's answer is what `FunctionSig.suspends` carries.
            for (name, sig) in sigs.fns.iter_mut() {
                sig.suspends = sig.suspends || suspends.contains(name.as_str());
            }
            checked_files += 1;
            for item in &module.items {
                let Item::Function(f) = item else {
                    continue;
                };
                if !suspends.contains(&f.name) {
                    continue;
                }
                checked_fns += 1;
                let flagged = f
                    .body
                    .stmts
                    .iter()
                    .any(|s| stmt_may_suspend_conservative(s, &sigs));
                if !flagged {
                    failures.push(format!(
                        "{}::{} is in the may-block suspends set but no statement of its body \
                         is flagged by stmt_may_suspend_conservative",
                        path.file_name().unwrap().to_string_lossy(),
                        f.name
                    ));
                }
            }
        }
        assert!(
            checked_files >= 100 && checked_fns >= 50,
            "vacuous parity sweep: {checked_files} files / {checked_fns} suspending fns checked"
        );
        assert!(
            failures.is_empty(),
            "suspends-set / conservative-predicate parity broken:\n{}",
            failures.join("\n")
        );
    }
}
