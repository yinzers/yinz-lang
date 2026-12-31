use std::collections::HashMap;

use ynz_ast::nodes::Expr;

use crate::types::Type;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerReturn {
    HandOver,
    CopyAtReturn,
    MoveOut,
    Refuse,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HolderAfterReturn {
    OutlivesTheCall,
    DiesWithTheCall,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReturnedSource {
    Fresh,
    OwnedLocalAtLastUse,
    Held(Vec<HolderAfterReturn>),
    CellOfDyingOwner,
    PieceOfTemporary,
    Untraceable,
}

pub fn element_taken_from<'e>(
    value: &'e Expr,
    type_of: &dyn Fn(&Expr) -> Option<Type>,
) -> Option<&'e Expr> {
    one_cell_receiver(value, type_of, false)
}

fn one_cell_receiver<'e>(
    value: &'e Expr,
    type_of: &dyn Fn(&Expr) -> Option<Type>,
    include_fixed_lists: bool,
) -> Option<&'e Expr> {
    let (receiver, reads_one_array_cell, reads_one_map_cell) = match value {
        Expr::MethodCall {
            receiver, method, ..
        } => (
            receiver.as_ref(),
            crate::non_owned_reads::ELEMENT_READ_METHODS.contains(&method.as_str()),
            method == "get",
        ),
        Expr::IndexAccess { receiver, .. } => (receiver.as_ref(), true, true),
        _ => return None,
    };
    let takes_one_cell = match type_of(receiver)? {
        Type::BuiltinArray { .. } => reads_one_array_cell,
        Type::BuiltinFixed { .. } => include_fixed_lists && reads_one_array_cell,
        Type::BuiltinMap { .. } => reads_one_map_cell,
        _ => false,
    };
    takes_one_cell.then_some(receiver)
}

pub fn reads_one_list_position(value: &Expr, type_of: &dyn Fn(&Expr) -> Option<Type>) -> bool {
    let receiver = match value {
        Expr::MethodCall {
            receiver, method, ..
        } if crate::non_owned_reads::ELEMENT_READ_METHODS.contains(&method.as_str()) => receiver,
        Expr::IndexAccess { receiver, .. } => receiver,
        _ => return false,
    };
    matches!(
        type_of(receiver),
        Some(Type::BuiltinArray { .. } | Type::BuiltinFixed { .. })
    )
}

pub fn is_text_element_read(value: &Expr, type_of: &dyn Fn(&Expr) -> Option<Type>) -> bool {
    one_cell_receiver(value, type_of, true).is_some()
        && match type_of(value) {
            Some(Type::Maybe { inner }) => {
                crate::owned_copy::maybe_payload(&inner) == crate::owned_copy::MaybePayload::String
            }
            Some(Type::String) => true,
            _ => false,
        }
}

pub fn returned_container_verdict(source: &ReturnedSource) -> ContainerReturn {
    match source {
        ReturnedSource::Fresh | ReturnedSource::OwnedLocalAtLastUse => ContainerReturn::HandOver,
        ReturnedSource::CellOfDyingOwner => ContainerReturn::MoveOut,
        ReturnedSource::Held(holders)
            if !holders.is_empty()
                && holders
                    .iter()
                    .all(|holder| *holder == HolderAfterReturn::OutlivesTheCall) =>
        {
            ContainerReturn::CopyAtReturn
        }
        ReturnedSource::Held(_)
        | ReturnedSource::PieceOfTemporary
        | ReturnedSource::Untraceable => ContainerReturn::Refuse,
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReturnedContainers {
    verdicts: HashMap<(usize, usize), ContainerReturn>,
    owners_taken_out_of: HashMap<(usize, usize), String>,
}

impl ReturnedContainers {
    pub fn insert(&mut self, start: usize, end: usize, verdict: ContainerReturn) {
        self.verdicts.insert((start, end), verdict);
    }
    pub fn insert_move_out(&mut self, start: usize, end: usize, owner: String) {
        self.verdicts.insert((start, end), ContainerReturn::MoveOut);
        self.owners_taken_out_of.insert((start, end), owner);
    }
    pub fn owners_taken_out_of(&self) -> impl Iterator<Item = (usize, usize, &str)> {
        self.owners_taken_out_of
            .iter()
            .map(|(&(start, end), owner)| (start, end, owner.as_str()))
    }
    pub fn verdict_of(&self, start: usize, end: usize) -> Option<ContainerReturn> {
        self.verdicts.get(&(start, end)).copied()
    }
    pub fn len(&self) -> usize {
        self.verdicts.len()
    }
    pub fn is_empty(&self) -> bool {
        self.verdicts.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HolderAfterReturn::{DiesWithTheCall, OutlivesTheCall};

    #[test]
    fn the_verdict_follows_who_keeps_the_container_past_the_call() {
        let rows: Vec<(&str, ReturnedSource, ContainerReturn)> = vec![
            (
                "fresh value",
                ReturnedSource::Fresh,
                ContainerReturn::HandOver,
            ),
            (
                "owned local at its last use",
                ReturnedSource::OwnedLocalAtLastUse,
                ContainerReturn::HandOver,
            ),
            (
                "piece of a share parameter",
                ReturnedSource::Held(vec![OutlivesTheCall]),
                ContainerReturn::CopyAtReturn,
            ),
            (
                "piece of two parameters",
                ReturnedSource::Held(vec![OutlivesTheCall, OutlivesTheCall]),
                ContainerReturn::CopyAtReturn,
            ),
            (
                "element of an owner that dies with the call",
                ReturnedSource::CellOfDyingOwner,
                ContainerReturn::MoveOut,
            ),
            (
                "piece of a dying local",
                ReturnedSource::Held(vec![DiesWithTheCall]),
                ContainerReturn::Refuse,
            ),
            (
                "piece of a parameter and of a dying local",
                ReturnedSource::Held(vec![OutlivesTheCall, DiesWithTheCall]),
                ContainerReturn::Refuse,
            ),
            (
                "held by nobody named",
                ReturnedSource::Held(Vec::new()),
                ContainerReturn::Refuse,
            ),
            (
                "piece of a temporary",
                ReturnedSource::PieceOfTemporary,
                ContainerReturn::Refuse,
            ),
            (
                "untraceable value",
                ReturnedSource::Untraceable,
                ContainerReturn::Refuse,
            ),
        ];
        for (name, source, expected) in rows {
            assert_eq!(returned_container_verdict(&source), expected, "{name}");
        }
    }

    #[test]
    fn the_record_answers_by_the_returned_expressions_span() {
        let mut record = ReturnedContainers::default();
        record.insert(10, 20, ContainerReturn::CopyAtReturn);
        assert_eq!(
            record.verdict_of(10, 20),
            Some(ContainerReturn::CopyAtReturn)
        );
        assert_eq!(record.verdict_of(10, 21), None);
        assert_eq!(record.len(), 1);
    }

    #[test]
    fn a_move_out_remembers_the_owner_it_was_taken_out_of() {
        let mut record = ReturnedContainers::default();
        record.insert_move_out(10, 20, "rows".to_string());
        assert_eq!(record.verdict_of(10, 20), Some(ContainerReturn::MoveOut));
        assert_eq!(
            record.owners_taken_out_of().collect::<Vec<_>>(),
            vec![(10, 20, "rows")]
        );
    }
}
