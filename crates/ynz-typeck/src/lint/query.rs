use std::sync::Arc;

use ynz_diagnostics::Diagnostic;
use ynz_parser::{parse_query, SourceFile, SourceFileRegistry};

use super::{
    context::{LintAnalyses, LintContext},
    dispatch::builtin_dispatch,
    references::ReferenceIndex,
    walker::walk_module,
};
use crate::queries::{
    check_query, cpu_promotion_query, int_range_query, layout_decisions_query, soa_layout_lints,
};

#[salsa::tracked(lru = 64)]
pub fn lint_query(db: &dyn SourceFileRegistry, source: SourceFile) -> Arc<Vec<Diagnostic>> {
    let check = check_query(db, source);
    if check.diagnostics.has_errors() {
        return Arc::new(Vec::new());
    }
    let parse = parse_query(db, source);
    let layout = layout_decisions_query(db, source);
    let int_ranges = int_range_query(db, source);
    let promotion = cpu_promotion_query(db, source);
    let source_text = source.text(db);

    let mut diagnostics = soa_layout_lints(db, source);

    let references = ReferenceIndex::build(&parse.module);
    let analyses = LintAnalyses {
        effective_ownership: &check.effective_ownership,
        suspends_set: &check.suspends_set,
        functions_pausing_with_auto_parallel: promotion.hosts.pausing_when_auto_parallel_is_on(),
        layout: &layout,
        int_ranges: &int_ranges,
        references: &references,
        referenced_names: &check.referenced_names,
        contract_methods: &check.contract_methods,
        expr_types: &check.typed_module.expr_types,
    };
    let ctx = LintContext::new(analyses, source_text.as_str());
    walk_module(&parse.module, builtin_dispatch(), &ctx);
    diagnostics.extend(ctx.into_diagnostics());
    Arc::new(diagnostics)
}
