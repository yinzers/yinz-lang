use std::collections::HashMap;

use ynz_diagnostics::DiagnosticKind;

use crate::lint::{
    context::LintContext,
    node::{LintNode, NodeKind},
    pass::LintPass,
};

const UNUSED_IMPORTS: &str = "unused-imports";

pub(super) struct UnusedImports;

impl LintPass for UnusedImports {
    fn rule(&self) -> &'static str {
        UNUSED_IMPORTS
    }

    fn interested_in(&self) -> &'static [NodeKind] {
        &[NodeKind::Import]
    }

    fn visit(&self, context: &LintContext, node: &LintNode) {
        let LintNode::Import(import) = node else {
            return;
        };
        for imported in &import.names {
            if context
                .analyses()
                .referenced_names
                .contains(imported.local_name)
            {
                continue;
            }
            let vars = HashMap::from([("name", imported.local_name)]);
            let kind = DiagnosticKind::UnusedImport {
                name: imported.local_name.to_string(),
            };
            context.report_as(UNUSED_IMPORTS, imported.local_name_span, &vars, kind);
        }
    }
}
