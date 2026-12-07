//! Reads a flow folder into a [`Machine`].
//!
//! Loading parses `machine.toml`, reads every file it names and checks each step on its own.
//! [`crate::graph`] then checks how the steps fit together. Nothing stops at the first problem: what is
//! broken gets a placeholder, so that one check lists everything there is to fix.

pub(crate) mod step;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path};

use toml::de::DeValue;

use crate::document::{Document, Table, to_json, value_kind};
use crate::duration::parse_duration_ms;
use crate::limits::{MAX_CHILDREN, MAX_PARALLEL, MAX_STATES, MAX_TRANSITIONS};
use crate::machine::{Diagnostic, FORMAT_VERSION, FailurePolicy, Machine, Param, RunSettings};
use crate::say;
use crate::suggest::did_you_mean;
use crate::types::{self, Records, Slot, Type, check_value, parse_slot, record_names};

pub const MACHINE_FILE: &str = "machine.toml";
pub(crate) const CONTEXT_FILE: &str = "prompts/_context.md";

/// Loads and checks one flow folder.
///
/// # Errors
/// Every problem found, in the order of the files.
pub fn load_machine_dir(dir: &Path) -> Result<Machine, Vec<Diagnostic>> {
    let mut problems = Vec::new();
    let Some(text) = read_text_file(dir, MACHINE_FILE, "", &mut problems) else {
        return Err(problems);
    };
    let document = Document::parse(MACHINE_FILE, &text).map_err(|problem| vec![problem])?;
    // Another version of the format would fail everywhere, and only this says why.
    if let Err(mut problem) = check_format(&document.root()) {
        document.locate(std::slice::from_mut(&mut problem));
        return Err(vec![problem]);
    }
    let machine = build_machine(dir, &document.root(), &mut problems);
    crate::graph::check(&machine, &mut problems);
    if problems.is_empty() {
        return Ok(machine);
    }
    document.locate(&mut problems);
    problems.sort_by(|a, b| {
        let place = |p: &Diagnostic| (p.file != MACHINE_FILE, p.file.clone(), p.line);
        place(a).cmp(&place(b))
    });
    problems.dedup();
    Err(problems)
}

fn check_format(root: &Table) -> Result<(), Diagnostic> {
    let problem = |message| Err(Diagnostic::new(MACHINE_FILE, "format", message));
    let Some(value) = root.get("format") else {
        return problem(say!(
            "missing; the first line of the file is format = {FORMAT_VERSION}",
            "faltou; a primeira linha do arquivo é format = {FORMAT_VERSION}",
            "falta; la primera línea del archivo es format = {FORMAT_VERSION}"
        ));
    };
    match root.integer("format", &mut Vec::new()) {
        Some(FORMAT_VERSION) => Ok(()),
        Some(newer) if newer > FORMAT_VERSION => problem(say!(
            "this flow uses format {newer}, and this version of the mod reads up to {FORMAT_VERSION}; update the mod",
            "este fluxo usa o formato {newer}, e esta versão do mod lê até o {FORMAT_VERSION}; atualize o mod",
            "este flujo usa el formato {newer}, y esta versión del mod lee hasta el {FORMAT_VERSION}; actualiza el mod"
        )),
        _ => {
            let got = value_kind(value);
            problem(say!(
                "expected {FORMAT_VERSION}, got {got}",
                "esperava {FORMAT_VERSION}, veio {got}",
                "esperaba {FORMAT_VERSION}, llegó {got}"
            ))
        }
    }
}

