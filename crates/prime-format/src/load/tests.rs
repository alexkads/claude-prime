use std::path::Path;

use serde_json::{Value, json};

use crate::types::{describe_record, describe_slot};
use crate::{bind_params, load_machine_dir};

const MACHINE: &str = r#"format = 1
name = "review-loop"
version = 2
description = "Plan, judge twice, and route"

[params]
task = { type = "text" }
max_loc = { type = "int", default = 400 }

[run]
budget = "2h"
max_parallel = 3

[roles]
judge = { model = "opus" }

[types.finding]
severity = "enum(blocker, nit)"
at = "text"

[types.verdict]
decision = "enum(approve, rework)"
findings = "list[finding]"

[states.design]
entry = true
agent = { prompt = "prompts/design.md", model = "sonnet" }
inputs = { rework = "triage.rework?" }
outputs = { plan = "text" }
max_entries = 3
next = ["review-a", "review-b"]

[states.review-a]
agent = { role = "judge", prompt = "prompts/review.md", rubric = "rubrics/quality.toml", name = "judge-a" }
inputs = { plan = "design.plan" }
outputs = { verdict = "verdict" }
max_entries = 3
next = "triage"

[states.review-b]
agent = { role = "judge", prompt = "prompts/review.md", name = "judge-b" }
inputs = { plan = "design.plan" }
outputs = { verdict = "verdict" }
max_entries = 3
next = "triage"

[states.triage]
kind = "command"
run = "sh nodes/triage.sh"
join = ["review-a", "review-b"]
inputs = { a = "review-a.verdict", b = "review-b.verdict" }
outputs = { action = "enum(ship, rework)", rework = "list[finding]" }
max_entries = 3
route = { on = "action", ship = "ship", rework = "design" }

[states.ship]
agent = { prompt = "prompts/ship.md" }
inputs = { plan = "design.plan" }
outputs = { url = "text" }
"#;

const FILES: &[(&str, &str)] = &[
    ("prompts/_context.md", "Task: {{task}}\n"),
    (
        "prompts/design.md",
        "Write a plan under {{max_loc}} lines.\n\nRework: {{rework}}\n",
    ),
    ("prompts/review.md", "Review this plan:\n\n{{plan}}\n"),
    ("prompts/ship.md", "Ship {{plan}}.\n"),
    (
        "rubrics/quality.toml",
        "[[rule]]\nid = \"tests.unpinned\"\ncheck = \"Does a test fail without the fix?\"\ndefault = \"blocker\"\n",
    ),
    (
        "nodes/triage.sh",
        "printf '{\"action\": \"ship\", \"rework\": []}'\n",
    ),
];

/// Text replacements, or (path, content) files.
type Edits<'a> = &'a [(&'a str, &'a str)];

fn write_dir(root: &Path, machine: &str, files: &[(&str, &str)]) {
    std::fs::write(root.join("machine.toml"), machine).unwrap();
    for (path, content) in files {
        let full = root.join(path);
        std::fs::create_dir_all(full.parent().unwrap()).unwrap();
        std::fs::write(full, content).unwrap();
    }
}

fn edited(edits: Edits) -> String {
    let mut machine = MACHINE.to_string();
    for (old, new) in edits {
        assert!(machine.contains(old), "the base machine has no {old:?}");
        machine = machine.replacen(old, new, 1);
    }
    machine
}

/// Load the base machine with `edits` applied to machine.toml and
/// `extra` files written over the base ones; return the diagnostics.
fn problems(edits: &[(&str, &str)], extra: &[(&str, &str)]) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let machine = edited(edits);
    write_dir(dir.path(), &machine, FILES);
    write_dir(dir.path(), &machine, extra);
    match load_machine_dir(dir.path()) {
        Ok(_) => Vec::new(),
        Err(found) => found.iter().map(ToString::to_string).collect(),
    }
}

#[test]
fn the_base_machine_loads() {
    assert_eq!(problems(&[], &[]), [""; 0]);
    let file = (
        "outputs = { url = \"text\" }",
        "outputs = { url = \"file\" }",
    );
    assert_eq!(problems(&[file], &[]), [""; 0]);
}

