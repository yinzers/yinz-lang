mod int_overflow_checks_removed;
mod long_parameter_list;
mod prefer_fixed_when_immutable;

use super::pass::LintPass;

pub fn builtin_passes() -> Vec<Box<dyn LintPass>> {
    vec![
        Box::new(long_parameter_list::LongParameterList),
        Box::new(int_overflow_checks_removed::IntOverflowChecksRemoved),
        Box::new(prefer_fixed_when_immutable::PreferFixedWhenImmutable),
    ]
}
