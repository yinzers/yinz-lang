mod duplicate_code;
mod function_fingerprint;
mod long_parameter_list;
mod magic_numbers;
mod max_function_length;
mod max_nesting_depth;
mod single_letter_variables;
mod source_view;

use super::pass::LintPass;

pub fn builtin_passes() -> Vec<Box<dyn LintPass>> {
    vec![
        Box::new(long_parameter_list::LongParameterList),
        Box::new(max_function_length::MaxFunctionLength),
        Box::new(max_nesting_depth::MaxNestingDepth),
        Box::new(single_letter_variables::SingleLetterVariables),
        Box::new(magic_numbers::MagicNumbers),
        Box::new(duplicate_code::DuplicateCode),
    ]
}
