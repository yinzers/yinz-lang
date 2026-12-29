use std::{collections::HashMap, sync::OnceLock};

use super::{node::NodeKind, pass::LintPass, passes::builtin_passes};

pub struct Dispatch {
    passes: Vec<Box<dyn LintPass>>,
    by_kind: HashMap<NodeKind, Vec<usize>>,
}

impl Dispatch {
    pub fn new(passes: Vec<Box<dyn LintPass>>) -> Self {
        let mut by_kind: HashMap<NodeKind, Vec<usize>> = HashMap::new();
        for (pass_index, pass) in passes.iter().enumerate() {
            for kind in pass.interested_in() {
                by_kind.entry(*kind).or_default().push(pass_index);
            }
        }
        Self { passes, by_kind }
    }

    pub fn passes(&self) -> &[Box<dyn LintPass>] {
        &self.passes
    }

    pub(super) fn passes_for(&self, kind: NodeKind) -> impl Iterator<Item = &dyn LintPass> {
        self.by_kind
            .get(&kind)
            .into_iter()
            .flatten()
            .map(|pass_index| self.passes[*pass_index].as_ref())
    }
}

pub fn builtin_dispatch() -> &'static Dispatch {
    static BUILTIN: OnceLock<Dispatch> = OnceLock::new();
    BUILTIN.get_or_init(|| Dispatch::new(builtin_passes()))
}
