use std::collections::{HashMap, HashSet};

use ynz_ast::nodes::{
    BinOpKind, Block, Expr, FunctionDecl, Item, MatchPatternKind, Stmt, StringPart,
    Type as AstType, UnaryOpKind,
};
use ynz_diagnostics::SourceSpan;

use crate::check::TypedModule;
use crate::int_loop_batching::{batched_loops_of_function, BatchedLoop, BatchingInputs};
use crate::loop_unroll::{unrolled_loops_of_function, UnrollInputs, UnrolledLoop};
use crate::soa::LayoutDecisions;
use crate::types::Type;

const INT_LOW: i128 = i64::MIN as i128;
const INT_HIGH: i128 = i64::MAX as i128;
const MAX_LOOP_DEPTH: usize = 3;
const MAX_WIDENING_PASSES: usize = 4;

pub(crate) type SpanKey = (usize, usize);
type State = HashMap<String, Interval>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Interval {
    low: i128,
    high: i128,
}

impl Interval {
    const FULL: Interval = Interval {
        low: INT_LOW,
        high: INT_HIGH,
    };

    fn point(value: i128) -> Interval {
        Interval {
            low: value,
            high: value,
        }
    }

    fn hull(self, other: Interval) -> Interval {
        Interval {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }

    fn meet(self, other: Interval) -> Option<Interval> {
        let low = self.low.max(other.low);
        let high = self.high.min(other.high);
        (low <= high).then_some(Interval { low, high })
    }

    fn fits_int(self) -> bool {
        self.low >= INT_LOW && self.high <= INT_HIGH
    }

    fn clamped_to_int(self) -> Interval {
        self.meet(Interval::FULL).unwrap_or(Interval::FULL)
    }

    fn add(self, other: Interval) -> Interval {
        Interval {
            low: self.low.saturating_add(other.low),
            high: self.high.saturating_add(other.high),
        }
    }

    fn subtract(self, other: Interval) -> Interval {
        Interval {
            low: self.low.saturating_sub(other.high),
            high: self.high.saturating_sub(other.low),
        }
    }

    fn multiply(self, other: Interval) -> Interval {
        let corners = [
            self.low.saturating_mul(other.low),
            self.low.saturating_mul(other.high),
            self.high.saturating_mul(other.low),
            self.high.saturating_mul(other.high),
        ];
        Interval {
            low: corners.iter().copied().min().unwrap_or(INT_LOW),
            high: corners.iter().copied().max().unwrap_or(INT_HIGH),
        }
    }

    fn negate(self) -> Interval {
        if self.low <= INT_LOW {
            return Interval::FULL;
        }
        Interval {
            low: -self.high,
            high: -self.low,
        }
    }

    fn divide_by_constant(self, divisor: i128) -> Interval {
        if divisor == 0 || (divisor == -1 && self.low <= INT_LOW) {
            return Interval::FULL;
        }
        let first = self.low / divisor;
        let second = self.high / divisor;
        Interval {
            low: first.min(second),
            high: first.max(second),
        }
    }

    fn remainder_by_constant(self, divisor: i128) -> Interval {
        if divisor == 0 {
            return Interval::FULL;
        }
        let largest_remainder = divisor.abs() - 1;
        let low = if self.low >= 0 {
            0
        } else {
            self.low.max(-largest_remainder)
        };
        let high = if self.high <= 0 {
            0
        } else {
            self.high.min(largest_remainder)
        };
        Interval { low, high }
    }

    fn as_constant(self) -> Option<i128> {
        (self.low == self.high).then_some(self.low)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FunctionProofs {
    pub function_name: String,
    pub name_start: usize,
    pub name_end: usize,
    pub removed_checks: usize,
    pub first_removed_start: usize,
    pub first_removed_end: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntRangeFacts {
    proven_operations: HashSet<SpanKey>,
    batched_loops: HashMap<SpanKey, BatchedLoop>,
    unrolled_loops: HashMap<SpanKey, UnrolledLoop>,
    pub functions_taught_by_loop_limit: Vec<FunctionProofs>,
}

impl IntRangeFacts {
    pub fn is_proven(&self, operation_span: &SourceSpan) -> bool {
        self.proven_operations
            .contains(&(operation_span.start, operation_span.end))
    }

    pub fn proven_count(&self) -> usize {
        self.proven_operations.len()
    }

    pub fn batched_loop(&self, loop_span: &SourceSpan) -> Option<&BatchedLoop> {
        self.batched_loops.get(&(loop_span.start, loop_span.end))
    }

    pub fn batched_loops_in_source_order(&self) -> Vec<&BatchedLoop> {
        let mut loops: Vec<&BatchedLoop> = self.batched_loops.values().collect();
        loops.sort_by_key(|batched| batched.header_start);
        loops
    }

    pub fn unrolled_loop(&self, loop_span: &SourceSpan) -> Option<&UnrolledLoop> {
        self.unrolled_loops.get(&(loop_span.start, loop_span.end))
    }

    pub fn unrolled_loops_in_source_order(&self) -> Vec<&UnrolledLoop> {
        let mut loops: Vec<&UnrolledLoop> = self.unrolled_loops.values().collect();
        loops.sort_by_key(|unrolled| unrolled.header_start);
        loops
    }
}

pub struct ModuleContext<'a> {
    pub layout: &'a LayoutDecisions,
    pub pausing_functions: &'a HashSet<String>,
}

pub fn analyze_module(typed: &TypedModule, context: &ModuleContext) -> IntRangeFacts {
    let Ok(renamed) = typed.binding_names.apply(&typed.module) else {
        return IntRangeFacts::default();
    };
    let mut facts = IntRangeFacts::default();
    for item in &renamed.items {
        let Item::Function(function) = item else {
            continue;
        };
        if !function.generics.is_empty() {
            continue;
        }
        let outcome = analyze_function(function, &typed.expr_types, BoundMode::Every);
        let proven = outcome.proven;
        let batched = batched_loops_of_function(
            function,
            &BatchingInputs {
                expr_types: &typed.expr_types,
                layout: context.layout,
                pausing_functions: context.pausing_functions,
                proven_operations: &proven,
            },
        );
        let batched_spans: HashSet<SpanKey> = batched.iter().map(|(span, _)| *span).collect();
        facts.unrolled_loops.extend(unrolled_loops_of_function(
            function,
            &UnrollInputs {
                expr_types: &typed.expr_types,
                pausing_functions: context.pausing_functions,
                batched_loops: &batched_spans,
                trip_bounds: &outcome.trip_bounds,
            },
        ));
        facts.batched_loops.extend(batched);
        if proven.is_empty() {
            continue;
        }
        let without_bounds = analyze_function(function, &typed.expr_types, BoundMode::Off).proven;
        let with_known_limits =
            analyze_function(function, &typed.expr_types, BoundMode::KnownLimitOnly).proven;
        let taught: Vec<SpanKey> = with_known_limits
            .difference(&without_bounds)
            .copied()
            .collect();
        if let Some(first) = taught.iter().min().copied() {
            facts.functions_taught_by_loop_limit.push(FunctionProofs {
                function_name: function.name.clone(),
                name_start: function.name_span.start,
                name_end: function.name_span.end,
                removed_checks: taught.len(),
                first_removed_start: first.0,
                first_removed_end: first.1,
            });
        }
        facts.proven_operations.extend(proven);
    }
    facts
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundMode {
    Off,
    KnownLimitOnly,
    Every,
}

#[derive(Clone, Copy)]
struct TripBound {
    trips: u128,
    limit_is_known_exactly: bool,
}

struct FunctionOutcome {
    proven: HashSet<SpanKey>,
    trip_bounds: HashMap<SpanKey, u128>,
}

fn analyze_function(
    function: &FunctionDecl,
    expr_types: &HashMap<SpanKey, Type>,
    bound_mode: BoundMode,
) -> FunctionOutcome {
    let mut analysis = FunctionAnalysis {
        expr_types,
        bound_mode,
        recording: true,
        proven: HashSet::new(),
        refuted: HashSet::new(),
        trip_bounds: HashMap::new(),
        collecting: None,
        loop_depth: 0,
    };
    analysis.block(&function.body, State::new());
    FunctionOutcome {
        proven: analysis
            .proven
            .difference(&analysis.refuted)
            .copied()
            .collect(),
        trip_bounds: analysis.trip_bounds,
    }
}

enum LoopKind<'tree> {
    While {
        condition: &'tree Expr,
    },
    Counted {
        variable: &'tree str,
        variable_range: Option<Interval>,
        trip_bound: Option<TripBound>,
    },
}

pub struct AccumulatorTerm<'tree> {
    pub is_subtracted: bool,
    pub term: &'tree Expr,
}

struct IncrementCollection {
    targets: HashSet<String>,
    increments: HashMap<SpanKey, Interval>,
}

struct AssignmentSite<'tree> {
    target: &'tree str,
    statement: &'tree Stmt,
    inside_nested_loop: bool,
}

struct FunctionAnalysis<'tree> {
    expr_types: &'tree HashMap<SpanKey, Type>,
    bound_mode: BoundMode,
    recording: bool,
    proven: HashSet<SpanKey>,
    refuted: HashSet<SpanKey>,
    trip_bounds: HashMap<SpanKey, u128>,
    collecting: Option<IncrementCollection>,
    loop_depth: usize,
}

