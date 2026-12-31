mod avoid_float_for_finance;
mod duplicate_code;
mod function_fingerprint;
mod int_loop_checks_batched;
mod int_overflow_checks_removed;
mod long_parameter_list;
mod loop_unrolled_by_two;
mod magic_numbers;
mod max_function_length;
mod max_nesting_depth;
mod naming_case;
mod prefer_fixed_when_immutable;
mod prefer_no_redundant_is;
mod prefer_shape_when_static_keys;
mod single_letter_variables;
mod source_view;
mod string_appended_in_place;
mod type_naming;
mod unused_follows;
mod unused_function_parameters;
mod unused_imports;
mod unused_private_functions;
mod unused_private_types;
mod unused_variables;
mod variable_naming;

use super::{context::LintAnalyses, pass::LintPass};

pub fn builtin_passes() -> Vec<Box<dyn LintPass>> {
    vec![
        Box::new(long_parameter_list::LongParameterList),
        Box::new(avoid_float_for_finance::AvoidFloatForFinance),
        Box::new(max_function_length::MaxFunctionLength),
        Box::new(max_nesting_depth::MaxNestingDepth),
        Box::new(single_letter_variables::SingleLetterVariables),
        Box::new(magic_numbers::MagicNumbers),
        Box::new(duplicate_code::DuplicateCode),
        Box::new(int_loop_checks_batched::IntLoopChecksBatched),
        Box::new(int_overflow_checks_removed::IntOverflowChecksRemoved),
        Box::new(loop_unrolled_by_two::LoopUnrolledByTwo),
        Box::new(prefer_fixed_when_immutable::PreferFixedWhenImmutable),
        Box::new(prefer_shape_when_static_keys::PreferShapeWhenStaticKeys),
        Box::new(string_appended_in_place::StringAppendedInPlace),
        Box::new(prefer_no_redundant_is::PreferNoRedundantIs),
        Box::new(unused_imports::UnusedImports),
        Box::new(unused_variables::UnusedVariables),
        Box::new(unused_private_functions::UnusedPrivateFunctions),
        Box::new(unused_private_types::UnusedPrivateTypes),
        Box::new(unused_function_parameters::UnusedFunctionParameters),
        Box::new(unused_follows::UnusedFollows),
        Box::new(type_naming::TypeNaming),
        Box::new(variable_naming::VariableNaming),
    ]
}

fn is_contract_method(analyses: &LintAnalyses, function_name: &str) -> bool {
    analyses
        .contract_methods
        .values()
        .any(|methods| methods.iter().any(|method| method == function_name))
}
