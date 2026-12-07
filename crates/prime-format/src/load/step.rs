//! One step of `[states]`, with the files it names.

use std::collections::BTreeSet;
use std::path::Path;

use crate::document::{Document, Table, repeated};
use crate::limits::{FOREACH_MAX, MAX_ENTRIES, MAX_PYTHON_MS, MAX_RETRIES};
use crate::machine::{
    Agent, Diagnostic, Foreach, Input, Output, PythonCall, Route, Rubric, RubricRule, State, Work,
};
use crate::say;
use crate::suggest::{did_you_mean, listed};
use crate::types::{self, Records, Type};

use super::{
    Roles, bounded, check_identifier, duration, filled_text, is_identifier, is_state_id, policy,
    read_model, read_slot, read_text_file,
};

const LABEL_MAX_CHARS: usize = 64;
const SEVERITIES: [&str; 4] = ["blocker", "major", "minor", "nit"];

/// Python's lowercase keywords. An output name is a name a Python step can use as a variable.
const PYTHON_KEYWORDS: [&str; 32] = [
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif",
    "else", "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda",
    "nonlocal", "not", "or", "pass", "raise", "return", "try", "while", "with", "yield",
];

pub(super) fn build_state(
    dir: &Path,
    id: &str,
    table: &Table,
    roles: &Roles,
    records: &Records,
    problems: &mut Vec<Diagnostic>,
) -> State {
    table.only(
        &[
            "entry",
            "kind",
            "agent",
            "run",
            "inputs",
            "outputs",
            "next",
            "route",
            "join",
            "max_entries",
            "retries",
            "budget",
            "failure_policy",
            "foreach",
        ],
        problems,
    );
    if !is_state_id(id) {
        let message = say!(
            "{id:?} is not a name for a step; use lowercase letters, digits and -, up to 64 characters",
            "{id:?} não serve como nome de etapa; use letras minúsculas, dígitos e -, até 64 caracteres",
            "{id:?} no sirve como nombre de paso; usa letras minúsculas, dígitos y -, hasta 64 caracteres"
        );
        table.report("", message, problems);
    }
    let work = build_work(dir, table, roles, problems);
    let budget_ms = duration(table, "budget", problems);
    if matches!(work, Work::Python(_)) && budget_ms.is_some_and(|ms| ms > MAX_PYTHON_MS) {
        let message = say!(
            "a Python step takes at most 9 minutes",
            "uma etapa Python leva no máximo 9 minutos",
            "un paso de Python dura como máximo 9 minutos"
        );
        table.report("budget", message, problems);
    }
    State {
        id: id.to_string(),
        entry: table.flag("entry", problems),
        inputs: build_inputs(table, problems),
        outputs: build_outputs(table, &work, records, problems),
        next: table.texts("next", problems),
        route: build_route(table, problems),
        join: table.texts("join", problems),
        max_entries: bounded(table, "max_entries", 1, MAX_ENTRIES, problems),
        retries: bounded(table, "retries", 0, MAX_RETRIES, problems),
        budget_ms,
        failure_policy: policy(table, problems),
        foreach: build_foreach(table, problems),
        work,
    }
}

/// A broken work becomes an empty one of the same kind.
fn build_work(dir: &Path, table: &Table, roles: &Roles, problems: &mut Vec<Diagnostic>) -> Work {
    let (has_agent, has_run) = (table.get("agent").is_some(), table.get("run").is_some());
    let is_python = match table.text("kind", problems).as_deref() {
        Some("python") => true,
        Some(other) => {
            let message = say!(
                "{other:?} is not a kind of step; use \"python\", or leave it out for a subagent",
                "{other:?} não é um tipo de etapa; use \"python\", ou deixe de fora para um subagente",
                "{other:?} no es un tipo de paso; usa \"python\", o déjalo fuera para un subagente"
            );
            table.report("kind", message, problems);
            has_run
        }
        // The other kind was probably meant, and the key is what is missing.
        None if has_run && !has_agent && table.get("kind").is_none() => {
            let message = say!(
                "a step with run also needs kind = \"python\"",
                "uma etapa com run também precisa de kind = \"python\"",
                "un paso con run también necesita kind = \"python\""
            );
            table.report("run", message, problems);
            true
        }
        None => has_run && !has_agent,
    };
    if is_python {
        if has_agent {
            let message = say!(
                "a Python step has run, not agent",
                "uma etapa Python tem run, não agent",
                "un paso de Python tiene run, no agent"
            );
            table.report("agent", message, problems);
        } else if !has_run {
            let message = say!(
                "a Python step needs run = \"nodes/<file>.py:<function>\"",
                "uma etapa Python precisa de run = \"nodes/<arquivo>.py:<função>\"",
                "un paso de Python necesita run = \"nodes/<archivo>.py:<función>\""
            );
            table.report("", message, problems);
        }
        return Work::Python(build_python(dir, table, problems).unwrap_or_default());
    }
    if !has_agent {
        let message = say!(
            "a step needs agent = {{ prompt = \"prompts/<file>.md\" }}, or kind = \"python\" and run",
            "uma etapa precisa de agent = {{ prompt = \"prompts/<arquivo>.md\" }}, ou de kind = \"python\" e run",
            "un paso necesita agent = {{ prompt = \"prompts/<archivo>.md\" }}, o kind = \"python\" y run"
        );
        table.report("", message, problems);
    } else if has_run {
        let message = say!(
            "run is for a Python step, and this one has agent",
            "run é para uma etapa Python, e esta tem agent",
            "run es para un paso de Python, y este tiene agent"
        );
        table.report("run", message, problems);
    }
    let agent = table
        .table("agent", problems)
        .map(|agent| build_agent(dir, &agent, roles, problems));
    Work::Agent(agent.unwrap_or_default())
}

