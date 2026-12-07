//! Checks on how the steps fit together.
//!
//! Every input names a real output, every route covers every value of the type it switches on, and every
//! join is waited for by its members. Once all of that holds, [`crate::paths`] follows the flow itself.

use std::collections::BTreeMap;

use crate::document::line_at;
use crate::load::step::repeats;
use crate::load::{CONTEXT_FILE, MACHINE_FILE, is_identifier};
use crate::machine::{Diagnostic, Input, Machine, Route, State, Work};
use crate::say;
use crate::suggest::{did_you_mean, listed};
use crate::types::{Type, describe};

/// Adds what it finds to `problems`, which comes with what loading found.
pub(crate) fn check(machine: &Machine, problems: &mut Vec<Diagnostic>) {
    let mut graph = Graph {
        machine,
        broken: problems
            .iter()
            .filter(|problem| problem.file == MACHINE_FILE)
            .map(|problem| problem.at.clone())
            .collect(),
        problems,
    };
    graph.check_whole();
    for state in &machine.states {
        graph.check_inputs(state);
        graph.check_limits(state);
        graph.check_next(state);
        if let Some(route) = &state.route {
            graph.check_route(state, route);
        }
        graph.check_join(state);
        graph.check_texts(state);
    }
    // The paths of a flow with a wrong name in it say nothing.
    if problems.iter().all(|problem| problem.file != MACHINE_FILE) {
        crate::paths::check(machine, problems);
    }
}

struct Graph<'a> {
    machine: &'a Machine,
    /// Where loading found a problem.
    broken: Vec<String>,
    problems: &'a mut Vec<Diagnostic>,
}

impl<'a> Graph<'a> {
    fn report(&mut self, state: &State, key: &str, message: String) {
        let id = &state.id;
        let at = if key.is_empty() {
            format!("states.{id}")
        } else {
            format!("states.{id}.{key}")
        };
        self.problems
            .push(Diagnostic::new(MACHINE_FILE, at, message));
    }

    /// Whether loading already has a problem with `section` or with this name in it. Then what the name
    /// means is not known, and a second error about it would only confuse.
    fn is_unsure(&self, section: &str, name: &str) -> bool {
        self.broken.iter().any(|at| {
            at == section
                || at
                    .strip_prefix(section)
                    .and_then(|rest| rest.strip_prefix('.'))
                    .and_then(|rest| rest.strip_prefix(name))
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
        })
    }