fn span_key(span: &SourceSpan) -> SpanKey {
    (span.start, span.end)
}

fn join_paths(first: Option<State>, second: Option<State>) -> Option<State> {
    match (first, second) {
        (Some(first), Some(second)) => Some(join_states(&first, &second)),
        (Some(only), None) | (None, Some(only)) => Some(only),
        (None, None) => None,
    }
}

fn join_states(first: &State, second: &State) -> State {
    first
        .iter()
        .filter_map(|(name, interval)| {
            second
                .get(name)
                .map(|other| (name.clone(), interval.hull(*other)))
        })
        .collect()
}

fn widen_state(previous: &State, next: &State) -> State {
    next.iter()
        .map(|(name, grown)| {
            let widened = match previous.get(name) {
                Some(old) => Interval {
                    low: if grown.low < old.low {
                        INT_LOW
                    } else {
                        old.low
                    },
                    high: if grown.high > old.high {
                        INT_HIGH
                    } else {
                        old.high
                    },
                },
                None => *grown,
            };
            (name.clone(), widened)
        })
        .collect()
}

fn narrow_state(wide: &State, narrowed: &State) -> State {
    wide.iter()
        .map(|(name, interval)| {
            let tighter = narrowed
                .get(name)
                .and_then(|candidate| interval.meet(*candidate))
                .unwrap_or(*interval);
            (name.clone(), tighter)
        })
        .collect()
}

