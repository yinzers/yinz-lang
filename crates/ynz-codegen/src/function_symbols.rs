use inkwell::module::{Linkage, Module};
use ynz_typeck::resolve_import::module_symbol_name;
use ynz_typeck::signatures::FunctionSig;

use crate::state_machine::resume_fn_name;

const ENTRY_POINT_SYMBOL: &str = "main";
const FILE_SEPARATOR: char = '@';

pub(crate) fn qualified_symbol(symbol: &str, declaring_module: &str) -> String {
    format!("{symbol}{FILE_SEPARATOR}{declaring_module}")
}

pub(crate) fn imported_function_symbol(local_name: &str, signature: &FunctionSig) -> String {
    let exported_name = signature.original_name.as_deref().unwrap_or(local_name);
    qualified_symbol(exported_name, &signature.declaring_module)
}

pub(crate) fn imported_resume_symbol(local_name: &str, signature: &FunctionSig) -> String {
    let exported_name = signature.original_name.as_deref().unwrap_or(local_name);
    qualified_symbol(&resume_fn_name(exported_name), &signature.declaring_module)
}

pub(crate) fn qualify_defined_functions(module: &Module<'_>, source_path: &str) {
    let declaring_module = module_symbol_name(source_path);
    let mut defined = Vec::new();
    let mut next = module.get_first_function();
    while let Some(function) = next {
        next = function.get_next_function();
        if function.count_basic_blocks() > 0 && function.get_linkage() == Linkage::External {
            defined.push(function);
        }
    }
    for function in defined {
        let name = function.get_name().to_string_lossy().into_owned();
        if name == ENTRY_POINT_SYMBOL || name.contains(FILE_SEPARATOR) {
            continue;
        }
        function
            .as_global_value()
            .set_name(&qualified_symbol(&name, &declaring_module));
    }
}
