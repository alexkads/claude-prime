//! What a step has to deliver, and the check of each value it delivers.

use serde_json::{Map, Value};

use crate::machine::{Machine, Output};
use crate::say;
use crate::suggest::{did_you_mean, listed};
use crate::types::{Records, Slot, check_value, record_names};

/// The outputs of a step and the records their types use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contract {
    pub outputs: Vec<(String, Slot)>,
    pub records: Records,
}

impl Contract {
    /// The contract for one state's declared outputs.
    #[must_use]
    pub fn for_outputs(machine: &Machine, outputs: &[Output]) -> Self {
        let mut records = Records::default();
        let mut pending: Vec<&str> = outputs
            .iter()
            .flat_map(|output| record_names(&output.slot.ty))
            .collect();
        while let Some(name) = pending.pop() {
            if records.0.contains_key(name) {
                continue;
            }
            if let Some(fields) = machine.records.fields(name) {
                pending.extend(fields.iter().flat_map(|(_, slot)| record_names(&slot.ty)));
                records.0.insert(name.to_string(), fields.to_vec());
            }
        }
        Self {
            outputs: outputs
                .iter()
                .map(|output| (output.name.clone(), output.slot.clone()))
                .collect(),
            records,
        }
    }

    #[must_use]
    pub fn slot(&self, port: &str) -> Option<&Slot> {
        self.outputs
            .iter()
            .find(|(name, _)| name == port)
            .map(|(_, slot)| slot)
    }

    /// Takes out the optional outputs that came as `null`: the same as not delivering them.
    pub fn drop_empty(&self, values: &mut Map<String, Value>) {
        values
            .retain(|port, value| !value.is_null() || self.slot(port).is_none_or(|s| !s.optional));
    }

    /// Check each named value against its port. Unknown ports and wrong
    /// values are all reported; nothing is partial.
    ///
    /// # Errors
    /// Returns one `<port path>: <reason>` line per problem.
    pub fn check(&self, values: &Map<String, Value>) -> Result<(), Vec<String>> {
        let mut problems = Vec::new();
        for (port, value) in values {
            match self.slot(port) {
                None => {
                    let names = || self.outputs.iter().map(|(name, _)| name.as_str());
                    let (hint, known) = (did_you_mean(port, names()), listed(names()));
                    problems.push(say!(
                        "{port}: not an output of this step{hint}; it has: {known}",
                        "{port}: não é uma saída desta etapa{hint}; ela tem: {known}",
                        "{port}: no es una salida de este paso{hint}; tiene: {known}"
                    ));
                }
                Some(slot) => {
                    if let Err(error) = check_value(&slot.ty, value, &self.records, port) {
                        problems.push(error.to_string());
                    }
                }
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems)
        }
    }

    /// The required ports `emitted` does not carry yet.
    #[must_use]
    pub fn missing(&self, emitted: &Map<String, Value>) -> Vec<&str> {
        self.outputs
            .iter()
            .filter(|(name, slot)| !slot.optional && !emitted.contains_key(name))
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::parse_slot;
    use serde_json::json;
    use std::collections::BTreeMap;

    fn contract() -> Contract {
        Contract {
            outputs: vec![
                ("verdict".to_string(), parse_slot("verdict").unwrap()),
                ("note".to_string(), parse_slot("text?").unwrap()),
            ],
            records: Records(BTreeMap::from([(
                "verdict".to_string(),
                vec![(
                    "decision".to_string(),
                    parse_slot("enum(approve, rework)").unwrap(),
                )],
            )])),
        }
    }

    #[test]
    fn checks_every_port_and_names_the_missing_ones() {
        let contract = contract();
        let values = |value: Value| value.as_object().cloned().unwrap();
        assert_eq!(
            contract.check(&values(json!({"verdict": {"decision": "approve"}}))),
            Ok(())
        );
        assert_eq!(
            contract.check(&values(
                json!({"verdict": {"decision": "ship"}, "notes": "x", "note": null})
            )),
            Err(vec![
                "verdict.decision: \"ship\" is not one of approve, rework".to_string(),
                "notes: not an output of this step (did you mean \"note\"?); it has: verdict, note"
                    .to_string(),
                "note: expected text, got null".to_string(),
            ])
        );
        let mut given = values(json!({"verdict": null, "note": null}));
        contract.drop_empty(&mut given);
        assert_eq!(given, values(json!({"verdict": null})));
        assert_eq!(contract.missing(&values(json!({"note": "n"}))), ["verdict"]);
        assert!(contract.missing(&values(json!({"verdict": {}}))).is_empty());
    }
}
