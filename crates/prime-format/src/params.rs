use serde_json::{Map, Value};

use crate::machine::Machine;
use crate::say;
use crate::suggest::{did_you_mean, listed};
use crate::types::{check_value, describe};

/// The parameters of a run: the given ones checked against their types, the others from their defaults.
///
/// # Errors
/// Every problem: a wrong type, a missing parameter, a name the flow does not have.
pub fn bind_params(
    machine: &Machine,
    given: &Map<String, Value>,
) -> Result<Map<String, Value>, Vec<String>> {
    let mut problems = Vec::new();
    for name in given.keys() {
        if machine.param(name).is_none() {
            let names = || machine.params.iter().map(|param| param.name.as_str());
            let (hint, known) = (did_you_mean(name, names()), listed(names()));
            problems.push(say!(
                "{name}: not a parameter of this flow{hint}; it has: {known}",
                "{name}: não é um parâmetro deste fluxo{hint}; ele tem: {known}",
                "{name}: no es un parámetro de este flujo{hint}; tiene: {known}"
            ));
        }
    }
    let mut bound = Map::new();
    for param in &machine.params {
        let name = &param.name;
        let value = match (given.get(name), &param.default) {
            (Some(value), _) => {
                if let Err(error) = check_value(&param.ty, value, &machine.records, name) {
                    problems.push(error.to_string());
                }
                value.clone()
            }
            (None, Some(default)) => default.clone(),
            (None, None) => {
                let kind = describe(&param.ty);
                problems.push(say!(
                    "{name}: required; write {name}=<{kind}>",
                    "{name}: obrigatório; escreva {name}=<{kind}>",
                    "{name}: obligatorio; escribe {name}=<{kind}>"
                ));
                continue;
            }
        };
        bound.insert(name.clone(), value);
    }
    if problems.is_empty() {
        Ok(bound)
    } else {
        Err(problems)
    }
}
