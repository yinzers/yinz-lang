//! The one place that decides the linker symbol of a Yinz function.
//!
//! Every function a module defines is emitted under its source name while the module is built,
//! so the by-name lookups in `emit` keep working, then renamed once by
//! [`qualify_defined_functions`] to `<source name>@<declaring file>`. A function another module
//! imports is declared under the symbol [`imported_function_symbol`] derives from the declaring
//! file recorded in its signature, which is the symbol the declaring module's rename produces.
//! Two files can therefore each define `speak` without the linker seeing the same symbol twice,
//! and a file's own `speak` never shares a name with an imported one.

use inkwell::module::{Linkage, Module};
use ynz_typeck::signatures::FunctionSig;

use crate::state_machine::resume_fn_name;

const ENTRY_POINT_SYMBOL: &str = "main";
const FILE_SEPARATOR: char = '@';

/// `speak` declared in `/project/a.ynz` becomes `speak@/project/a.ynz`. A function name never
/// contains `@`, so two different (name, file) pairs never share a symbol.
pub(crate) fn qualified_symbol(symbol: &str, declaring_file: &str) -> String {
    format!("{symbol}{FILE_SEPARATOR}{declaring_file}")
}

/// The symbol the declaring module gives the function a caller knows as `local_name`: the
/// exported name when the import is aliased, qualified by the file that declares it.
pub(crate) fn imported_function_symbol(local_name: &str, signature: &FunctionSig) -> String {
    let exported_name = signature.original_name.as_deref().unwrap_or(local_name);
    qualified_symbol(exported_name, &signature.decl_span.file)
}

/// The symbol of the state-machine resume function of an imported suspending function.
pub(crate) fn imported_resume_symbol(local_name: &str, signature: &FunctionSig) -> String {
    let exported_name = signature.original_name.as_deref().unwrap_or(local_name);
    qualified_symbol(&resume_fn_name(exported_name), &signature.decl_span.file)
}

/// Qualifies, with `declaring_file`, every function this module defines for others to link
/// against: each function with a body and external linkage. `main` keeps its name because the C
/// runtime start-up looks it up, and a symbol that already carries a file (a shape's defaults
/// initializer, an imported declaration) is left alone because it is qualified where it is made.
///
/// O(functions in the module) time and space.
pub(crate) fn qualify_defined_functions(module: &Module<'_>, declaring_file: &str) {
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
            .set_name(&qualified_symbol(&name, declaring_file));
    }
}