fn collect_assignments<'tree>(
    block: &'tree Block,
    inside_nested_loop: bool,
    found: &mut Vec<AssignmentSite<'tree>>,
) {
    for statement in &block.stmts {
        match statement {
            Stmt::Assign { target, .. } => found.push(AssignmentSite {
                target,
                statement,
                inside_nested_loop,
            }),
            Stmt::If { body, .. } => collect_assignments(body, inside_nested_loop, found),
            Stmt::Match { arms, else_arm, .. } => {
                for arm in arms {
                    collect_assignments(&arm.body, inside_nested_loop, found);
                }
                if let Some(else_body) = else_arm {
                    collect_assignments(else_body, inside_nested_loop, found);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => {
                collect_assignments(body, true, found)
            }
            _ => {}
        }
    }
}

pub(crate) fn mentions_name(expr: &Expr, name: &str) -> bool {
    let mut found = false;
    visit_children(expr, &mut |child| {
        if mentions_name(child, name) {
            found = true;
        }
    });
    found || matches!(expr, Expr::Ident(candidate, _) if candidate == name)
}

fn visit_children<'tree>(expr: &'tree Expr, visit: &mut impl FnMut(&'tree Expr)) {
    match expr {
        Expr::Call(call) => {
            visit(&call.callee);
            for argument in &call.args {
                visit(argument);
            }
        }
        Expr::BinOp { lhs, rhs, .. } => {
            visit(lhs);
            visit(rhs);
        }
        Expr::UnaryOp { operand, .. } => visit(operand),
        Expr::MethodCall { receiver, args, .. } => {
            visit(receiver);
            for argument in args {
                visit(argument);
            }
        }
        Expr::FieldAccess { receiver, .. } | Expr::PostfixOp { receiver, .. } => visit(receiver),
        Expr::StructLit { fields, .. } => {
            for field in fields {
                visit(&field.value);
            }
        }
        Expr::IndexAccess {
            receiver, index, ..
        } => {
            visit(receiver);
            visit(index);
        }
        Expr::ArrayLit { elements, .. } => {
            for element in elements {
                visit(element);
            }
        }
        Expr::MapLit { entries, .. } => {
            for (key, value) in entries {
                visit(key);
                visit(value);
            }
        }
        Expr::Is { expr, .. } => visit(expr),
        Expr::InterpolatedString(parts, _) => {
            for part in parts {
                if let StringPart::Expr(inner, _) = part {
                    visit(inner);
                }
            }
        }
        Expr::Wait(inner, _) | Expr::Background(inner, _) => visit(inner),
        Expr::Ident(..)
        | Expr::StringLit(..)
        | Expr::Error(_)
        | Expr::IntLit(..)
        | Expr::NumberLit(..)
        | Expr::BoolLit(..)
        | Expr::SelfValue { .. }
        | Expr::NoneLit { .. } => {}
    }
}

pub fn accumulator_spine<'tree>(
    value: &'tree Expr,
    target: &str,
    terms: &mut Vec<AccumulatorTerm<'tree>>,
) -> bool {
    match value {
        Expr::Ident(name, _) => name == target,
        Expr::BinOp { op, lhs, rhs, .. } if matches!(op, BinOpKind::Add | BinOpKind::Sub) => {
            if !accumulator_spine(lhs, target, terms) || mentions_name(rhs, target) {
                return false;
            }
            terms.push(AccumulatorTerm {
                is_subtracted: matches!(op, BinOpKind::Sub),
                term: rhs,
            });
            true
        }
        _ => false,
    }
}

fn accumulator_sites(body: &Block) -> HashMap<&str, Vec<SpanKey>> {
    let mut assignments = Vec::new();
    collect_assignments(body, false, &mut assignments);
    let mut by_target: HashMap<&str, Vec<SpanKey>> = HashMap::new();
    let mut disqualified: HashSet<&str> = HashSet::new();
    for assignment in &assignments {
        let Stmt::Assign { value, span, .. } = assignment.statement else {
            continue;
        };
        let mut terms = Vec::new();
        let is_accumulation = !assignment.inside_nested_loop
            && accumulator_spine(value, assignment.target, &mut terms);
        if !is_accumulation {
            disqualified.insert(assignment.target);
            continue;
        }
        by_target
            .entry(assignment.target)
            .or_default()
            .push(span_key(span));
    }
    by_target.retain(|target, _| !disqualified.contains(target));
    by_target
}

fn flatten_conjuncts<'tree>(condition: &'tree Expr, found: &mut Vec<&'tree Expr>) {
    match condition {
        Expr::BinOp {
            op: BinOpKind::And,
            lhs,
            rhs,
            ..
        } => {
            flatten_conjuncts(lhs, found);
            flatten_conjuncts(rhs, found);
        }
        other => found.push(other),
    }
}