#[test]
fn every_load_error_names_its_place() {
    let cases: &[(Edits, Edits, &str)] = &[
        (
            &[("format = 1", "format = 2")],
            &[],
            "machine.toml:1: format: this flow uses format 2, and this version of the mod reads up to 1; update the mod",
        ),
        (
            &[("format = 1\n", "")],
            &[],
            "machine.toml: format: missing; the first line of the file is format = 1",
        ),
        (
            &[(
                "next = \"triage\"\n\n[states.review-b]",
                "nxt = \"triage\"\n\n[states.review-b]",
            )],
            &[],
            "machine.toml:38: states.review-a.nxt: unknown field (did you mean \"next\"?)",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { Url = \"text\" }",
            )],
            &[],
            "machine.toml:59: states.ship.outputs.Url: \"Url\" is not a valid name here; use lowercase letters, digits and _",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"Text\" }",
            )],
            &[],
            "machine.toml:59: states.ship.outputs.url: \"Text\" is not a type (did you mean \"text\"?); use text, int, float, bool, file, json, enum(a, b), list[T] or a record of [types]",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"receipt\" }",
            )],
            &[],
            "machine.toml:59: states.ship.outputs.url: there is no type \"receipt\"; a record is declared in [types.receipt]",
        ),
        (
            &[(
                "role = \"judge\", prompt = \"prompts/review.md\", name = \"judge-b\"",
                "role = \"jduge\", prompt = \"prompts/review.md\", name = \"judge-b\"",
            )],
            &[],
            "machine.toml:41: states.review-b.agent.role: there is no role \"jduge\" (did you mean \"judge\"?); [roles] has: judge",
        ),
        (
            &[("prompts/ship.md", "prompts/missing.md")],
            &[],
            "machine.toml:57: states.ship.agent.prompt: cannot read prompts/missing.md: ",
        ),
        (
            &[("prompts/ship.md", "../ship.md")],
            &[],
            "machine.toml:57: states.ship.agent.prompt: \"../ship.md\" must be a file inside the folder of the flow, with a relative path",
        ),
        (
            &[("run = \"sh nodes/triage.sh\"", "run = \"  \"")],
            &[],
            "machine.toml:49: states.triage.run: write the command line the step runs",
        ),
        (
            &[("kind = \"command\"", "kind = \"python\"")],
            &[],
            "machine.toml:48: states.triage.kind: Python steps were removed; write the step as kind = \"command\"",
        ),
        (
            &[("kind = \"command\"\n", "")],
            &[],
            "machine.toml:48: states.triage.run: a step with run also needs kind = \"command\"",
        ),
        (
            &[("a = \"review-a.verdict\"", "a = \"review-a.verdikt\"")],
            &[],
            "machine.toml:51: states.triage.inputs.a: review-a has no output \"verdikt\" (did you mean \"verdict\"?); it has: verdict",
        ),
        (
            &[("a = \"review-a.verdict\"", "a = \"review-c.verdict\"")],
            &[],
            "machine.toml:51: states.triage.inputs.a: there is no step \"review-c\" (did you mean \"review-a\"?); the flow has: design, review-a, review-b, triage, ship",
        ),
        (
            &[("rework = \"triage.rework?\"", "rework = \"triage.rework\"")],
            &[],
            "machine.toml:28: states.design.inputs.rework: this step starts the flow, and nothing has been delivered yet; add ? at the end",
        ),
        (
            &[(", rework = \"design\" }", " }")],
            &[],
            "machine.toml:54: states.triage.route: every value needs a step, and these have none: rework",
        ),
        (
            &[(
                ", rework = \"design\" }",
                ", rework = \"design\", hold = \"ship\" }",
            )],
            &[],
            "machine.toml:54: states.triage.route.hold: \"hold\" is not a value of action; it has: ship, rework",
        ),
        (
            &[("route = { on = \"action\"", "route = { on = \"rework\"")],
            &[],
            "machine.toml:54: states.triage.route.on: a route switches on an enum or a bool, not on this (a list of finding objects); compute the choice in a command step",
        ),
        (
            &[(
                "next = \"triage\"\n\n[states.triage]",
                "next = \"ship\"\n\n[states.triage]",
            )],
            &[],
            "machine.toml:50: states.triage.join: review-b must have triage in its next",
        ),
        (
            &[(
                "join = [\"review-a\", \"review-b\"]",
                "join = [\"review-a\"]",
            )],
            &[],
            "machine.toml:45: states.review-b.next: triage waits for review-a; put review-b in its join too, or go to another step",
        ),
        (
            &[(
                "next = [\"review-a\", \"review-b\"]",
                "next = [\"review-a\"]",
            )],
            &[],
            "machine.toml:40: states.review-b: nothing leads to this step; name it in the next or in the route of another one",
        ),
        (
            &[],
            &[("prompts/ship.md", "Ship {{plann}}.\n")],
            "prompts/ship.md:1: states.ship: {{plann}} is not a parameter nor an input of this step (did you mean \"plan\"?); it has: plan, task, max_loc",
        ),
        (
            &[],
            &[("prompts/ship.md", "Ship {plan}.\n")],
            "prompts/ship.md:1: states.ship: {plan} has single braces; write {{plan}} to put the value there",
        ),
        (
            &[("entry = true\n", "")],
            &[],
            "machine.toml:25: states: no step starts the flow; put entry = true in the first one",
        ),
        (
            &[("budget = \"2h\"", "budget = \"2 hours\"")],
            &[],
            "machine.toml:11: run.budget: \"2 hours\" is not a duration; write it as 90s, 30m, 6h, 1d or 1h30m",
        ),
        (
            &[],
            &[(
                "rubrics/quality.toml",
                "[[rule]]\nid = \"a\"\ncheck = \"b\"\ndefault = \"high\"\n",
            )],
            "rubrics/quality.toml:4: rule[0].default: \"high\" is not a severity; use one of blocker, major, minor, nit",
        ),
        (
            &[],
            &[(
                "rubrics/quality.toml",
                "[[rule]]\nid = \"a\"\ncheck = \"Does {{nope}} hold?\"\ndefault = \"blocker\"\n",
            )],
            "rubrics/quality.toml:3: states.review-a: {{nope}} is not a parameter nor an input of this step; it has: plan, task, max_loc",
        ),
        (
            &[(
                "rework = \"list[finding]\" }",
                "rework = \"list[finding]\", report = \"file\" }",
            )],
            &[],
            "machine.toml:52: states.triage.outputs.report: a command step cannot have a file output; only what a subagent delivers is copied",
        ),
        (
            &[("name = \"judge-b\"", "name = \"judge-a\"")],
            &[],
            "machine.toml:41: states.review-b.agent.name: \"judge-a\" is already the name in the step \"review-a\"",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"list[file]\" }",
            )],
            &[],
            "machine.toml:59: states.ship.outputs.url: a file inside a list or a record (url[]) is not copied on delivery; make each file an output of its own",
        ),
        (
            &[("at = \"text\"", "at = \"file\"")],
            &[],
            "machine.toml:36: states.review-a.outputs.verdict: a file inside a list or a record (verdict.findings[].at) is not copied on delivery; make each file an output of its own",
        ),
        (
            &[(
                "max_entries = 3\nnext",
                "max_entries = 3\nbudget = \"3h\"\nnext",
            )],
            &[],
            "machine.toml:31: states.design.budget: more than the budget of the whole flow; raise run.budget or lower this one",
        ),
        (
            &[("default = 400", "default = \"400\"")],
            &[],
            "machine.toml:8: params.max_loc.default: expected a whole number, got the text \"400\"",
        ),
        (
            &[(
                "outputs = { url = \"text\" }",
                "outputs = { url = \"text\" }\nroute = { on = \"url\" }\nnext = \"design\"",
            )],
            &[],
            "machine.toml:60: states.ship.route: a route needs a <value> = \"<step>\" for each value",
        ),
        (
            &[("at = \"text\"", "at = \"text\"\nnested = \"finding?\"")],
            &[],
            "machine.toml:17: types.finding: a record cannot contain itself, directly or through another one",
        ),
        (
            &[("format = 1\n", "format = 1\nname = [\n")],
            &[],
            "machine.toml:3: not valid TOML: ",
        ),
        (
            &[("max_entries = 3\nroute", "route")],
            &[],
            "machine.toml:47: states.triage: this step can run again in a loop; say how many times at most, as max_entries = 3",
        ),
        (
            &[(
                "inputs = { plan = \"design.plan\" }\noutputs = { url = \"text\" }",
                "inputs = { plan = \"late.text\" }\noutputs = { url = \"text\" }\nnext = \"late\"\n\n[states.late]\nagent = { prompt = \"prompts/late.md\" }\noutputs = { text = \"text\" }",
            )],
            &[("prompts/late.md", "x")],
            "machine.toml:58: states.ship.inputs.plan: the flow can get to ship without running late; add ? at the end, or make every path go through late",
        ),
        (
            &[("model = \"opus\"", "model = \"gpt-5\"")],
            &[],
            "machine.toml:15: roles.judge.model: \"gpt-5\" is not a model that runs here; use haiku, sonnet, opus, fable or a claude-* id",
        ),
        (
            &[("max_parallel = 3", "max_paralel = 3")],
            &[],
            "machine.toml:12: run.max_paralel: unknown field (did you mean \"max_parallel\"?)",
        ),
        (
            &[(
                "run = \"sh nodes/triage.sh\"",
                "run = \"sh nodes/triage.sh\"\nbudget = \"20m\"",
            )],
            &[],
            "machine.toml:50: states.triage.budget: a command step takes at most 9 minutes",
        ),
        (
            &[(
                "outputs = { plan = \"text\" }",
                "outputs = { plan = \"text?\" }",
            )],
            &[],
            "machine.toml:35: states.review-a.inputs.plan: design.plan is optional, so this input is too; add ? at the end",
        ),
        (
            &[(
                "action = \"enum(ship, rework)\"",
                "action = \"enum(ship, rework)?\"",
            )],
            &[],
            "machine.toml:54: states.triage.route.on: a route cannot switch on an optional value",
        ),
    ];
    for (edits, extra, expected) in cases {
        let found = problems(edits, extra);
        assert!(
            found.iter().any(|problem| problem.starts_with(expected)),
            "expected {expected:?} in {found:#?}"
        );
    }
}

