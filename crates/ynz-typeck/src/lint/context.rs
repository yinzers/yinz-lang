use std::{
    any::{Any, TypeId},
    cell::Cell,
    cell::RefCell,
    collections::HashMap,
    collections::HashSet,
};

use ynz_diagnostics::{Diagnostic, DiagnosticKind, SourceSpan};

use super::references::ReferenceIndex;
use crate::{
    effective_ownership::EffectiveOwnershipReport, inlay_hint_passes::PromotionHint,
    int_ranges::IntRangeFacts, return_paths::CoveringMatches, soa::LayoutDecisions,
};

pub struct LintAnalyses<'a> {
    pub effective_ownership: &'a EffectiveOwnershipReport,
    pub suspends_set: &'a HashSet<String>,
    pub non_suspending_functions: &'a HashSet<String>,
    pub covering_matches: &'a CoveringMatches,
    pub let_to_const_hints: &'a [PromotionHint],
    pub functions_pausing_with_auto_parallel: &'a HashSet<String>,
    pub layout: &'a LayoutDecisions,
    pub int_ranges: &'a IntRangeFacts,
    pub references: &'a ReferenceIndex,
    pub referenced_names: &'a HashSet<String>,
    pub contract_methods: &'a HashMap<String, Vec<String>>,
    pub expr_types: &'a HashMap<(usize, usize), crate::types::Type>,
}

pub struct LintContext<'a> {
    analyses: LintAnalyses<'a>,
    source_text: &'a str,
    reported: RefCell<Vec<Diagnostic>>,
    current_function: Cell<Option<&'a str>>,
    block_depth: Cell<u32>,
    file_state: RefCell<HashMap<TypeId, Box<dyn Any>>>,
}

impl<'a> LintContext<'a> {
    pub(super) fn new(analyses: LintAnalyses<'a>, source_text: &'a str) -> Self {
        Self {
            analyses,
            source_text,
            reported: RefCell::new(Vec::new()),
            current_function: Cell::new(None),
            block_depth: Cell::new(0),
            file_state: RefCell::new(HashMap::new()),
        }
    }

    pub fn analyses(&self) -> &LintAnalyses<'a> {
        &self.analyses
    }

    pub fn source_text(&self, span: &SourceSpan) -> Option<&'a str> {
        self.source_text.get(span.start..span.end)
    }

    pub fn full_source_text(&self) -> &'a str {
        self.source_text
    }

    pub fn current_function(&self) -> Option<&'a str> {
        self.current_function.get()
    }

    pub fn block_depth(&self) -> u32 {
        self.block_depth.get()
    }

    pub fn with_file_state<State: Default + 'static, Output>(
        &self,
        use_state: impl FnOnce(&mut State) -> Output,
    ) -> Output {
        let mut all_states = self.file_state.borrow_mut();
        let state = all_states
            .entry(TypeId::of::<State>())
            .or_insert_with(|| Box::new(State::default()))
            .downcast_mut::<State>()
            .expect("file state is stored under the TypeId of its own type");
        use_state(state)
    }

    pub fn report(&self, rule: &str, span: &SourceSpan, vars: &HashMap<&str, &str>) {
        let diagnostic = super::report::rule_diagnostic(rule, span, vars);
        self.reported.borrow_mut().push(diagnostic);
    }

    pub fn report_as(
        &self,
        rule: &str,
        span: &SourceSpan,
        vars: &HashMap<&str, &str>,
        kind: DiagnosticKind,
    ) {
        let diagnostic = super::report::rule_diagnostic(rule, span, vars).with_kind(kind);
        self.reported.borrow_mut().push(diagnostic);
    }

    pub(super) fn enter_function(&self, name: &'a str) {
        self.current_function.set(Some(name));
    }

    pub(super) fn leave_function(&self) {
        self.current_function.set(None);
    }

    pub(super) fn enter_block(&self) {
        self.block_depth.set(self.block_depth.get() + 1);
    }

    pub(super) fn leave_block(&self) {
        self.block_depth.set(self.block_depth.get() - 1);
    }

    pub(super) fn into_diagnostics(self) -> Vec<Diagnostic> {
        self.reported.into_inner()
    }
}