struct UpperBound<'tree> {
    variable: &'tree str,
    limit: &'tree Expr,
    inclusive: bool,
}

fn as_upper_bound(conjunct: &Expr) -> Option<UpperBound<'_>> {
    let Expr::BinOp { op, lhs, rhs, .. } = conjunct else {
        return None;
    };
    match (op, &**lhs, &**rhs) {
        (BinOpKind::Lt, Expr::Ident(name, _), limit) => Some(UpperBound {
            variable: name,
            limit,
            inclusive: false,
        }),
        (BinOpKind::LtEq, Expr::Ident(name, _), limit) => Some(UpperBound {
            variable: name,
            limit,
            inclusive: true,
        }),
        (BinOpKind::Gt, limit, Expr::Ident(name, _)) => Some(UpperBound {
            variable: name,
            limit,
            inclusive: false,
        }),
        (BinOpKind::GtEq, limit, Expr::Ident(name, _)) => Some(UpperBound {
            variable: name,
            limit,
            inclusive: true,
        }),
        _ => None,
    }
}

fn constant_step(statement: &Stmt, variable: &str) -> Option<i128> {
    let Stmt::Assign { value, .. } = statement else {
        return None;
    };
    let Expr::BinOp {
        op: BinOpKind::Add,
        lhs,
        rhs,
        ..
    } = value
    else {
        return None;
    };
    match (&**lhs, &**rhs) {
        (Expr::Ident(name, _), Expr::IntLit(step, _)) if name == variable && *step > 0 => {
            Some(i128::from(*step))
        }
        _ => None,
    }
}

