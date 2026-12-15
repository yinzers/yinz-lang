use ynz_ast::nodes::Stmt;

use super::{expr_refs_ident, ident_read_in_stmt};

pub(super) struct DerivedName {
    pub name: String,
    pub declared_at: usize,
}

pub(super) struct MoveInExtent {
    pub window_end: usize,
    pub derived: Vec<DerivedName>,
}

pub(super) fn move_in_extent(
    stmts: &[Stmt],
    name: &str,
    first: usize,
    last: usize,
) -> MoveInExtent {
    let mut derived: Vec<DerivedName> = Vec::new();
    loop {
        let reads_a_tracked_name = |stmt: &Stmt| {
            ident_read_in_stmt(stmt, name)
                || derived
                    .iter()
                    .any(|alias| ident_read_in_stmt(stmt, &alias.name))
        };
        let window_end = (last..stmts.len())
            .rev()
            .find(|index| reads_a_tracked_name(&stmts[*index]))
            .unwrap_or(last);
        let newly_derived: Vec<DerivedName> = stmts[first..=window_end]
            .iter()
            .enumerate()
            .filter_map(|(offset, stmt)| match stmt {
                Stmt::Let {
                    name: declared,
                    value,
                    ..
                } if declared != name
                    && !derived.iter().any(|alias| &alias.name == declared)
                    && (expr_refs_ident(value, name)
                        || derived
                            .iter()
                            .any(|alias| expr_refs_ident(value, &alias.name))) =>
                {
                    Some(DerivedName {
                        name: declared.clone(),
                        declared_at: first + offset,
                    })
                }
                _ => None,
            })
            .collect();
        if newly_derived.is_empty() {
            return MoveInExtent {
                window_end,
                derived,
            };
        }
        derived.extend(newly_derived);
    }
}
