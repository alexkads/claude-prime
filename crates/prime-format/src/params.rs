use serde_json::{Map, Value};

use crate::load::MACHINE_FILE;
use crate::machine::{Diagnostic, Machine};
use crate::types::{check_value, describe};

/// The parameters of a run: the given ones checked against their types, the others from their defaults.
///
/// # Errors
/// Every problem: a wrong type, a missing parameter, a name the flow does not have.
pub fn bind_params(
    machine: &Machine,
    given: &Map<String, Value>,
) -> Result<Map<String, Value>, Vec<Diagnostic>> {
    let mut problems = Vec::new();
    for name in given.keys() {
        if machine.param(name).is_none() {
            let declared: Vec<&str> = machine
                .params
                .iter()
                .map(|param| param.name.as_str())
                .collect();
            problems.push(Diagnostic::new(
                MACHINE_FILE,
                "params",
                format!(
                    "unknown param {name:?} (declared: {})",
                    if declared.is_empty() {
                        "none".to_string()
                    } else {
                        declared.join(", ")
                    }
                ),
            ));
        }
    }
    let mut bound = Map::new();
    for param in &machine.params {
        let value = match (given.get(&param.name), &param.default) {
            (Some(value), _) => {
                if let Err(error) = check_value(
                    &param.ty,
                    value,
                    &machine.records,
                    &format!("params.{}", param.name),
                ) {
                    problems.push(Diagnostic::new(MACHINE_FILE, "", error));
                }
                value.clone()
            }
            (None, Some(default)) => default.clone(),
            (None, None) => {
                problems.push(Diagnostic::new(
                    MACHINE_FILE,
                    format!("params.{}", param.name),
                    format!(
                        "required: pass it when the flow starts ({}={})",
                        param.name,
                        describe(&param.ty)
                    ),
                ));
                continue;
            }
        };
        bound.insert(param.name.clone(), value);
    }
    if problems.is_empty() {
        Ok(bound)
    } else {
        Err(problems)
    }
}
