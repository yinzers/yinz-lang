mod long_parameter_list;

use super::pass::LintPass;

pub fn builtin_passes() -> Vec<Box<dyn LintPass>> {
    vec![Box::new(long_parameter_list::LongParameterList)]
}