    /// The step of this name; reports one that does not exist.
    fn find(&mut self, from: &State, key: &str, id: &str) -> Option<&'a State> {
        let found = self.machine.state(id);
        if found.is_none() && !self.is_unsure("states", id) {
            let names = || self.machine.states.iter().map(|state| state.id.as_str());
            let (hint, known) = (did_you_mean(id, names()), listed(names()));
            let message = say!(
                "there is no step {id:?}{hint}; the flow has: {known}",
                "não existe a etapa {id:?}{hint}; o fluxo tem: {known}",
                "no existe el paso {id:?}{hint}; el flujo tiene: {known}"
            );
            self.report(from, key, message);
        }
        found
    }

    fn check_whole(&mut self) {
        let states = &self.machine.states;
        if states.is_empty() {
            if !self.broken.iter().any(|at| at.starts_with("states")) {
                let message = say!(
                    "a flow needs at least one step, as [states.<name>]",
                    "um fluxo precisa de pelo menos uma etapa, como [states.<nome>]",
                    "un flujo necesita al menos un paso, como [states.<nombre>]"
                );
                self.problems
                    .push(Diagnostic::new(MACHINE_FILE, "states", message));
            }
        } else if !states.iter().any(|state| state.entry) {
            let message = say!(
                "no step starts the flow; put entry = true in the first one",
                "nenhuma etapa começa o fluxo; ponha entry = true na primeira",
                "ningún paso empieza el flujo; pon entry = true en el primero"
            );
            self.problems
                .push(Diagnostic::new(MACHINE_FILE, "states", message));
        }
        let mut labels: BTreeMap<&str, &str> = BTreeMap::new();
        for state in states {
            if let Work::Agent(agent) = &state.work
                && let Some(label) = &agent.label
                && let Some(first) = labels.insert(label, &state.id)
            {
                let message = say!(
                    "{label:?} is already the name in the step {first:?}",
                    "{label:?} já é o nome na etapa {first:?}",
                    "{label:?} ya es el nombre en el paso {first:?}"
                );
                self.report(state, "agent.name", message);
            }
        }
    }

    fn check_inputs(&mut self, state: &State) {
        for input in &state.inputs {
            let name = &input.name;
            let key = format!("inputs.{name}");
            if self.machine.param(name).is_some() {
                let message = say!(
                    "{name:?} is also a parameter; give the input another name",
                    "{name:?} também é um parâmetro; dê outro nome à entrada",
                    "{name:?} también es un parámetro; dale otro nombre a la entrada"
                );
                self.report(state, &key, message);
            }
            if state.entry && !input.optional {
                let message = say!(
                    "this step starts the flow, and nothing has been delivered yet; add ? at the end",
                    "esta etapa começa o fluxo, e ainda não há nada entregue; ponha ? no fim",
                    "este paso empieza el flujo, y todavía no hay nada entregado; pon ? al final"
                );
                self.report(state, &key, message);
            } else if input.state == state.id && !input.optional {
                let message = say!(
                    "a step cannot require what it delivers itself; add ? at the end",
                    "uma etapa não pode exigir o que ela mesma entrega; ponha ? no fim",
                    "un paso no puede exigir lo que él mismo entrega; pon ? al final"
                );
                self.report(state, &key, message);
            }
            let Some(source) = self.find(state, &key, &input.state) else {
                continue;
            };
            self.check_output(state, &key, input, source);
        }
    }

    fn check_output(&mut self, state: &State, key: &str, input: &Input, source: &State) {
        let Input {
            state: from, port, ..
        } = input;
        let Some(output) = source.output(port) else {
            if !self.is_unsure(&format!("states.{from}.outputs"), port) {
                let message = missing_output(from, port, source);
                self.report(state, key, message);
            }
            return;
        };
        if output.slot.optional && !input.optional {
            let message = say!(
                "{from}.{port} is optional, so this input is too; add ? at the end",
                "{from}.{port} é opcional, então esta entrada também é; ponha ? no fim",
                "{from}.{port} es opcional, así que esta entrada también; pon ? al final"
            );
            self.report(state, key, message);
        }
    }

    fn check_limits(&mut self, state: &State) {
        // The flow would pause before the step ran out of time.
        if let (Some(budget), Some(run)) = (state.budget_ms, self.machine.run.budget_ms)
            && budget > run
        {
            let message = say!(
                "more than the budget of the whole flow; raise run.budget or lower this one",
                "maior que o tempo do fluxo inteiro; aumente run.budget ou diminua este",
                "mayor que el tiempo del flujo entero; aumenta run.budget o reduce este"
            );
            self.report(state, "budget", message);
        }
        let Some(foreach) = &state.foreach else {
            return;
        };
        if matches!(state.work, Work::Command(_)) {
            let message = say!(
                "only a step with a subagent can have foreach",
                "só uma etapa com subagente pode ter foreach",
                "solo un paso con subagente puede tener foreach"
            );
            self.report(state, "foreach", message);
        }
        let over = &foreach.over;
        let Some(input) = state.input(over) else {
            if !self.is_unsure(&format!("states.{}.inputs", state.id), over) {
                let names = || state.inputs.iter().map(|input| input.name.as_str());
                let (hint, known) = (did_you_mean(over, names()), listed(names()));
                let message = say!(
                    "{over:?} is not an input of this step{hint}; it has: {known}",
                    "{over:?} não é uma entrada desta etapa{hint}; ela tem: {known}",
                    "{over:?} no es una entrada de este paso{hint}; tiene: {known}"
                );
                self.report(state, "foreach.over", message);
            }
            return;
        };
        let Some((source, output)) = self
            .machine
            .state(&input.state)
            .and_then(|source| Some((source, source.output(&input.port)?)))
        else {
            return;
        };
        // What a step with foreach delivers is already one list, except for texts, which become one text.
        let is_list = match &output.slot.ty {
            Type::List(_) | Type::Json => true,
            Type::Text => false,
            _ => source.foreach.is_some(),
        };
        if !is_list {
            let kind = describe(&output.slot.ty);
            let message = say!(
                "{input} is not a list: {kind}",
                "{input} não é uma lista: {kind}",
                "{input} no es una lista: {kind}"
            );
            self.report(state, "foreach.over", message);
        }
    }

    fn check_next(&mut self, state: &State) {
        if !state.next.is_empty() && state.route.is_some() {
            let message = say!(
                "use next or route, not both",
                "use next ou route, não os dois",
                "usa next o route, no los dos"
            );
            self.report(state, "route", message);
        }
        for message in repeats(&state.next) {
            self.report(state, "next", message);
        }
        for target in &state.next {
            let Some(found) = self.find(state, "next", target) else {
                continue;
            };
            if !found.join.is_empty() && !found.join.contains(&state.id) {
                let (id, members) = (&state.id, found.join.join(", "));
                let message = say!(
                    "{target} waits for {members}; put {id} in its join too, or go to another step",
                    "{target} espera por {members}; ponha {id} no join dela também, ou vá para outra etapa",
                    "{target} espera a {members}; pon {id} en su join también, o ve a otro paso"
                );
                self.report(state, "next", message);
            }
        }
    }

    fn check_route(&mut self, state: &State, route: &Route) {
        if let Some(values) = self.routed_values(state, route) {
            let known = values.join(", ");
            let missing: Vec<&str> = values
                .iter()
                .map(String::as_str)
                .filter(|value| !route.arms.iter().any(|(arm, _)| arm == value))
                .collect();
            if !missing.is_empty() {
                let missing = missing.join(", ");
                let message = say!(
                    "every value needs a step, and these have none: {missing}",
                    "todo valor precisa de uma etapa, e estes não têm: {missing}",
                    "cada valor necesita un paso, y estos no lo tienen: {missing}"
                );
                self.report(state, "route", message);
            }
            for (value, _) in &route.arms {
                if !values.contains(value) {
                    let (port, hint) = (&route.port, did_you_mean(value, missing.iter().copied()));
                    let message = say!(
                        "{value:?} is not a value of {port}{hint}; it has: {known}",
                        "{value:?} não é um valor de {port}{hint}; ele tem: {known}",
                        "{value:?} no es un valor de {port}{hint}; tiene: {known}"
                    );
                    self.report(state, &format!("route.{value}"), message);
                }
            }
        }
        for (value, target) in &route.arms {
            let key = format!("route.{value}");
            if let Some(found) = self.find(state, &key, target)
                && !found.join.is_empty()
            {
                let message = say!(
                    "{target} is a join, and a join is reached only with next",
                    "{target} é uma junção, e só se chega a uma junção com next",
                    "{target} es una unión, y a una unión solo se llega con next"
                );
                self.report(state, &key, message);
            }
        }
    }

    /// The values a route has to cover, or `None` when what it switches on is wrong.
    fn routed_values(&mut self, state: &State, route: &Route) -> Option<Vec<String>> {
        let port = &route.port;
        if self.is_unsure(&format!("states.{}.outputs", state.id), port) {
            return None;
        }
        let Some(output) = state.output(port) else {
            let message = missing_output(&state.id, port, state);
            self.report(state, "route.on", message);
            return None;
        };
        let mut slot = &output.slot;
        if let Some(field) = &route.field {
            let Type::Record(record) = &slot.ty else {
                let message = say!(
                    "{port} is not a record, so it has no field {field:?}",
                    "{port} não é um registro, então não tem o campo {field:?}",
                    "{port} no es un registro, así que no tiene el campo {field:?}"
                );
                self.report(state, "route.on", message);
                return None;
            };
            if self.is_unsure(&format!("types.{record}"), field) {
                return None;
            }
            let fields = self.machine.records.fields(record).unwrap_or_default();
            let Some((_, inner)) = fields.iter().find(|(name, _)| name == field) else {
                let names = || fields.iter().map(|(name, _)| name.as_str());
                let (hint, known) = (did_you_mean(field, names()), listed(names()));
                let message = say!(
                    "{record} has no field {field:?}{hint}; it has: {known}",
                    "{record} não tem o campo {field:?}{hint}; ele tem: {known}",
                    "{record} no tiene el campo {field:?}{hint}; tiene: {known}"
                );
                self.report(state, "route.on", message);
                return None;
            };
            if !slot.optional {
                slot = inner;
            }
        }
        if slot.optional {
            let message = say!(
                "a route cannot switch on an optional value",
                "um route não pode escolher por um valor opcional",
                "un route no puede elegir por un valor opcional"
            );
            self.report(state, "route.on", message);
            return None;
        }
        match &slot.ty {
            Type::Enum(values) => Some(values.clone()),
            Type::Bool => Some(vec!["true".to_string(), "false".to_string()]),
            other => {
                let kind = describe(other);
                let message = say!(
                    "a route switches on an enum or a bool, not on this ({kind}); compute the choice in a command step",
                    "um route escolhe por um enum ou um bool, não por isto ({kind}); calcule a escolha em uma etapa de comando",
                    "un route elige por un enum o un bool, no por esto ({kind}); calcula la elección en un paso de comando"
                );
                self.report(state, "route.on", message);
                None
            }
        }
    }

    fn check_join(&mut self, state: &State) {
        if state.join.len() == 1 {
            let message = say!(
                "a join waits for two steps or more",
                "uma junção espera por duas etapas ou mais",
                "una unión espera a dos pasos o más"
            );
            self.report(state, "join", message);
        }
        for message in repeats(&state.join) {
            self.report(state, "join", message);
        }
        for member in &state.join {
            if let Some(found) = self.find(state, "join", member)
                && !found.next.contains(&state.id)
                && !self.is_unsure(&format!("states.{member}"), "next")
            {
                let id = &state.id;
                let message = say!(
                    "{member} must have {id} in its next",
                    "{member} precisa ter {id} no next dela",
                    "{member} debe tener {id} en su next"
                );
                self.report(state, "join", message);
            }
        }
    }

    /// The placeholders of the prompt, of the context and of the rubric, which joins the prompt.
    fn check_texts(&mut self, state: &State) {
        let Work::Agent(agent) = &state.work else {
            return;
        };
        self.check_text(state, &agent.prompt_file, &agent.prompt, 1);
        if let Some(context) = &self.machine.context {
            self.check_text(state, CONTEXT_FILE, context, 1);
        }
        if let Some(rubric) = &agent.rubric {
            for rule in &rubric.rules {
                self.check_text(state, &rubric.file, &rule.check, rule.line);
            }
        }
    }

    fn check_text(&mut self, state: &State, file: &str, text: &str, first_line: usize) {
        let machine = self.machine;
        let names = || {
            let inputs = state.inputs.iter().map(|input| input.name.as_str());
            inputs.chain(machine.params.iter().map(|param| param.name.as_str()))
        };
        for Placeholder {
            name,
            offset,
            doubled,
        } in placeholders(text)
        {
            let is_known = names().any(|known| known == name);
            let message = if doubled
                && !is_known
                && !self.is_unsure("params", name)
                && !self.is_unsure(&format!("states.{}.inputs", state.id), name)
            {
                let (hint, known) = (did_you_mean(name, names()), listed(names()));
                say!(
                    "{{{{{name}}}}} is not a parameter nor an input of this step{hint}; it has: {known}",
                    "{{{{{name}}}}} não é um parâmetro nem uma entrada desta etapa{hint}; ela tem: {known}",
                    "{{{{{name}}}}} no es un parámetro ni una entrada de este paso{hint}; tiene: {known}"
                )
            } else if !doubled && is_known {
                say!(
                    "{{{name}}} has single braces; write {{{{{name}}}}} to put the value there",
                    "{{{name}}} tem chaves simples; escreva {{{{{name}}}}} para pôr o valor ali",
                    "{{{name}}} tiene llaves simples; escribe {{{{{name}}}}} para poner el valor ahí"
                )
            } else {
                continue;
            };
            let mut problem = Diagnostic::new(file, format!("states.{}", state.id), message);
            problem.line = Some(first_line + line_at(text, offset) - 1);
            self.problems.push(problem);
        }
    }
}

