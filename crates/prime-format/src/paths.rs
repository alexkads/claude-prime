//! Follows every way a flow can go, before it runs.
//!
//! The flow is taken as steps that only read and write names: which value a route chooses is never known,
//! so everything here holds for all the values together.

use std::collections::{BTreeMap, BTreeSet};

use crate::load::MACHINE_FILE;
use crate::machine::{Diagnostic, Machine, State};
use crate::say;

/// A set of steps, by their place in the file.
type Steps = BTreeSet<usize>;

/// Checks a flow whose names are all right.
pub(crate) fn check(machine: &Machine, problems: &mut Vec<Diagnostic>) {
    let paths = Paths::new(machine);
    let mut report = |state: &State, key: &str, message: String| {
        let at = format!("states.{}{key}", state.id);
        problems.push(Diagnostic::new(MACHINE_FILE, at, message));
    };
    let reached = paths.reach(&paths.entries, None);
    for (i, state) in machine.states.iter().enumerate() {
        if !reached.contains(&i) {
            let message = say!(
                "nothing leads to this step; name it in the next or in the route of another one",
                "nada leva a esta etapa; cite-a no next ou no route de outra",
                "nada lleva a este paso; nómbralo en el next o en el route de otro"
            );
            report(state, "", message);
        }
    }
    if reached.len() < machine.states.len() {
        return;
    }
    for (i, state) in machine.states.iter().enumerate() {
        if state.max_entries.is_none() && paths.reach(&paths.after[i], None).contains(&i) {
            let message = say!(
                "this step can run again in a loop; say how many times at most, as max_entries = 3",
                "esta etapa pode rodar de novo em uma volta; diga quantas vezes no máximo, como max_entries = 3",
                "este paso puede ejecutarse de nuevo en un bucle; di cuántas veces como máximo, como max_entries = 3"
            );
            report(state, "", message);
        }
    }
    let mut has_dead_join = false;
    for (i, state) in machine.states.iter().enumerate() {
        if let Some((a, b)) = paths.apart(i) {
            let (a, b) = (&machine.states[a].id, &machine.states[b].id);
            let message = say!(
                "{a} and {b} never run in the same pass, so this step would wait forever; go to it with next from each one, without join",
                "{a} e {b} nunca rodam na mesma passagem, então esta etapa esperaria para sempre; chegue a ela com next de cada uma, sem join",
                "{a} y {b} nunca se ejecutan en la misma pasada, así que este paso esperaría para siempre; llega a él con next desde cada uno, sin join"
            );
            report(state, ".join", message);
            has_dead_join = true;
        }
    }
    // After a join that never opens, every input would look missing.
    if has_dead_join {
        return;
    }
    let before = paths.before();
    for (i, state) in machine.states.iter().enumerate() {
        let mut certain = None;
        for input in state.inputs.iter().filter(|input| !input.optional) {
            let source = paths.places[input.state.as_str()];
            if before[i].contains(&source)
                || certain
                    .get_or_insert_with(|| paths.certain(i, &before[i]))
                    .contains(&source)
            {
                continue;
            }
            let (id, from) = (&state.id, &input.state);
            let message = say!(
                "the flow can get to {id} without running {from}; add ? at the end, or make every path go through {from}",
                "o fluxo pode chegar a {id} sem rodar {from}; ponha ? no fim, ou faça todo caminho passar por {from}",
                "el flujo puede llegar a {id} sin ejecutar {from}; pon ? al final, o haz que todo camino pase por {from}"
            );
            report(state, &format!(".inputs.{}", input.name), message);
        }
    }
}

struct Paths<'a> {
    places: BTreeMap<&'a str, usize>,
    entries: Steps,
    /// Where `next` leads: to all of them.
    next: Vec<Steps>,
    /// Where the route leads: to one of them.
    arms: Vec<Steps>,
    /// `next` and `arms` together.
    after: Vec<Steps>,
    join: Vec<Steps>,
    /// The steps whose outputs each one requires.
    requires: Vec<Steps>,
}

impl<'a> Paths<'a> {
    fn new(machine: &'a Machine) -> Self {
        let states = &machine.states;
        let places: BTreeMap<&str, usize> = states
            .iter()
            .enumerate()
            .map(|(i, state)| (state.id.as_str(), i))
            .collect();
        let find = |ids: &mut dyn Iterator<Item = &String>| -> Steps {
            ids.filter_map(|id| places.get(id.as_str()).copied())
                .collect()
        };
        let next: Vec<Steps> = states.iter().map(|s| find(&mut s.next.iter())).collect();
        let arms: Vec<Steps> = states
            .iter()
            .map(|s| {
                let arms = s.route.iter().flat_map(|route| &route.arms);
                find(&mut arms.map(|(_, target)| target))
            })
            .collect();
        Self {
            entries: (0..states.len()).filter(|i| states[*i].entry).collect(),
            after: next.iter().zip(&arms).map(|(a, b)| a | b).collect(),
            join: states.iter().map(|s| find(&mut s.join.iter())).collect(),
            requires: states
                .iter()
                .map(|s| {
                    let required = s.inputs.iter().filter(|input| !input.optional);
                    find(&mut required.map(|input| &input.state))
                })
                .collect(),
            next,
            arms,
            places,
        }
    }