fn build_inputs(table: &Table, problems: &mut Vec<Diagnostic>) -> Vec<Input> {
    let mut inputs = Vec::new();
    let Some(table) = table.table("inputs", problems) else {
        return inputs;
    };
    for (name, _) in table.entries() {
        if !check_identifier(&table, name, problems) {
            continue;
        }
        let Some(from) = table.text(name, problems) else {
            continue;
        };
        let reference = from.strip_suffix('?');
        let optional = reference.is_some();
        match reference.unwrap_or(&from).split_once('.') {
            Some((state, port)) if !state.is_empty() && !port.is_empty() && !port.contains('.') => {
                inputs.push(Input {
                    name: name.to_string(),
                    state: state.to_string(),
                    port: port.to_string(),
                    optional,
                });
            }
            _ => {
                let message = say!(
                    "{from:?} must be an output of a step, as \"<step>.<output>\" (with ? at the end when it is optional)",
                    "{from:?} precisa ser a saída de uma etapa, como \"<etapa>.<saída>\" (com ? no fim quando for opcional)",
                    "{from:?} debe ser la salida de un paso, como \"<paso>.<salida>\" (con ? al final cuando sea opcional)"
                );
                table.report(name, message, problems);
            }
        }
    }
    inputs
}

fn build_outputs(
    table: &Table,
    work: &Work,
    records: &Records,
    problems: &mut Vec<Diagnostic>,
) -> Vec<Output> {
    let mut outputs = Vec::new();
    let Some(table) = table.table("outputs", problems) else {
        return outputs;
    };
    for (name, _) in table.entries() {
        if !check_identifier(&table, name, problems) {
            continue;
        }
        if PYTHON_KEYWORDS.contains(&name) {
            let message = say!(
                "{name:?} is a word of Python; use another name",
                "{name:?} é uma palavra do Python; use outro nome",
                "{name:?} es una palabra de Python; usa otro nombre"
            );
            table.report(name, message, problems);
            continue;
        }
        let mut slot = read_slot(&table, name, problems);
        let error = if let Some(error) = types::unknown_record(&slot.ty, records) {
            Some(error)
        } else if let Some(path) = nested_file(
            &slot.ty,
            records,
            name.to_string(),
            false,
            &mut BTreeSet::new(),
        ) {
            Some(say!(
                "a file inside a list or a record ({path}) is not copied on delivery; make each file an output of its own",
                "um arquivo dentro de uma lista ou de um registro ({path}) não é copiado na entrega; faça de cada arquivo uma saída própria",
                "un archivo dentro de una lista o de un registro ({path}) no se copia en la entrega; haz de cada archivo una salida propia"
            ))
        } else if matches!(work, Work::Python(_)) && slot.ty == Type::File {
            Some(say!(
                "a Python step cannot have a file output; only what a subagent delivers is copied",
                "uma etapa Python não pode ter uma saída file; só o que um subagente entrega é copiado",
                "un paso de Python no puede tener una salida file; solo se copia lo que entrega un subagente"
            ))
        } else {
            None
        };
        if let Some(error) = error {
            table.report(name, error, problems);
            slot.ty = Type::Json;
        }
        outputs.push(Output {
            name: name.to_string(),
            slot,
        });
    }
    outputs
}

