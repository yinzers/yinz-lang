use std::collections::{BTreeSet, HashMap, HashSet};

use ynz_ast::nodes::{BinOpKind, Block, Expr, MatchArm, Stmt, UnaryOpKind};
use ynz_diagnostics::SourceSpan;

use crate::binding_names::DeclKey;
use crate::return_paths::{analyze_return_paths, CoveringMatches};
use crate::types::Type;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VariantFact {
    OneOf(BTreeSet<String>),
    NoneOf(BTreeSet<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Held {
    #[default]
    Declared,
    Variant {
        name: String,
        since: Option<SourceSpan>,
    },
}

impl Held {
    pub fn after_check(variant: &str) -> Self {
        Self::Variant {
            name: variant.to_string(),
            since: None,
        }
    }

    pub fn after_assignment(declared: &Type, assigned: &Type, assignment: &SourceSpan) -> Self {
        let (Some(view), Type::Shape { name }) = (UnionView::of(declared), assigned) else {
            return Self::Declared;
        };
        if view.shape_variants.contains(name) {
            Self::Variant {
                name: name.clone(),
                since: Some(assignment.clone()),
            }
        } else {
            Self::Declared
        }
    }

    pub fn variant_name(&self) -> Option<&str> {
        match self {
            Self::Declared => None,
            Self::Variant { name, .. } => Some(name),
        }
    }

    pub fn joined<'path>(
        entry: &Self,
        paths_reaching_the_join: impl IntoIterator<Item = &'path Self>,
    ) -> Self {
        if paths_reaching_the_join
            .into_iter()
            .all(|path| path == entry)
        {
            entry.clone()
        } else {
            Self::Declared
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnionFlow {
    pub covering_matches: CoveringMatches,
    pub assigned_variant: HashSet<(usize, usize)>,
    pub widened_before: HashMap<(usize, usize), Vec<DeclKey>>,
    pub widened_after: HashMap<(usize, usize), Vec<DeclKey>>,
}

pub fn check_is_always_true(scrutinee: &Type, variant: &str) -> bool {
    !matches!(scrutinee, Type::Union { .. } | Type::Error)
        && crate::types::type_name(scrutinee) == variant
}

pub fn assigned_names(block: &Block) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    collect_assigned_names(&block.stmts, &mut names);
    names
}

fn collect_assigned_names(stmts: &[Stmt], names: &mut BTreeSet<String>) {
    for stmt in stmts {
        match stmt {
            Stmt::Assign { target, .. } => {
                names.insert(target.clone());
            }
            Stmt::If { body, .. } | Stmt::While { body, .. } | Stmt::For { body, .. } => {
                collect_assigned_names(&body.stmts, names);
            }
            Stmt::Match { arms, else_arm, .. } => {
                for MatchArm { body, .. } in arms {
                    collect_assigned_names(&body.stmts, names);
                }
                if let Some(else_body) = else_arm {
                    collect_assigned_names(&else_body.stmts, names);
                }
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remaining {
    Empty,
    One(String),
    Many(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnionView {
    pub shape_variants: Vec<String>,
    pub has_non_shape_variant: bool,
}

impl UnionView {
    pub fn of(ty: &Type) -> Option<Self> {
        let Type::Union { variants } = ty else {
            return None;
        };
        let shape_variants: Vec<String> = variants
            .iter()
            .filter_map(|variant| match variant {
                Type::Shape { name } => Some(name.clone()),
                _ => None,
            })
            .collect();
        Some(Self {
            has_non_shape_variant: shape_variants.len() != variants.len(),
            shape_variants,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    facts: Vec<(String, VariantFact)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConditionFacts {
    pub when_true: Known,
    pub when_false: Known,
}

impl VariantFact {
    fn is_variant(variant: &str) -> Self {
        Self::OneOf(BTreeSet::from([variant.to_string()]))
    }

    fn is_not_variant(variant: &str) -> Self {
        Self::NoneOf(BTreeSet::from([variant.to_string()]))
    }

    fn both(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::OneOf(left), Self::OneOf(right)) => {
                Self::OneOf(left.intersection(right).cloned().collect())
            }
            (Self::OneOf(allowed), Self::NoneOf(excluded))
            | (Self::NoneOf(excluded), Self::OneOf(allowed)) => {
                Self::OneOf(allowed.difference(excluded).cloned().collect())
            }
            (Self::NoneOf(left), Self::NoneOf(right)) => {
                Self::NoneOf(left.union(right).cloned().collect())
            }
        }
    }

    fn either(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::OneOf(left), Self::OneOf(right)) => {
                Self::OneOf(left.union(right).cloned().collect())
            }
            (Self::OneOf(allowed), Self::NoneOf(excluded))
            | (Self::NoneOf(excluded), Self::OneOf(allowed)) => {
                Self::NoneOf(excluded.difference(allowed).cloned().collect())
            }
            (Self::NoneOf(left), Self::NoneOf(right)) => {
                Self::NoneOf(left.intersection(right).cloned().collect())
            }
        }
    }

    pub fn holds_for(&self, variant: &str) -> bool {
        match self {
            Self::OneOf(allowed) => allowed.contains(variant),
            Self::NoneOf(excluded) => !excluded.contains(variant),
        }
    }
}

impl Known {
    pub fn is_empty(&self) -> bool {
        self.facts.is_empty()
    }

    pub fn get(&self, binding: &str) -> Option<&VariantFact> {
        self.facts
            .iter()
            .find(|(name, _)| name == binding)
            .map(|(_, fact)| fact)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &VariantFact)> {
        self.facts.iter().map(|(name, fact)| (name.as_str(), fact))
    }

    pub fn single_variant(&self, binding: &str) -> Option<&str> {
        match self.get(binding)? {
            VariantFact::OneOf(allowed) if allowed.len() == 1 => {
                allowed.iter().next().map(String::as_str)
            }
            _ => None,
        }
    }

    pub fn remaining(&self, binding: &str, variants: &[String]) -> Remaining {
        let kept: Vec<String> = variants
            .iter()
            .filter(|variant| match self.get(binding) {
                Some(fact) => fact.holds_for(variant),
                None => true,
            })
            .cloned()
            .collect();
        match kept.as_slice() {
            [] => Remaining::Empty,
            [only] => Remaining::One(only.clone()),
            _ => Remaining::Many(kept),
        }
    }

    pub fn narrowed_variants(
        &self,
        mut union_of: impl FnMut(&str) -> Option<UnionView>,
    ) -> Vec<(String, String)> {
        self.iter()
            .filter_map(|(binding, fact)| {
                let view = union_of(binding)?;
                let variant = match (fact, self.remaining(binding, &view.shape_variants)) {
                    (VariantFact::OneOf(_), Remaining::One(variant)) => variant,
                    (VariantFact::NoneOf(_), Remaining::One(variant))
                        if !view.has_non_shape_variant =>
                    {
                        variant
                    }
                    _ => return None,
                };
                Some((binding.to_string(), variant))
            })
            .collect()
    }

    fn both(&self, other: &Self) -> Self {
        let mut facts = self.facts.clone();
        for (name, fact) in &other.facts {
            match facts.iter_mut().find(|(existing, _)| existing == name) {
                Some((_, existing_fact)) => *existing_fact = existing_fact.both(fact),
                None => facts.push((name.clone(), fact.clone())),
            }
        }
        Self { facts }
    }

    fn either(&self, other: &Self) -> Self {
        let facts = self
            .facts
            .iter()
            .filter_map(|(name, fact)| {
                let other_fact = other.get(name)?;
                Some((name.clone(), fact.either(other_fact)))
            })
            .collect();
        Self { facts }
    }

    fn about(binding: &str, fact: VariantFact) -> Self {
        Self {
            facts: vec![(binding.to_string(), fact)],
        }
    }
}

pub fn facts_of_condition(cond: &Expr) -> ConditionFacts {
    match cond {
        Expr::Is { expr, types, .. } => match expr.as_ref() {
            Expr::Ident(binding, _) => types
                .iter()
                .filter(|listed| !listed.name.is_empty())
                .map(|listed| ConditionFacts {
                    when_true: Known::about(binding, VariantFact::is_variant(&listed.name)),
                    when_false: Known::about(binding, VariantFact::is_not_variant(&listed.name)),
                })
                .reduce(|so_far, next| ConditionFacts {
                    when_true: so_far.when_true.either(&next.when_true),
                    when_false: so_far.when_false.both(&next.when_false),
                })
                .unwrap_or_default(),
            _ => ConditionFacts::default(),
        },
        Expr::UnaryOp {
            op: UnaryOpKind::Not,
            operand,
            ..
        } => {
            let inner = facts_of_condition(operand);
            ConditionFacts {
                when_true: inner.when_false,
                when_false: inner.when_true,
            }
        }
        Expr::BinOp {
            op: BinOpKind::And,
            lhs,
            rhs,
            ..
        } => {
            let (left, right) = (facts_of_condition(lhs), facts_of_condition(rhs));
            ConditionFacts {
                when_true: left.when_true.both(&right.when_true),
                when_false: left.when_false.either(&right.when_false),
            }
        }
        Expr::BinOp {
            op: BinOpKind::Or,
            lhs,
            rhs,
            ..
        } => {
            let (left, right) = (facts_of_condition(lhs), facts_of_condition(rhs));
            ConditionFacts {
                when_true: left.when_true.either(&right.when_true),
                when_false: left.when_false.both(&right.when_false),
            }
        }
        _ => ConditionFacts::default(),
    }
}

pub fn scrutinee_of<'cond>(cond: &'cond Expr, binding: &str) -> Option<&'cond Expr> {
    match cond {
        Expr::Is { expr, .. } => match expr.as_ref() {
            Expr::Ident(name, _) if name == binding => Some(expr.as_ref()),
            _ => None,
        },
        Expr::UnaryOp { operand, .. } => scrutinee_of(operand, binding),
        Expr::BinOp { lhs, rhs, .. } => {
            scrutinee_of(lhs, binding).or_else(|| scrutinee_of(rhs, binding))
        }
        _ => None,
    }
}

pub fn facts_after_if(cond: &Expr, body: &Block, covering: &CoveringMatches) -> Known {
    if analyze_return_paths(body, covering).all_paths_return {
        facts_of_condition(cond).when_false
    } else {
        Known::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use ynz_ast::nodes::TypePath;

    const BINDINGS: [&str; 2] = ["a", "b"];
    const VARIANTS: [&str; 3] = ["Circle", "Square", "Triangle"];

    fn span() -> SourceSpan {
        SourceSpan::new("narrow-test", 0, 0)
    }

    fn is_check(binding: &str, variant: &str) -> Expr {
        Expr::Is {
            expr: Box::new(Expr::Ident(binding.to_string(), span())),
            types: vec![TypePath {
                name: variant.to_string(),
                span: span(),
            }],
            span: span(),
        }
    }

    fn not(operand: Expr) -> Expr {
        Expr::UnaryOp {
            op: UnaryOpKind::Not,
            operand: Box::new(operand),
            span: span(),
        }
    }

    fn binary(op: BinOpKind, lhs: Expr, rhs: Expr) -> Expr {
        Expr::BinOp {
            op,
            lhs: Box::new(lhs),
            rhs: Box::new(rhs),
            span: span(),
        }
    }

    fn evaluate(cond: &Expr, held: &[&str; 2]) -> bool {
        match cond {
            Expr::Is { expr, types, .. } => match expr.as_ref() {
                Expr::Ident(binding, _) => {
                    let index = BINDINGS.iter().position(|name| name == binding).unwrap();
                    types.iter().any(|listed| held[index] == listed.name)
                }
                other => panic!("test conditions only test identifiers, got {other:?}"),
            },
            Expr::UnaryOp { operand, .. } => !evaluate(operand, held),
            Expr::BinOp {
                op: BinOpKind::And,
                lhs,
                rhs,
                ..
            } => evaluate(lhs, held) && evaluate(rhs, held),
            Expr::BinOp {
                op: BinOpKind::Or,
                lhs,
                rhs,
                ..
            } => evaluate(lhs, held) || evaluate(rhs, held),
            other => panic!("test conditions are built from is/!/&&/||, got {other:?}"),
        }
    }

    fn condition_strategy() -> impl Strategy<Value = Expr> {
        let leaf = (0..BINDINGS.len(), 0..VARIANTS.len())
            .prop_map(|(binding, variant)| is_check(BINDINGS[binding], VARIANTS[variant]));
        leaf.prop_recursive(4, 24, 2, |inner| {
            prop_oneof![
                inner.clone().prop_map(not),
                (inner.clone(), inner.clone()).prop_map(|(lhs, rhs)| binary(
                    BinOpKind::And,
                    lhs,
                    rhs
                )),
                (inner.clone(), inner).prop_map(|(lhs, rhs)| binary(BinOpKind::Or, lhs, rhs)),
            ]
        })
    }

    fn assert_facts_hold(known: &Known, held: &[&str; 2]) -> Result<(), TestCaseError> {
        for (binding, fact) in known.iter() {
            let index = BINDINGS.iter().position(|name| *name == binding).unwrap();
            prop_assert!(
                fact.holds_for(held[index]),
                "{binding} holds {} but the fact {fact:?} rules it out",
                held[index]
            );
        }
        Ok(())
    }

    proptest! {
        #[test]
        fn high_a_fact_the_condition_does_not_prove_would_narrow_to_the_wrong_variant_layout(
            cond in condition_strategy(),
            first in 0..VARIANTS.len(),
            second in 0..VARIANTS.len(),
        ) {
            let held = [VARIANTS[first], VARIANTS[second]];
            let facts = facts_of_condition(&cond);
            let known = if evaluate(&cond, &held) { facts.when_true } else { facts.when_false };
            assert_facts_hold(&known, &held)?;
        }
    }

    fn variants() -> Vec<String> {
        VARIANTS.iter().map(|variant| variant.to_string()).collect()
    }

    #[test]
    fn high_negated_is_read_as_plain_is_narrows_the_tail_to_the_wrong_variant() {
        let facts = facts_of_condition(&not(is_check("a", "Circle")));
        assert_eq!(facts.when_false.single_variant("a"), Some("Circle"));
        assert_eq!(facts.when_true.single_variant("a"), None);
        assert_eq!(
            facts.when_true.remaining("a", &variants()),
            Remaining::Many(vec!["Square".into(), "Triangle".into()])
        );
    }

    #[test]
    fn high_or_narrowed_to_one_side_lets_the_other_sides_variant_read_through() {
        let cond = binary(
            BinOpKind::Or,
            is_check("a", "Circle"),
            is_check("a", "Square"),
        );
        let facts = facts_of_condition(&cond);
        assert_eq!(facts.when_true.single_variant("a"), None);
        assert_eq!(
            facts.when_true.remaining("a", &variants()),
            Remaining::Many(vec!["Circle".into(), "Square".into()])
        );
        assert_eq!(
            facts.when_false.remaining("a", &variants()),
            Remaining::One("Triangle".into())
        );
    }

    #[test]
    fn high_and_loses_one_bindings_fact_so_the_body_cannot_read_it() {
        let cond = binary(
            BinOpKind::And,
            is_check("a", "Circle"),
            is_check("b", "Square"),
        );
        let facts = facts_of_condition(&cond);
        assert_eq!(facts.when_true.single_variant("a"), Some("Circle"));
        assert_eq!(facts.when_true.single_variant("b"), Some("Square"));
        assert!(facts.when_false.is_empty());
    }

    #[test]
    fn high_contradicting_checks_stay_satisfiable_so_always_false_never_fires() {
        let cond = binary(
            BinOpKind::And,
            is_check("a", "Circle"),
            is_check("a", "Square"),
        );
        let facts = facts_of_condition(&cond);
        assert_eq!(
            facts.when_true.remaining("a", &variants()),
            Remaining::Empty
        );
    }

    #[test]
    fn high_an_if_that_can_fall_through_narrows_the_code_after_it() {
        let returns = ynz_parser_block("return");
        let falls_through = ynz_parser_block("print(1)");
        let cond = not(is_check("a", "Circle"));
        assert_eq!(
            facts_after_if(&cond, &returns, &CoveringMatches::new()).single_variant("a"),
            Some("Circle")
        );
        assert!(facts_after_if(&cond, &falls_through, &CoveringMatches::new()).is_empty());
    }

    fn view(shapes: &[&str], has_non_shape_variant: bool) -> UnionView {
        UnionView {
            shape_variants: shapes.iter().map(|shape| shape.to_string()).collect(),
            has_non_shape_variant,
        }
    }

    #[test]
    fn high_not_this_variant_narrows_to_a_shape_the_value_may_not_be_when_the_union_has_a_non_shape_variant(
    ) {
        let negated = facts_of_condition(&not(is_check("a", "Circle"))).when_true;
        let pairs = |union: UnionView| negated.narrowed_variants(|_| Some(union.clone()));
        assert_eq!(
            pairs(view(&["Circle", "Square"], false)),
            vec![("a".to_string(), "Square".to_string())]
        );
        assert!(pairs(view(&["Circle", "Square", "Triangle"], false)).is_empty());
        assert!(pairs(view(&["Circle", "Square"], true)).is_empty());
        let positive = facts_of_condition(&is_check("a", "Circle")).when_true;
        assert_eq!(
            positive.narrowed_variants(|_| Some(view(&["Circle", "Square"], true))),
            vec![("a".to_string(), "Circle".to_string())]
        );
        assert!(positive
            .narrowed_variants(|_| Some(view(&["Square", "Triangle"], false)))
            .is_empty());
    }

    fn figure_union() -> Type {
        Type::Union {
            variants: vec![
                Type::Shape {
                    name: "Circle".into(),
                },
                Type::Shape {
                    name: "Square".into(),
                },
            ],
        }
    }

    fn held_square_since(assignment: &SourceSpan) -> Held {
        Held::Variant {
            name: "Square".into(),
            since: Some(assignment.clone()),
        }
    }

    #[test]
    fn high_a_variant_value_assigned_into_its_union_is_known_as_that_variant_from_there() {
        let assignment = SourceSpan::new("narrow-test", 3, 9);
        let square = Type::Shape {
            name: "Square".into(),
        };
        assert_eq!(
            Held::after_assignment(&figure_union(), &square, &assignment),
            held_square_since(&assignment)
        );
    }

    #[test]
    fn high_a_union_value_or_a_foreign_shape_assigned_into_a_union_leaves_the_declared_union() {
        let assignment = SourceSpan::new("narrow-test", 3, 9);
        let triangle = Type::Shape {
            name: "Triangle".into(),
        };
        assert_eq!(
            Held::after_assignment(&figure_union(), &figure_union(), &assignment),
            Held::Declared
        );
        assert_eq!(
            Held::after_assignment(&figure_union(), &triangle, &assignment),
            Held::Declared
        );
        assert_eq!(
            Held::after_assignment(&Type::Int, &Type::Int, &assignment),
            Held::Declared
        );
    }

    #[test]
    fn high_a_join_keeps_what_held_before_only_when_every_path_still_holds_it() {
        let before = Held::after_check("Circle");
        let assigned = held_square_since(&SourceSpan::new("narrow-test", 3, 9));
        assert_eq!(Held::joined(&before, [&before, &before]), before);
        assert_eq!(Held::joined(&before, [&before, &assigned]), Held::Declared);
        assert_eq!(
            Held::joined(&Held::Declared, [&assigned, &assigned]),
            Held::Declared,
            "a join never proves a variant that did not hold before the branch"
        );
    }

    #[test]
    fn high_a_loop_body_that_assigns_in_a_nested_block_names_the_binding_for_the_loop_head() {
        let body = ynz_parser_block(
            "let a = 1\n  if (a > 0) {\n    fig = other\n  }\n  while (a > 0) {\n    inner = other\n  }\n  for (i in range(0, 2)) {\n    looped = other\n  }",
        );
        let names: Vec<String> = assigned_names(&body).into_iter().collect();
        assert_eq!(names, vec!["fig", "inner", "looped"]);
        assert!(assigned_names(&ynz_parser_block("let a = 1")).is_empty());
    }

    fn ynz_parser_block(statement: &str) -> Block {
        let source = format!("function f() -> Nothing {{\n  {statement}\n}}\n");
        let db = ynz_parser::CompilerDb::default();
        let file = ynz_parser::SourceFile::new(&db, "narrow-test".into(), source);
        let output = ynz_parser::parse_query(&db, file);
        let Some(ynz_ast::nodes::Item::Function(function)) = output.module.items.first() else {
            panic!("the test source declares one function");
        };
        function.body.clone()
    }
}