impl FunctionAnalysis<'_> {
    fn is_int(&self, expr: &Expr) -> bool {
        matches!(self.expr_types.get(&span_key(expr.span())), Some(Type::Int))
    }

    fn quietly<Output>(&mut self, work: impl FnOnce(&mut Self) -> Output) -> Output {
        let was_recording = std::mem::replace(&mut self.recording, false);
        let output = work(self);
        self.recording = was_recording;
        output
    }

    fn block(&mut self, block: &Block, entry: State) -> Option<State> {
        let mut state = entry;
        for statement in &block.stmts {
            state = self.statement(statement, state)?;
        }
        Some(state)
    }

    fn statement(&mut self, statement: &Stmt, mut state: State) -> Option<State> {
        match statement {
            Stmt::Expr(expr) => {
                self.eval(expr, &state);
                Some(state)
            }
            Stmt::Let {
                name, ty, value, ..
            } => {
                let interval = self.eval(value, &state);
                let binding_is_int = match ty {
                    Some(annotation) => matches!(annotation, AstType::Int),
                    None => self.is_int(value),
                };
                if binding_is_int {
                    state.insert(name.clone(), interval);
                } else {
                    state.remove(name);
                }
                Some(state)
            }
            Stmt::Assign {
                target,
                value,
                span,
                ..
            } => {
                let interval = self.eval(value, &state);
                self.collect_accumulator_increment(target, value, span_key(span), &state);
                if self.is_int(value) {
                    state.insert(target.clone(), interval);
                } else {
                    state.remove(target);
                }
                Some(state)
            }
            Stmt::If { cond, body, .. } => {
                self.eval(cond, &state);
                let taken = self
                    .refine(&state, cond, true)
                    .and_then(|refined| self.block(body, refined));
                let skipped = self.refine(&state, cond, false);
                join_paths(taken, skipped)
            }
            Stmt::Match {
                scrutinee,
                arms,
                else_arm,
                ..
            } => {
                self.eval(scrutinee, &state);
                let mut result = if else_arm.is_none() {
                    Some(state.clone())
                } else {
                    None
                };
                for arm in arms {
                    if let MatchPatternKind::Value(pattern) = &arm.pattern.kind {
                        self.eval(pattern, &state);
                    }
                    let arm_result = self.block(&arm.body, state.clone());
                    result = join_paths(result, arm_result);
                }
                if let Some(else_body) = else_arm {
                    let else_result = self.block(else_body, state.clone());
                    result = join_paths(result, else_result);
                }
                result
            }
            Stmt::While { cond, body, span } => {
                let kind = LoopKind::While { condition: cond };
                self.record_trip_bound(span, &kind, body, &state);
                self.run_loop(&kind, body, state)
            }
            Stmt::For {
                var,
                iter,
                body,
                span,
                ..
            } => {
                let kind = self.counted_loop_kind(var, iter, &state);
                self.record_trip_bound(span, &kind, body, &state);
                self.run_loop(&kind, body, state)
            }
            Stmt::Return { value, .. } => {
                if let Some(returned) = value {
                    self.eval(returned, &state);
                }
                None
            }
            Stmt::FieldAssign { target, value, .. } => {
                self.eval(target, &state);
                self.eval(value, &state);
                Some(state)
            }
            Stmt::IndexAssign {
                receiver,
                index,
                value,
                ..
            } => {
                self.eval(receiver, &state);
                self.eval(index, &state);
                self.eval(value, &state);
                Some(state)
            }
        }
    }

    fn record_trip_bound(
        &mut self,
        loop_span: &SourceSpan,
        kind: &LoopKind<'_>,
        body: &Block,
        entry: &State,
    ) {
        if !self.recording {
            return;
        }
        if let Some(bound) = self.trip_bound(kind, body, entry) {
            self.trip_bounds.insert(span_key(loop_span), bound.trips);
        }
    }

    fn counted_loop_kind<'tree>(
        &mut self,
        variable: &'tree str,
        iterable: &'tree Expr,
        state: &State,
    ) -> LoopKind<'tree> {
        let range_arguments = match iterable {
            Expr::Call(call)
                if matches!(&call.callee, Expr::Ident(name, _) if name == "range")
                    && (1..=2).contains(&call.args.len())
                    && call.args.iter().all(|argument| self.is_int(argument)) =>
            {
                Some(&call.args)
            }
            _ => None,
        };
        let Some(arguments) = range_arguments else {
            self.eval(iterable, state);
            return LoopKind::Counted {
                variable,
                variable_range: None,
                trip_bound: None,
            };
        };
        let intervals: Vec<Interval> = arguments
            .iter()
            .map(|argument| self.eval(argument, state))
            .collect();
        let (start, end) = match intervals.as_slice() {
            [end] => (Interval::point(0), *end),
            [start, end] => (*start, *end),
            _ => (Interval::FULL, Interval::FULL),
        };
        let last = (end.high - 1).max(start.low);
        let trips = (end.high - start.low).max(0);
        LoopKind::Counted {
            variable,
            variable_range: Interval {
                low: start.low,
                high: last,
            }
            .meet(Interval::FULL),
            trip_bound: u128::try_from(trips).ok().map(|trips| TripBound {
                trips,
                limit_is_known_exactly: end.as_constant().is_some(),
            }),
        }
    }

    fn enter_loop_body(&mut self, kind: &LoopKind<'_>, head: &State) -> Option<State> {
        match kind {
            LoopKind::While { condition } => {
                self.eval(condition, head);
                self.refine(head, condition, true)
            }
            LoopKind::Counted {
                variable,
                variable_range,
                ..
            } => {
                let mut inside = head.clone();
                match variable_range {
                    Some(range) => {
                        inside.insert((*variable).to_string(), *range);
                    }
                    None => {
                        inside.remove(*variable);
                    }
                }
                Some(inside)
            }
        }
    }

    fn exit_loop(&mut self, kind: &LoopKind<'_>, head: &State) -> Option<State> {
        match kind {
            LoopKind::While { condition } => self.refine(head, condition, false),
            LoopKind::Counted { .. } => Some(head.clone()),
        }
    }

    fn body_result(&mut self, kind: &LoopKind<'_>, body: &Block, head: &State) -> Option<State> {
        let inside = self.enter_loop_body(kind, head)?;
        self.block(body, inside)
    }

    fn run_loop(&mut self, kind: &LoopKind<'_>, body: &Block, entry: State) -> Option<State> {
        let mut assignments = Vec::new();
        collect_assignments(body, false, &mut assignments);
        let written: HashSet<&str> = assignments.iter().map(|site| site.target).collect();
        let depth_at_entry = self.loop_depth;
        self.loop_depth += 1;
        let (body_head, exit_head) = if depth_at_entry >= MAX_LOOP_DEPTH {
            let head = Self::without_names(&entry, &written);
            (head.clone(), head)
        } else {
            let invariant = self.loop_invariant(kind, body, &entry, &written);
            self.apply_accumulator_bounds(kind, body, invariant, &entry)
        };
        let recorded_body = self.body_result(kind, body, &body_head);
        drop(recorded_body);
        if let LoopKind::While { condition } = kind {
            self.eval(condition, &exit_head);
        }
        self.loop_depth = depth_at_entry;
        self.exit_loop(kind, &exit_head)
    }

    fn without_names(state: &State, names: &HashSet<&str>) -> State {
        state
            .iter()
            .filter(|(name, _)| !names.contains(name.as_str()))
            .map(|(name, interval)| (name.clone(), *interval))
            .collect()
    }

    fn loop_invariant(
        &mut self,
        kind: &LoopKind<'_>,
        body: &Block,
        entry: &State,
        written: &HashSet<&str>,
    ) -> State {
        let mut head = entry.clone();
        let mut is_stable = false;
        for _ in 0..MAX_WIDENING_PASSES {
            let after_body = self.quietly(|analysis| analysis.body_result(kind, body, &head));
            let reached = join_paths(Some(entry.clone()), after_body).unwrap_or_default();
            let widened = widen_state(&head, &reached);
            if widened == head {
                is_stable = true;
                break;
            }
            head = widened;
        }
        if !is_stable {
            return Self::without_names(entry, written);
        }
        let after_body = self.quietly(|analysis| analysis.body_result(kind, body, &head));
        let reached = join_paths(Some(entry.clone()), after_body).unwrap_or_default();
        narrow_state(&head, &reached)
    }

    fn trip_bound(
        &mut self,
        kind: &LoopKind<'_>,
        body: &Block,
        entry: &State,
    ) -> Option<TripBound> {
        let condition = match kind {
            LoopKind::Counted { trip_bound, .. } => {
                return trip_bound.as_ref().map(|bound| TripBound {
                    trips: bound.trips,
                    limit_is_known_exactly: bound.limit_is_known_exactly,
                })
            }
            LoopKind::While { condition } => *condition,
        };
        let mut assignments = Vec::new();
        collect_assignments(body, false, &mut assignments);
        let mut conjuncts = Vec::new();
        flatten_conjuncts(condition, &mut conjuncts);
        conjuncts
            .into_iter()
            .filter_map(|conjunct| {
                let bound = as_upper_bound(conjunct)?;
                let own_writes: Vec<&AssignmentSite> = assignments
                    .iter()
                    .filter(|site| site.target == bound.variable)
                    .collect();
                let [only_write] = own_writes.as_slice() else {
                    return None;
                };
                let is_top_level = body
                    .stmts
                    .iter()
                    .any(|statement| std::ptr::eq(statement, only_write.statement));
                let step = constant_step(only_write.statement, bound.variable)?;
                let limit_is_invariant = assignments
                    .iter()
                    .all(|site| !mentions_name(bound.limit, site.target));
                if !is_top_level || !limit_is_invariant || !self.is_int(bound.limit) {
                    return None;
                }
                let start = entry.get(bound.variable)?;
                let limit = self.quietly(|analysis| analysis.eval(bound.limit, entry));
                let largest_value = if bound.inclusive {
                    limit.high
                } else {
                    limit.high - 1
                };
                if largest_value < start.low {
                    return Some(TripBound {
                        trips: 0,
                        limit_is_known_exactly: limit.as_constant().is_some(),
                    });
                }
                let trips = u128::try_from((largest_value - start.low) / step + 1).ok()?;
                Some(TripBound {
                    trips,
                    limit_is_known_exactly: limit.as_constant().is_some(),
                })
            })
            .min_by_key(|bound| bound.trips)
    }

    fn apply_accumulator_bounds(
        &mut self,
        kind: &LoopKind<'_>,
        body: &Block,
        head: State,
        entry: &State,
    ) -> (State, State) {
        let sites_by_target = accumulator_sites(body);
        if sites_by_target.is_empty() {
            return (head.clone(), head);
        }
        let Some(trip_bound) = self.trip_bound(kind, body, entry) else {
            return (head.clone(), head);
        };
        let is_allowed = match self.bound_mode {
            BoundMode::Off => false,
            BoundMode::KnownLimitOnly => trip_bound.limit_is_known_exactly,
            BoundMode::Every => true,
        };
        if !is_allowed {
            return (head.clone(), head);
        }
        let trips = trip_bound.trips;
        let mut body_head = head.clone();
        let mut exit_head = head.clone();
        let outer_collection = self.collecting.replace(IncrementCollection {
            targets: sites_by_target
                .keys()
                .map(|target| (*target).to_string())
                .collect(),
            increments: HashMap::new(),
        });
        let _ = self.quietly(|analysis| analysis.body_result(kind, body, &head));
        let increments = self
            .collecting
            .take()
            .map(|collection| collection.increments)
            .unwrap_or_default();
        self.collecting = outer_collection;
        let trips = i128::try_from(trips).unwrap_or(i128::MAX);
        for (target, sites) in &sites_by_target {
            let Some(at_entry) = entry.get(*target) else {
                continue;
            };
            let per_turn = sites.iter().fold(Interval::point(0), |total, site| {
                let site_increment = increments.get(site).copied().unwrap_or(Interval::point(0));
                total.add(Interval {
                    low: site_increment.low.min(0),
                    high: site_increment.high.max(0),
                })
            });
            let bound_after = |completed_turns: i128| {
                Interval {
                    low: at_entry
                        .low
                        .saturating_add(completed_turns.saturating_mul(per_turn.low)),
                    high: at_entry
                        .high
                        .saturating_add(completed_turns.saturating_mul(per_turn.high)),
                }
                .clamped_to_int()
            };
            for (state, completed_turns) in [
                (&mut body_head, trips.saturating_sub(1)),
                (&mut exit_head, trips),
            ] {
                let bound = bound_after(completed_turns);
                let tightened = match state.get(*target) {
                    Some(current) => current.meet(bound).unwrap_or(*current),
                    None => bound,
                };
                state.insert((*target).to_string(), tightened);
            }
        }
        (body_head, exit_head)
    }

    fn collect_accumulator_increment(
        &mut self,
        target: &str,
        value: &Expr,
        statement_key: SpanKey,
        state: &State,
    ) {
        let is_collected = self
            .collecting
            .as_ref()
            .is_some_and(|collection| collection.targets.contains(target));
        if !is_collected {
            return;
        }
        let mut terms = Vec::new();
        if !accumulator_spine(value, target, &mut terms) {
            return;
        }
        let mut increment = Interval::point(0);
        for term in &terms {
            let term_range = self.eval(term.term, state);
            increment = if term.is_subtracted {
                increment.subtract(term_range)
            } else {
                increment.add(term_range)
            };
        }
        if let Some(collection) = self.collecting.as_mut() {
            collection.increments.insert(statement_key, increment);
        }
    }

    fn eval(&mut self, expr: &Expr, state: &State) -> Interval {
        match expr {
            Expr::IntLit(value, _) => Interval::point(i128::from(*value)),
            Expr::Ident(name, _) => {
                if self.is_int(expr) {
                    state.get(name).copied().unwrap_or(Interval::FULL)
                } else {
                    Interval::FULL
                }
            }
            Expr::BinOp { op, lhs, rhs, span } => self.eval_binary(expr, op, lhs, rhs, span, state),
            Expr::UnaryOp { op, operand, .. } => {
                let inner = self.eval(operand, state);
                if matches!(op, UnaryOpKind::Neg) && self.is_int(expr) {
                    inner.negate()
                } else {
                    Interval::FULL
                }
            }
            Expr::Wait(inner, _) => self.eval(inner, state),
            other => {
                let mut children = Vec::new();
                visit_children(other, &mut |child| children.push(child));
                for child in children {
                    self.eval(child, state);
                }
                Interval::FULL
            }
        }
    }

    fn eval_binary(
        &mut self,
        expr: &Expr,
        op: &BinOpKind,
        lhs: &Expr,
        rhs: &Expr,
        span: &SourceSpan,
        state: &State,
    ) -> Interval {
        if matches!(op, BinOpKind::And | BinOpKind::Or) {
            self.eval(lhs, state);
            let lhs_truth = matches!(op, BinOpKind::And);
            if let Some(refined) = self.refine(state, lhs, lhs_truth) {
                self.eval(rhs, &refined);
            }
            return Interval::FULL;
        }
        let left = self.eval(lhs, state);
        let right = self.eval(rhs, state);
        let is_int_arithmetic = self.is_int(expr) && self.is_int(lhs) && self.is_int(rhs);
        if !is_int_arithmetic {
            return Interval::FULL;
        }
        let exact = match op {
            BinOpKind::Add => left.add(right),
            BinOpKind::Sub => left.subtract(right),
            BinOpKind::Mul => left.multiply(right),
            BinOpKind::Div => {
                return right
                    .as_constant()
                    .map_or(Interval::FULL, |divisor| left.divide_by_constant(divisor));
            }
            BinOpKind::Rem => {
                return right.as_constant().map_or(Interval::FULL, |divisor| {
                    left.remainder_by_constant(divisor)
                });
            }
            _ => return Interval::FULL,
        };
        if exact.fits_int() {
            if self.recording {
                self.proven.insert(span_key(span));
            }
            exact
        } else {
            if self.recording {
                self.refuted.insert(span_key(span));
            }
            exact.clamped_to_int()
        }
    }

    fn refine(&mut self, state: &State, condition: &Expr, truth: bool) -> Option<State> {
        match condition {
            Expr::UnaryOp {
                op: UnaryOpKind::Not,
                operand,
                ..
            } => self.refine(state, operand, !truth),
            Expr::BinOp {
                op: BinOpKind::And,
                lhs,
                rhs,
                ..
            } if truth => {
                let after_left = self.refine(state, lhs, true)?;
                self.refine(&after_left, rhs, true)
            }
            Expr::BinOp {
                op: BinOpKind::Or,
                lhs,
                rhs,
                ..
            } if !truth => {
                let after_left = self.refine(state, lhs, false)?;
                self.refine(&after_left, rhs, false)
            }
            Expr::BinOp { op, lhs, rhs, .. } => self.refine_comparison(state, op, lhs, rhs, truth),
            _ => Some(state.clone()),
        }
    }

    fn refine_comparison(
        &mut self,
        state: &State,
        op: &BinOpKind,
        lhs: &Expr,
        rhs: &Expr,
        truth: bool,
    ) -> Option<State> {
        if !(self.is_int(lhs) && self.is_int(rhs)) {
            return Some(state.clone());
        }
        let effective = match (op, truth) {
            (BinOpKind::Lt, true) | (BinOpKind::GtEq, false) => BinOpKind::Lt,
            (BinOpKind::LtEq, true) | (BinOpKind::Gt, false) => BinOpKind::LtEq,
            (BinOpKind::Gt, true) | (BinOpKind::LtEq, false) => BinOpKind::Gt,
            (BinOpKind::GtEq, true) | (BinOpKind::Lt, false) => BinOpKind::GtEq,
            (BinOpKind::EqEq, true) | (BinOpKind::NotEq, false) => BinOpKind::EqEq,
            _ => return Some(state.clone()),
        };
        let left = self.quietly(|analysis| analysis.eval(lhs, state));
        let right = self.quietly(|analysis| analysis.eval(rhs, state));
        let mut refined = state.clone();
        if let Expr::Ident(name, _) = lhs {
            let allowed = match effective {
                BinOpKind::Lt => Interval {
                    low: INT_LOW,
                    high: right.high - 1,
                },
                BinOpKind::LtEq => Interval {
                    low: INT_LOW,
                    high: right.high,
                },
                BinOpKind::Gt => Interval {
                    low: right.low + 1,
                    high: INT_HIGH,
                },
                BinOpKind::GtEq => Interval {
                    low: right.low,
                    high: INT_HIGH,
                },
                _ => right,
            };
            let narrowed = left.meet(allowed)?;
            refined.insert(name.clone(), narrowed);
        }
        if let Expr::Ident(name, _) = rhs {
            let allowed = match effective {
                BinOpKind::Lt => Interval {
                    low: left.low + 1,
                    high: INT_HIGH,
                },
                BinOpKind::LtEq => Interval {
                    low: left.low,
                    high: INT_HIGH,
                },
                BinOpKind::Gt => Interval {
                    low: INT_LOW,
                    high: left.high - 1,
                },
                BinOpKind::GtEq => Interval {
                    low: INT_LOW,
                    high: left.high,
                },
                _ => left,
            };
            let narrowed = right.meet(allowed)?;
            refined.insert(name.clone(), narrowed);
        }
        Some(refined)
    }
}
