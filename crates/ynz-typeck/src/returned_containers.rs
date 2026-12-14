use std::collections::HashMap;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContainerReturn {
    HandOver,
    CopyAtReturn,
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
    PieceOfTemporary,
    Untraceable,
}
pub fn returned_container_verdict(source: &ReturnedSource) -> ContainerReturn {
    match source {
        ReturnedSource::Fresh | ReturnedSource::OwnedLocalAtLastUse => ContainerReturn::HandOver,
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
}

impl ReturnedContainers {
    pub fn insert(&mut self, start: usize, end: usize, verdict: ContainerReturn) {
        self.verdicts.insert((start, end), verdict);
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
        // bug: a returned container that leaks, dangles or is copied for nothing | tier: High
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
        // bug: a verdict read for the wrong return | tier: Medium
        let mut record = ReturnedContainers::default();
        record.insert(10, 20, ContainerReturn::CopyAtReturn);
        assert_eq!(
            record.verdict_of(10, 20),
            Some(ContainerReturn::CopyAtReturn)
        );
        assert_eq!(record.verdict_of(10, 21), None);
        assert_eq!(record.len(), 1);
    }
}