fn build_machine(dir: &Path, root: &Table, problems: &mut Vec<Diagnostic>) -> Machine {
    root.only(
        &[
            "format",
            "name",
            "version",
            "description",
            "params",
            "run",
            "roles",
            "types",
            "states",
        ],
        problems,
    );
    let name = root.required_text("name", problems).unwrap_or_default();
    if root.get("name").is_some_and(|name| name.as_str().is_some()) && !is_machine_name(&name) {
        let message = say!(
            "{name:?} is not a name for a flow; use lowercase letters, digits and -, up to 64 characters",
            "{name:?} não serve como nome de fluxo; use letras minúsculas, dígitos e -, até 64 caracteres",
            "{name:?} no sirve como nombre de flujo; usa letras minúsculas, dígitos y -, hasta 64 caracteres"
        );
        root.report("name", message, problems);
    }
    root.required("version", problems);
    let version = bounded(root, "version", 1, i64::MAX, problems).unwrap_or(1);
    root.required("description", problems);
    let description = filled_text(root, "description", problems).unwrap_or_default();

    let records = build_records(root, problems);
    let params = build_params(root, &records, problems);
    let run = build_run(root, problems);
    let roles = build_roles(root, problems);
    let context = dir
        .join(CONTEXT_FILE)
        .exists()
        .then(|| read_text_file(dir, CONTEXT_FILE, "", problems))
        .flatten();

    let mut states = Vec::new();
    if let Some(table) = root.table("states", problems) {
        for (id, _) in table.entries() {
            if let Some(state) = table.table(id, problems) {
                states.push(step::build_state(
                    dir, id, &state, &roles, &records, problems,
                ));
            }
        }
        let count = table.entries().count();
        if count > MAX_STATES {
            let message = say!(
                "at most {MAX_STATES} steps, and there are {count}",
                "no máximo {MAX_STATES} etapas, e há {count}",
                "como máximo {MAX_STATES} pasos, y hay {count}"
            );
            root.report("states", message, problems);
        }
    }
    Machine {
        dir: dir.to_path_buf(),
        name,
        version,
        description,
        params,
        run,
        records,
        context,
        states,
    }
}

/// The words of a name are joined by hyphens, and it does not end in one.
fn is_machine_name(text: &str) -> bool {
    is_state_id(text) && !text.ends_with('-')
}

fn is_state_id(text: &str) -> bool {
    text.len() <= 64 && types::is_word(text) && !text.contains('_')
}

/// A name usable as a Python identifier and a prompt placeholder.
pub(crate) fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// Reports `name`, an entry of `table`, when it is not an identifier.
fn check_identifier(table: &Table, name: &str, problems: &mut Vec<Diagnostic>) -> bool {
    let fits = is_identifier(name);
    if !fits {
        let message = say!(
            "{name:?} is not a valid name here; use lowercase letters, digits and _",
            "{name:?} não é um nome válido aqui; use letras minúsculas, dígitos e _",
            "{name:?} no es un nombre válido aquí; usa letras minúsculas, dígitos y _"
        );
        table.report(name, message, problems);
    }
    fits
}

/// The type of an output or of a field: `"text"`, or `{ type = "text", description = "..." }`. One that is
/// broken is reported and becomes `json`, which fits everywhere.
fn read_slot(table: &Table, key: &str, problems: &mut Vec<Diagnostic>) -> Slot {
    let mut slot = Slot {
        ty: Type::Json,
        optional: false,
        description: None,
    };
    match table.get(key) {
        Some(DeValue::String(text)) => match parse_slot(text) {
            Ok(parsed) => slot = parsed,
            Err(error) => table.report(key, error, problems),
        },
        Some(DeValue::Table(_)) => {
            if let Some(inner) = table.table(key, problems) {
                inner.only(&["type", "description"], problems);
                if let Some(text) = inner.required_text("type", problems) {
                    match parse_slot(&text) {
                        Ok(parsed) => slot = parsed,
                        Err(error) => inner.report("type", error, problems),
                    }
                }
                slot.description = filled_text(&inner, "description", problems)
                    .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "));
            }
        }
        Some(other) => {
            let got = value_kind(other);
            let message = say!(
                "expected a type, as \"text\" or {{ type = \"text\", description = \"...\" }}, got {got}",
                "esperava um tipo, como \"text\" ou {{ type = \"text\", description = \"...\" }}, veio {got}",
                "esperaba un tipo, como \"text\" o {{ type = \"text\", description = \"...\" }}, llegó {got}"
            );
            table.report(key, message, problems);
        }
        None => {}
    }
    slot
}

fn build_records(root: &Table, problems: &mut Vec<Diagnostic>) -> Records {
    let mut records = Records::default();
    let Some(table) = root.table("types", problems) else {
        return records;
    };
    for (name, _) in table.entries() {
        let Some(fields) = table.table(name, problems) else {
            continue;
        };
        if !types::is_word(name) || types::is_builtin(name) {
            let message = say!(
                "{name:?} cannot name a record; use a lowercase word that is not a type of the format",
                "{name:?} não pode ser o nome de um registro; use uma palavra minúscula que não seja um tipo do formato",
                "{name:?} no puede ser el nombre de un registro; usa una palabra en minúsculas que no sea un tipo del formato"
            );
            table.report(name, message, problems);
            continue;
        }
        if fields.entries().next().is_none() {
            let message = say!(
                "a record needs at least one field",
                "um registro precisa de pelo menos um campo",
                "un registro necesita al menos un campo"
            );
            table.report(name, message, problems);
        }
        let mut slots = Vec::new();
        for (field, _) in fields.entries() {
            if check_identifier(&fields, field, problems) {
                slots.push((field.to_string(), read_slot(&fields, field, problems)));
            }
        }
        records.0.insert(name.to_string(), slots);
    }
    for (name, fields) in &records.0 {
        for (field, slot) in fields {
            if let Some(error) = types::unknown_record(&slot.ty, &records) {
                table.report(&format!("{name}.{field}"), error, problems);
            }
        }
        if refers_to(&records, name, name, &mut BTreeSet::new()) {
            let message = say!(
                "a record cannot contain itself, directly or through another one",
                "um registro não pode conter a si mesmo, direto ou por meio de outro",
                "un registro no puede contenerse a sí mismo, directamente o a través de otro"
            );
            table.report(name, message, problems);
        }
    }
    records
}

