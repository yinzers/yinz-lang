mod avoid_float_for_finance;
mod constant_condition;
mod dead_code;
mod dead_statements;
mod duplicate_code;
mod empty_error_handling;
mod function_fingerprint;
mod identical_branches;
mod int_loop_checks_batched;
mod int_overflow_checks_removed;
mod long_parameter_list;
mod loop_unrolled_by_two;
mod magic_numbers;
mod max_function_length;
mod max_nesting_depth;
mod mutable_when_const_suffices;
mod naming_case;
mod prefer_fixed_when_immutable;
mod prefer_no_redundant_is;
mod prefer_shape_when_static_keys;
mod shadowed_variables;
mod single_letter_variables;
mod source_view;
mod string_appended_in_place;
mod type_naming;
mod unnecessary_wait;
mod unreachable_after_return;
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
        Box::new(shadowed_variables::ShadowedVariables),
        Box::new(mutable_when_const_suffices::MutableWhenConstSuffices),
        Box::new(empty_error_handling::EmptyErrorHandling),
        Box::new(identical_branches::IdenticalBranches),
        Box::new(constant_condition::ConstantConditionCheck),
        Box::new(unnecessary_wait::UnnecessaryWait),
        Box::new(unreachable_after_return::UnreachableAfterReturn),
        Box::new(dead_code::DeadCode),
    ]
}

fn is_contract_method(analyses: &LintAnalyses, function_name: &str) -> bool {
    analyses
        .contract_methods
        .values()
        .any(|methods| methods.iter().any(|method| method == function_name))
}