#[test]
fn every_problem_comes_at_once_in_the_order_of_the_file() {
    let found = problems(
        &[
            ("name = \"review-loop\"", "name = \"Review Loop\""),
            ("max_parallel", "max_paralel"),
            (
                "plan = \"design.plan\" }\noutputs = { url",
                "plan = \"desing.plan\" }\noutputs = { url",
            ),
        ],
        &[("prompts/ship.md", "First line.\n\nShip {{plann}}.\n")],
    );
    assert_eq!(
        found,
        [
            "machine.toml:2: name: \"Review Loop\" is not a name for a flow; use lowercase letters, digits and -, up to 64 characters",
            "machine.toml:12: run.max_paralel: unknown field (did you mean \"max_parallel\"?)",
            "machine.toml:58: states.ship.inputs.plan: there is no step \"desing\" (did you mean \"design\"?); the flow has: design, review-a, review-b, triage, ship",
            "prompts/ship.md:3: states.ship: {{plann}} is not a parameter nor an input of this step (did you mean \"plan\"?); it has: plan, task, max_loc",
        ]
    );
}

#[test]
fn an_output_may_be_optional_and_have_a_description() {
    let edits: Edits = &[
        (
            "outputs = { plan = \"text\" }",
            "outputs = { plan = \"text\", risk = { type = \"text?\", description = \"What may break.\" } }",
        ),
        (
            "inputs = { plan = \"design.plan\" }\noutputs = { url",
            "inputs = { plan = \"design.plan\", risk = \"design.risk?\" }\noutputs = { url",
        ),
        (
            "at = \"text\"",
            "at = { type = \"text\", description = \"File and line.\" }",
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    write_dir(dir.path(), &edited(edits), FILES);
    let machine = load_machine_dir(dir.path()).unwrap();
    let risk = &machine.state("design").unwrap().outputs[1].slot;
    assert!(risk.optional);
    assert_eq!(
        describe_slot("risk", risk),
        "`risk`: text. What may break. (optional: leave it out when there is none)"
    );
    assert!(
        describe_record("finding", &machine.records).ends_with("  - `at`: text. File and line.\n")
    );
}

/// Loads a flow made of these states, each with a prompt in `p.md`.
fn flow(states: &str) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let head = "format = 1\nname = \"f\"\nversion = 1\ndescription = \"d\"\n";
    let files = [("p.md", "Do it.")];
    write_dir(dir.path(), &format!("{head}{states}"), &files);
    match load_machine_dir(dir.path()) {
        Ok(_) => Vec::new(),
        Err(found) => found.iter().map(ToString::to_string).collect(),
    }
}

const CHOOSE: &str = r#"
[states.choose]
entry = true
kind = "command"
run = "printf '{\"big\": true}'"
outputs = { big = "bool" }
route = { on = "big", true = "deep", false = "quick" }

[states.deep]
agent = { prompt = "p.md" }
outputs = { text = "text" }
next = "end"

[states.quick]
agent = { prompt = "p.md" }
outputs = { text = "text" }
next = "end"

[states.end]
agent = { prompt = "p.md" }
"#;

#[test]
fn a_flow_that_could_not_get_to_the_end_is_refused() {
    let joined = flow(&format!("{CHOOSE}join = [\"deep\", \"quick\"]\n"));
    assert_eq!(joined.len(), 1, "{joined:#?}");
    assert!(
        joined[0].starts_with(
            "machine.toml:25: states.end.join: deep and quick never run in the same pass"
        ),
        "{joined:#?}"
    );
    assert_eq!(
        flow(&format!(
            "{CHOOSE}inputs = {{ a = \"deep.text\", b = \"quick.text?\" }}\n"
        )),
        [
            "machine.toml:25: states.end.inputs.a: the flow can get to end without running deep; add ? at the end, or make every path go through deep"
        ]
    );
    assert_eq!(
        flow(&format!(
            "{CHOOSE}inputs = {{ a = \"deep.text?\", b = \"quick.text?\" }}\n"
        )),
        [""; 0]
    );
}

#[test]
fn what_a_foreach_step_delivers_can_feed_another_one() {
    let found = flow(
        r#"
[states.list]
entry = true
agent = { prompt = "p.md" }
outputs = { items = "list[text]" }
next = "each"

[states.each]
agent = { prompt = "p.md" }
inputs = { item = "list.items" }
outputs = { score = "int", note = "text" }
foreach = { over = "item", max = 5 }
next = "again"

[states.again]
agent = { prompt = "p.md" }
inputs = { score = "each.score" }
foreach = { over = "score", max = 5 }
"#,
    );
    assert_eq!(found, [""; 0]);
}

#[test]
fn the_parameters_are_checked() {
    let dir = tempfile::tempdir().unwrap();
    write_dir(dir.path(), MACHINE, FILES);
    let machine = load_machine_dir(dir.path()).unwrap();
    let bind = |params: Value| bind_params(&machine, params.as_object().unwrap());
    assert_eq!(
        bind(json!({ "task": "t" })).map(Value::Object),
        Ok(json!({ "task": "t", "max_loc": 400 }))
    );
    assert_eq!(
        bind(json!({})).unwrap_err(),
        ["task: required; write task=<text>"]
    );
    assert_eq!(
        bind(json!({ "task": "t", "max_loc": "lots", "tsak": "t" })).unwrap_err(),
        [
            "tsak: not a parameter of this flow (did you mean \"task\"?); it has: task, max_loc",
            "max_loc: expected a whole number, got the text \"lots\"",
        ]
    );
}

/// A relative in-dir path that leaves the machine dir through a symlink is
/// refused before any text is read.
#[test]
#[cfg(unix)]
fn a_symlink_pointing_outside_the_dir_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().with_extension("secret");
    std::fs::write(&outside, "SECRET-OUTSIDE-THE-MACHINE-DIR {task}").unwrap();
    write_dir(dir.path(), MACHINE, FILES);
    let symlink = dir.path().join("prompts/design.md");
    std::fs::remove_file(&symlink).unwrap();
    std::os::unix::fs::symlink(&outside, &symlink).unwrap();
    match load_machine_dir(dir.path()) {
        Ok(_) => panic!("a symlink pointing outside the machine dir loaded"),
        Err(found) => {
            let lines: Vec<String> = found.iter().map(ToString::to_string).collect();
            assert!(
                lines
                    .iter()
                    .any(|line| line.contains("must be a file inside the folder of the flow")),
                "the symlink must name its escape: {lines:?}"
            );
            for line in &lines {
                assert!(
                    !line.contains("SECRET-OUTSIDE"),
                    "the outside content must never be read: {line:?}"
                );
            }
        }
    }
}

/// The guard does not regress the missing-file report: a machine naming a
/// nonexistent file still reports the file, not a silent drop.
#[test]
fn a_missing_file_still_reports_its_own_diagnostic() {
    let lines = problems(
        &[(
            "prompt = \"prompts/design.md\"",
            "prompt = \"prompts/missing.md\"",
        )],
        &[],
    );
    assert!(
        lines.iter().any(|line| line.contains("prompts/missing.md")),
        "the missing file must be named: {lines:?}"
    );
}
