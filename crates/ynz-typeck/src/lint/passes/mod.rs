mod long_parameter_list;
mod naming_case;
mod type_naming;
mod variable_naming;

use super::pass::LintPass;

pub fn builtin_passes() -> Vec<Box<dyn LintPass>> {
    vec![
        Box::new(long_parameter_list::LongParameterList),
        Box::new(type_naming::TypeNaming),
        Box::new(variable_naming::VariableNaming),
    ]
}
