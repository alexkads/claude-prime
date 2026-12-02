//! Finds the flows, checks that this executor can run them and reads the typed parameters.

use prime_format::types::Type;
use prime_format::{Diagnostic, Level, Machine, Work, bind_params, scan_library};
use serde_json::{Map, Value, json};

use crate::language::say;

/// A Python step is a single call, and the Claude Code engine cuts it at ten minutes.
pub const MAX_PYTHON_MS: u64 = 9 * 60 * 1000;

pub fn join(problems: &[Diagnostic]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn list(levels: &[Level]) -> Value {
    let found = scan_library(levels);
    let flows: Vec<Value> = found
        .machines()
        .map(|m| json!({ "name": m.name, "description": m.description, "source": m.source }))
        .collect();
    json!({ "flows": flows, "problems": found.warnings })
}

/// Finds by name and checks everything before any step runs.
/// The second value is the level it came from.
pub fn find(levels: &[Level], name: &str) -> Result<(Machine, String), String> {
    if name.is_empty() {
        return Err(say!(
            "Say the name of the flow.",
            "Diga o nome do fluxo.",
            "Di el nombre del flujo."
        ));
    }
    let found = scan_library(levels);
    let flow = found.resolve(name)?;
    let machine = prime_format::load_machine_dir(&flow.path).map_err(|problems| join(&problems))?;
    let problems = unsupported(&machine);
    if problems.is_empty() {
        Ok((machine, flow.source.clone()))
    } else {
        Err(problems.join("\n"))
    }
}

/// What the format accepts and this executor does not do. Refusing beats ignoring.
pub fn unsupported(machine: &Machine) -> Vec<String> {
    let mut problems = Vec::new();
    for state in &machine.states {
        let id = &state.id;
        match &state.work {
            Work::Agent(agent) => {
                if let Some(model) = &agent.model
                    && !model_accepted(model)
                {
                    problems.push(say!(
                        "{id}: model {model:?} does not run here; use haiku, sonnet, opus, fable or a claude-* id",
                        "{id}: o modelo {model:?} não roda aqui; use haiku, sonnet, opus, fable ou um id claude-*",
                        "{id}: el modelo {model:?} no se ejecuta aquí; usa haiku, sonnet, opus, fable o un id claude-*"
                    ));
                }
            }
            Work::Python(_) => {
                if state.budget_ms.is_some_and(|ms| ms > MAX_PYTHON_MS) {
                    problems.push(say!(
                        "{id}: a Python step takes at most 9 minutes",
                        "{id}: uma etapa Python leva no máximo 9 minutos",
                        "{id}: un paso de Python dura como máximo 9 minutos"
                    ));
                }
            }
        }
    }
    problems
}

fn model_accepted(model: &str) -> bool {
    matches!(model, "haiku" | "sonnet" | "opus" | "fable") || model.starts_with("claude-")
}

/// `a=1 b=text with spaces`: each value runs until the next `parameter=`. With no `=` at all, the
/// whole text is the value of the only required parameter.
pub fn read_params(machine: &Machine, text: &str) -> Result<Map<String, Value>, String> {
    let mut marks: Vec<(usize, usize, &str)> = Vec::new();
    for param in &machine.params {
        let key = format!("{}=", param.name);
        for (start, _) in text.match_indices(&key) {
            let at_word_start = text[..start]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace);
            if at_word_start {
                marks.push((start, start + key.len(), &param.name));
            }
        }
    }
    marks.sort_unstable();

    let mut typed: Vec<(&str, &str)> = Vec::new();
    if marks.is_empty() && !text.is_empty() {
        let required: Vec<&str> = machine
            .params
            .iter()
            .filter(|p| p.default.is_none())
            .map(|p| p.name.as_str())
            .collect();
        let [only] = required.as_slice() else {
            return Err(say!(
                "Write each parameter as name=value. {}",
                "Escreva cada parâmetro como nome=valor. {}",
                "Escribe cada parámetro como nombre=valor. {}";
                crate::text::params(machine)
            ));
        };
        typed.push((only, text));
    } else if let Some((first, _, _)) = marks.first()
        && !text[..*first].trim().is_empty()
    {
        return Err(say!(
            "Did not understand {:?} before the parameters. {}",
            "Não entendi {:?} antes dos parâmetros. {}",
            "No entendí {:?} antes de los parámetros. {}";
            text[..*first].trim(),
            crate::text::params(machine)
        ));
    }
    for (i, (_, start, name)) in marks.iter().enumerate() {
        let end = marks.get(i + 1).map_or(text.len(), |m| m.0);
        typed.push((name, text[*start..end].trim()));
    }

    let mut values = Map::new();
    for (name, raw) in typed {
        let value = match machine.param(name).map(|p| &p.ty) {
            Some(Type::Text | Type::Enum(_) | Type::File) | None => json!(raw),
            Some(_) => serde_json::from_str(raw).unwrap_or_else(|_| json!(raw)),
        };
        if values.insert(name.to_string(), value).is_some() {
            return Err(say!(
                "Parameter {name} appeared twice.",
                "O parâmetro {name} apareceu duas vezes.",
                "El parámetro {name} apareció dos veces."
            ));
        }
    }
    bind_params(machine, &values).map_err(|problems| join(&problems))
}