/// The path of a `file` inside a list or a record of `ty` (`report[]`, `report.findings[].at`). Only an
/// output of type `file` is copied on delivery, so a nested one would reach the later steps as the path of
/// the subagent that wrote it.
fn nested_file(
    ty: &Type,
    records: &Records,
    path: String,
    nested: bool,
    seen: &mut BTreeSet<String>,
) -> Option<String> {
    match ty {
        Type::File => nested.then_some(path),
        Type::List(item) => nested_file(item, records, format!("{path}[]"), true, seen),
        Type::Record(name) if seen.insert(name.clone()) => records
            .fields(name)
            .unwrap_or_default()
            .iter()
            .find_map(|(field, slot)| {
                nested_file(&slot.ty, records, format!("{path}.{field}"), true, seen)
            }),
        _ => None,
    }
}

fn build_foreach(table: &Table, problems: &mut Vec<Diagnostic>) -> Option<Foreach> {
    let foreach = table.table("foreach", problems)?;
    foreach.only(&["over", "max"], problems);
    let over = foreach.required_text("over", problems);
    foreach.required("max", problems);
    let max = bounded(&foreach, "max", 1, FOREACH_MAX, problems);
    Some(Foreach {
        over: over?,
        max: max.unwrap_or(1),
    })
}

fn build_route(table: &Table, problems: &mut Vec<Diagnostic>) -> Option<Route> {
    let mut arms = table.pairs("route", problems)?;
    let route = table.table("route", problems)?;
    let Some(on) = route.get("on") else {
        let message = say!(
            "a route needs on = \"<output>\", or \"<output>.<field>\"",
            "um route precisa de on = \"<saída>\", ou \"<saída>.<campo>\"",
            "un route necesita on = \"<salida>\", o \"<salida>.<campo>\""
        );
        table.report("route", message, problems);
        return None;
    };
    arms.retain(|(value, _)| value != "on");
    if route.entries().count() == 1 {
        let message = say!(
            "a route needs a <value> = \"<step>\" for each value",
            "um route precisa de um <valor> = \"<etapa>\" para cada valor",
            "un route necesita un <valor> = \"<paso>\" para cada valor"
        );
        table.report("route", message, problems);
        return None;
    }
    let on = on.as_str()?;
    let (port, field) = match on.split_once('.') {
        Some((port, field)) => (port, Some(field.to_string())),
        None => (on, None),
    };
    Some(Route {
        port: port.to_string(),
        field,
        arms,
    })
}

fn build_agent(dir: &Path, table: &Table, roles: &Roles, problems: &mut Vec<Diagnostic>) -> Agent {
    table.only(&["prompt", "role", "model", "name", "rubric"], problems);
    let own = read_model(table, problems);
    let role = table.text("role", problems);
    if role.is_some() && table.get("model").is_some() {
        let message = say!(
            "use role or model, not both",
            "use role ou model, não os dois",
            "usa role o model, no los dos"
        );
        table.report("role", message, problems);
    }
    let role_model = role.and_then(|role| {
        if let Some(model) = roles.get(&role) {
            return model.clone();
        }
        let names = || roles.keys().map(String::as_str);
        let (hint, known) = (did_you_mean(&role, names()), listed(names()));
        let message = say!(
            "there is no role {role:?}{hint}; [roles] has: {known}",
            "não existe o papel {role:?}{hint}; [roles] tem: {known}",
            "no existe el rol {role:?}{hint}; [roles] tiene: {known}"
        );
        table.report("role", message, problems);
        None
    });

    let label = filled_text(table, "name", problems);
    if label
        .as_ref()
        .is_some_and(|label| label.chars().count() > LABEL_MAX_CHARS)
    {
        let message = say!(
            "at most {LABEL_MAX_CHARS} characters",
            "no máximo {LABEL_MAX_CHARS} caracteres",
            "como máximo {LABEL_MAX_CHARS} caracteres"
        );
        table.report("name", message, problems);
    }

    let prompt_file = table.required_text("prompt", problems).unwrap_or_default();
    let mut prompt = None;
    if Path::new(&prompt_file)
        .extension()
        .is_some_and(|ext| ext == "md")
    {
        prompt = read_text_file(dir, &prompt_file, &table.path("prompt"), problems);
    } else if table
        .get("prompt")
        .is_some_and(|prompt| prompt.as_str().is_some())
    {
        let message = say!(
            "{prompt_file:?} must be a Markdown file, as \"prompts/<name>.md\"",
            "{prompt_file:?} precisa ser um arquivo Markdown, como \"prompts/<nome>.md\"",
            "{prompt_file:?} debe ser un archivo Markdown, como \"prompts/<nombre>.md\""
        );
        table.report("prompt", message, problems);
    }
    let rubric = table
        .text("rubric", problems)
        .and_then(|file| load_rubric(dir, &file, &table.path("rubric"), problems));
    Agent {
        prompt_file,
        prompt: prompt.unwrap_or_default(),
        model: own.or(role_model),
        label,
        rubric,
    }
}

