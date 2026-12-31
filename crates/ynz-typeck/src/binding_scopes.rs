use std::collections::HashMap;

use ynz_ast::nodes::{ForDestructureBinding, FunctionDecl};

#[derive(Default)]
pub struct BindingScopes {
    scopes: Vec<HashMap<String, Option<usize>>>,
}

impl BindingScopes {
    pub fn of_parameters(function: &FunctionDecl) -> Self {
        Self {
            scopes: vec![function
                .params
                .iter()
                .map(|parameter| (parameter.name.clone(), None))
                .collect()],
        }
    }

    pub fn enter(&mut self) {
        self.scopes.push(HashMap::new());
    }

    pub fn leave(&mut self) {
        self.scopes.pop();
    }

    pub fn declare(&mut self, name: &str, binding: Option<usize>) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), binding);
        }
    }

    pub fn resolve(&self, name: &str) -> Option<usize> {
        self.scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
            .copied()
            .flatten()
    }

    pub fn declare_loop_names(
        &mut self,
        variable: &str,
        destructure_pattern: &Option<Vec<ForDestructureBinding>>,
        map_destructure_pattern: &Option<(String, String)>,
    ) {
        self.declare(variable, None);
        for binding in destructure_pattern.iter().flatten() {
            self.declare(binding.alias.as_deref().unwrap_or(&binding.field), None);
        }
        if let Some((key_name, value_name)) = map_destructure_pattern {
            self.declare(key_name, None);
            self.declare(value_name, None);
        }
    }
}