    /// Everything the flow can get to from these steps, themselves included, without going through `without`.
    fn reach(&self, from: &Steps, without: Option<usize>) -> Steps {
        let mut reached = Steps::new();
        let mut queue: Vec<usize> = from.iter().copied().collect();
        while let Some(i) = queue.pop() {
            if Some(i) != without && reached.insert(i) {
                queue.extend(&self.after[i]);
            }
        }
        reached
    }

    /// Two members of the join `i` that only different values of a route lead to.
    fn apart(&self, i: usize) -> Option<(usize, usize)> {
        let members: Vec<usize> = self.join[i].iter().copied().collect();
        let reach: Vec<Steps> = (0..self.after.len())
            .map(|from| self.reach(&Steps::from([from]), Some(i)))
            .collect();
        // Two steps that start together, one leading to each member.
        let forks = |starts: &Steps, a: usize, b: usize| {
            starts.iter().any(|x| {
                reach[*x].contains(&a) && starts.iter().any(|y| x != y && reach[*y].contains(&b))
            })
        };
        members.iter().enumerate().find_map(|(n, a)| {
            let b = members[n + 1..].iter().find(|b| {
                !(reach[*a].contains(b)
                    || reach[**b].contains(a)
                    || forks(&self.entries, *a, **b)
                    || self.next.iter().any(|starts| forks(starts, *a, **b)))
            })?;
            Some((*a, *b))
        })
    }

    /// The steps that have run whenever each step starts, whatever the path.
    fn before(&self) -> Vec<Steps> {
        let count = self.after.len();
        let all: Steps = (0..count).collect();
        let mut from = vec![Steps::new(); count];
        for (i, targets) in self.after.iter().enumerate() {
            for target in targets {
                from[*target].insert(i);
            }
        }
        let mut before = vec![all.clone(); count];
        loop {
            let mut changed = false;
            for i in 0..count {
                let with_itself = |p: &usize| {
                    let mut set = before[*p].clone();
                    set.insert(*p);
                    set
                };
                let now = if self.entries.contains(&i) {
                    Steps::new()
                } else if self.join[i].is_empty() {
                    from[i]
                        .iter()
                        .map(with_itself)
                        .fold(all.clone(), |a, b| &a & &b)
                } else {
                    self.join[i].iter().flat_map(with_itself).collect()
                };
                if now != before[i] {
                    before[i] = now;
                    changed = true;
                }
            }
            if !changed {
                return before;
            }
        }
    }

    /// The steps that end up running on every path that gets to `target`, even if `target` has to wait for
    /// them: the flow holds a step whose input is still being made.
    fn certain(&self, target: usize, before: &Steps) -> Steps {
        let mut certain: Steps = before | &self.entries;
        certain.remove(&target);
        loop {
            let mut more: Steps = certain
                .iter()
                .flat_map(|i| {
                    self.next[*i]
                        .iter()
                        .copied()
                        .chain(self.in_all_arms(*i, target))
                })
                .filter(|i| {
                    *i != target
                        && !certain.contains(i)
                        && self.join[*i].is_subset(&certain)
                        && self.requires[*i].is_subset(&certain)
                })
                .collect();
            if more.is_empty() {
                return certain;
            }
            certain.append(&mut more);
        }
    }

    /// The steps that run whatever the route of `i` chooses, while `waiting` has not finished.
    fn in_all_arms(&self, i: usize, waiting: usize) -> Steps {
        self.arms[i]
            .iter()
            .map(|arm| self.follows(*arm, waiting))
            .reduce(|a, b| &a & &b)
            .unwrap_or_default()
    }

    /// The steps that always run once `start` runs, while `waiting` has not finished.
    fn follows(&self, start: usize, waiting: usize) -> Steps {
        let count = self.after.len();
        let mut follows: Vec<Steps> = (0..count)
            .map(|i| self.reach(&Steps::from([i]), None))
            .collect();
        follows[waiting] = Steps::from([waiting]);
        loop {
            let mut changed = false;
            for i in (0..count).filter(|i| *i != waiting) {
                let mut now = Steps::from([i]);
                for target in &self.next[i] {
                    // A join also depends on its other members.
                    if self.join[*target].is_empty() {
                        now.extend(&follows[*target]);
                    }
                }
                now.extend(
                    self.arms[i]
                        .iter()
                        .map(|arm| follows[*arm].clone())
                        .reduce(|a, b| &a & &b)
                        .unwrap_or_default(),
                );
                if now != follows[i] {
                    follows[i] = now;
                    changed = true;
                }
            }
            if !changed {
                return std::mem::take(&mut follows[start]);
            }
        }
    }
}