fn load_rubric(dir: &Path, file: &str, at: &str, problems: &mut Vec<Diagnostic>) -> Option<Rubric> {
    let text = read_text_file(dir, file, at, problems)?;
    let document = match Document::parse(file, &text) {
        Ok(document) => document,
        Err(problem) => {
            problems.push(problem);
            return None;
        }
    };
    let mut found = Vec::new();
    let root = document.root();
    root.only(&["rule"], &mut found);
    let tables = root.tables("rule", &mut found);
    if tables.is_empty() && found.is_empty() {
        let message = say!(
            "a rubric needs at least one [[rule]]",
            "uma rubrica precisa de pelo menos uma [[rule]]",
            "una rúbrica necesita al menos una [[rule]]"
        );
        root.report("", message, &mut found);
    }
    let mut rules: Vec<RubricRule> = Vec::new();
    for table in tables {
        table.only(&["id", "check", "default"], &mut found);
        let id = table.required_text("id", &mut found);
        if let Some(id) = &id {
            if !id.split('.').all(types::is_word) {
                let message = say!(
                    "{id:?} is not an id for a rule; use lowercase words joined by dots, as tests.unpinned",
                    "{id:?} não serve como id de regra; use palavras minúsculas ligadas por pontos, como tests.unpinned",
                    "{id:?} no sirve como id de regla; usa palabras en minúsculas unidas por puntos, como tests.unpinned"
                );
                table.report("id", message, &mut found);
            } else if rules.iter().any(|rule| rule.id == *id) {
                let message = twice(id);
                table.report("id", message, &mut found);
            }
        }
        table.required("check", &mut found);
        let check = filled_text(&table, "check", &mut found);
        let default = table.required_text("default", &mut found);
        if let Some(default) = &default
            && !SEVERITIES.contains(&default.as_str())
        {
            let hint = did_you_mean(default, SEVERITIES);
            let known = SEVERITIES.join(", ");
            let message = say!(
                "{default:?} is not a severity{hint}; use one of {known}",
                "{default:?} não é uma gravidade{hint}; use uma destas: {known}",
                "{default:?} no es una gravedad{hint}; usa una de estas: {known}"
            );
            table.report("default", message, &mut found);
        }
        rules.push(RubricRule {
            id: id.unwrap_or_default(),
            check: check.unwrap_or_default(),
            line: document.line_of(&table.path("check")).unwrap_or(1),
            default: default.unwrap_or_default(),
        });
    }
    document.locate(&mut found);
    problems.append(&mut found);
    Some(Rubric {
        file: file.to_string(),
        rules,
    })
}

/// The message for a name that comes a second time in a list.
pub(crate) fn twice(name: &str) -> String {
    say!(
        "{name:?} appears twice",
        "{name:?} aparece duas vezes",
        "{name:?} aparece dos veces"
    )
}

/// Reports what comes twice in the list `key` of the step.
pub(crate) fn repeats(names: &[String]) -> impl Iterator<Item = String> {
    repeated(names).into_iter().map(twice)
}

fn build_python(dir: &Path, table: &Table, problems: &mut Vec<Diagnostic>) -> Option<PythonCall> {
    let target = table.text("run", problems)?;
    let found = target.rsplit_once(':').filter(|(file, function)| {
        let stem = Path::new(file).file_stem().and_then(|stem| stem.to_str());
        Path::new(file).extension().is_some_and(|ext| ext == "py")
            && stem.is_some_and(is_identifier)
            && is_identifier(function)
    });
    let Some((file, function)) = found else {
        let message = say!(
            "{target:?} must be \"<file>.py:<function>\", both names with lowercase letters, digits and _",
            "{target:?} precisa ser \"<arquivo>.py:<função>\", os dois nomes com letras minúsculas, dígitos e _",
            "{target:?} debe ser \"<archivo>.py:<función>\", los dos nombres con letras minúsculas, dígitos y _"
        );
        table.report("run", message, problems);
        return None;
    };
    let source = read_text_file(dir, file, &table.path("run"), problems)?;
    let functions: Vec<&str> = source
        .lines()
        .filter_map(|line| {
            let line = line.strip_prefix("async ").unwrap_or(line);
            Some(line.strip_prefix("def ")?.split_once('(')?.0.trim())
        })
        .collect();
    if !functions.contains(&function) {
        let names = || functions.iter().copied();
        let (hint, known) = (did_you_mean(function, names()), listed(names()));
        let message = say!(
            "there is no function {function:?} in {file}{hint}; it has: {known}",
            "não existe a função {function:?} em {file}{hint}; ele tem: {known}",
            "no existe la función {function:?} en {file}{hint}; tiene: {known}"
        );
        table.report("run", message, problems);
        return None;
    }
    Some(PythonCall {
        file: file.to_string(),
        function: function.to_string(),
    })
}
