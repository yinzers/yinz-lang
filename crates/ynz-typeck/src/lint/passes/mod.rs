mod int_overflow_checks_removed;
mod long_parameter_list;

use super::pass::LintPass;

pub fn builtin_passes() -> Vec<Box<dyn LintPass>> {
    vec![
        Box::new(long_parameter_list::LongParameterList),
        Box::new(int_overflow_checks_removed::IntOverflowChecksRemoved),
    ]
}