fn missing_output(id: &str, port: &str, state: &State) -> String {
    let names = || state.outputs.iter().map(|output| output.name.as_str());
    let (hint, known) = (did_you_mean(port, names()), listed(names()));
    say!(
        "{id} has no output {port:?}{hint}; it has: {known}",
        "{id} não tem a saída {port:?}{hint}; ela tem: {known}",
        "{id} no tiene la salida {port:?}{hint}; tiene: {known}"
    )
}

struct Placeholder<'a> {
    name: &'a str,
    offset: usize,
    /// Written as `{{name}}`, and not as the `{name}` of who forgot a brace.
    doubled: bool,
}

fn placeholders(text: &str) -> Vec<Placeholder<'_>> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(open) = text[from..].find('{') {
        let offset = from + open;
        let doubled = text[offset..].starts_with("{{");
        let (inner, end) = if doubled {
            (offset + 2, "}}")
        } else {
            (offset + 1, "}")
        };
        from = inner;
        if let Some(length) = text[inner..].find(end) {
            let name = &text[inner..inner + length];
            let name = if doubled { name.trim() } else { name };
            if is_identifier(name) {
                found.push(Placeholder {
                    name,
                    offset,
                    doubled,
                });
                from = inner + length + end.len();
            }
        }
    }
    found
}