fn refers_to(records: &Records, from: &str, target: &str, seen: &mut BTreeSet<String>) -> bool {
    if !seen.insert(from.to_string()) {
        return false;
    }
    records
        .fields(from)
        .unwrap_or_default()
        .iter()
        .any(|(_, slot)| {
            record_names(&slot.ty)
                .into_iter()
                .any(|name| name == target || refers_to(records, name, target, seen))
        })
}

fn build_params(root: &Table, records: &Records, problems: &mut Vec<Diagnostic>) -> Vec<Param> {
    let mut params = Vec::new();
    let Some(table) = root.table("params", problems) else {
        return params;
    };
    for (name, _) in table.entries() {
        let is_name = check_identifier(&table, name, problems);
        let Some(param) = table.table(name, problems) else {
            continue;
        };
        param.only(&["type", "default", "description"], problems);
        param.required("type", problems);
        let slot = read_slot(&param, "type", problems);
        if slot.optional {
            let message = say!(
                "a parameter has no ?; give it a default to make it optional",
                "um parâmetro não tem ?; dê um default para ele ser opcional",
                "un parámetro no lleva ?; dale un default para que sea opcional"
            );
            param.report("type", message, problems);
        }
        let mut ty = slot.ty;
        if let Some(error) = types::unknown_record(&ty, records) {
            param.report("type", error, problems);
            ty = Type::Json;
        }
        let default = param.get("default").map(to_json);
        if let Some(value) = &default
            && let Err(error) = check_value(&ty, value, records, "default")
        {
            param.report(&error.path, error.reason, problems);
        }
        let description = param.text("description", problems);
        if is_name {
            params.push(Param {
                name: name.to_string(),
                ty,
                default,
                description,
            });
        }
    }
    params
}

fn build_run(root: &Table, problems: &mut Vec<Diagnostic>) -> RunSettings {
    let Some(run) = root.table("run", problems) else {
        return RunSettings::default();
    };
    run.only(
        &[
            "budget",
            "max_parallel",
            "max_children",
            "max_transitions",
            "failure_policy",
        ],
        problems,
    );
    RunSettings {
        budget_ms: duration(&run, "budget", problems),
        max_parallel: bounded(&run, "max_parallel", 1, MAX_PARALLEL, problems),
        max_children: bounded(&run, "max_children", 1, MAX_CHILDREN, problems),
        max_transitions: bounded(&run, "max_transitions", 1, MAX_TRANSITIONS, problems),
        failure_policy: policy(&run, problems),
    }
}

/// The model of each role, or `None` when it is broken.
type Roles = BTreeMap<String, Option<String>>;

fn build_roles(root: &Table, problems: &mut Vec<Diagnostic>) -> Roles {
    let mut roles = Roles::new();
    let Some(table) = root.table("roles", problems) else {
        return roles;
    };
    for (name, _) in table.entries() {
        let model = table.table(name, problems).and_then(|role| {
            role.only(&["model"], problems);
            role.required("model", problems);
            read_model(&role, problems)
        });
        roles.insert(name.to_string(), model);
    }
    roles
}

const MODELS: [&str; 4] = ["haiku", "sonnet", "opus", "fable"];

/// What the mod can ask Claude Code for.
fn read_model(table: &Table, problems: &mut Vec<Diagnostic>) -> Option<String> {
    let model = table.text("model", problems)?;
    let accepted = MODELS.contains(&model.as_str())
        || model
            .strip_prefix("claude-")
            .is_some_and(|rest| !rest.is_empty());
    if accepted {
        return Some(model);
    }
    let hint = did_you_mean(&model, MODELS);
    let message = say!(
        "{model:?} is not a model that runs here{hint}; use haiku, sonnet, opus, fable or a claude-* id",
        "{model:?} não é um modelo que roda aqui{hint}; use haiku, sonnet, opus, fable ou um id claude-*",
        "{model:?} no es un modelo que se ejecute aquí{hint}; usa haiku, sonnet, opus, fable o un id claude-*"
    );
    table.report("model", message, problems);
    None
}

