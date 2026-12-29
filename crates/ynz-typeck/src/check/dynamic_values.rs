use ynz_ast::nodes::{Expr, Type as AstType};
use ynz_diagnostics::SourceSpan;

use super::Checker;
use crate::dynamic_use::{
    dynamic_annotation_diagnostics, dynamic_not_followed_diagnostic, shape_widens_to_dynamic,
    DynamicPlace, DynamicWidening,
};
use crate::types::Type;

impl<'b> Checker<'b> {
    pub(super) fn check_dynamic_annotation(&mut self, annotation: &AstType, place: DynamicPlace) {
        let found = dynamic_annotation_diagnostics(annotation, place, self.shape_table);
        for diagnostic in found {
            self.diags.push(diagnostic);
        }
    }

    pub(super) fn accept_dynamic_widening(
        &mut self,
        value: &Expr,
        expected: &Type,
        actual: &Type,
    ) -> bool {
        if !shape_widens_to_dynamic(self.shape_table, expected, actual) {
            return false;
        }
        let (Type::Dynamic { contract }, Type::Shape { name }) = (expected, actual) else {
            return false;
        };
        let span = value.span();
        self.dynamic_widenings.insert(
            (span.start, span.end),
            DynamicWidening {
                shape: name.clone(),
                contract: contract.clone(),
            },
        );
        true
    }

    pub(super) fn dynamic_contract_of(&self, value: &Expr) -> Option<String> {
        let span = value.span();
        match self.expr_types.get(&(span.start, span.end)) {
            Some(Type::Dynamic { contract }) => Some(contract.clone()),
            _ => None,
        }
    }

    pub(super) fn report_shape_not_dynamic(
        &mut self,
        span: &SourceSpan,
        expected: &Type,
        actual: &Type,
        what_is_stored: &str,
    ) -> bool {
        let (Type::Dynamic { contract }, Type::Shape { name }) = (expected, actual) else {
            return false;
        };
        self.diags.push(dynamic_not_followed_diagnostic(
            span,
            name,
            contract,
            what_is_stored,
        ));
        true
    }
}