/// A text with something in it.
fn filled_text(table: &Table, key: &str, problems: &mut Vec<Diagnostic>) -> Option<String> {
    let text = table.text(key, problems)?;
    if text.trim().is_empty() {
        let message = say!(
            "cannot be empty",
            "não pode ficar vazio",
            "no puede quedar vacío"
        );
        table.report(key, message, problems);
        return None;
    }
    Some(text)
}

fn duration(table: &Table, key: &str, problems: &mut Vec<Diagnostic>) -> Option<u64> {
    let text = table.text(key, problems)?;
    parse_duration_ms(&text)
        .map_err(|error| table.report(key, error, problems))
        .ok()
}

fn bounded(
    table: &Table,
    key: &str,
    low: i64,
    high: i64,
    problems: &mut Vec<Diagnostic>,
) -> Option<u64> {
    let value = table.integer(key, problems)?;
    if (low..=high).contains(&value) {
        return u64::try_from(value).ok();
    }
    let message = if high == i64::MAX {
        say!(
            "must be {low} or more, got {value}",
            "precisa ser {low} ou mais, veio {value}",
            "debe ser {low} o más, llegó {value}"
        )
    } else {
        say!(
            "must be {low} to {high}, got {value}",
            "precisa ser de {low} a {high}, veio {value}",
            "debe ser de {low} a {high}, llegó {value}"
        )
    };
    table.report(key, message, problems);
    None
}

fn policy(table: &Table, problems: &mut Vec<Diagnostic>) -> Option<FailurePolicy> {
    let text = table.text("failure_policy", problems)?;
    let parsed = FailurePolicy::parse(&text);
    if parsed.is_none() {
        let hint = did_you_mean(&text, FailurePolicy::NAMES);
        let names = FailurePolicy::NAMES.join(", ");
        let message = say!(
            "{text:?} is not a failure policy{hint}; use one of {names}",
            "{text:?} não é uma política de falha{hint}; use uma destas: {names}",
            "{text:?} no es una política de fallos{hint}; usa una de estas: {names}"
        );
        table.report("failure_policy", message, problems);
    }
    parsed
}

/// Reads a UTF-8 file that `at`, in `machine.toml`, names. The path stays inside the folder.
fn read_text_file(
    dir: &Path,
    relative: &str,
    at: &str,
    problems: &mut Vec<Diagnostic>,
) -> Option<String> {
    let path = Path::new(relative);
    let full = dir.join(path);
    let is_inside = !relative.is_empty()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        // A link (`prompts/a.md -> /tmp/secret`) would take an outside file to the prompt of a subagent.
        // What does not exist has no real path, and the read below reports it.
        && match (dir.canonicalize(), full.canonicalize()) {
            (Ok(dir), Ok(full)) => full.starts_with(dir),
            _ => true,
        };
    if !is_inside {
        let message = say!(
            "{relative:?} must be a file inside the folder of the flow, with a relative path",
            "{relative:?} precisa ser um arquivo dentro da pasta do fluxo, com caminho relativo",
            "{relative:?} debe ser un archivo dentro de la carpeta del flujo, con ruta relativa"
        );
        problems.push(Diagnostic::new(MACHINE_FILE, at, message));
        return None;
    }
    let bytes = match std::fs::read(&full) {
        Ok(bytes) => bytes,
        Err(error) => {
            let message = say!(
                "cannot read {relative}: {error}",
                "não consegui ler {relative}: {error}",
                "no pude leer {relative}: {error}"
            );
            problems.push(Diagnostic::new(MACHINE_FILE, at, message));
            return None;
        }
    };
    let message = match String::from_utf8(bytes) {
        Ok(text) if !text.trim().is_empty() => return Some(text),
        Ok(_) => say!(
            "the file is empty",
            "o arquivo está vazio",
            "el archivo está vacío"
        ),
        Err(_) => say!(
            "the file is not UTF-8 text",
            "o arquivo não é um texto UTF-8",
            "el archivo no es un texto UTF-8"
        ),
    };
    problems.push(Diagnostic::new(relative, "", message));
    None
}

#[cfg(test)]
mod tests;
